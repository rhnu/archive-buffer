//! Inspect the first header or follow leading skippable frame boundaries in sequential output.

use crate::format::{
    Format,
    header::{self, Header},
};

use super::Candidate;

/// Track the next frame boundary and any immediately preceding 7-Zip ZS MT wrapper.
#[derive(Default)]
pub(super) struct FrameStart {
    pub(super) offset: u64,
    wrapper: Option<u64>,
}

impl FrameStart {
    pub(super) fn skip(&mut self, length: u64, zs_mt: bool) -> Option<()> {
        let offset = self.offset.checked_add(length)?;
        self.wrapper = zs_mt.then_some(self.offset);
        self.offset = offset;
        Some(())
    }

    pub(super) fn candidate(&self, format: Format) -> Candidate {
        let offset = match format {
            // The LZ handlers expect this specific wrapper at byte zero when they
            // see a skippable frame, so discard any unrelated leading metadata.
            Format::Lz4 | Format::Lz5 | Format::Lizard => self.wrapper.unwrap_or(self.offset),
            _ => 0,
        };
        Candidate::new(format, offset)
    }
}

pub(super) struct StartSurvey {
    prefix: [u8; header::TAR_BLOCK],
    filled: usize,
    needed: usize,
    skip: u64,
    frame: FrameStart,
    candidate: Option<Candidate>,
}

impl StartSurvey {
    pub(super) fn new() -> Self {
        Self {
            prefix: [0; header::TAR_BLOCK],
            filled: 0,
            needed: 4,
            skip: 0,
            frame: FrameStart::default(),
            candidate: None,
        }
    }

    pub(super) fn feed(&mut self, mut bytes: &[u8]) {
        while self.needed != 0 && !bytes.is_empty() {
            let skipped = self.skip.min(bytes.len() as u64) as usize;
            bytes = &bytes[skipped..];
            self.skip -= skipped as u64;
            let take = (self.needed - self.filled).min(bytes.len());
            let end = self.filled + take;
            self.prefix[self.filled..end].copy_from_slice(&bytes[..take]);
            self.filled = end;
            bytes = &bytes[take..];
            if self.filled < self.needed {
                return;
            }
            match header::inspect(&self.prefix[..self.filled], self.frame.offset == 0) {
                Header::Need(size) => self.needed = size,
                Header::Skip { length, zs_mt } => {
                    if self.frame.skip(length, zs_mt).is_none() {
                        self.needed = 0;
                        return;
                    }
                    self.skip = length - self.filled as u64;
                    self.filled = 0;
                    self.needed = 4;
                }
                Header::Found(format) => {
                    self.candidate = Some(self.frame.candidate(format));
                    // Keep the bzip2 candidate at EOF, but give a complete TAR header priority.
                    self.needed = if format == Format::Bzip2 && self.filled < header::TAR_BLOCK {
                        header::TAR_BLOCK
                    } else {
                        0
                    };
                }
                Header::Unknown => self.needed = 0,
            }
        }
    }

    pub(super) fn candidate(&self) -> Option<Candidate> {
        self.candidate
    }
}
