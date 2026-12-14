use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::format::Format;
use crate::i18n::tr;
use crate::input::{Input, Volumes};
use crate::probe::{self, Candidate, VolumeKind};
use crate::source::Source;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Family {
    Raw,
    Zip,
    RarPart,
    RarLegacy,
}

struct Member<'a> {
    directory: &'a str,
    stem: &'a str,
    family: Family,
    /// Zero-based position. The name of the last native ZIP volume has no index.
    index: Option<usize>,
    width: usize,
}

impl<'a> Member<'a> {
    fn parse(name: &'a str) -> Option<Self> {
        let (directory, leaf) = name.rsplit_once(['/', '\\']).unwrap_or(("", name));
        let (stem, suffix) = leaf.rsplit_once('.')?;
        if stem.is_empty() {
            return None;
        }

        let (stem, family, index, width) = if suffix.eq_ignore_ascii_case("zip") {
            (stem, Family::Zip, None, 2)
        } else if suffix.eq_ignore_ascii_case("rar") {
            match stem.rsplit_once('.').and_then(|(prefix, suffix)| {
                let digits = digits_after(suffix, "part")?;
                Some((prefix, number(digits)?.checked_sub(1)?, digits.len()))
            }) {
                Some((stem, index, width)) if !stem.is_empty() => {
                    (stem, Family::RarPart, Some(index), width)
                }
                _ => (stem, Family::RarLegacy, Some(0), 2),
            }
        } else if suffix.len() >= 3 && suffix.bytes().all(|byte| byte.is_ascii_digit()) {
            (
                stem,
                Family::Raw,
                Some(number(suffix)?.checked_sub(1)?),
                suffix.len(),
            )
        } else if let Some(digits) = digits_after(suffix, "z").filter(|digits| digits.len() >= 2) {
            (stem, Family::Zip, Some(number(digits)?.checked_sub(1)?), 2)
        } else {
            let digits = digits_after(suffix, "r").filter(|digits| digits.len() == 2)?;
            (stem, Family::RarLegacy, Some(number(digits)? + 1), 2)
        };
        Some(Self {
            directory,
            stem,
            family,
            index,
            width,
        })
    }

    fn matches(&self, other: &Self) -> bool {
        self.key() == other.key()
    }

    fn key(&self) -> (Family, String, String) {
        (
            self.family,
            self.directory.replace('\\', "/").to_lowercase(),
            self.stem.to_lowercase(),
        )
    }

    fn logical_name(&self, index: usize) -> String {
        let width = self.width;
        match self.family {
            Family::Raw => format!("{}.{:0width$}", self.stem, index + 1),
            Family::Zip => format!("{}.z{:02}", self.stem, index + 1),
            Family::RarPart => format!("{}.part{:0width$}.rar", self.stem, index + 1),
            Family::RarLegacy if index == 0 => format!("{}.rar", self.stem),
            Family::RarLegacy => format!("{}.r{:02}", self.stem, index - 1),
        }
    }

    fn zip_last_name(&self) -> String {
        format!("{}.zip", self.stem)
    }
}

fn digits_after<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
    name.get(..prefix.len())?
        .eq_ignore_ascii_case(prefix)
        .then(|| &name[prefix.len()..])
}

fn number(digits: &str) -> Option<usize> {
    if digits.bytes().all(|byte| byte.is_ascii_digit()) {
        digits.parse().ok()
    } else {
        None
    }
}

/// Identify a single standard volume set and return its positions in physical order.
pub(crate) fn standard_order(names: &[impl AsRef<str>]) -> Result<Option<Vec<usize>>> {
    if names.len() < 2 {
        return Ok(None);
    }
    let Some(first) = Member::parse(names[0].as_ref()) else {
        return Ok(None);
    };
    let first_key = first.key();
    let Some(members) = names
        .iter()
        .enumerate()
        .map(|(position, name)| {
            let member = Member::parse(name.as_ref())?;
            (first_key == member.key()).then_some((position, member.index))
        })
        .collect::<Option<Vec<_>>>()
    else {
        return Ok(None);
    };

    Ok(Some(group_order(&first, members)?))
}

fn group_order(first: &Member<'_>, mut members: Vec<(usize, Option<usize>)>) -> Result<Vec<usize>> {
    members.sort_unstable_by_key(|&(_, index)| index.unwrap_or(usize::MAX));
    for (expected, &(_, actual)) in members.iter().enumerate() {
        match actual {
            Some(actual) if actual > expected => {
                bail!(tr!(
                    "volume-set-missing-member",
                    name = first.logical_name(expected)
                ));
            }
            Some(actual) if actual < expected => {
                bail!(tr!(
                    "volume-set-duplicate-member",
                    name = first.logical_name(actual),
                ));
            }
            None if expected != members.len() - 1 => {
                bail!(tr!(
                    "volume-set-duplicate-member",
                    name = first.zip_last_name()
                ));
            }
            _ => {}
        }
    }
    if first.family == Family::Zip && members.last().is_some_and(|&(_, index)| index.is_some()) {
        bail!(tr!(
            "volume-set-missing-final-member",
            name = first.zip_last_name()
        ));
    }
    Ok(members.into_iter().map(|(position, _)| position).collect())
}

/// A complete standard group with additional siblings belongs to the current layer.
pub(crate) fn has_complete_subset(
    names: &[impl AsRef<str>],
    profiles: &[(u64, Option<Candidate>)],
) -> bool {
    if names.len() < 3 || names.len() != profiles.len() {
        return false;
    }
    standard_subsets(names).any(|(family, order)| complete_group(family, &order, profiles))
}

/// Return numbered raw ZIP or RAR subsets whose completeness needs a combined read.
pub(crate) fn raw_subsets(
    names: &[impl AsRef<str>],
    profiles: &[(u64, Option<Candidate>)],
) -> Vec<Vec<usize>> {
    if names.len() < 3 || names.len() != profiles.len() {
        return Vec::new();
    }
    standard_subsets(names)
        .filter_map(|(family, order)| {
            let (length, first) = profiles[order[0]];
            let first = first?;
            let raw = family == Family::Raw
                && matches!(first.format, Format::Zip | Format::Rar | Format::Rar5)
                && first
                    .extent
                    .is_none_or(|extent| extent > length.saturating_sub(first.offset))
                && order.iter().all(|&index| {
                    profiles[index].1.is_none_or(|candidate| {
                        matches!(candidate.volume, VolumeKind::Unknown | VolumeKind::Single)
                            && candidate.volume_count.is_none_or(|count| count == 1)
                    })
                });
            raw.then_some(order)
        })
        .collect()
}

fn standard_subsets(names: &[impl AsRef<str>]) -> impl Iterator<Item = (Family, Vec<usize>)> + '_ {
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for (index, name) in names.iter().enumerate() {
        if let Some(member) = Member::parse(name.as_ref()) {
            groups
                .entry(member.key())
                .or_default()
                .push((index, member));
        }
    }
    groups.into_values().filter_map(|members| {
        if members.len() < 2 || members.len() == names.len() {
            return None;
        }
        let first = &members[0].1;
        let numbered = members
            .iter()
            .map(|(index, member)| (*index, member.index))
            .collect();
        Some((first.family, group_order(first, numbered).ok()?))
    })
}

fn complete_group(family: Family, order: &[usize], profiles: &[(u64, Option<Candidate>)]) -> bool {
    let (first_length, first) = profiles[order[0]];
    let (last_length, last) = profiles[order[order.len() - 1]];
    let Some(first) = first else { return false };
    match family {
        Family::Raw => {
            let Some(end) = seven_z_end(Some(first)) else {
                return false;
            };
            let previous = order[..order.len() - 1]
                .iter()
                .try_fold(0_u64, |size, &index| size.checked_add(profiles[index].0));
            previous.is_some_and(|size| {
                first_length < end
                    && size < end
                    && size
                        .checked_add(last_length)
                        .is_some_and(|total| end <= total)
            })
        }
        Family::Zip => {
            first.format == Format::Zip
                && first.volume != VolumeKind::Single
                && first.volume_index.is_none_or(|index| index == 0)
                && last.is_some_and(|last| {
                    last.format == Format::Zip
                        && last
                            .volume_count
                            .is_some_and(|count| count as usize == order.len())
                })
        }
        Family::RarLegacy | Family::RarPart => {
            let start = matches!(first.format, Format::Rar | Format::Rar5)
                && (first.volume == VolumeKind::First
                    || (first.format == Format::Rar && first.volume == VolumeKind::Unknown));
            start
                && order.iter().enumerate().all(|(position, &index)| {
                    profiles[index].1.is_some_and(|candidate| {
                        candidate.format == first.format
                            && candidate.volume != VolumeKind::Single
                            && candidate
                                .volume_index
                                .is_none_or(|index| index as usize == position)
                    })
                })
                && last.is_some_and(|last| {
                    last.extent
                        .is_some_and(|extent| extent <= last_length.saturating_sub(last.offset))
                })
        }
    }
}

/// Resolve the selected path and, for standard names, its matching siblings.
pub(crate) fn outer(path: &Path, explicit: &[PathBuf]) -> Result<Input> {
    let name = file_name(path)?;
    if !explicit.is_empty() {
        let parts = std::iter::once(path)
            .chain(explicit.iter().map(PathBuf::as_path))
            .map(|path| open_part(path, file_name(path)?))
            .collect::<Result<_>>()?;
        return ordered(parts);
    }
    let Some(first) = Member::parse(&name) else {
        return ordered(vec![open_part(path, name)?]);
    };
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let directory = directory.unwrap_or_else(|| Path::new("."));
    let mut paths = Vec::new();
    let mut names = Vec::new();
    for entry in fs::read_dir(directory)
        .with_context(|| tr!("volume-read-directory", path = directory.display()))?
    {
        let entry = entry
            .with_context(|| tr!("volume-read-directory-entry", path = directory.display()))?;
        let sibling = entry.file_name().to_string_lossy().into_owned();
        if Member::parse(&sibling).is_some_and(|member| first.matches(&member))
            && !entry.file_type()?.is_dir()
        {
            paths.push(entry.path());
            names.push(sibling);
        }
    }
    let Some(order) = standard_order(&names)? else {
        return ordered(vec![open_part(path, name)?]);
    };
    // An explicit path that is absent must not silently open a similarly named set.
    let folded = name.to_lowercase();
    if !names.iter().any(|other| other.to_lowercase() == folded) {
        return ordered(vec![open_part(path, name)?]);
    }
    let parts = order
        .into_iter()
        .map(|index| open_part(&paths[index], names[index].clone()))
        .collect::<Result<_>>()?;
    ordered(parts)
}

fn open_part(path: &Path, name: String) -> Result<(String, Source)> {
    let source =
        Source::open(path).with_context(|| tr!("volume-open-input", path = path.display()))?;
    Ok((name, source))
}

fn file_name(path: &Path) -> Result<String> {
    Ok(path
        .file_name()
        .with_context(|| tr!("volume-input-needs-file-name"))?
        .to_string_lossy()
        .into_owned())
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RenamedOrder {
    None,
    NeedsOrder,
}

pub(crate) fn independent_count(parts: &[(u64, Option<Candidate>)]) -> usize {
    parts
        .iter()
        .filter(|(length, candidate)| {
            candidate.as_ref().is_some_and(|candidate| {
                (candidate.volume == VolumeKind::Single || candidate.format == Format::SevenZ)
                    && candidate
                        .extent
                        .is_some_and(|extent| extent <= length.saturating_sub(candidate.offset))
            })
        })
        .count()
}

pub(crate) fn has_independent_rar_starts(parts: &[(u64, Option<Candidate>)]) -> bool {
    parts
        .iter()
        .filter_map(|(_, candidate)| *candidate)
        .filter(|candidate| {
            matches!(candidate.format, Format::Rar | Format::Rar5)
                && candidate.volume == VolumeKind::Single
        })
        .nth(1)
        .is_some()
}

/// Decide if an unnumbered set has enough evidence to ask for its physical order.
pub(crate) fn renamed_order(parts: &[(u64, Option<Candidate>)]) -> Result<RenamedOrder> {
    if parts.len() < 2 || independent_count(parts) != 0 || has_independent_rar_starts(parts) {
        return Ok(RenamedOrder::None);
    }
    let mut candidates = parts.iter().filter_map(|(_, candidate)| candidate.as_ref());
    let Some(first) = candidates.next() else {
        return Ok(RenamedOrder::None);
    };
    // A TAR or stream header says nothing about other files in the same folder.
    // Only numbered slices or an explicit -v list establish their physical order.
    if first.format == Format::Tar || first.format.is_stream() {
        return Ok(RenamedOrder::None);
    }
    if !candidates
        .clone()
        .all(|candidate| candidate.format == first.format)
    {
        return Ok(RenamedOrder::None);
    }
    let first_volumes = parts
        .iter()
        .filter(|(_, candidate)| {
            candidate
                .as_ref()
                .is_some_and(|candidate| candidate.volume == VolumeKind::First)
        })
        .count();
    if first_volumes > 1 {
        return Ok(RenamedOrder::None);
    }

    let native = first_volumes == 1
        || parts.iter().any(|(_, candidate)| {
            candidate.as_ref().is_some_and(|candidate| {
                candidate.volume == VolumeKind::Continuation
                    || candidate.volume_count.is_some_and(|count| count > 1)
                    || (candidate.format == Format::Rar && candidate.volume == VolumeKind::Unknown)
            })
        });
    let raw = first.format == Format::Zip || candidates.next().is_none();
    if native || raw {
        Ok(RenamedOrder::NeedsOrder)
    } else {
        Ok(RenamedOrder::None)
    }
}

/// Use known physical order to supply native volumes or one concatenated byte stream.
pub(crate) fn ordered(parts: Vec<(String, Source)>) -> Result<Input> {
    let mut parts = parts.into_iter();
    let (name, source) = parts.next().with_context(|| tr!("volume-none-available"))?;
    if parts.len() == 0 {
        if Member::parse(&name)
            .is_some_and(|member| member.family == Family::Raw && member.index == Some(0))
        {
            check_seven_z_end(&name, probe::head(&source)?, 1, source.length())?;
        }
        return single(name, source);
    }
    let first = first_candidate(&source, &name)?;
    let total = parts
        .as_slice()
        .iter()
        .fold(source.length(), |sum, (_, source)| {
            sum.saturating_add(source.length())
        });
    // A verified 7z start header describes the continuous bytes still needed from its slices.
    let raw_seven_z = seven_z_end(first).is_some_and(|end| end >= total && end > source.length());
    let count = parts.len() + 1;
    let last = if raw_seven_z {
        None
    } else {
        parts
            .as_slice()
            .last()
            .map(|(name, source)| first_candidate(source, name))
            .transpose()?
            .flatten()
    };
    // Native ZIP records on the first and last disks establish the number of disks.
    let native_zip = first.is_some_and(|candidate| {
        candidate.format == Format::Zip && candidate.volume == VolumeKind::First
    }) && last.is_some_and(|candidate| {
        candidate.format == Format::Zip
            && candidate.volume_count.is_some_and(|expected| expected > 1)
    });
    let mut surveyed = Vec::with_capacity(count);
    surveyed.push((name, source, first));
    for (index, (name, source)) in parts.enumerate() {
        let candidate = if index + 2 == count {
            last
        } else if raw_seven_z || native_zip {
            None
        } else {
            first_candidate(&source, &name)?
        };
        surveyed.push((name, source, candidate));
    }
    ordered_surveyed(surveyed)
}

/// Reuse per-item surveys when the parent preflight has already examined these bytes.
pub(crate) fn ordered_surveyed(parts: Vec<(String, Source, Option<Candidate>)>) -> Result<Input> {
    let mut parts = parts.into_iter();
    let (name, mut source, first) = parts.next().with_context(|| tr!("volume-none-available"))?;
    if parts.len() == 0 {
        return single(name, source);
    }
    let sightings: Vec<_> = std::iter::once((source.length(), first))
        .chain(
            parts
                .as_slice()
                .iter()
                .map(|(_, source, candidate)| (source.length(), *candidate)),
        )
        .collect();
    if independent_count(&sightings) > 1 || has_independent_rar_starts(&sightings) {
        bail!(tr!("volume-independent-archives"));
    }
    let family = native_family(&name, &source, &sightings)?;
    if family == Family::Raw {
        let count = parts.len() + 1;
        let name = match Member::parse(&name) {
            Some(member)
                if member.family == Family::Raw
                    && member.index == Some(0)
                    && Format::stream_hint(member.stem).is_some() =>
            {
                member.stem.to_owned()
            }
            _ => name,
        };
        let source = Source::concat(
            std::iter::once(source)
                .chain(parts.map(|(_, source, _)| source))
                .collect(),
        )?;
        check_seven_z_end(&name, first, count, source.length())?;
        return single(name, source);
    }

    let logical = logical_group(&name, family);
    let count = sightings.len();
    let volumes = Volumes::named(parts.enumerate().map(|(index, (_, source, _))| {
        let index = index + 1;
        let name = if family == Family::Zip && index + 1 == count {
            logical.zip_last_name()
        } else {
            logical.logical_name(index)
        };
        (name, source)
    }))?;

    // A ZIP spanning marker belongs at disk offset zero. A prefix added before it
    // is outside the split archive and would shift the first disk's local headers.
    if family == Family::Zip
        && let Some(marker) = first.filter(|c| c.volume == VolumeKind::First)
    {
        source = source.subrange(marker.offset, source.length().saturating_sub(marker.offset))?;
    }
    Ok(Input {
        name: logical.logical_name(0),
        source,
        volumes,
    })
}

fn single(name: String, source: Source) -> Result<Input> {
    Ok(Input {
        name,
        source,
        volumes: Volumes::named([])?,
    })
}

fn logical_group(name: &str, family: Family) -> Member<'_> {
    Member::parse(name)
        .filter(|member| member.family == family && !member.stem.contains(':'))
        .unwrap_or(Member {
            directory: "",
            stem: "archive",
            family,
            index: None,
            width: 1,
        })
}

fn native_family(
    name: &str,
    source: &Source,
    sightings: &[(u64, Option<Candidate>)],
) -> Result<Family> {
    let candidates = || sightings.iter().filter_map(|(_, candidate)| *candidate);
    let first = sightings.first().and_then(|(_, candidate)| *candidate);
    if candidates().any(|candidate| {
        candidate.format == Format::Zip
            && (matches!(
                candidate.volume,
                VolumeKind::First | VolumeKind::Continuation
            ) || candidate.volume_count.is_some_and(|count| count > 1))
    }) {
        if first.is_some_and(|candidate| {
            candidate.format != Format::Zip
                || candidate.volume_index.is_some_and(|index| index != 0)
        }) {
            bail!(tr!("volume-zip-first-member-required"));
        }
        let logical = logical_group(name, Family::Zip);
        let expected = sightings
            .last()
            .and_then(|(_, candidate)| *candidate)
            .filter(|candidate| candidate.format == Format::Zip)
            .and_then(|candidate| candidate.volume_count)
            .filter(|&count| count > 1)
            .with_context(|| {
                tr!(
                    "volume-zip-missing-valid-final-member",
                    name = logical.zip_last_name()
                )
            })?;
        let count = sightings.len();
        if count < expected as usize {
            bail!(tr!(
                "volume-zip-missing-member-with-count",
                name = logical.logical_name(count - 1),
                expected = expected,
                provided = count,
            ));
        }
        if count > expected as usize {
            bail!(tr!(
                "volume-zip-count-mismatch",
                expected = expected,
                provided = count
            ));
        }
        return Ok(Family::Zip);
    }

    let Some(first) = first else {
        return Ok(Family::Raw);
    };
    let rar = match first.format {
        Format::Rar if first.volume != VolumeKind::Single => rar_family(source, first.offset)?,
        Format::Rar5
            if matches!(first.volume, VolumeKind::First | VolumeKind::Continuation)
                || (first.volume == VolumeKind::Unknown
                    && sightings.iter().all(|(_, candidate)| {
                        candidate.is_some_and(|candidate| {
                            candidate.format == Format::Rar5
                                && candidate.volume != VolumeKind::Single
                        })
                    })) =>
        {
            Family::RarPart
        }
        _ => return Ok(Family::Raw),
    };
    let logical = logical_group(name, rar);
    for (index, (_, candidate)) in sightings.iter().enumerate() {
        if let Some(actual) = candidate.and_then(|candidate| candidate.volume_index)
            && actual as usize != index
        {
            bail!(tr!(
                "volume-rar-order-mismatch",
                name = logical.logical_name(index),
                position = index + 1,
                actual = u64::from(actual) + 1,
            ));
        }
    }
    Ok(rar)
}

fn seven_z_end(candidate: Option<Candidate>) -> Option<u64> {
    let candidate = candidate.filter(|candidate| candidate.format == Format::SevenZ)?;
    candidate.offset.checked_add(candidate.extent?)
}

fn check_seven_z_end(
    name: &str,
    first: Option<Candidate>,
    count: usize,
    length: u64,
) -> Result<()> {
    if let Some(end) = seven_z_end(first)
        && end > length
    {
        if let Some(member) = Member::parse(name).filter(|member| member.family == Family::Raw) {
            bail!(tr!(
                "volume-7z-missing-member-with-length",
                name = member.logical_name(count),
                expected = end,
                provided = length,
            ));
        }
        bail!(tr!(
            "volume-7z-incomplete",
            expected = end,
            provided = length
        ));
    }
    Ok(())
}

fn first_candidate(source: &Source, name: &str) -> Result<Option<Candidate>> {
    probe::visit(source, probe::head(source)?, |candidate| {
        Ok(Some(candidate))
    })
    .with_context(|| tr!("volume-inspect-member", name = name))
}

fn rar_family(source: &Source, offset: u64) -> Result<Family> {
    // RAR 1.5-4.x places the main header flags after the signature, CRC and type.
    const FLAGS_OFFSET: u64 = 10;
    let mut reader = source.open_cursor();
    let offset = offset
        .checked_add(FLAGS_OFFSET)
        .with_context(|| tr!("volume-rar-main-header-out-of-range"))?;
    reader.seek(SeekFrom::Start(offset))?;
    let mut flags = [0; 2];
    reader.read_exact(&mut flags)?;
    let flags = u16::from_le_bytes(flags);
    Ok(if flags & 0x10 == 0 {
        Family::RarLegacy
    } else {
        Family::RarPart
    })
}

#[cfg(test)]
mod tests;
