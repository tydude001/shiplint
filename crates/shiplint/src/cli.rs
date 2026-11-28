//! Command-line interface.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand, ValueEnum};

use crate::config::Config;
use crate::{Error, Report, Setup, Severity, exit};

#[derive(Debug, Parser)]
#[command(name = "shiplint", version, about)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    Text,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum InspectFormat {
    Json,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Check one or more .rpm, .deb or AppImage artifacts.
    Check {
        /// Artifacts to check. The format is detected from magic bytes, not the extension.
        #[arg(required = true, value_name = "ARTIFACT")]
        artifacts: Vec<PathBuf>,
        /// Use the distro tables (*.toml) in this directory instead of the built-in ones.
        #[arg(long, value_name = "DIR")]
        tables: Option<PathBuf>,
        /// Check against this distro id only. Repeat for more than one.
        #[arg(long = "target", value_name = "ID")]
        targets: Vec<String>,
        /// A project's shiplint.toml: the dlopen level and waivers.
        #[arg(long, value_name = "FILE")]
        config: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = OutputFormat::Text)]
        format: OutputFormat,
        /// Exit 1 if any finding is at or above this severity.
        #[arg(long, value_enum, default_value_t = Severity::Error)]
        fail_on: Severity,
    },
    /// Print the unpacked model of one artifact.
    Inspect {
        #[arg(value_name = "ARTIFACT")]
        artifact: PathBuf,
        #[arg(long, value_enum, default_value_t = InspectFormat::Json)]
        format: InspectFormat,
    },
}

/// Run a parsed command. Prints the report to stdout and errors to stderr, and returns the
/// process exit code.
pub fn run(cli: Cli) -> u8 {
    match cli.command {
        Command::Check {
            artifacts,
            tables,
            targets,
            config,
            format,
            fail_on,
        } => {
            let report = setup(tables.as_deref(), &targets, config.as_deref())
                .and_then(|setup| check(&artifacts, &setup));
            emit(report, format, fail_on)
        }
        Command::Inspect { artifact, format } => {
            let InspectFormat::Json = format;
            match inspect(&artifact) {
                Ok(()) => exit::OK,
                Err(e) => fail(&e),
            }
        }
    }
}

fn setup(tables: Option<&Path>, targets: &[String], config: Option<&Path>) -> Result<Setup, Error> {
    let tables = match tables {
        Some(dir) => crate::tables::load_dir(dir),
        None => crate::tables::built_in(),
    }
    .map_err(|e| Error::Setup {
        message: format!("distro table {e}"),
    })?;
    let mut setup = Setup {
        tables,
        ..Setup::default()
    };
    if let Some(id) = targets
        .iter()
        .find(|id| !setup.tables.iter().any(|t| t.id == **id))
    {
        return Err(Error::Setup {
            message: format!("no distro table has the id {id}"),
        });
    }
    if !targets.is_empty() {
        setup.tables.retain(|t| targets.contains(&t.id));
    }
    if let Some(path) = config {
        setup.config = Config::load(path).map_err(|e| Error::Setup {
            message: format!("{}: {e}", path.display()),
        })?;
    }
    Ok(setup)
}

fn check(artifacts: &[PathBuf], setup: &Setup) -> Result<Report, Error> {
    let mut reports = Vec::with_capacity(artifacts.len());
    for path in artifacts {
        let (report, notes) = crate::check_artifact(path, setup)?;
        for note in notes {
            eprintln!("shiplint: note: {}: {note}", path.display());
        }
        reports.push(report);
    }
    Ok(Report::new(reports))
}

fn inspect(path: &Path) -> Result<(), Error> {
    let inspection = crate::inspect_artifact(path)?;
    let mut out = std::io::stdout().lock();
    // A reader that closes the pipe early, such as `head`, is not an error.
    let written = serde_json::to_writer_pretty(&mut out, &inspection)
        .map_err(std::io::Error::from)
        .and_then(|()| writeln!(out));
    match written {
        Err(source) if source.kind() != std::io::ErrorKind::BrokenPipe => {
            Err(Error::Write { source })
        }
        _ => Ok(()),
    }
}

fn emit(report: Result<Report, Error>, format: OutputFormat, fail_on: Severity) -> u8 {
    match report {
        Ok(report) => {
            match format {
                OutputFormat::Text => {
                    print!("{}", report.to_text());
                    if let Some(line) = table_dates(&report) {
                        println!("{line}");
                    }
                }
                OutputFormat::Json => println!("{}", report.to_json()),
            }
            report.exit_code(fail_on)
        }
        Err(e) => fail(&e),
    }
}

/// Each output prints the table date (PLAN § 3.4). JSON carries it per artifact.
fn table_dates(report: &Report) -> Option<String> {
    let tables: BTreeSet<String> = report
        .artifacts
        .iter()
        .flat_map(|a| &a.tables)
        .map(|t| format!("{} ({})", t.id, t.date))
        .collect();
    (!tables.is_empty()).then(|| {
        let tables: Vec<String> = tables.into_iter().collect();
        format!("tables: {}", tables.join(", "))
    })
}

fn fail(e: &Error) -> u8 {
    eprintln!("shiplint: error: {e}");
    exit::ERROR
}
