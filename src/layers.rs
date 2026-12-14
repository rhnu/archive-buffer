use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use tracing::debug;

use crate::budget::Budget;
use crate::engine::{Engine, EngineErrorKind, Entry, resource_error};
use crate::format::Format;
use crate::i18n::tr;
use crate::input::{Input, Volumes};
use crate::inspect::{self, CacheLimit};
use crate::location::{Attempt, Located, Opened, hinted_format, locate};
use crate::output::prepare_paths;
use crate::passwords::Passwords;
use crate::probe::VolumeKind;
use crate::source::Source;
use crate::{display, terminal, volumes};

pub(crate) struct Terminal<'e> {
    pub layer: Opened<'e>,
    pub depth: usize,
    pub entries: Vec<Entry>,
    pub cached: BTreeMap<u32, Source>,
}

enum Decision<'e> {
    Next(Opened<'e>),
    End(BTreeMap<u32, Source>),
}

/// Drop the parent archive and its input as soon as the next layer owns its volumes.
pub(crate) fn discover<'e>(
    engine: &'e Engine,
    budget: &Budget,
    input: Input,
    passwords: &mut Passwords,
) -> Result<Terminal<'e>> {
    let name = input.name.clone();
    let mut current = locate(engine, input, budget)
        .with_context(|| tr!("layer-context", layer = 1, name = name))?
        .with_context(|| tr!("layer-no-extractable-archive"))?;
    for depth in 1.. {
        let name = current.location.input.name.clone();
        let (decision, entries, reader) = passwords
            .retry(depth, &name, |password| {
                budget.preflight(1)?;
                let format = current.location.format;
                let mut attempt = current.attempt(engine, budget, password);
                let mut entries = attempt.reader()?.entries()?;
                display::layer(depth, &name, format, entries.len());
                let resolve_names = format.is_stream() || format == Format::Tar;
                if resolve_names {
                    prepare_paths(format, &name, &mut entries)?;
                }
                let decision = classify(budget, &mut attempt, &entries)?;
                // Existing containers can carry wrappers whose paths are never written.
                if !resolve_names && matches!(decision, Decision::End(_)) {
                    prepare_paths(format, &name, &mut entries)?;
                }
                Ok((decision, entries, attempt.archive))
            })
            .with_context(|| tr!("layer-context", layer = depth, name = name))?;
        match decision {
            Decision::Next(next) => current = next,
            Decision::End(cached) => {
                current.archive = reader;
                return Ok(Terminal {
                    layer: current,
                    depth,
                    entries,
                    cached,
                });
            }
        }
    }
    unreachable!("layer numbers start at one")
}

fn child(name: &str, source: Source) -> Result<Input> {
    let leaf = Path::new(name)
        .file_name()
        .with_context(|| tr!("layer-entry-needs-file-name"))?;
    Ok(Input {
        name: leaf.to_string_lossy().into_owned(),
        source,
        volumes: Volumes::named([])?,
    })
}

fn singleton<'e>(
    parent: &mut Attempt<'_, 'e>,
    entries: &[Entry],
    entry: &Entry,
    budget: &Budget,
) -> Result<Decision<'e>> {
    let indices = [entry.index];
    // Most wrapper files fit. Decode once and reuse the same bytes for opening or final output.
    let room = budget.available_growth()?;
    if entry.size.is_some_and(|n| n <= room) {
        match inspect::capture(parent.reader()?, entries, &indices, budget)
            .and_then(|files| cached_singleton(parent, entry, files))
        {
            Ok(decision) => return Ok(decision),
            Err(error) if resource_error(&error) => {
                parent.archive = None;
                debug!(?error, entry = %entry.path, "{}", tr!("layer-stream-after-releasing-cache"));
            }
            Err(error) => return Err(error),
        }
    }

    // A terminal file may be much larger than RAM. Inspect the stream first; retain
    // only the archive range if it contains a credible embedded archive.
    let cache = entry.size.is_none().then_some(CacheLimit::Ordinary);
    let (observations, cached) = inspect::survey(parent, entries, &indices, budget, cache)?;
    if !cached.is_empty() {
        match cached_singleton(parent, entry, cached) {
            Err(error) if resource_error(&error) => {
                debug!(?error, entry = %entry.path, "{}", tr!("layer-stream-after-releasing-cache"));
            }
            result => return result,
        }
    }
    let (length, candidate) = observations
        .into_iter()
        .next()
        .with_context(|| tr!("layer-missing-entry-survey"))?;
    let (offset, extent) = match candidate {
        Some(candidate) => (candidate.offset, candidate.extent),
        None if hinted_format(&entry.path).is_some() => (0, None),
        None => return Ok(Decision::End(BTreeMap::new())),
    };
    let available = length
        .checked_sub(offset)
        .with_context(|| tr!("layer-candidate-offset-outside-entry"))?;
    let count = extent.unwrap_or(available).min(available);
    budget
        .preflight(count)
        .with_context(|| tr!("layer-retain-inner-entry", path = entry.path, bytes = count))?;
    let source = inspect::capture_range(parent.reader()?, entry, offset, count, budget)?;
    Ok(match parent.locate_child(child(&entry.path, source)?)? {
        Some(layer) => Decision::Next(layer),
        None => Decision::End(BTreeMap::new()),
    })
}

fn cached_singleton<'e>(
    parent: &mut Attempt<'_, 'e>,
    entry: &Entry,
    files: BTreeMap<u32, Source>,
) -> Result<Decision<'e>> {
    let source = files
        .get(&entry.index)
        .with_context(|| tr!("layer-missing-entry-data"))?;
    Ok(
        match parent.locate_child(child(&entry.path, source.clone())?)? {
            Some(layer) => Decision::Next(layer),
            None => Decision::End(files),
        },
    )
}

fn classify<'e>(
    budget: &Budget,
    parent_archive: &mut Attempt<'_, 'e>,
    entries: &[Entry],
) -> Result<Decision<'e>> {
    let files: Vec<&Entry> = entries.iter().filter(|e| !e.is_dir).collect();
    let end = || Decision::End(BTreeMap::new());
    let Some(first) = files.first() else {
        return Ok(end());
    };
    if entries.iter().any(|e| e.is_link) {
        return Ok(end());
    }
    if files.len() == 1 {
        return singleton(parent_archive, entries, first, budget);
    }

    // Native volume lookup is local to a directory inside the parent archive.
    let parent = |e: &Entry| {
        Path::new(&e.path)
            .parent()
            .map(|p| p.to_string_lossy().to_lowercase())
    };
    let folder = parent(first);
    if files.iter().skip(1).any(|e| parent(e) != folder) {
        return Ok(end());
    }
    let names: Vec<_> = files.iter().map(|e| e.path.as_str()).collect();
    let indices: Vec<_> = files.iter().map(|e| e.index).collect();
    let standard = volumes::standard_order(&names);
    let limit = if matches!(standard, Ok(Some(_))) {
        CacheLimit::StandardVolumes
    } else {
        CacheLimit::Ordinary
    };
    let (surveys, mut cached) =
        inspect::survey(parent_archive, entries, &indices, budget, Some(limit))?;
    if surveys.iter().all(|(_, c)| c.is_none())
        || volumes::independent_count(&surveys) != 0
        || volumes::has_independent_rar_starts(&surveys)
        || volumes::has_complete_subset(&names, &surveys)
    {
        return Ok(Decision::End(cached));
    }
    // ZIP and RAR cut into raw .001 files need their directory/end record read
    // across the slice boundary. A complete subset leaves its siblings at this layer.
    for group in volumes::raw_subsets(&names, &surveys) {
        let selected: Vec<_> = group.iter().map(|&i| indices[i]).collect();
        let length = group
            .iter()
            .try_fold(0_u64, |n, &i| n.checked_add(surveys[i].0))
            .with_context(|| tr!("layer-candidate-slices-length-overflow"))?;
        if inspect::survey_group(
            parent_archive.reader()?,
            entries,
            &selected,
            budget,
            &cached,
            length,
        )?
        .is_some_and(|c| {
            c.volume == VolumeKind::Single
                && c.extent
                    .is_some_and(|n| n <= length.saturating_sub(c.offset))
        }) {
            return Ok(Decision::End(cached));
        }
    }
    for (i, (_, signature)) in surveys.iter().enumerate() {
        let Some(candidate) = signature.filter(|c| {
            c.volume == VolumeKind::Single
                && matches!(c.format, Format::Rar | Format::Rar5)
                && c.extent.is_none()
        }) else {
            continue;
        };
        let length = surveys[i].0.saturating_sub(candidate.offset);
        let sample = if let Some(source) = cached.get(&indices[i]) {
            source.subrange(candidate.offset, length)?
        } else if length <= budget.available_growth()? {
            inspect::capture_range(
                parent_archive.reader()?,
                files[i],
                candidate.offset,
                length,
                budget,
            )?
        } else {
            continue;
        };
        let single = Located {
            input: child(names[i], sample)?,
            format: candidate.format,
        };
        parent_archive.archive = None;
        match single.open(parent_archive.engine, None) {
            Ok(_) => return Ok(Decision::End(cached)),
            Err(e) if matches!(e.kind(), EngineErrorKind::Io | EngineErrorKind::Resource) => {
                return Err(e.into());
            }
            _ => (),
        }
    }
    let order = if let Some(order) = standard? {
        order
    } else {
        match volumes::renamed_order(&surveys)? {
            volumes::RenamedOrder::None => return Ok(Decision::End(cached)),
            volumes::RenamedOrder::NeedsOrder => {
                let Some(order) = display::suspend(|| terminal::volume_order(&files))? else {
                    return Ok(Decision::End(cached));
                };
                order
            }
        }
    };
    if cached.is_empty() {
        let needed = surveys
            .iter()
            .try_fold(0u64, |sum, p| sum.checked_add(p.0))
            .with_context(|| tr!("layer-volumes-length-overflow"))?;
        budget
            .preflight(needed)
            .with_context(|| tr!("layer-retain-inner-volumes"))?;
        cached = inspect::capture(parent_archive.reader()?, entries, &indices, budget)?;
    }
    let parts = order
        .into_iter()
        .map(|i| {
            Ok((
                names[i].to_owned(),
                cached
                    .remove(&indices[i])
                    .with_context(|| tr!("layer-missing-candidate-volume-data"))?,
                surveys[i].1,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    let grouped = volumes::ordered_surveyed(parts)?;
    let located = parent_archive.locate_child(grouped)?;
    Ok(Decision::Next(
        located.with_context(|| tr!("layer-volume-set-not-opened"))?,
    ))
}
