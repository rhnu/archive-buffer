//! Finds plausible archive boundaries. The caller asks 7-Zip to open each candidate.

use std::io;

use crc32fast::{Hasher, hash as crc32};
use memchr::{memchr3_iter, memmem};

use crate::display::{Phase, Progress};
use crate::format::{Format, header};
use crate::source::Source;

mod rar_extent;
mod start;
#[cfg(test)]
mod tests;

use rar_extent::{RarExtent, RarProgress};
use start::{FrameStart, StartSurvey};

const ZIP_LOCAL: &[u8] = b"PK\x03\x04";
const ZIP_CENTRAL: &[u8] = b"PK\x01\x02";
const ZIP_END: &[u8] = b"PK\x05\x06";
const ZIP_SPLIT: &[u8] = b"PK\x07\x08";
const ZIP64_END: &[u8] = b"PK\x06\x06";
const ZIP64_LOCATOR: &[u8] = b"PK\x06\x07";
const RAR3: &[u8] = b"Rar!\x1A\x07\x00";
const RAR5: &[u8] = b"Rar!\x1A\x07\x01\x00";
const SEVEN_Z: &[u8] = b"7z\xBC\xAF\x27\x1C";

const ZIP_END_SIZE: usize = 22;
const ZIP64_END_SIZE: usize = 56;
const LOCATOR_SIZE: usize = 20;
const ZIP_TAIL: usize = ZIP_END_SIZE + u16::MAX as usize;
const WINDOW: usize = 64;
const READ_SIZE: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VolumeKind {
    Unknown,
    Single,
    First,
    Continuation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub(crate) format: Format,
    pub(crate) offset: u64,
    /// Archive length measured from offset. It can exceed the available bytes for an incomplete input.
    pub(crate) extent: Option<u64>,
    pub(crate) volume: VolumeKind,
    pub(crate) volume_index: Option<u32>,
    pub(crate) volume_count: Option<u32>,
}

impl Candidate {
    fn new(format: Format, offset: u64) -> Self {
        Self {
            format,
            offset,
            extent: None,
            volume: VolumeKind::Unknown,
            volume_index: None,
            volume_count: None,
        }
    }
}

/// Check byte zero without scanning the remainder of the source.
pub(crate) fn head(source: &Source) -> io::Result<Option<Candidate>> {
    let mut buffer = [0; header::TAR_BLOCK];
    let mut count = read_at(source, 0, &mut buffer)?;
    let mut frame = FrameStart::default();
    loop {
        let bytes = &buffer[..count];
        match header::inspect(bytes, frame.offset == 0) {
            header::Header::Found(format) => return Ok(Some(frame.candidate(format))),
            header::Header::Skip { length, zs_mt } => {
                if frame.skip(length, zs_mt).is_none() || frame.offset >= source.length() {
                    return Ok(None);
                }
                count = read_at(source, frame.offset, &mut buffer[..header::FRAME_HEADER])?;
            }
            header::Header::Need(_) | header::Header::Unknown => {
                if frame.offset == 0
                    && let Some(candidate) = start_candidate(bytes, 0)
                    && verify_start(source, bytes, candidate)?
                {
                    return Ok(Some(candidate));
                }
                return Ok(None);
            }
        }
    }
}

/// Visit the initial candidate, ZIP directory and embedded archives until one is accepted.
pub(crate) fn visit<T>(
    source: &Source,
    at_start: Option<Candidate>,
    mut visitor: impl FnMut(Candidate) -> anyhow::Result<Option<T>>,
) -> anyhow::Result<Option<T>> {
    // An end record supplies ZIP's actual extent even when the source has extra trailing bytes.
    if let Some(candidate) = at_start.filter(|candidate| candidate.format != Format::Zip)
        && let Some(result) = visitor(candidate)?
    {
        return Ok(Some(result));
    }

    let mut buffer = vec![0; READ_SIZE + WINDOW];
    let tail_offset = source.length().saturating_sub(ZIP_TAIL as u64);
    let count = read_at(source, tail_offset, &mut buffer[..ZIP_TAIL])?;
    let tail = &buffer[..count];
    let mut tail_candidate = None;
    for index in memmem::rfind_iter(tail, ZIP_END) {
        let position = tail_offset + index as u64;
        if let Some(candidate) = zip_end_candidate(source, position, &tail[index..], None)? {
            if let Some(result) = visitor(candidate)? {
                return Ok(Some(result));
            }
            tail_candidate = Some(candidate);
        }
    }
    if let Some(candidate) = at_start.filter(|candidate| candidate.format == Format::Zip)
        && tail_candidate.is_none_or(|tail| tail.offset != candidate.offset)
        && let Some(result) = visitor(candidate)?
    {
        return Ok(Some(result));
    }

    let mut progress = Progress::new(Phase::Scan);
    progress.total(None, Some(source.length()));
    let mut offset = 0;
    let mut carry = 0;
    let mut zip64_end = None;
    let mut first_zip_local = None;
    while offset < source.length() {
        let read_offset = offset + carry as u64;
        let count = read_at(source, read_offset, &mut buffer[carry..])?;
        let total = carry + count;
        let eof = read_offset + count as u64 == source.length();
        let starts = if eof { total } else { total - WINDOW };
        let data = &buffer[..total];
        for index in memchr3_iter(b'P', b'R', b'7', &data[..starts]) {
            let position = offset + index as u64;
            let bytes = &data[index..];
            let candidate = if bytes.starts_with(ZIP64_END) {
                if zip64_record(bytes).is_some() {
                    zip64_end = Some(position);
                }
                None
            } else if bytes.starts_with(ZIP_END) {
                let candidate = zip_end_candidate(source, position, bytes, zip64_end)?;
                candidate.filter(|candidate| Some(*candidate) != tail_candidate)
            } else if position != 0 {
                match start_candidate(bytes, position) {
                    Some(candidate) if candidate.format == Format::Zip => {
                        // Local records can occur for every member. Use the directory to locate
                        // an intact ZIP, and keep the first local record for an incomplete ZIP.
                        first_zip_local.get_or_insert(candidate);
                        None
                    }
                    result => result,
                }
            } else {
                None
            };
            if let Some(candidate) = candidate
                && verify_start(source, bytes, candidate)?
                && let Some(result) = visitor(candidate)?
            {
                return Ok(Some(result));
            }
        }
        buffer.copy_within(starts..total, 0);
        carry = total - starts;
        offset += starts as u64;
        progress.completed(None, Some(offset));
    }
    if let Some(candidate) = first_zip_local
        && tail_candidate.is_none_or(|tail| tail.offset != candidate.offset)
    {
        return visitor(candidate);
    }
    Ok(None)
}

fn start_candidate(bytes: &[u8], offset: u64) -> Option<Candidate> {
    if bytes.starts_with(SEVEN_Z) {
        let header = bytes.get(..32)?;
        if header[6] != 0 || crc32(&header[12..]) != le32(header, 8) {
            return None;
        }
        let extent = 32_u64
            .checked_add(le64(header, 12))?
            .checked_add(le64(header, 20))?;
        offset.checked_add(extent)?;
        return Some(Candidate {
            extent: Some(extent),
            ..Candidate::new(Format::SevenZ, offset)
        });
    }
    if let Some(header) = bytes.strip_prefix(RAR3) {
        let main = header.get(..13)?;
        let flags = le16(main, 3);
        let size = usize::from(le16(main, 5));
        if main[2] != 0x73 || size < main.len() {
            return None;
        }
        // A RAR 3 archive header can carry an inline comment whose bytes have their own CRC.
        if crc32(&main[2..]) as u16 != le16(main, 0) {
            return None;
        }
        let volume = match flags & 0x0111 {
            value if value & 1 == 0 => VolumeKind::Single,
            value if value & 0x100 != 0 => VolumeKind::First,
            value if value & 0x10 != 0 => VolumeKind::Continuation,
            _ => VolumeKind::Unknown,
        };
        return Some(Candidate {
            volume,
            volume_index: (volume == VolumeKind::First).then_some(0),
            volume_count: (volume == VolumeKind::Single).then_some(1),
            ..Candidate::new(Format::Rar, offset)
        });
    }
    if let Some(header) = bytes.strip_prefix(RAR5) {
        return rar5_candidate(header, offset);
    }
    if zip_local_header(bytes) {
        return Some(Candidate::new(Format::Zip, offset));
    }
    if let Some(local) = bytes.strip_prefix(ZIP_SPLIT)
        && zip_local_header(local)
    {
        return Some(Candidate {
            volume: VolumeKind::First,
            volume_index: Some(0),
            ..Candidate::new(Format::Zip, offset)
        });
    }
    None
}

fn rar5_candidate(header: &[u8], offset: u64) -> Option<Candidate> {
    let crc = le32(header.get(..4)?, 0);
    let (mut body, content_size) = rar5_content(header)?;
    if let Some(whole) = header.get(4..4 + content_size)
        && crc32(whole) != crc
    {
        return None;
    }
    let kind = vint(&mut body)?;
    let flags = vint(&mut body)?;
    let mut candidate = Candidate::new(Format::Rar5, offset);
    match kind {
        1 => {
            if flags & 1 != 0 {
                vint(&mut body)?;
            }
            if flags & 2 != 0 {
                vint(&mut body)?;
            }
            let archive_flags = vint(&mut body)?;
            if archive_flags & 1 == 0 {
                candidate.volume = VolumeKind::Single;
                candidate.volume_count = Some(1);
            } else {
                let index = if archive_flags & 2 == 0 {
                    0
                } else {
                    u32::try_from(vint(&mut body)?).ok()?
                };
                candidate.volume = if index == 0 {
                    VolumeKind::First
                } else {
                    VolumeKind::Continuation
                };
                candidate.volume_index = Some(index);
            }
        }
        // Encrypted main headers follow a separate, unencrypted encryption record.
        4 => {
            vint(&mut body)?;
        }
        _ => return None,
    }
    Some(candidate)
}

fn rar5_content(header: &[u8]) -> Option<(&[u8], usize)> {
    let content = header.get(4..)?;
    let mut body = content;
    let size = usize::try_from(vint(&mut body)?).ok()?;
    let size_field = content.len() - body.len();
    if size_field > 3 || size < 3 {
        return None;
    }
    Some((&body[..size.min(body.len())], size_field + size))
}

fn verify_start(source: &Source, bytes: &[u8], candidate: Candidate) -> io::Result<bool> {
    if candidate.format != Format::Rar5 {
        return Ok(true);
    }
    let header = &bytes[RAR5.len()..];
    let Some((_, content_size)) = rar5_content(header) else {
        return Ok(false);
    };
    let skip = RAR5.len() + 4;
    if bytes.len() >= skip + content_size {
        return Ok(true);
    }
    let position = candidate.offset + skip as u64;
    if source.length().saturating_sub(position) < content_size as u64 {
        // A structurally complete prefix can still identify a truncated volume.
        return Ok(true);
    }
    let mut buffer = [0; 4096];
    let mut checked = 0;
    let mut crc = Hasher::new();
    while checked < content_size {
        let count = buffer.len().min(content_size - checked);
        let count = read_at(source, position + checked as u64, &mut buffer[..count])?;
        crc.update(&buffer[..count]);
        checked += count;
    }
    Ok(crc.finalize() == le32(header, 0))
}

fn zip_local_header(bytes: &[u8]) -> bool {
    bytes.starts_with(ZIP_LOCAL)
        && bytes.len() >= 30
        && (10..=99).contains(&le16(bytes, 4))
        && le16(bytes, 26) != 0
        && bytes.get(30).is_some_and(|byte| *byte != 0)
}

struct ZipEnd {
    disk: u32,
    central_disk: u32,
    entries: u64,
    central_size: u64,
    central_offset: u64,
    record_end: u64,
}

impl ZipEnd {
    fn update_from_zip64(&mut self, header: &[u8; ZIP64_END_SIZE]) {
        self.disk = le32(header, 16);
        self.central_disk = le32(header, 20);
        self.entries = le64(header, 32);
        self.central_size = le64(header, 40);
        self.central_offset = le64(header, 48);
    }
}

fn zip_end(bytes: &[u8], offset: u64) -> Option<ZipEnd> {
    if !bytes.starts_with(ZIP_END) || bytes.len() < ZIP_END_SIZE {
        return None;
    }
    let disk = u32::from(le16(bytes, 4));
    let central_disk = u32::from(le16(bytes, 6));
    let entries_here = u64::from(le16(bytes, 8));
    let entries = u64::from(le16(bytes, 10));
    if disk < central_disk || entries_here > entries {
        return None;
    }
    let central_size = u64::from(le32(bytes, 12));
    let central_offset = u64::from(le32(bytes, 16));
    let record_end = offset.checked_add(ZIP_END_SIZE as u64 + u64::from(le16(bytes, 20)))?;
    if entries == 0 && (central_offset != 0 || central_size != 0) {
        return None;
    }
    Some(ZipEnd {
        disk,
        central_disk,
        entries,
        central_size,
        central_offset,
        record_end,
    })
}

fn zip64_record(bytes: &[u8]) -> Option<u64> {
    if !bytes.starts_with(ZIP64_END) || bytes.len() < ZIP64_END_SIZE {
        return None;
    }
    let size = le64(bytes, 4);
    (size >= 44).then_some(size)?.checked_add(12)
}

fn zip_end_candidate(
    source: &Source,
    position: u64,
    bytes: &[u8],
    previous_zip64: Option<u64>,
) -> io::Result<Option<Candidate>> {
    let Some(mut end) = zip_end(bytes, position) else {
        return Ok(None);
    };
    if end.record_end > source.length() {
        return Ok(None);
    }
    let mut central_end = position;
    let mut volume_count = end.disk.checked_add(1);
    let mut locator = [0; LOCATOR_SIZE];
    if let Some(locator_offset) = position.checked_sub(LOCATOR_SIZE as u64) {
        let count = read_at(source, locator_offset, &mut locator)?;
        if count == locator.len() && locator.starts_with(ZIP64_LOCATOR) {
            let fallback = locator_offset.checked_sub(ZIP64_END_SIZE as u64);
            let mut header = [0; ZIP64_END_SIZE];
            let mut record_start = None;
            for offset in [previous_zip64, fallback].into_iter().flatten() {
                let count = read_at(source, offset, &mut header)?;
                if zip64_record(&header[..count]).and_then(|size| offset.checked_add(size))
                    == Some(locator_offset)
                {
                    record_start = Some(offset);
                    break;
                }
            }
            let Some(record_start) = record_start else {
                return Ok(None);
            };
            end.update_from_zip64(&header);
            central_end = record_start;
            volume_count = Some(le32(&locator, 16)).filter(|count| *count > end.disk);
        }
    }
    if end.entries == 0 {
        if end.disk != 0 || end.central_size != 0 || end.central_offset != 0 {
            return Ok(None);
        }
        return Ok(Some(zip_candidate(
            central_end,
            end.record_end,
            0,
            volume_count,
        )));
    }
    if end.central_disk != end.disk || end.central_size / 46 < end.entries {
        return Ok(None);
    }
    let Some(central_start) = central_end.checked_sub(end.central_size) else {
        return Ok(None);
    };
    let Some(base) = central_start.checked_sub(end.central_offset) else {
        return Ok(None);
    };
    let mut central = [0; 46];
    if read_at(source, central_start, &mut central)? != central.len()
        || !central.starts_with(ZIP_CENTRAL)
    {
        return Ok(None);
    }
    if end.disk != 0 {
        return Ok(Some(zip_candidate(
            base,
            end.record_end,
            end.disk,
            volume_count,
        )));
    }
    let mut local = [0; 4];
    if read_at(source, base, &mut local)? == local.len() && local == ZIP_LOCAL {
        return Ok(Some(zip_candidate(base, end.record_end, 0, volume_count)));
    }
    // Some self-extracting ZIPs record relative offsets from the executable instead of the
    // first ZIP member. Locate the first ZIP header even when offsets include that prefix.
    let relative = u64::from(le32(&central, 42));
    let Some(member) = base
        .checked_add(relative)
        .filter(|value| *value < central_start)
    else {
        return Ok(None);
    };
    if read_at(source, member, &mut local)? == local.len() && local == ZIP_LOCAL {
        return Ok(Some(zip_candidate(member, end.record_end, 0, volume_count)));
    }
    Ok(None)
}

fn zip_candidate(offset: u64, end: u64, disk: u32, count: Option<u32>) -> Candidate {
    Candidate {
        extent: Some(end - offset),
        volume: if disk != 0 {
            VolumeKind::Continuation
        } else {
            VolumeKind::Single
        },
        volume_index: Some(disk),
        volume_count: count,
        ..Candidate::new(Format::Zip, offset)
    }
}

/// Checks streamed output for a structurally plausible archive without retaining its contents.
pub(crate) struct Survey {
    start: StartSurvey,
    total: u64,
    tail: [u8; WINDOW],
    copied: usize,
    first: Option<Candidate>,
    zip_end: Option<(ZipEnd, u64)>,
    zip64: Option<(u64, u64, [u8; ZIP64_END_SIZE])>,
    locator: Option<(u64, u32)>,
    saw_central: bool,
    rar_extent: Option<RarExtent>,
}

impl Survey {
    pub(crate) fn new() -> Self {
        Self {
            start: StartSurvey::new(),
            total: 0,
            tail: [0; WINDOW],
            copied: 0,
            first: None,
            zip_end: None,
            zip64: None,
            locator: None,
            saw_central: false,
            rar_extent: None,
        }
    }

    pub(crate) fn feed(&mut self, bytes: &[u8]) {
        self.start.feed(bytes);
        if self.start.candidate().is_some() {
            return;
        }
        if self.rar_extent.is_none()
            && self
                .first
                .is_some_and(|candidate| candidate.format != Format::Zip)
        {
            return;
        }
        let previous = self.copied;
        let mut bridge = [0; WINDOW * 2];
        let extra = bytes.len().min(WINDOW);
        bridge[..previous].copy_from_slice(&self.tail[..previous]);
        bridge[previous..previous + extra].copy_from_slice(&bytes[..extra]);
        let bridge_len = previous + extra;
        let boundary_starts = previous.min(bridge_len.saturating_sub(WINDOW));
        self.inspect(
            &bridge[..bridge_len],
            boundary_starts,
            self.total - previous as u64,
        );
        self.inspect(bytes, bytes.len().saturating_sub(WINDOW), self.total);
        self.total += bytes.len() as u64;

        if bytes.len() >= WINDOW {
            self.tail.copy_from_slice(&bytes[bytes.len() - WINDOW..]);
            self.copied = WINDOW;
        } else {
            let keep = bridge_len - WINDOW.min(bridge_len);
            self.copied = bridge_len - keep;
            self.tail[..self.copied].copy_from_slice(&bridge[keep..bridge_len]);
        }
    }

    fn inspect(&mut self, bytes: &[u8], starts: usize, base: u64) {
        if starts == 0 {
            return;
        }
        if self
            .first
            .is_some_and(|candidate| candidate.format != Format::Zip)
        {
            self.inspect_rar(bytes, starts, base);
            return;
        }
        for index in memchr3_iter(b'P', b'R', b'7', &bytes[..starts]) {
            let available = &bytes[index..];
            let offset = base + index as u64;
            if self.first.is_none()
                && let Some(candidate) = start_candidate(available, offset)
            {
                self.first = Some(candidate);
                if candidate.format != Format::Zip {
                    self.rar_extent = RarExtent::new(candidate, available);
                    self.inspect_rar(bytes, starts, base);
                    return;
                }
            }
            if let Some(size) = zip64_record(available) {
                if let Some(end) = offset.checked_add(size) {
                    let header = available[..ZIP64_END_SIZE].try_into().unwrap();
                    self.zip64 = Some((offset, end, header));
                }
            } else if available.starts_with(ZIP_CENTRAL) {
                self.saw_central = true;
            } else if available.starts_with(ZIP64_LOCATOR) && available.len() >= LOCATOR_SIZE {
                self.locator = Some((offset, le32(available, 16)));
            } else if let Some(mut end) = zip_end(available, offset) {
                let mut central_end = offset;
                if let (Some((start, finish, header)), Some((locator, count))) =
                    (self.zip64, self.locator)
                    && finish == locator
                    && locator.checked_add(LOCATOR_SIZE as u64) == Some(offset)
                {
                    end.update_from_zip64(&header);
                    if count <= end.disk {
                        continue;
                    }
                    central_end = start;
                }
                if end.entries == 0 || end.central_size / 46 >= end.entries {
                    self.zip_end = Some((end, central_end));
                }
            }
        }
    }

    fn inspect_rar(&mut self, bytes: &[u8], starts: usize, base: u64) {
        let (Some(cursor), Some(candidate)) = (&mut self.rar_extent, &mut self.first) else {
            return;
        };
        match cursor.inspect(bytes, starts, base) {
            RarProgress::Continue => (),
            RarProgress::Unconfirmed => self.rar_extent = None,
            RarProgress::Finished(end) => {
                candidate.extent = Some(end - candidate.offset);
                if let Some(index) = candidate.volume_index {
                    candidate.volume_count = index.checked_add(1);
                }
                self.rar_extent = None;
            }
        }
    }

    pub(crate) fn finish(mut self) -> Option<Candidate> {
        if let Some(candidate) = self.start.candidate() {
            return Some(candidate);
        }
        let tail = self.tail;
        self.inspect(
            &tail[..self.copied],
            self.copied,
            self.total - self.copied as u64,
        );
        if self
            .first
            .is_some_and(|candidate| candidate.format != Format::Zip)
        {
            return self.first;
        }
        let Some((end, central_end)) = self.zip_end.filter(|(end, _)| end.record_end <= self.total)
        else {
            return self.first;
        };
        if end.central_disk != end.disk {
            return self.first.or_else(|| {
                (end.disk != 0)
                    .then(|| zip_candidate(0, end.record_end, end.disk, end.disk.checked_add(1)))
            });
        }
        let Some(relative_central_end) = end.central_size.checked_add(end.central_offset) else {
            return self.first;
        };
        let base = central_end.checked_sub(relative_central_end);
        match (self.first, base) {
            (Some(first), Some(base))
                if end.disk == 0
                    && (end.entries == 0 || base == first.offset || self.saw_central) =>
            {
                Some(zip_candidate(base, end.record_end, 0, Some(1)))
            }
            (Some(first), _) => Some(Candidate {
                volume_count: end.disk.checked_add(1),
                ..first
            }),
            (None, Some(base)) if end.entries == 0 || end.disk != 0 => Some(zip_candidate(
                base,
                end.record_end,
                end.disk,
                end.disk.checked_add(1),
            )),
            (None, base) if self.saw_central || end.disk != 0 => Some(Candidate {
                extent: relative_central_end.checked_add(end.record_end - central_end),
                volume: if end.disk != 0 {
                    VolumeKind::Continuation
                } else {
                    VolumeKind::Unknown
                },
                volume_index: (end.disk != 0).then_some(end.disk),
                volume_count: if end.disk != 0 {
                    end.disk.checked_add(1)
                } else {
                    None
                },
                ..Candidate::new(Format::Zip, base.unwrap_or(0))
            }),
            (None, _) => None,
        }
    }
}

fn read_at(source: &Source, position: u64, out: &mut [u8]) -> io::Result<usize> {
    let mut total = 0;
    while total < out.len() {
        let count = source.read_at(position + total as u64, &mut out[total..])?;
        if count == 0 {
            break;
        }
        total += count;
    }
    Ok(total)
}

fn le16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn le32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn le64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

fn vint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, remaining) = bytes.split_first()?;
        *bytes = remaining;
        if shift == 63 && byte > 1 {
            return None;
        }
        value |= u64::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}
