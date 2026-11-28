//! shiplint: a Linux packaging linter.
//!
//! It reads built `.rpm`, `.deb` and AppImage artifacts and checks what they declare against
//! what their ELF binaries need, per target distro. See `docs/PLAN.md` for the design.

pub mod checks;
pub mod cli;
pub mod config;
pub mod declared;
pub mod elf;
pub mod finding;
pub mod model;
pub mod report;
pub mod tables;
pub mod unpack;
pub mod version;

use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::Serialize;

pub use finding::{Code, Finding, Severity};
pub use report::{ArtifactReport, Format, Report, SCHEMA_VERSION, TableRef, Tool};

/// An error that stops a run with exit code 2.
#[derive(Debug)]
pub enum Error {
    /// The artifact could not be opened or read.
    Read { path: PathBuf, source: io::Error },
    /// The output could not be written.
    Write { source: io::Error },
    /// The artifact was read, but its format is not one this version can unpack.
    UnsupportedFormat { path: PathBuf },
    /// The artifact's format was recognised, but it could not be unpacked.
    Unpack {
        path: PathBuf,
        source: unpack::UnpackError,
    },
    /// There is no distro table, so nothing can be checked.
    NoTables,
    /// A distro table or the configuration file could not be loaded.
    Setup { message: String },
    /// The artifact was unpacked, but it could not be checked.
    Check { path: PathBuf, message: String },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Read { path, source } => {
                write!(f, "cannot read {}: {source}", path.display())
            }
            Error::Write { source } => write!(f, "cannot write the output: {source}"),
            Error::UnsupportedFormat { path } => {
                write!(f, "{}: format not supported", path.display())
            }
            Error::Unpack { path, source } => {
                write!(f, "cannot unpack {}: {source}", path.display())
            }
            Error::NoTables => {
                write!(f, "no distro tables to check against")
            }
            Error::Setup { message } => f.write_str(message),
            Error::Check { path, message } => {
                write!(f, "cannot check {}: {message}", path.display())
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Read { source, .. } | Error::Write { source } => Some(source),
            Error::Unpack { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Exit codes per PLAN § 3.6.
pub mod exit {
    pub const OK: u8 = 0;
    pub const FINDINGS: u8 = 1;
    pub const ERROR: u8 = 2;
}

/// Open an input file, mapping any I/O failure (missing, a directory, no permission) to
/// [`Error::Read`].
pub fn open_input(path: &Path) -> Result<File, Error> {
    let read_err = |source| Error::Read {
        path: path.to_owned(),
        source,
    };
    let file = File::open(path).map_err(read_err)?;
    let meta = file.metadata().map_err(read_err)?;
    if meta.is_dir() {
        return Err(read_err(io::Error::new(
            io::ErrorKind::IsADirectory,
            "is a directory",
        )));
    }
    Ok(file)
}

/// Read an artifact into memory and detect its format from its magic bytes.
fn load(path: &Path) -> Result<(Format, Vec<u8>), Error> {
    let read_err = |source| Error::Read {
        path: path.to_owned(),
        source,
    };
    let mut file = open_input(path)?;
    let mut data = Vec::new();
    // Enough to detect the format, so that an unrelated large file is not read in full.
    (&mut file)
        .take(64)
        .read_to_end(&mut data)
        .map_err(read_err)?;
    let format = unpack::detect(&data).ok_or_else(|| Error::UnsupportedFormat {
        path: path.to_owned(),
    })?;
    file.take(unpack::MAX_INPUT)
        .read_to_end(&mut data)
        .map_err(read_err)?;
    if data.len() as u64 > unpack::MAX_INPUT {
        return Err(Error::Unpack {
            path: path.to_owned(),
            source: unpack::UnpackError("the artifact is too large".to_owned()),
        });
    }
    Ok((format, data))
}

/// What `shiplint inspect` prints: the unpacked model and where it came from.
#[derive(Debug, Clone, Serialize)]
pub struct Inspection {
    pub schema_version: u32,
    pub tool: report::Tool,
    pub path: String,
    pub sha256: String,
    #[serde(flatten)]
    pub package: model::Package,
}

/// Unpack one artifact.
pub fn inspect_artifact(path: &Path) -> Result<Inspection, Error> {
    let (format, data) = load(path)?;
    let package = unpack::unpack(format, &data).map_err(|source| Error::Unpack {
        path: path.to_owned(),
        source,
    })?;
    Ok(Inspection {
        schema_version: SCHEMA_VERSION,
        tool: report::Tool::current(),
        path: path.display().to_string(),
        sha256: unpack::sha256_hex(&data),
        package,
    })
}

/// What a check run is measured against.
#[derive(Debug, Default)]
pub struct Setup {
    /// The command line fills this with [`tables::built_in`] unless `--tables` is given.
    pub tables: Vec<tables::Table>,
    pub config: config::Config,
}

/// Read and check one artifact. The second value is what was left out or waived.
pub fn check_artifact(path: &Path, setup: &Setup) -> Result<(ArtifactReport, Vec<String>), Error> {
    let (format, data) = load(path)?;
    // Without a table nothing is checked, and a package must not be reported as clean.
    if setup.tables.is_empty() {
        return Err(Error::NoTables);
    }
    let package = unpack::unpack(format, &data).map_err(|source| Error::Unpack {
        path: path.to_owned(),
        source,
    })?;
    let check_error = |message: String| Error::Check {
        path: path.to_owned(),
        message,
    };
    // The parsers run on their own thread, like unpacking, so a panic is an error here too.
    let outcome = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name(unpack::THREAD_NAME.to_owned())
            .spawn_scoped(scope, || {
                checks::run(&package, &setup.tables, &setup.config)
            })
            .map_err(|e| e.to_string())?
            .join()
            .unwrap_or_else(|_| Err("malformed artifact: a binary could not be read".to_owned()))
    })
    .map_err(check_error)?;
    let report = ArtifactReport {
        path: path.display().to_string(),
        sha256: unpack::sha256_hex(&data),
        format,
        arch: package.arch.clone(),
        tables: outcome.tables,
        findings: outcome.findings,
    };
    Ok((report, outcome.notes))
}
