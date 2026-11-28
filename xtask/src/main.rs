//! `cargo xtask`: repository tasks. They use the network; the tool and its tests never do.

mod deb;
mod fetch;
mod portable;
mod replay;
mod rpm;
mod sonames;
mod sources;
mod table;
mod version;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "xtask")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Build the distro tables of PLAN § 3.4 from live repository metadata.
    Data {
        /// Build only this distro id. Repeat for more than one.
        #[arg(long = "distro", value_name = "ID")]
        distros: Vec<String>,
        /// The watch list.
        #[arg(long, value_name = "FILE", default_value = "data/watch.toml")]
        watch: PathBuf,
        /// Where the tables are written.
        #[arg(long, value_name = "DIR", default_value = "data/distros")]
        out: PathBuf,
        /// Where downloaded metadata is kept [default: ~/.cache/shiplint-data].
        #[arg(long, value_name = "DIR")]
        cache: Option<PathBuf>,
        /// The date written into the tables [default: today, local time].
        #[arg(long)]
        date: Option<String>,
        /// Use the cached copy of every index, and fetch nothing that is cached.
        #[arg(long)]
        offline: bool,
    },
    /// Run the tool over the replay corpus and compare it with PLAN § 5.2.
    Replay {
        /// Compare only these codes, or code prefixes such as SL2. Comma separated.
        #[arg(long, value_name = "CODES", value_delimiter = ',')]
        only: Vec<String>,
        /// The corpus file.
        #[arg(long, value_name = "FILE", default_value = "corpus/corpus.toml")]
        corpus: PathBuf,
        /// Where artifacts are kept [default: $SHIPLINT_CORPUS or ~/.cache/shiplint-corpus].
        #[arg(long, value_name = "DIR")]
        cache: Option<PathBuf>,
    },
    /// Run the static binary in bare distro containers over the corpus and compare its JSON
    /// with the host build's (PLAN § 6, M4).
    Portable {
        /// The corpus file.
        #[arg(long, value_name = "FILE", default_value = "corpus/corpus.toml")]
        corpus: PathBuf,
        /// Where artifacts are kept [default: $SHIPLINT_CORPUS or ~/.cache/shiplint-corpus].
        #[arg(long, value_name = "DIR")]
        cache: Option<PathBuf>,
    },
    /// Print every library name that the binaries in these packages need or name.
    Sonames {
        #[arg(required = true, value_name = "ARTIFACT")]
        artifacts: Vec<PathBuf>,
    },
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Data {
            distros,
            watch,
            out,
            cache,
            date,
            offline,
        } => table::data(&distros, &watch, &out, cache, date, offline),
        Command::Replay {
            only,
            corpus,
            cache,
        } => replay::run(&only, &corpus, cache),
        Command::Portable { corpus, cache } => portable::run(&corpus, cache),
        Command::Sonames { artifacts } => sonames::run(&artifacts),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xtask: error: {e}");
            ExitCode::FAILURE
        }
    }
}
