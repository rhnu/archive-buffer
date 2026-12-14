//! Recognize the formats whose headers can be tested at byte zero.

use crc32fast::hash as crc32;

use super::Format;

pub(crate) const TAR_BLOCK: usize = 512;
pub(crate) const FRAME_HEADER: usize = 21;

pub(crate) enum Header {
    Found(Format),
    /// Total prefix bytes needed at the current frame boundary.
    Need(usize),
    /// Length of a skippable frame, including its eight-byte header.
    Skip {
        length: u64,
        zs_mt: bool,
    },
    Unknown,
}

/// After a skippable frame, only formats that use this framing can identify the stream.
pub(crate) fn inspect(bytes: &[u8], initial: bool) -> Header {
    use Format::*;
    use Header::*;

    let Some(magic) = bytes.first_chunk() else {
        return Need(4);
    };
    match u32::from_le_bytes(*magic) {
        0x184D_2A50..=0x184D_2A5F => return skippable(bytes, initial),
        0xFD2F_B528 => return zstd(bytes),
        // Legacy Zstandard formats enabled by the engine. They have different frame headers.
        0xFD2F_B51E | 0xFD2F_B522..=0xFD2F_B527 => return Found(Zstd),
        0x184D_2204 => return lz_frame(bytes, Lz4),
        0x184D_2205 => return lz_frame(bytes, Lz5),
        0x184D_2206 => return lz_frame(bytes, Lizard),
        _ if !initial => return Unknown,
        _ => {}
    }

    match *magic {
        [0x1F, 0x8B, 8, flags] if flags & 0xE0 == 0 => {
            if bytes.len() < 10 {
                return Need(10);
            }
            return Found(Gzip);
        }
        [b'L', b'Z', b'I', b'P'] => {
            if bytes.len() < 6 {
                return Need(6);
            }
            if bytes[4] == 1 && (12..=29).contains(&(bytes[5] & 0x1F)) {
                return Found(Lzip);
            }
        }
        [0xFD, b'7', b'z', b'X'] => {
            if bytes.len() < 12 {
                return Need(12);
            }
            if bytes.starts_with(b"\xFD7zXZ\0")
                && bytes[6] == 0
                && bytes[7] <= 0x0F
                && crc32(&bytes[6..8]).to_le_bytes() == bytes[8..12]
            {
                return Found(Xz);
            }
        }
        [b'B', b'Z', b'h', b'1'..=b'9'] => {
            if bytes.len() < 10 {
                return Need(10);
            }
            if bytes[4..10] == *b"1AY&SY" || bytes[4..10] == *b"\x17\x72\x45\x38\x50\x90" {
                // The bzip2 block signature is printable, so a TAR name can match it.
                if bytes.first_chunk::<TAR_BLOCK>().is_some_and(tar) {
                    return Found(Tar);
                }
                return Found(Bzip2);
            }
        }
        _ => {}
    }

    match bytes.first_chunk::<TAR_BLOCK>() {
        Some(block) if tar(block) => Found(Tar),
        Some(_) => Unknown,
        None => Need(TAR_BLOCK),
    }
}

fn skippable(bytes: &[u8], initial: bool) -> Header {
    let Some(length) = bytes.get(4..).and_then(<[u8]>::first_chunk) else {
        return Header::Need(8);
    };
    let length = u32::from_le_bytes(*length);
    // The Brotli MT container uses this eight-byte payload as its own frame header.
    if initial && bytes[0] == 0x50 && length == 8 {
        let Some(header) = bytes.get(..16) else {
            return Header::Need(16);
        };
        if header[12..14] == *b"BR" && header[8..12] != [0; 4] {
            return Header::Found(Format::Brotli);
        }
    }
    let mut zs_mt = false;
    if bytes[0] == 0x50 && length == 4 {
        let Some(payload) = bytes.get(8..12) else {
            return Header::Need(12);
        };
        zs_mt = payload != [0; 4];
    }
    Header::Skip {
        length: 8 + u64::from(length),
        zs_mt,
    }
}

fn zstd(bytes: &[u8]) -> Header {
    let Some(&descriptor) = bytes.get(4) else {
        return Header::Need(5);
    };
    if descriptor & 0x08 != 0 {
        return Header::Unknown;
    }
    let single_segment = descriptor & 0x20 != 0;
    let dictionary_size = [0, 1, 2, 4][usize::from(descriptor & 3)];
    let content_size = [usize::from(single_segment), 2, 4, 8][usize::from(descriptor >> 6)];
    let block_offset = 5 + usize::from(!single_segment) + dictionary_size + content_size;
    let Some(&[first, middle, last]) = bytes.get(block_offset..).and_then(<[u8]>::first_chunk)
    else {
        return Header::Need(block_offset + 3);
    };
    let block_header = u32::from_le_bytes([first, middle, last, 0]);
    if first & 6 != 6 && block_header >> 3 <= 128 * 1024 {
        Header::Found(Format::Zstd)
    } else {
        Header::Unknown
    }
}

fn lz_frame(bytes: &[u8], format: Format) -> Header {
    let Some(&[flags, block]) = bytes.get(4..).and_then(<[u8]>::first_chunk) else {
        return Header::Need(6);
    };
    let (reserved_flags, min_block) = if format == Format::Lz4 {
        (0x02, 4)
    } else {
        (0x13, 1)
    };
    if flags >> 6 != 1 || flags & reserved_flags != 0 || block & 0x8F != 0 || block >> 4 < min_block
    {
        return Header::Unknown;
    }
    let content_size = if flags & 8 != 0 { 8 } else { 0 };
    let dict_size = if flags & 1 != 0 { 4 } else { 0 };
    let header_size = 7 + content_size + dict_size;
    if bytes.len() < header_size {
        Header::Need(header_size)
    } else {
        Header::Found(format)
    }
}

fn tar(block: &[u8; TAR_BLOCK]) -> bool {
    if block[0] == 0 && block[257..262] != *b"ustar" {
        return false;
    }
    let Some(checksum) = octal(&block[148..156]) else {
        return false;
    };
    let mut unsigned = 8 * u32::from(b' ');
    let mut signed = 8 * i32::from(b' ');
    for &byte in block[..148].iter().chain(&block[156..]) {
        unsigned += u32::from(byte);
        signed += i32::from(byte as i8);
    }
    if checksum != u64::from(unsigned) && checksum != u64::from(signed as u32) {
        return false;
    }

    // Historic TAR headers have no ustar marker. Their numeric fields and checksum
    // still distinguish them from other 512-byte records.
    let mode = &block[100..108];
    let size = &block[124..136];
    let mode_valid = empty_number(mode) || octal(mode).is_some();
    let size_valid = empty_number(size)
        || (size[0] == 0x80 && size[1..4] == [0; 3] && size[4] & 0x80 == 0)
        || octal(size).is_some();
    mode_valid && size_valid
}

fn empty_number(bytes: &[u8]) -> bool {
    bytes
        .trim_ascii_start()
        .first()
        .is_none_or(|byte| *byte == 0)
}

fn octal(bytes: &[u8]) -> Option<u64> {
    let bytes = bytes.trim_ascii_start();
    let end = bytes
        .iter()
        .position(|byte| matches!(byte, 0 | b' '))
        .unwrap_or(bytes.len());
    if end == 0 || bytes[end..].iter().any(|byte| !matches!(byte, 0 | b' ')) {
        return None;
    }
    bytes[..end].iter().try_fold(0, |value, &byte| {
        (b'0'..=b'7')
            .contains(&byte)
            .then(|| value * 8 + u64::from(byte - b'0'))
    })
}
