//! Archive formats supported by the extraction engine.

use std::fmt;

pub(crate) mod header;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    Zip,
    Rar,
    Rar5,
    SevenZ,
    Tar,
    Zstd,
    Lz4,
    Lz5,
    Lizard,
    Brotli,
    Lzip,
    Gzip,
    Xz,
    Bzip2,
}

const STREAM_SUFFIXES: &[(Format, &[&str], &[&str])] = &[
    (Format::Zstd, &["zst", "zstd"], &["tzst", "tzstd"]),
    (Format::Lz4, &["lz4"], &["tlz4"]),
    (Format::Lz5, &["lz5"], &["tlz5"]),
    (Format::Lizard, &["liz"], &["tliz"]),
    (Format::Brotli, &["br", "brotli"], &["tbr"]),
    (Format::Lzip, &["lz"], &["tlz"]),
    (Format::Gzip, &["gz", "gzip"], &["tgz"]),
    (Format::Xz, &["xz"], &["txz"]),
    (Format::Bzip2, &["bz2", "bzip2"], &["tbz2", "tbz"]),
];

impl Format {
    /// Handler class IDs from the 7-Zip and 7-Zip ZS archive registrations.
    pub(crate) fn class_id(self) -> u8 {
        match self {
            Self::Zip => 1,
            Self::Rar => 3,
            Self::Rar5 => 0xCC,
            Self::SevenZ => 7,
            Self::Tar => 0xEE,
            Self::Zstd => 0x0E,
            Self::Lz4 => 0x0F,
            Self::Lz5 => 0x10,
            Self::Lizard => 0x11,
            Self::Brotli => 0x1F,
            Self::Lzip => 0x12,
            Self::Gzip => 0xEF,
            Self::Xz => 0x0C,
            Self::Bzip2 => 2,
        }
    }

    pub(crate) fn matches_start(self, mut bytes: &[u8]) -> bool {
        match self {
            Self::Zip => {
                return bytes.starts_with(b"PK\x03\x04")
                    || bytes.starts_with(b"PK\x05\x06")
                    || bytes.starts_with(b"PK\x07\x08");
            }
            Self::Rar => return bytes.starts_with(b"Rar!\x1A\x07\x00"),
            Self::Rar5 => return bytes.starts_with(b"Rar!\x1A\x07\x01\x00"),
            Self::SevenZ => return bytes.starts_with(b"7z\xBC\xAF\x27\x1C"),
            _ => {}
        }
        let mut initial = true;
        loop {
            match header::inspect(bytes, initial) {
                header::Header::Found(format) => return format == self,
                header::Header::Skip { length, .. } if length <= bytes.len() as u64 => {
                    bytes = &bytes[length as usize..];
                    initial = false;
                }
                _ => return false,
            }
        }
    }

    pub(crate) fn is_stream(self) -> bool {
        !matches!(
            self,
            Self::Zip | Self::Rar | Self::Rar5 | Self::SevenZ | Self::Tar
        )
    }

    /// Use a known stream suffix as a hint when no header identifies the input.
    pub(crate) fn stream_hint(name: &str) -> Option<Self> {
        stream_suffix(name).map(|(format, _, _)| format)
    }

    /// Derive the name of a stream's item when it carries no original filename.
    pub(crate) fn stream_name(self, input: &str) -> String {
        if let Some((format, stem, tar)) = stream_suffix(input)
            && format == self
        {
            if tar {
                return if stem.is_empty() {
                    "data.tar".to_owned()
                } else {
                    format!("{stem}.tar")
                };
            }
            if !stem.is_empty() && stem != "." && stem != ".." {
                return stem.to_owned();
            }
        }
        "data".to_owned()
    }
}

/// Return the compression format, remaining name, and whether the suffix abbreviates `.tar`.
fn stream_suffix(name: &str) -> Option<(Format, &str, bool)> {
    let name = name.rsplit(['/', '\\']).next()?;
    let (stem, extension) = name.rsplit_once('.')?;
    for &(format, suffixes, tar_suffixes) in STREAM_SUFFIXES {
        if suffixes
            .iter()
            .any(|suffix| extension.eq_ignore_ascii_case(suffix))
        {
            return Some((format, stem, false));
        }
        if tar_suffixes
            .iter()
            .any(|suffix| extension.eq_ignore_ascii_case(suffix))
        {
            return Some((format, stem, true));
        }
    }
    None
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Zip => "ZIP",
            Self::Rar => "RAR",
            Self::Rar5 => "RAR5",
            Self::SevenZ => "7z",
            Self::Tar => "TAR",
            Self::Zstd => "Zstandard",
            Self::Lz4 => "LZ4",
            Self::Lz5 => "LZ5",
            Self::Lizard => "Lizard",
            Self::Brotli => "Brotli",
            Self::Lzip => "lzip",
            Self::Gzip => "gzip",
            Self::Xz => "XZ",
            Self::Bzip2 => "bzip2",
        })
    }
}

#[cfg(test)]
mod tests;
