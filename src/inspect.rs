use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::{self, Read, Write};

use anyhow::Result;
use tracing::debug;

use crate::budget::Budget;
use crate::capture::{Capture, check_item, check_size, decoded_end, regular_entry};
use crate::display::{Phase, Progress};
use crate::engine::{Archive, EngineErrorKind, Entry, ExtractOutput, ItemResult, resource_error};
use crate::i18n::tr;
use crate::probe::{Candidate, Survey};
use crate::source::{ChunkWriter, Source};

type Observation = (u64, Option<Candidate>);
type CachedSurvey = (Vec<Observation>, BTreeMap<u32, Source>);

// Allow space for B-tree nodes and shared Source storage even for empty items.
const CACHE_ENTRY_BYTES: u64 = size_of::<(u32, Source)>() as u64 * 2;
const MAX_ORDINARY_CACHE_BYTES: u64 = 64 * 1024 * 1024;

enum CacheLimit {
    Ordinary,
    StandardVolumes,
}

impl CacheLimit {
    fn byte_allowance(
        &self,
        entries: &[Entry],
        indices: &[u32],
        available: u64,
    ) -> io::Result<Option<u64>> {
        let ceiling = match self {
            Self::Ordinary => (available / 4).min(MAX_ORDINARY_CACHE_BYTES),
            Self::StandardVolumes => available,
        };
        let metadata = (indices.len() as u64).saturating_mul(CACHE_ENTRY_BYTES);
        let Some(data) = ceiling.checked_sub(metadata) else {
            return Ok(None);
        };

        // A batch with unknown sizes can still fit. Its actual bytes use the same allowance.
        let mut remaining = data;
        for &index in indices {
            let size = regular_entry(entries, index)?.size.unwrap_or_default();
            let Some(unused) = remaining.checked_sub(size) else {
                return Ok(None);
            };
            remaining = unused;
        }
        Ok(Some(data))
    }
}

/// Inspect ascending item indices without retaining any of their decoded data.
pub(crate) fn survey(
    archive: &mut Archive<'_>,
    entries: &[Entry],
    indices: &[u32],
    budget: &Budget,
) -> Result<Vec<Observation>> {
    Ok(survey_items(archive, entries, indices, budget, None)?.0)
}

/// Inspect ascending item indices and retain their data if the complete batch fits.
pub(crate) fn survey_cached(
    archive: &mut Archive<'_>,
    entries: &[Entry],
    indices: &[u32],
    budget: &Budget,
    standard_volumes: bool,
) -> Result<CachedSurvey> {
    let limit = if standard_volumes {
        CacheLimit::StandardVolumes
    } else {
        CacheLimit::Ordinary
    };
    survey_items(archive, entries, indices, budget, Some(limit))
}

fn survey_items(
    archive: &mut Archive<'_>,
    entries: &[Entry],
    indices: &[u32],
    budget: &Budget,
    limit: Option<CacheLimit>,
) -> Result<CachedSurvey> {
    if indices.is_empty() {
        return Ok((Vec::new(), BTreeMap::new()));
    }
    let mut output = SurveyOutput::new(entries, indices, budget)?;
    if let Some(limit) = limit
        && let Some(available) =
            limit.byte_allowance(entries, indices, budget.available_growth()?)?
    {
        output.cache = Some(SurveyCache::new(budget, available));
    }
    budget.preflight(1)?;
    match archive.extract(indices, &mut output) {
        Err(error)
            if error.kind() == EngineErrorKind::Resource
                && output.cache.as_ref().is_some_and(SurveyCache::has_data) =>
        {
            output.reset();
            debug!(?error, "{}", tr!("inspect-retry-without-cache"));
            budget.preflight(1)?;
            archive.extract(indices, &mut output)?;
        }
        result => result?,
    }
    Ok(output.into_result()?)
}

/// Inspect physically ordered slices as one byte stream.
pub(crate) fn survey_group(
    archive: &mut Archive<'_>,
    entries: &[Entry],
    indices_in_volume_order: &[u32],
    budget: &Budget,
    cached: &BTreeMap<u32, Source>,
    length: u64,
) -> Result<Option<Candidate>> {
    if indices_in_volume_order
        .iter()
        .all(|index| cached.contains_key(index))
    {
        return survey_cached_group(indices_in_volume_order, cached, length);
    }
    if indices_in_volume_order
        .windows(2)
        .any(|pair| pair[0] >= pair[1])
        && length <= budget.available_growth()?
    {
        match capture(archive, entries, indices_in_volume_order, budget) {
            Ok(files) => return survey_cached_group(indices_in_volume_order, &files, length),
            Err(error) if resource_error(&error) => {
                debug!(?error, "{}", tr!("inspect-stream-volume-parts"));
            }
            Err(error) => return Err(error),
        }
    }

    let mut survey = Survey::new();
    let mut total = 0;
    // Each native call needs ascending indices. Preserve physical order between calls.
    for batch in indices_in_volume_order.chunk_by(|previous, next| previous < next) {
        let prefix = group_batch(archive, entries, batch, budget, &mut survey, &mut total)?;
        // A handler can deliver the batch out of order. Revisit only the unconsumed suffix.
        for index in &batch[prefix..] {
            group_batch(
                archive,
                entries,
                std::slice::from_ref(index),
                budget,
                &mut survey,
                &mut total,
            )?;
        }
    }
    Ok(survey.finish())
}

fn survey_cached_group(
    indices: &[u32],
    cached: &BTreeMap<u32, Source>,
    length: u64,
) -> Result<Option<Candidate>> {
    let mut progress = Progress::new(Phase::Scan);
    progress.total(None, Some(length));
    let mut scanned = 0;
    let mut survey = Survey::new();
    let mut buffer = [0; 64 * 1024];
    for index in indices {
        let source = cached.get(index).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                tr!("inspect-cache-missing-part", index = index),
            )
        })?;
        let mut cursor = source.open_cursor();
        loop {
            let count = cursor.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            survey.feed(&buffer[..count]);
            scanned += count as u64;
            progress.completed(None, Some(scanned));
        }
    }
    Ok(survey.finish())
}

fn group_batch(
    archive: &mut Archive<'_>,
    entries: &[Entry],
    batch: &[u32],
    budget: &Budget,
    survey: &mut Survey,
    total: &mut u64,
) -> Result<usize> {
    budget.preflight((batch.len().div_ceil(8) as u64).max(1))?;
    let mut output = GroupSurvey {
        entries,
        delivery: Delivery::new(batch)?,
        survey,
        total,
        next: 0,
        active: None,
    };
    archive.extract(batch, &mut output)?;
    output.delivery.check_complete()?;
    Ok(output.next)
}

struct GroupSurvey<'a> {
    entries: &'a [Entry],
    delivery: Delivery<'a>,
    survey: &'a mut Survey,
    total: &'a mut u64,
    next: usize,
    active: Option<ActiveItem<'a>>,
}

impl ExtractOutput for GroupSurvey<'_> {
    fn start(&mut self, index: u32) -> io::Result<&str> {
        let item = ActiveItem::start(self.entries, &self.delivery, index)?;
        let path = &item.entry.path;
        self.active = Some(item);
        Ok(path)
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let active = self.active.as_mut().ok_or_else(no_active_item)?;
        active.actual = decoded_end(active.actual, bytes)?;
        if active.slot == self.next {
            *self.total = decoded_end(*self.total, bytes)?;
            self.survey.feed(bytes);
        }
        Ok(bytes.len())
    }

    fn finish(&mut self, index: u32, result: ItemResult) -> io::Result<()> {
        let active = self.active.take().ok_or_else(no_active_item)?;
        let active = active.checked(index, result)?;
        self.delivery.complete(active.slot);
        if active.slot == self.next {
            self.next += 1;
        }
        Ok(())
    }
}

/// Capture a batch of whole entries with a single native extraction call.
pub(crate) fn capture(
    archive: &mut Archive<'_>,
    entries: &[Entry],
    indices: &[u32],
    budget: &Budget,
) -> Result<BTreeMap<u32, Source>> {
    if indices.is_empty() {
        return Ok(BTreeMap::new());
    }
    let selected = ordered_indices(indices, budget)?;
    let declared = selected.iter().try_fold(0_u64, |total, &index| {
        let entry = regular_entry(entries, index)?;
        total
            .checked_add(entry.size.unwrap_or_default())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::OutOfMemory,
                    tr!("inspect-total-length-overflow"),
                )
            })
    })?;
    budget.preflight(declared.max(1))?;
    let mut output = Capture::new(budget, entries, None);
    archive.extract(&selected, &mut output)?;
    if let Some(index) = selected
        .iter()
        .find(|index| !output.files.contains_key(index))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            tr!("extract-entry-data-missing", entry = index),
        )
        .into());
    }
    Ok(output.files)
}

/// Retain a candidate byte range while decoding and validating the complete original item.
pub(crate) fn capture_range(
    archive: &mut Archive<'_>,
    entry: &Entry,
    offset: u64,
    length: u64,
    budget: &Budget,
) -> Result<Source> {
    let end = offset.checked_add(length).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, tr!("inspect-range-overflow"))
    })?;
    if let Some(expected) = entry.size
        && end > expected
    {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            tr!(
                "inspect-range-exceeds-declared-length",
                path = entry.path,
                expected = expected,
                end = end,
            ),
        )
        .into());
    }
    budget.preflight(length.max(1))?;
    let mut output = Capture::new(budget, std::slice::from_ref(entry), Some(offset..end));
    archive.extract(&[entry.index], &mut output)?;
    output.files.remove(&entry.index).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            tr!("inspect-incomplete-range", index = entry.index),
        )
        .into()
    })
}

struct SurveyOutput<'a> {
    entries: &'a [Entry],
    delivery: Delivery<'a>,
    observations: Vec<Observation>,
    active: Option<ActiveSurvey<'a>>,
    cache: Option<SurveyCache<'a>>,
}

struct ActiveSurvey<'a> {
    item: ActiveItem<'a>,
    survey: Survey,
}

impl<'a> SurveyOutput<'a> {
    fn new(entries: &'a [Entry], indices: &'a [u32], budget: &Budget) -> io::Result<Self> {
        let mut observations = metadata_vec(indices.len(), budget)?;
        observations.resize(indices.len(), (0, None));
        budget.preflight(indices.len().div_ceil(8) as u64)?;
        Ok(Self {
            entries,
            delivery: Delivery::new(indices)?,
            observations,
            active: None,
            cache: None,
        })
    }

    fn reset(&mut self) {
        self.cache = None;
        self.active = None;
        self.delivery.reset();
    }

    fn into_result(self) -> io::Result<CachedSurvey> {
        self.delivery.check_complete()?;
        let files = self.cache.map(|cache| cache.files).unwrap_or_default();
        Ok((self.observations, files))
    }

    fn update_cache(
        &mut self,
        update: impl FnOnce(&mut SurveyCache<'a>) -> io::Result<()>,
    ) -> io::Result<()> {
        let Some(cache) = &mut self.cache else {
            return Ok(());
        };
        match update(cache) {
            Err(error) if error.kind() == io::ErrorKind::OutOfMemory => {
                self.cache = None;
                debug!(?error, "{}", tr!("inspect-continue-without-cache"));
                Ok(())
            }
            result => result,
        }
    }
}

impl ExtractOutput for SurveyOutput<'_> {
    fn start(&mut self, index: u32) -> io::Result<&str> {
        let item = ActiveItem::start(self.entries, &self.delivery, index)?;
        let path = &item.entry.path;
        if let Some(cache) = &mut self.cache {
            cache.writer = Some(ChunkWriter::new(cache.budget, item.entry.size));
        }
        self.active = Some(ActiveSurvey {
            item,
            survey: Survey::new(),
        });
        Ok(path)
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let active = self.active.as_mut().ok_or_else(no_active_item)?;
        active.item.actual = decoded_end(active.item.actual, bytes)?;
        active.survey.feed(bytes);
        self.update_cache(|cache| cache.write(bytes))?;
        Ok(bytes.len())
    }

    fn finish(&mut self, index: u32, result: ItemResult) -> io::Result<()> {
        let active = self.active.take().ok_or_else(no_active_item)?;
        let item = active.item.checked(index, result)?;
        self.update_cache(|cache| cache.finish(index))?;
        self.observations[item.slot] = (item.actual, active.survey.finish());
        self.delivery.complete(item.slot);
        Ok(())
    }
}

struct SurveyCache<'a> {
    budget: &'a Budget,
    remaining: u64,
    files: BTreeMap<u32, Source>,
    writer: Option<ChunkWriter<'a>>,
    has_data: bool,
}

impl<'a> SurveyCache<'a> {
    fn new(budget: &'a Budget, available: u64) -> Self {
        Self {
            budget,
            remaining: available,
            files: BTreeMap::new(),
            writer: None,
            has_data: false,
        }
    }

    fn has_data(&self) -> bool {
        self.has_data || !self.files.is_empty()
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let remaining = self
            .remaining
            .checked_sub(bytes.len() as u64)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::OutOfMemory,
                    tr!("inspect-cache-budget-reached"),
                )
            })?;
        self.writer
            .as_mut()
            .ok_or_else(no_active_item)?
            .write_all(bytes)?;
        self.remaining = remaining;
        self.has_data |= !bytes.is_empty();
        Ok(())
    }

    fn finish(&mut self, index: u32) -> io::Result<()> {
        let writer = self.writer.take().ok_or_else(no_active_item)?;
        self.budget
            .reserve_buffer(CACHE_ENTRY_BYTES, CACHE_ENTRY_BYTES, |_| {
                self.files.insert(index, writer.finish());
                Ok(())
            })
    }
}

struct ActiveItem<'a> {
    entry: &'a Entry,
    slot: usize,
    actual: u64,
}

impl<'a> ActiveItem<'a> {
    fn start(entries: &'a [Entry], delivery: &Delivery<'_>, index: u32) -> io::Result<Self> {
        Ok(Self {
            entry: regular_entry(entries, index)?,
            slot: delivery.pending_slot(index)?,
            actual: 0,
        })
    }

    fn checked(self, index: u32, result: ItemResult) -> io::Result<Self> {
        if self.entry.index != index {
            return Err(no_active_item());
        }
        check_item(self.entry, result)?;
        check_size(self.entry, self.actual)?;
        Ok(self)
    }
}

fn no_active_item() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, tr!("inspect-no-current-item"))
}

/// Track completed callbacks independently of handler order using one bit per item.
struct Delivery<'a> {
    selected: &'a [u32],
    completed: Vec<u8>,
}

impl<'a> Delivery<'a> {
    fn new(selected: &'a [u32]) -> io::Result<Self> {
        if !selected.windows(2).all(|pair| pair[0] < pair[1]) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                tr!("inspect-entry-indices-not-ascending"),
            ));
        }
        let bytes = selected.len().div_ceil(8);
        let mut completed = Vec::new();
        completed
            .try_reserve_exact(bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
        completed.resize(bytes, 0);
        Ok(Self {
            selected,
            completed,
        })
    }

    fn is_complete(&self, slot: usize) -> bool {
        self.completed[slot / 8] & (1 << (slot % 8)) != 0
    }

    fn pending_slot(&self, index: u32) -> io::Result<usize> {
        let slot = self.selected.binary_search(&index).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                tr!("inspect-unrequested-entry", index = index),
            )
        })?;
        if self.is_complete(slot) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                tr!("inspect-duplicate-entry-result", index = index),
            ));
        }
        Ok(slot)
    }

    fn complete(&mut self, slot: usize) {
        self.completed[slot / 8] |= 1 << (slot % 8);
    }

    fn check_complete(&self) -> io::Result<()> {
        if let Some((_, index)) = self
            .selected
            .iter()
            .enumerate()
            .find(|(slot, _)| !self.is_complete(*slot))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                tr!("inspect-incomplete-entry", index = index),
            ));
        }
        Ok(())
    }

    fn reset(&mut self) {
        self.completed.fill(0);
    }
}

fn ordered_indices<'a>(indices: &'a [u32], budget: &Budget) -> io::Result<Cow<'a, [u32]>> {
    if indices.windows(2).all(|pair| pair[0] < pair[1]) {
        return Ok(Cow::Borrowed(indices));
    }
    let mut sorted = metadata_vec(indices.len(), budget)?;
    sorted.extend_from_slice(indices);
    sorted.sort_unstable();
    sorted.dedup();
    Ok(Cow::Owned(sorted))
}

fn metadata_vec<T>(length: usize, budget: &Budget) -> io::Result<Vec<T>> {
    budget.preflight(length.saturating_mul(size_of::<T>()) as u64)?;
    let mut items = Vec::new();
    items
        .try_reserve_exact(length)
        .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
    Ok(items)
}

#[cfg(test)]
mod tests;
