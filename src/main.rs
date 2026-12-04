#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
compile_error!("archive-buffer targets Windows x64");

mod budget;
mod capture;
mod cli;
mod engine;
mod i18n;
mod input;
mod inspect;
mod layers;
mod location;
mod output;
mod passwords;
mod probe;
mod source;
mod terminal;
mod volumes;

use std::{env, path::PathBuf, process::ExitCode, time::Instant};

use anyhow::{Context, Result};
use tracing::info;

use budget::Budget;
use engine::Engine;
use i18n::tr;

fn main() -> ExitCode {
    let args = cli::Args::parse_i18n_or_exit();
    tracing_subscriber::fmt()
        .without_time()
        .with_target(false)
        .with_ansi(false)
        .with_writer(std::io::stderr)
        .init();
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: cli::Args) -> Result<()> {
    let started = Instant::now();
    let budget = Budget::new().with_context(|| tr!("setup-memory-limit"))?;
    let dll = env::current_exe()?.with_file_name("7z.dll");
    let engine = Engine::load(&dll)?;
    let dest = args.output.unwrap_or_else(|| {
        let mut path = args.input.as_os_str().to_owned();
        path.push(".unpacked");
        PathBuf::from(path)
    });
    let report = budget.report()?;
    info!(startup_limit_mib = report.startup_limit >> 20, input = %args.input.display(), "{}", tr!("extraction-started"));
    let result = (|| -> Result<()> {
        let input = volumes::outer(&args.input, &args.volumes)
            .with_context(|| tr!("read-outer-volumes"))?;
        let mut passwords = passwords::Passwords::new(args.password);
        let terminal = layers::discover(&engine, &budget, input, &mut passwords)?;
        let depth = terminal.depth;
        let stats = output::extract(&engine, &budget, terminal, &mut passwords, &dest)
            .with_context(|| tr!("extract-to-directory", layer = depth, path = dest.display()))?;
        info!(layer=depth, files=stats.files, directories=stats.dirs, bytes=stats.bytes,
            destination=%dest.display(), "{}", tr!("extraction-complete"));
        Ok(())
    })();
    if let Ok(report) = budget.report() {
        info!(
            elapsed_ms = started.elapsed().as_millis() as u64,
            peak_commit_mib = report.peak >> 20,
            "{}",
            tr!("extraction-statistics")
        );
        return result.map_err(|error| {
            if engine::resource_error(&error) {
                error.context(tr!(
                    "memory-exhausted",
                    limit = report.hard_limit >> 20,
                    committed = report.current >> 20,
                    available = report.available_growth >> 20
                ))
            } else {
                error
            }
        });
    }
    result
}
