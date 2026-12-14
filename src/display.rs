//! User-facing status and line-oriented diagnostics share stderr. Input stays independent.

mod progress;
#[cfg(test)]
mod tests;
pub(crate) use progress::{Phase, Progress, monitor, suspend};

use std::borrow::Cow;
use std::io::{self, IsTerminal};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;
use std::{env, fmt};

use console::{Alignment, Color, pad_str, style};
use indicatif::{HumanBytes, HumanCount};
use tracing::{error, info, warn};

use crate::cli::DisplayMode;
use crate::format::Format;
use crate::i18n::tr;
use crate::output::OutputStats;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Live,
    Summary,
    Plain,
}

impl Mode {
    fn select(request: DisplayMode, terminal: bool, ci: bool) -> Self {
        match request {
            DisplayMode::Plain => Self::Plain,
            DisplayMode::Auto if ci || !terminal => Self::Plain,
            DisplayMode::Progress if !terminal => Self::Summary,
            _ => Self::Live,
        }
    }
}

static MODE: OnceLock<Mode> = OnceLock::new();

pub(crate) fn init(request: DisplayMode) {
    let terminal = io::stderr().is_terminal() && !console::is_dumb();
    let ci = env::var_os("CI")
        .is_some_and(|v| !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("false"));
    let mode = Mode::select(request, terminal, ci);
    MODE.set(mode)
        .expect("display is initialized once at startup");
    if mode != Mode::Live || env::var_os("NO_COLOR").is_some() {
        console::set_colors_enabled_stderr(false);
    }
    tracing_subscriber::fmt()
        .without_time()
        .with_target(false)
        .with_ansi(false)
        .with_writer(io::stderr)
        .init();
}

fn mode() -> Mode {
    MODE.get().copied().unwrap_or(Mode::Plain)
}

/// Archive names can contain line breaks and terminal escape characters.
pub(crate) fn single_line(text: &str) -> Cow<'_, str> {
    if text.contains(char::is_control) {
        let mut escaped = String::with_capacity(text.len());
        for c in text.chars() {
            if c.is_control() {
                escaped.extend(c.escape_debug());
            } else {
                escaped.push(c);
            }
        }
        Cow::Owned(escaped)
    } else {
        Cow::Borrowed(text)
    }
}

fn status(color: Color, label: &str, value: impl fmt::Display) {
    let label = pad_str(label, 12, Alignment::Right, None);
    let label = style(label).for_stderr().fg(color).bold();
    eprintln!("{label}  {value}");
}

pub(crate) fn volume_size(bytes: u64) -> String {
    if mode() == Mode::Plain {
        format!("{bytes} B")
    } else {
        HumanBytes(bytes).to_string()
    }
}

pub(crate) fn memory_trimmed(trimmed: usize, skipped: usize, before: u64, after: u64) {
    if mode() == Mode::Plain {
        info!(
            trimmed,
            skipped,
            available_before_bytes = before,
            available_after_bytes = after,
            "memory_trimmed"
        );
    } else {
        status(
            Color::Cyan,
            &tr!("display-trim"),
            tr!(
                "display-trim-results",
                trimmed = trimmed,
                skipped = skipped,
                before = HumanBytes(before),
                after = HumanBytes(after),
            ),
        );
    }
}

pub(crate) fn started(input: &Path, limit: u64) {
    if mode() == Mode::Plain {
        info!(
            ?input,
            startup_limit_mib = limit >> 20,
            "extraction_started"
        );
    } else {
        status(
            Color::Cyan,
            &tr!("extraction-started"),
            single_line(&input.to_string_lossy()),
        );
        status(Color::Cyan, &tr!("display-limit"), HumanBytes(limit));
    }
}

pub(crate) fn layer(depth: usize, input: &str, format: Format, entries: usize) {
    if mode() == Mode::Plain {
        info!(layer = depth, ?input, %format, entries, "layer_opened");
    } else {
        let count = tr!("display-entries", count = HumanCount(entries as u64));
        status(
            Color::Cyan,
            &tr!("display-layer", layer = depth),
            format_args!("{}  {format}  {count}", single_line(input)),
        );
    }
}

pub(crate) fn complete(layer: usize, destination: &Path, stats: &OutputStats) {
    if mode() == Mode::Plain {
        info!(
            layer,
            files = stats.files,
            directories = stats.dirs,
            bytes = stats.bytes,
            ?destination,
            "extraction_complete"
        );
    } else {
        status(
            Color::Green,
            &tr!("extraction-complete"),
            tr!(
                "display-results",
                files = HumanCount(stats.files),
                dirs = HumanCount(stats.dirs),
                size = HumanBytes(stats.bytes),
            ),
        );
        status(
            Color::Green,
            &tr!("display-destination"),
            single_line(&destination.to_string_lossy()),
        );
    }
}

pub(crate) fn statistics(elapsed: Duration, peak: Option<u64>) {
    if mode() == Mode::Plain {
        info!(
            elapsed_ms = elapsed.as_millis() as u64,
            peak_commit_mib = peak.map(|n| n >> 20),
            "statistics"
        );
    } else {
        status(Color::Cyan, &tr!("display-elapsed"), Time(elapsed));
        if let Some(peak) = peak {
            status(Color::Cyan, &tr!("display-peak"), HumanBytes(peak));
        }
    }
}

pub(crate) fn warning(message: &str) {
    if mode() == Mode::Plain {
        warn!(reason = ?message, "input_retry");
    } else {
        status(Color::Yellow, &tr!("display-warning"), single_line(message));
    }
}

pub(crate) fn trim_warning(error: &anyhow::Error) {
    if mode() == Mode::Plain {
        warn!(error = ?format!("{error:?}"), "memory_trim_warning");
    } else {
        diagnostic(Color::Yellow, &tr!("display-trim-warning"), error);
    }
}

pub(crate) fn failed(error: &anyhow::Error) {
    if mode() == Mode::Plain {
        error!(error = ?format!("{error:?}"), "extraction_failed");
    } else {
        diagnostic(Color::Red, &tr!("display-error"), error);
    }
}

fn diagnostic(color: Color, label: &str, error: &anyhow::Error) {
    status(color, label, single_line(&format!("{error:#}")));
    if error.backtrace().status() == std::backtrace::BacktraceStatus::Captured {
        eprintln!("{}", error.backtrace());
    }
}

/// Show fractional seconds for fast extractions and keep smaller units for long ones.
struct Time(Duration);

impl fmt::Display for Time {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let seconds = self.0.as_secs();
        match seconds {
            0 if self.0 < Duration::from_millis(10) => f.write_str("<0.01s"),
            0..=9 => write!(f, "{:.2}s", self.0.as_secs_f64()),
            10..=59 => write!(f, "{seconds}s"),
            60..=3599 => write!(f, "{}m {:02}s", seconds / 60, seconds % 60),
            _ => write!(
                f,
                "{}h {:02}m {:02}s",
                seconds / 3600,
                seconds / 60 % 60,
                seconds % 60
            ),
        }
    }
}
