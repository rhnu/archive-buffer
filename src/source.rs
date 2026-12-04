use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::FileExt;
use std::path::Path;
use std::sync::Arc;

use crate::budget::Budget;
use crate::i18n::tr;

const CHUNK_SIZE: usize = 256 * 1024;

// Sharing the Vec preserves its allocation when the writer hands a chunk to a Source.
type Chunk = Arc<Vec<u8>>;

/// A shareable range of file data, in-memory bytes, or ordered volumes.
#[derive(Clone)]
pub(crate) struct Source {
    storage: Storage,
    start: u64,
    length: u64,
}

#[derive(Clone)]
enum Storage {
    Empty,
    File(Arc<File>),
    Bytes(Chunk),
    Chunks(Arc<Vec<Chunk>>),
    Volumes(Arc<Vec<Volume>>),
}

struct Volume {
    start: u64,
    source: Source,
}

impl Source {
    pub(crate) fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let file = File::open(path)?;
        let length = file.metadata()?.len();
        Ok(Self::new(Storage::File(Arc::new(file)), length))
    }

    #[cfg(test)]
    pub(crate) fn from_bytes(bytes: Vec<u8>) -> Self {
        if bytes.is_empty() {
            Self::new(Storage::Empty, 0)
        } else {
            let length = bytes.len() as u64;
            Self::new(Storage::Bytes(Arc::new(bytes)), length)
        }
    }

    /// Treat volumes as consecutive byte ranges in input order.
    pub(crate) fn concat(sources: Vec<Self>) -> io::Result<Self> {
        let mut volumes = Vec::new();
        volumes
            .try_reserve_exact(sources.len())
            .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
        let mut length = 0_u64;
        for source in sources.into_iter().filter(|source| source.length != 0) {
            let start = length;
            length = length.checked_add(source.length).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    tr!("source-combined-volume-length-overflow"),
                )
            })?;
            volumes.push(Volume { start, source });
        }
        let storage = if volumes.is_empty() {
            Storage::Empty
        } else {
            Storage::Volumes(Arc::new(volumes))
        };
        Ok(Self::new(storage, length))
    }

    fn new(storage: Storage, length: u64) -> Self {
        Self {
            storage,
            start: 0,
            length,
        }
    }

    pub(crate) fn length(&self) -> u64 {
        self.length
    }

    pub(crate) fn has_separable_storage(&self) -> bool {
        matches!(self.storage, Storage::Chunks(_) | Storage::Volumes(_))
    }

    /// Create an independent cursor positioned at the start of this source.
    pub(crate) fn open_cursor(&self) -> SourceCursor {
        SourceCursor {
            source: self.clone(),
            position: 0,
        }
    }

    /// Share only the backing buffers and volumes that intersect this range.
    pub(crate) fn subrange(&self, offset: u64, length: u64) -> io::Result<Self> {
        if offset > self.length || length > self.length - offset {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                tr!("source-range-outside-length"),
            ));
        }
        if offset == 0 && length == self.length {
            return Ok(self.clone());
        }
        if length == 0 {
            return Ok(Self::new(Storage::Empty, 0));
        }

        let start = self.start + offset;
        let end = start + length;
        match &self.storage {
            Storage::Chunks(chunks) => {
                let first = (start / CHUNK_SIZE as u64) as usize;
                let last = ((end - 1) / CHUNK_SIZE as u64) as usize;
                let local_start = start % CHUNK_SIZE as u64;
                let (storage, start) = if first == 0 && last + 1 == chunks.len() {
                    (self.storage.clone(), start)
                } else if first == last {
                    (Storage::Bytes(chunks[first].clone()), local_start)
                } else {
                    let mut selected = Vec::new();
                    selected
                        .try_reserve_exact(last - first + 1)
                        .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
                    selected.extend_from_slice(&chunks[first..=last]);
                    (Storage::Chunks(Arc::new(selected)), local_start)
                };
                Ok(Self {
                    storage,
                    start,
                    length,
                })
            }
            Storage::Volumes(volumes) => {
                let first = volumes.partition_point(|volume| volume.start <= start) - 1;
                let stop = volumes.partition_point(|volume| volume.start < end);
                if first + 1 == stop {
                    let volume = &volumes[first];
                    return volume.source.subrange(start - volume.start, length);
                }
                let mut selected = Vec::new();
                selected
                    .try_reserve_exact(stop - first)
                    .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
                for volume in &volumes[first..stop] {
                    let volume_end = volume.start + volume.source.length;
                    let retained_start = start.max(volume.start);
                    let retained_end = end.min(volume_end);
                    let source = volume
                        .source
                        .subrange(retained_start - volume.start, retained_end - retained_start)?;
                    selected.push(Volume {
                        start: retained_start - start,
                        source,
                    });
                }
                Ok(Self::new(Storage::Volumes(Arc::new(selected)), length))
            }
            Storage::Empty | Storage::File(_) | Storage::Bytes(_) => Ok(Self {
                storage: self.storage.clone(),
                start,
                length,
            }),
        }
    }

    pub(crate) fn read_at(&self, offset: u64, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.length.saturating_sub(offset).min(buffer.len() as u64) as usize;
        if count == 0 {
            return Ok(0);
        }
        let buffer = &mut buffer[..count];
        let offset = self.start + offset;
        match &self.storage {
            Storage::Empty => Ok(0),
            Storage::File(file) => {
                // Each read supplies its offset, so no caller depends on the OS cursor.
                let count = file.seek_read(buffer, offset)?;
                if count == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        tr!("source-early-eof"),
                    ));
                }
                Ok(count)
            }
            Storage::Bytes(bytes) => {
                let offset = offset as usize;
                buffer.copy_from_slice(&bytes[offset..offset + count]);
                Ok(count)
            }
            Storage::Chunks(chunks) => {
                let chunk_index = (offset / CHUNK_SIZE as u64) as usize;
                let mut local_offset = (offset % CHUNK_SIZE as u64) as usize;
                let mut remaining = buffer;
                for chunk in &chunks[chunk_index..] {
                    let count = remaining.len().min(chunk.len() - local_offset);
                    let (output, rest) = remaining.split_at_mut(count);
                    output.copy_from_slice(&chunk[local_offset..local_offset + count]);
                    remaining = rest;
                    if remaining.is_empty() {
                        break;
                    }
                    local_offset = 0;
                }
                Ok(count)
            }
            Storage::Volumes(volumes) => read_volumes(volumes, offset, buffer),
        }
    }
}

fn read_volumes(volumes: &[Volume], mut offset: u64, buffer: &mut [u8]) -> io::Result<usize> {
    let first = volumes.partition_point(|volume| volume.start <= offset) - 1;
    let mut written = 0;
    for volume in &volumes[first..] {
        let local_offset = offset - volume.start;
        let remaining = &mut buffer[written..];
        let expected = (volume.source.length - local_offset).min(remaining.len() as u64) as usize;
        match volume.source.read_at(local_offset, remaining) {
            Ok(count) => {
                written += count;
                if count < expected || written == buffer.len() {
                    break;
                }
                offset += count as u64;
            }
            Err(error) if written == 0 => return Err(error),
            Err(_) => break,
        }
    }
    Ok(written)
}

pub(crate) struct SourceCursor {
    source: Source,
    position: u64,
}

impl Read for SourceCursor {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.source.read_at(self.position, buffer)?;
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for SourceCursor {
    fn seek(&mut self, seek: SeekFrom) -> io::Result<u64> {
        self.position = match seek {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::End(offset) => self.source.length.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, tr!("source-invalid-seek")))?;
        Ok(self.position)
    }
}

/// Append in memory and retain the chunks for subsequent random access.
pub(crate) struct ChunkWriter<'a> {
    budget: &'a Budget,
    expected_length: Option<u64>,
    chunks: Vec<Chunk>,
    length: u64,
}

impl<'a> ChunkWriter<'a> {
    pub(crate) fn new(budget: &'a Budget, expected_length: Option<u64>) -> Self {
        Self {
            budget,
            expected_length,
            chunks: Vec::new(),
            length: 0,
        }
    }

    pub(crate) fn finish(mut self) -> Source {
        let storage = match self.chunks.len() {
            0 => Storage::Empty,
            1 => Storage::Bytes(self.chunks.pop().expect("single chunk exists")),
            _ => Storage::Chunks(Arc::new(self.chunks)),
        };
        Source::new(storage, self.length)
    }

    fn reserve_chunk(&mut self, occupied: usize, needed: usize) -> io::Result<()> {
        let new_chunk = occupied == 0;
        let table_capacity = self.chunks.capacity();
        let table_target = if new_chunk && table_capacity == self.chunks.len() {
            table_capacity.saturating_mul(2).max(4)
        } else {
            0
        };
        // Reallocating can temporarily hold both the old buffer and its entire replacement.
        let table_bytes = table_target.saturating_mul(size_of::<Chunk>()) as u64;
        let chunk_metadata = if new_chunk {
            (size_of::<Vec<u8>>() + 2 * size_of::<usize>()) as u64
        } else {
            0
        };
        let overhead = table_bytes.saturating_add(chunk_metadata);
        let expected = self
            .expected_length
            .unwrap_or_default()
            .saturating_sub(self.length - occupied as u64)
            .min(CHUNK_SIZE as u64) as usize;
        let preferred = if expected >= needed {
            expected
        } else {
            needed.next_power_of_two()
        };
        self.budget.reserve_buffer(
            overhead.saturating_add(needed as u64),
            overhead.saturating_add(preferred as u64),
            |available| {
                let capacity = (available - overhead) as usize;
                if table_target != 0 {
                    self.chunks
                        .try_reserve_exact(table_target - self.chunks.len())
                        .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
                }
                if new_chunk {
                    let mut chunk = Vec::new();
                    chunk
                        .try_reserve_exact(capacity)
                        .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
                    self.chunks.push(Arc::new(chunk));
                } else {
                    self.current_chunk_mut()
                        .try_reserve_exact(capacity - occupied)
                        .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
                }
                Ok(())
            },
        )
    }

    fn current_chunk_mut(&mut self) -> &mut Vec<u8> {
        let chunk = self.chunks.last_mut().expect("current chunk was allocated");
        Arc::get_mut(chunk).expect("chunk is exclusively owned until the writer finishes")
    }
}

impl Write for ChunkWriter<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let remaining = u64::MAX - self.length;
        if remaining == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                tr!("source-length-overflow"),
            ));
        }
        let occupied = (self.length % CHUNK_SIZE as u64) as usize;
        let count = remaining.min(buffer.len().min(CHUNK_SIZE - occupied) as u64) as usize;
        let needed = occupied + count;
        if occupied == 0 || needed > self.chunks.last().expect("current chunk exists").capacity() {
            self.reserve_chunk(occupied, needed)?;
        }
        self.current_chunk_mut().extend_from_slice(&buffer[..count]);
        self.length += count as u64;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
