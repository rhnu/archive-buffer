//! Follow RAR block boundaries while surveying sequential output.

use crate::engine::Format;

use super::{Candidate, RAR3, RAR5, VolumeKind, crc32, le16, le32, rar5_content, vint};

pub(super) struct RarExtent {
    format: Format,
    next: u64,
}

pub(super) enum RarProgress {
    Continue,
    Finished(u64),
    Unconfirmed,
}

impl RarExtent {
    pub(super) fn new(candidate: Candidate, bytes: &[u8]) -> Option<Self> {
        let signature_size = match candidate.format {
            Format::Rar => RAR3.len(),
            Format::Rar5 if candidate.volume != VolumeKind::Unknown => {
                // The caller verified the main block CRC when it fit in the input window.
                let header = bytes.get(RAR5.len()..)?;
                let (_, content_size) = rar5_content(header)?;
                header.get(..4 + content_size)?;
                RAR5.len()
            }
            _ => return None,
        };
        Some(Self {
            format: candidate.format,
            next: candidate.offset.checked_add(signature_size as u64)?,
        })
    }

    /// Every invocation supplies a disjoint range of starting positions and lookahead.
    pub(super) fn inspect(&mut self, bytes: &[u8], starts: usize, base: u64) -> RarProgress {
        while self.next < base + starts as u64 {
            let Some(offset) = self.next.checked_sub(base) else {
                return RarProgress::Unconfirmed;
            };
            let header = &bytes[offset as usize..];
            let record = match self.format {
                Format::Rar => rar3_block(header),
                Format::Rar5 => rar5_block(header),
                _ => return RarProgress::Unconfirmed,
            };
            let Some(block) = record else {
                return RarProgress::Unconfirmed;
            };
            let Some(end) = self.next.checked_add(block.size) else {
                return RarProgress::Unconfirmed;
            };
            if block.last {
                return RarProgress::Finished(end);
            }
            self.next = end;
        }
        RarProgress::Continue
    }
}

struct Block {
    size: u64,
    last: bool,
}

fn rar3_block(bytes: &[u8]) -> Option<Block> {
    const MAIN: u8 = 0x73;
    const FILE: u8 = 0x74;
    const SERVICE: u8 = 0x7A;
    const END: u8 = 0x7B;
    bytes.get(..7)?;
    let block_type = bytes[2];
    let flags = le16(bytes, 3);
    let size = usize::from(le16(bytes, 5));
    if !(MAIN..=END).contains(&block_type) || size < 7 || (block_type == MAIN && flags & 0x80 != 0)
    {
        return None;
    }
    if block_type == END {
        let header = bytes.get(..size)?;
        let continues = flags & 1 != 0;
        if continues || crc32(&header[2..]) as u16 != le16(header, 0) {
            return None;
        }
        return Some(Block {
            size: size as u64,
            last: true,
        });
    }
    let mut packed = 0_u64;
    if matches!(block_type, FILE | SERVICE) || flags & 0x8000 != 0 {
        if size < 11 {
            return None;
        }
        packed = u64::from(le32(bytes.get(..11)?, 7));
        if flags & 0x0100 != 0 && matches!(block_type, FILE | SERVICE) {
            if size < 40 {
                return None;
            }
            packed |= u64::from(le32(bytes.get(..40)?, 32)) << 32;
        }
    }
    Some(Block {
        size: (size as u64).checked_add(packed)?,
        last: false,
    })
}

fn rar5_block(bytes: &[u8]) -> Option<Block> {
    let (mut body, content_size) = rar5_content(bytes)?;
    let header_size = 4 + content_size;
    let kind = vint(&mut body)?;
    let flags = vint(&mut body)?;
    if flags & 1 != 0 {
        vint(&mut body)?;
    }
    let packed = if flags & 2 != 0 { vint(&mut body)? } else { 0 };
    match kind {
        // The subsequent records are encrypted and there is no plaintext end record to check.
        4 => None,
        5 => {
            let header = bytes.get(..header_size)?;
            let continues = vint(&mut body)? & 1 != 0;
            if continues || packed != 0 || crc32(&header[4..]) != le32(header, 0) {
                return None;
            }
            Some(Block {
                size: header_size as u64,
                last: true,
            })
        }
        _ => Some(Block {
            size: (header_size as u64).checked_add(packed)?,
            last: false,
        }),
    }
}
