mod filesystem;

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::fmt;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

use anyhow::{Context, Result};

use crate::budget::Budget;
use crate::capture::{check_item, check_size, decoded_end};
use crate::display::{Phase, Progress};
use crate::engine::{Engine, Entry, ExtractOutput, ItemResult, resource_error};
use crate::format::Format;
use crate::i18n::tr;
use crate::layers::Terminal;
use crate::passwords::Passwords;
use crate::source::Source;

use filesystem::{Destination, PendingFile, open_directory};

#[derive(Default)]
pub(crate) struct OutputStats {
    pub(crate) files: u64,
    pub(crate) bytes: u64,
    /// Number of explicit archive directory entries successfully established.
    pub(crate) dirs: u64,
}

/// Resolve names before trying a child archive. TAR root markers keep their original
/// item indices so the decoder and the output plan address the same entries.
pub(crate) fn prepare_paths(format: Format, name: &str, entries: &mut [Entry]) -> Result<()> {
    for entry in entries {
        if entry.is_link {
            anyhow::bail!(tr!(
                "output-special-entry",
                path = format_args!("{:?}", entry.path)
            ));
        }
        if format == Format::Tar {
            let mut relative = entry.path.as_str();
            while let Some(path) = relative
                .strip_prefix("./")
                .or_else(|| relative.strip_prefix(".\\"))
            {
                relative = path;
            }
            if entry.is_dir && (relative == "." || (relative.is_empty() && !entry.path.is_empty()))
            {
                entry.path.clear();
                continue;
            }
            entry.path.drain(..entry.path.len() - relative.len());
        } else if format.is_stream() && entry.path.is_empty() {
            entry.path = format.stream_name(name);
        }
        // A gzip original name denotes one file, never a directory tree.
        let result = if format.is_stream() && entry.path.contains(['/', '\\']) {
            Err(invalid_path())
        } else {
            archive_path(&entry.path, entry.is_dir).map(drop)
        };
        result.with_context(|| {
            tr!(
                "output-check-entry",
                path = format_args!("{:?}", entry.path)
            )
        })?;
    }
    Ok(())
}

pub(crate) fn extract<'e>(
    engine: &'e Engine,
    budget: &Budget,
    terminal: Terminal<'e>,
    passwords: &mut Passwords,
    dest: &Path,
) -> Result<OutputStats> {
    let Terminal {
        mut layer,
        depth,
        entries,
        mut cached,
    } = terminal;
    let mut files = entries.iter().filter(|entry| !entry.is_dir);
    let file_count = files.clone().count();
    let total_bytes = files.try_fold(0u64, |sum, entry| sum.checked_add(entry.size?));
    if cached.len() == file_count {
        layer.archive = None;
    }
    let plan = match Plan::build(&entries, budget) {
        Err(error) if !cached.is_empty() && resource_error(&error) => {
            cached.clear();
            Plan::build(&entries, budget)?
        }
        result => result?,
    };
    // Fully cached files can now be written without retaining their parent input.
    let layer = (cached.len() < file_count).then_some(layer);
    let root = Destination::open(dest)
        .with_context(|| tr!("output-open-directory", path = dest.display()))?;
    let mut progress = Progress::new(Phase::Write);
    progress.total(Some(file_count as u64), total_bytes);
    let mut output = Output {
        entries: &entries,
        root,
        plan,
        stats: OutputStats::default(),
        progress,
        active: None,
    };
    let result = (|| -> Result<()> {
        output.prepare_directories()?;
        output.write_cached(cached)?;
        if let Some(mut layer) = layer {
            let mut pending = output.pending_indices(budget)?;
            let name = layer.location.input.name.clone();
            passwords.retry(depth, &name, |password| {
                pending.retain(|index| output.is_pending(*index));
                budget.preflight(1)?;
                let mut attempt = layer.attempt(engine, budget, password);
                let result = attempt
                    .reader()?
                    .extract(&pending, &mut output)
                    .map_err(anyhow::Error::from);
                let result = output.finish_attempt(result);
                if let Some(&index) = pending.iter().find(|&&index| output.is_pending(index)) {
                    result?;
                    anyhow::bail!(tr!(
                        "extract-entry-data-missing",
                        entry = format_args!("{:?}", output.entries[index as usize].path),
                    ));
                }
                // A decoder error after all files are complete has no remaining item to retry.
                Ok(result)
            })??;
        }
        Ok(())
    })();
    result.with_context(|| {
        tr!(
            "output-write-progress",
            path = dest.display(),
            files = output.stats.files,
            bytes = output.stats.bytes,
            dirs = output.stats.dirs,
        )
    })?;
    Ok(output.stats)
}

struct Directory<'a> {
    parent: Option<usize>,
    name: &'a str,
    explicit: u64,
    handle: Option<File>,
}

struct Target<'a> {
    parent: Option<usize>,
    name: &'a str,
    complete: bool,
}

struct Plan<'a> {
    directories: Vec<Directory<'a>>,
    targets: Vec<Option<Target<'a>>>,
}

impl<'a> Plan<'a> {
    fn build(entries: &'a [Entry], budget: &Budget) -> Result<Self> {
        let mut targets = reserve_vec(entries.len(), budget)?;
        let mut directories: Vec<Directory<'a>> = Vec::new();
        let mut ids = HashMap::new();
        for entry in entries {
            let mut components = entry.path.split_terminator(['/', '\\']).peekable();
            let mut parent = None;
            let mut target = None;
            while let Some(name) = components.next() {
                let last = components.peek().is_none();
                if last && !entry.is_dir {
                    target = Some(Target {
                        parent,
                        name,
                        complete: false,
                    });
                    break;
                }
                let key = (parent, name);
                let id = if let Some(&id) = ids.get(&key) {
                    id
                } else {
                    directories.try_reserve(1).map_err(allocation_error)?;
                    ids.try_reserve(1).map_err(allocation_error)?;
                    let id = directories.len();
                    directories.push(Directory {
                        parent,
                        name,
                        explicit: 0,
                        handle: None,
                    });
                    ids.insert(key, id);
                    id
                };
                if last {
                    directories[id].explicit += 1;
                }
                parent = Some(id);
            }
            targets.push(target);
        }
        Ok(Self {
            directories,
            targets,
        })
    }
}

struct Output<'a> {
    entries: &'a [Entry],
    root: Destination,
    plan: Plan<'a>,
    stats: OutputStats,
    progress: Progress,
    active: Option<ActiveFile>,
}

struct ActiveFile {
    index: u32,
    pending: PendingFile,
    actual: u64,
}

impl Output<'_> {
    fn directory(&self, id: Option<usize>) -> &File {
        match id {
            Some(id) => self.plan.directories[id]
                .handle
                .as_ref()
                .unwrap_or_else(|| panic!("{}", tr!("output-parent-not-prepared"))),
            None => self.root.handle(),
        }
    }

    fn prepare_directories(&mut self) -> Result<()> {
        for id in 0..self.plan.directories.len() {
            let directory = &self.plan.directories[id];
            let handle = open_directory(
                self.directory(directory.parent),
                OsStr::new(directory.name),
                true,
            )
            .with_context(|| {
                tr!(
                    "output-create-directory",
                    path = format_args!("{:?}", directory.name)
                )
            })?;
            self.stats.dirs += directory.explicit;
            self.plan.directories[id].handle = Some(handle);
        }
        Ok(())
    }

    fn target(&self, index: u32) -> io::Result<&Target<'_>> {
        self.plan
            .targets
            .get(index as usize)
            .and_then(Option::as_ref)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    tr!("output-entry-missing-path", index = index),
                )
            })
    }

    fn is_pending(&self, index: u32) -> bool {
        self.plan
            .targets
            .get(index as usize)
            .and_then(Option::as_ref)
            .is_some_and(|target| !target.complete)
    }

    fn pending_indices(&self, budget: &Budget) -> io::Result<Vec<u32>> {
        let remaining = self
            .plan
            .targets
            .iter()
            .flatten()
            .filter(|target| !target.complete)
            .count();
        let mut pending = reserve_vec(remaining, budget)?;
        pending.extend(
            self.entries
                .iter()
                .map(|entry| entry.index)
                .filter(|index| self.is_pending(*index)),
        );
        Ok(pending)
    }

    fn write_cached(&mut self, cached: BTreeMap<u32, Source>) -> Result<()> {
        for (index, source) in cached {
            self.start(index)?;
            if let Err(error) = io::copy(&mut source.open_cursor(), self) {
                return self.finish_attempt(Err(error.into()));
            }
            self.finish(index, ItemResult::Ok)?;
        }
        Ok(())
    }

    fn finish_attempt(&mut self, result: Result<()>) -> Result<()> {
        // A failed password attempt discards its partial file. Only verified files survive.
        self.progress
            .completed(Some(self.stats.files), Some(self.stats.bytes));
        let Some(active) = self.active.take() else {
            return result;
        };
        let error = result
            .err()
            .unwrap_or_else(|| anyhow::anyhow!(tr!("output-incomplete-file")));
        let context = FileContext {
            action: FileAction::Write,
            path: self.entries[active.index as usize].path.clone(),
            cleanup: active.pending.discard().err(),
        };
        Err(error.context(context))
    }
}

/// Send cached data through the same byte accounting as data delivered by the DLL.
impl Write for Output<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        ExtractOutput::write(self, bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.active
            .as_mut()
            .ok_or_else(|| io::Error::other(tr!("output-no-current-entry")))?
            .pending
            .file
            .flush()
    }
}

impl ExtractOutput for Output<'_> {
    fn decoder_progress(&self) -> Option<Progress> {
        // Native totals can include solid-block predecessors and exclude cached files.
        None
    }

    fn start(&mut self, index: u32) -> io::Result<&str> {
        let target = self.target(index)?;
        let path = &self.entries[index as usize].path;
        if target.complete {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                tr!("output-duplicate-entry", path = format_args!("{path:?}")),
            ));
        }
        let pending = PendingFile::create(self.directory(target.parent), target.name)
            .map_err(|error| file_error(path, FileAction::Create, error, None))?;
        self.progress.set_name(path);
        self.active = Some(ActiveFile {
            index,
            pending,
            actual: 0,
        });
        Ok(path)
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let active = self
            .active
            .as_mut()
            .ok_or_else(|| io::Error::other(tr!("output-no-current-entry")))?;
        let end = decoded_end(active.actual, bytes)?;
        active.pending.file.write_all(bytes)?;
        active.actual = end;
        self.progress.completed(
            Some(self.stats.files),
            Some(self.stats.bytes.saturating_add(end)),
        );
        Ok(bytes.len())
    }

    fn finish(&mut self, index: u32, result: ItemResult) -> io::Result<()> {
        let active = self
            .active
            .take()
            .ok_or_else(|| io::Error::other(tr!("output-current-entry-not-open")))?;
        let entry = &self.entries[index as usize];
        let total = check_item(entry, result)
            .and_then(|()| check_size(entry, active.actual))
            .and_then(|()| {
                self.stats
                    .bytes
                    .checked_add(active.actual)
                    .ok_or_else(|| io::Error::other(tr!("output-total-length-overflow")))
            });
        match total {
            Ok(total) => {
                active.pending.keep();
                self.stats.files += 1;
                self.stats.bytes = total;
                self.progress.completed(Some(self.stats.files), Some(total));
                self.plan.targets[index as usize]
                    .as_mut()
                    .unwrap_or_else(|| panic!("{}", tr!("output-target-not-prepared")))
                    .complete = true;
                Ok(())
            }
            Err(error) => Err(file_error(
                &entry.path,
                FileAction::Verify,
                error,
                active.pending.discard().err(),
            )),
        }
    }
}

#[derive(Debug)]
enum FileAction {
    Write,
    Create,
    Verify,
}

#[derive(Debug)]
struct FileContext {
    action: FileAction,
    path: String,
    cleanup: Option<io::Error>,
}

impl fmt::Display for FileContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let context = match self.action {
            FileAction::Write => tr!("output-write-file", path = format_args!("{:?}", self.path)),
            FileAction::Create => tr!("output-create-file", path = format_args!("{:?}", self.path)),
            FileAction::Verify => tr!("output-verify-file", path = format_args!("{:?}", self.path)),
        };
        match &self.cleanup {
            Some(error) => f.write_str(&tr!(
                "output-file-context-with-cleanup-error",
                context = context,
                error = format_args!("{error:?}"),
            )),
            None => f.write_str(&context),
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{context}")]
struct FileError {
    context: FileContext,
    source: io::Error,
}

fn file_error(
    path: &str,
    action: FileAction,
    source: io::Error,
    cleanup: Option<io::Error>,
) -> io::Error {
    io::Error::new(
        source.kind(),
        FileError {
            context: FileContext {
                action,
                path: path.to_owned(),
                cleanup,
            },
            source,
        },
    )
}

fn reserve_vec<T>(length: usize, budget: &Budget) -> io::Result<Vec<T>> {
    if length == 0 {
        return Ok(Vec::new());
    }
    budget.preflight(length.saturating_mul(size_of::<T>()) as u64)?;
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(length).map_err(allocation_error)?;
    Ok(buffer)
}

fn allocation_error(error: std::collections::TryReserveError) -> io::Error {
    io::Error::new(io::ErrorKind::OutOfMemory, error)
}

fn invalid_path() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        tr!("output-invalid-archive-path"),
    )
}

fn archive_path(path: &str, directory: bool) -> io::Result<impl Iterator<Item = &str>> {
    let path = if directory {
        path.strip_suffix(['/', '\\']).unwrap_or(path)
    } else {
        path
    };
    let components = path.split(['/', '\\']);
    if !components.clone().all(valid_name) {
        return Err(invalid_path());
    }
    Ok(components)
}

fn valid_name(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name.encode_utf16().count() > 255
        || name
            .chars()
            .any(|c| c < ' ' || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        return false;
    }
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "CLOCK$"]
        .iter()
        .any(|device| base.eq_ignore_ascii_case(device))
    {
        return false;
    }
    if let Some((prefix, suffix)) = base.get(..3).zip(base.get(3..))
        && (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
        && matches!(
            suffix,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
        )
    {
        return false;
    }
    true
}

#[cfg(test)]
mod tests;
