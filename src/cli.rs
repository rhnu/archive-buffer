use std::path::PathBuf;

use crate::i18n::tr;
use clap::{Parser, ValueEnum};
use clap_i18n_richformatter::clap_i18n;

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum DisplayMode {
    Auto,
    Progress,
    Plain,
}

#[derive(Parser)]
#[clap_i18n]
#[command(name = env!("CARGO_BIN_NAME"), version, about = tr!("about"))]
pub struct Args {
    #[arg(help = tr!("input"))]
    pub input: PathBuf,
    #[arg(short, long = "volume", value_name = "FILE", help = tr!("volume"))]
    pub volumes: Vec<PathBuf>,
    #[arg(short, long, allow_hyphen_values = true, help = tr!("password"))]
    pub password: Option<String>,
    #[arg(short, long, value_name = "DIRECTORY", help = tr!("output"))]
    pub output: Option<PathBuf>,
    #[arg(short = 'm', long, help = tr!("trim-memory"))]
    pub trim_memory: bool,
    #[arg(long, value_enum, default_value = "auto", value_name = "MODE", help = tr!("display"))]
    pub display: DisplayMode,
}
