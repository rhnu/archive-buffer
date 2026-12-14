use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use console::{Color, Term, measure_text_width};
use indicatif::{HumanBytes, HumanCount, ProgressBar, ProgressState, ProgressStyle};
use tracing::info;

use super::{Mode, Time, mode, single_line, status};
use crate::i18n::tr;

#[cfg(test)]
mod tests;

const REFRESH: Duration = Duration::from_millis(100);
const LOG_INTERVAL: Duration = Duration::from_secs(5);

// A scan can open a candidate archive, and a write can reopen its input after a retry.
// Only the innermost visible operation draws. Dropping it restores the enclosing operation.
static ACTIVE: Mutex<Vec<Stage>> = Mutex::new(Vec::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sample even when a decoder is silent. A single timer avoids creating a thread per
/// candidate and keeps terminal rendering and log writes out of the native callbacks.
pub(crate) fn monitor<T>(run: impl FnOnce() -> T) -> T {
    let interval = if mode() == Mode::Live {
        REFRESH
    } else {
        LOG_INTERVAL
    };
    thread::scope(|scope| {
        let (stop, receiver) = mpsc::channel::<()>();
        scope.spawn(move || {
            while let Err(mpsc::RecvTimeoutError::Timeout) = receiver.recv_timeout(interval) {
                let mut stages = lock(&ACTIVE);
                // A short candidate probe should not clear an ongoing scan.
                if let Some(index) = stages
                    .iter()
                    .rposition(|stage| stage.started.elapsed() >= REFRESH)
                {
                    for parent in &mut stages[..index] {
                        parent.live = None;
                    }
                    stages[index].draw();
                }
            }
        });
        let result = run();
        drop(stop);
        result
    })
}

/// Keep prompts visible for the entire read, including password entry without echo.
pub(crate) fn suspend<T>(read: impl FnOnce() -> T) -> T {
    let stages = lock(&ACTIVE);
    if let Some(live) = stages.iter().rev().find_map(|stage| stage.live.as_ref()) {
        live.bar.suspend(read)
    } else {
        read()
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Phase {
    Scan,
    Open,
    List,
    Decode,
    Write,
}

impl Phase {
    fn key(self) -> &'static str {
        match self {
            Self::Scan => "scanning",
            Self::Open => "opening",
            Self::List => "listing",
            Self::Decode => "decoding",
            Self::Write => "writing",
        }
    }

    fn label(self) -> String {
        tr!(&format!("progress-{}", self.key()))
    }
}

#[derive(Clone, Copy, Default)]
struct Counts {
    files: Option<u64>,
    bytes: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unit {
    Bytes,
    Entries,
    Unknown,
}

#[derive(Clone, Copy)]
struct Meter {
    unit: Unit,
    done: u64,
    total: Option<u64>,
}

impl Counts {
    /// Open may report only a file total alongside both a file and a byte position.
    fn meter(self, totals: Counts) -> Meter {
        let (unit, done, total) = match (self.bytes, self.files) {
            (Some(n), _) if totals.bytes.is_some_and(|total| total > 0 && n <= total) => {
                (Unit::Bytes, n, totals.bytes)
            }
            (_, Some(n)) if totals.files.is_some_and(|total| total > 0 && n <= total) => {
                (Unit::Entries, n, totals.files)
            }
            (Some(n), _) => (Unit::Bytes, n, None),
            (_, Some(n)) => (Unit::Entries, n, None),
            _ => (Unit::Unknown, 0, None),
        };
        Meter { unit, done, total }
    }
}

fn percent(done: u64, total: u64) -> u64 {
    (u128::from(done) * 100 / u128::from(total)) as u64
}

#[derive(Clone, Default)]
struct Snapshot {
    totals: Counts,
    counts: Counts,
    name: String,
}

/// One native invocation or one application pass owns a meter. Completed values are absolute.
pub(crate) struct Progress(Arc<Mutex<Snapshot>>);

impl Progress {
    pub(crate) fn new(phase: Phase) -> Self {
        let snapshot = Arc::new(Mutex::new(Snapshot::default()));
        lock(&ACTIVE).push(Stage {
            phase,
            started: Instant::now(),
            snapshot: Arc::clone(&snapshot),
            live: None,
        });
        Self(snapshot)
    }

    pub(crate) fn set_name(&mut self, name: &str) {
        if mode() == Mode::Live {
            name.clone_into(&mut lock(&self.0).name);
        }
    }

    pub(crate) fn total(&mut self, files: Option<u64>, bytes: Option<u64>) {
        lock(&self.0).totals = Counts { files, bytes };
    }

    pub(crate) fn completed(&mut self, files: Option<u64>, bytes: Option<u64>) {
        let mut snapshot = lock(&self.0);
        // NULL pointers from 7-Zip mean there is no new value for that counter.
        if files.is_some() {
            snapshot.counts.files = files;
        }
        if bytes.is_some() {
            snapshot.counts.bytes = bytes;
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        lock(&ACTIVE).retain(|stage| !Arc::ptr_eq(&stage.snapshot, &self.0));
    }
}

struct Stage {
    phase: Phase,
    started: Instant,
    snapshot: Arc<Mutex<Snapshot>>,
    live: Option<Live>,
}

impl Stage {
    fn draw(&mut self) {
        let elapsed = self.started.elapsed();
        let Snapshot {
            counts,
            totals,
            name,
        } = lock(&self.snapshot).clone();
        let meter = counts.meter(totals);
        if mode() == Mode::Live {
            let live = self
                .live
                .get_or_insert_with(|| Live::new(self.phase, elapsed));
            live.update(meter, &name);
            return;
        }
        let percent = meter.total.map(|n| percent(meter.done, n));
        if mode() == Mode::Plain {
            info!(
                phase = self.phase.key(),
                percent,
                files = counts.files,
                total_files = totals.files,
                bytes = counts.bytes,
                total_bytes = totals.bytes,
                elapsed_ms = elapsed.as_millis() as u64,
                "progress"
            );
        } else {
            let mut detail = match meter.unit {
                Unit::Bytes => HumanBytes(meter.done).to_string(),
                Unit::Entries => tr!("display-entries", count = HumanCount(meter.done)),
                Unit::Unknown => String::new(),
            };
            if let Some(percent) = percent {
                detail.push_str(&format!("  {percent}%"));
            }
            status(
                Color::Cyan,
                &self.phase.label(),
                format_args!("{detail}  {}", Time(elapsed)),
            );
        }
    }
}

struct Live {
    bar: ProgressBar,
    layout: Option<Layout>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Layout {
    unit: Unit,
    known: bool,
    compact: bool,
    named: bool,
}

impl Live {
    fn new(phase: Phase, elapsed: Duration) -> Self {
        let bar = ProgressBar::new_spinner()
            .with_prefix(phase.label())
            .with_elapsed(elapsed);
        Self { bar, layout: None }
    }

    fn update(&mut self, meter: Meter, name: &str) {
        let width = Term::stderr().size().1;
        let layout = Layout {
            unit: meter.unit,
            known: meter.total.is_some(),
            compact: width < 72,
            named: !name.is_empty(),
        };
        if self.layout != Some(layout) {
            if self.layout.is_some_and(|old| old.unit != meter.unit) {
                self.bar.reset_eta();
            }
            self.bar.set_style(progress_style(layout));
            self.layout = Some(layout);
        }
        // Keep the filename visible when a long archive path would hide it.
        let name = if measure_text_width(name) + 2 > usize::from(width) {
            name.rsplit(['/', '\\']).next().unwrap_or(name)
        } else {
            name
        };
        // The builder updates the message without emitting a frame with the previous position.
        self.bar = self
            .bar
            .clone()
            .with_message(single_line(name).into_owned());
        self.bar.update(|state| {
            state.set_pos(meter.done);
            if let Some(total) = meter.total {
                state.set_len(total);
            }
        });
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.bar.finish_and_clear();
    }
}

fn progress_style(
    Layout {
        unit,
        known,
        compact,
        named,
    }: Layout,
) -> ProgressStyle {
    let mut template = if known {
        "  {prefix:.bold.cyan}  {pct:>3}%  {wide_bar:.cyan/dim}".to_owned()
    } else {
        "  {spinner:.cyan} {prefix:.bold.cyan}".to_owned()
    };
    if unit != Unit::Unknown {
        template.push_str("\n  ");
    }
    template.push_str(match (unit, known, compact) {
        (Unit::Bytes, true, false) => "{bytes} / {total_bytes}{rate}",
        (Unit::Bytes, _, false) => "{bytes}{rate}",
        (Unit::Bytes, _, true) => "{bytes}",
        (Unit::Entries, true, _) => "{human_pos} / {human_len}",
        (Unit::Entries, false, _) => "{human_pos}",
        (Unit::Unknown, _, _) => "",
    });
    template.push_str("  {elapsed_precise}");
    if known && !compact {
        template.push_str("{remaining}");
    }
    if named {
        template.push_str("\n  {wide_msg}");
    }
    ProgressStyle::with_template(&template)
        .expect("static progress template")
        .progress_chars("█▉▊▋▌▍▎▏░")
        .with_key("rate", |state: &ProgressState, out: &mut dyn fmt::Write| {
            // A delayed first draw already has bytes, but the estimator has just started.
            if state.elapsed() >= Duration::from_secs(1) {
                let _ = write!(out, "  {}/s", HumanBytes(state.per_sec() as u64));
            }
        })
        .with_key("pct", |state: &ProgressState, out: &mut dyn fmt::Write| {
            if let Some(n) = state.len().filter(|&n| n > 0) {
                let _ = write!(out, "{}", percent(state.pos(), n));
            }
        })
        .with_key(
            "remaining",
            |state: &ProgressState, out: &mut dyn fmt::Write| {
                let eta = state.eta();
                if eta >= Duration::from_secs(1) && state.elapsed() >= Duration::from_secs(1) {
                    let _ = write!(out, "  {}", tr!("progress-remaining", time = Time(eta)));
                }
            },
        )
}
