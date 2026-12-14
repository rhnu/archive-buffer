use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, Write};
use std::ops::Range;

use crate::budget::Budget;
use crate::engine::{Entry, ExtractOutput, ItemResult};
use crate::i18n::tr;
use crate::source::{ChunkWriter, Source};

/// Preserve the per-item decoder result across the C callback boundary.
#[derive(Debug)]
pub(crate) struct ItemFailure {
    pub(crate) index: u32,
    pub(crate) result: ItemResult,
    pub(crate) encrypted: bool,
}

impl fmt::Display for ItemFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&tr!(
            "capture-item-failed",
            index = self.index,
            result = self.result
        ))
    }
}

impl std::error::Error for ItemFailure {}

pub(crate) fn check_item(entry: &Entry, result: ItemResult) -> io::Result<()> {
    if result == ItemResult::Ok {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            ItemFailure {
                index: entry.index,
                result,
                encrypted: entry.encrypted,
            },
        ))
    }
}

pub(crate) fn check_size(entry: &Entry, actual: u64) -> io::Result<()> {
    if let Some(expected) = entry.size
        && expected != actual
    {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            tr!(
                "capture-size-mismatch",
                path = entry.path,
                expected = expected,
                actual = actual,
            ),
        ));
    }
    Ok(())
}

/// Look up a regular entry from the archive's directory, in item-index order.
pub(crate) fn regular_entry(entries: &[Entry], index: u32) -> io::Result<&Entry> {
    let position = entries
        .binary_search_by_key(&index, |entry| entry.index)
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                tr!("capture-directory-missing-entry", index = index),
            )
        })?;
    let entry = &entries[position];
    if entry.is_dir || entry.is_link {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            tr!("capture-entry-not-file", path = entry.path),
        ));
    }
    Ok(entry)
}

pub(crate) fn decoded_end(position: u64, bytes: &[u8]) -> io::Result<u64> {
    position.checked_add(bytes.len() as u64).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            tr!("capture-decoded-length-overflow"),
        )
    })
}

/// Collect only the selected entries. Completed buffers become independent random-access sources.
pub(crate) struct Capture<'a> {
    budget: &'a Budget,
    entries: &'a [Entry],
    range: Option<Range<u64>>,
    active: Option<ActiveCapture<'a>>,
    pub(crate) files: BTreeMap<u32, Source>,
}

struct ActiveCapture<'a> {
    writer: ChunkWriter<'a>,
    actual: u64,
}

impl<'a> Capture<'a> {
    pub(crate) fn new(budget: &'a Budget, entries: &'a [Entry], range: Option<Range<u64>>) -> Self {
        Self {
            budget,
            entries,
            range,
            active: None,
            files: BTreeMap::new(),
        }
    }
}

impl ExtractOutput for Capture<'_> {
    fn start(&mut self, index: u32) -> io::Result<&str> {
        let entry = regular_entry(self.entries, index)?;
        let expected = self
            .range
            .as_ref()
            .map(|range| range.end - range.start)
            .or(entry.size);
        self.active = Some(ActiveCapture {
            writer: ChunkWriter::new(self.budget, expected),
            actual: 0,
        });
        Ok(&entry.path)
    }

    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let active = self
            .active
            .as_mut()
            .ok_or_else(|| io::Error::other(tr!("capture-no-current-item")))?;
        let end = decoded_end(active.actual, data)?;
        if let Some(range) = &self.range {
            let start = active.actual.max(range.start);
            let stop = end.min(range.end);
            if start < stop {
                active.writer.write_all(
                    &data[(start - active.actual) as usize..(stop - active.actual) as usize],
                )?;
            }
        } else {
            active.writer.write_all(data)?;
        }
        active.actual = end;
        Ok(data.len())
    }

    fn finish(&mut self, index: u32, result: ItemResult) -> io::Result<()> {
        let entry = regular_entry(self.entries, index)?;
        check_item(entry, result)?;
        let active = self
            .active
            .take()
            .ok_or_else(|| io::Error::other(tr!("capture-memory-output-not-open")))?;
        check_size(entry, active.actual)?;
        if let Some(range) = &self.range
            && active.actual < range.end
        {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                tr!(
                    "capture-range-exceeds-actual-length",
                    path = entry.path,
                    actual = active.actual,
                    end = range.end,
                ),
            ));
        }
        if self.files.insert(index, active.writer.finish()).is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                tr!("capture-duplicate-entry-data", index = index),
            ));
        }
        Ok(())
    }
}
