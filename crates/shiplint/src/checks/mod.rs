//! The checks, run on an unpacked package and the distro tables.

mod deps;
pub mod dirs;
mod glibc;

use crate::config::Config;
use crate::elf::{self, ElfInfo};
use crate::finding::Finding;
use crate::model::{ElfFile, FileType, Package};
use crate::report::{Format, TableRef};
use crate::tables::{ArchTable, Family, Table};

/// The result of checking one package.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub findings: Vec<Finding>,
    /// The tables that were used.
    pub tables: Vec<TableRef>,
    /// What was left out or waived, for the user to see.
    pub notes: Vec<String>,
}

/// One ELF file that was read.
struct Binary<'a> {
    file: &'a ElfFile,
    info: ElfInfo,
}

/// One target distro, at the package's architecture.
struct Target<'a> {
    id: &'a str,
    arch: &'a ArchTable,
}

/// The package's architecture as the tables spell it.
fn arch_name(arch: &str) -> &str {
    match arch {
        "amd64" => "x86_64",
        "arm64" => "aarch64",
        other => other,
    }
}

/// Check one package. An error means it could not be checked, which is not the same as clean.
pub fn run(package: &Package, tables: &[Table], config: &Config) -> Result<Outcome, String> {
    let family = match package.format {
        Format::Rpm => Some(Family::Rpm),
        Format::Deb => Some(Family::Deb),
        // An AppImage declares nothing, so every distro is a target of SL204.
        Format::AppImage => None,
    };
    let declared_arch = package
        .arch
        .as_deref()
        .map(arch_name)
        .filter(|a| !matches!(*a, "noarch" | "all"));

    let mut outcome = Outcome::default();
    let mut binaries: Vec<Binary> = Vec::new();
    let mut arch = declared_arch;
    for file in &package.elf {
        match elf::parse(&file.data) {
            Ok(Some(info)) => {
                // A package with no architecture of its own takes its first binary's.
                if arch.is_none() {
                    arch = info.arch;
                }
                if info.arch == arch && arch.is_some() {
                    binaries.push(Binary { file, info });
                } else {
                    outcome.notes.push(format!(
                        "{}: not checked: built for another architecture",
                        file.path
                    ));
                }
            }
            Ok(None) => {}
            Err(e) => outcome
                .notes
                .push(format!("{}: not checked: {e}", file.path)),
        }
    }
    // A package whose binaries could not be read was not checked. One with no binary at all
    // can still own a directory it should not, which only an rpm is asked about.
    if binaries.is_empty() {
        if let Some(first) = outcome.notes.first() {
            return Err(format!("no binary could be checked: {first}"));
        }
        if family != Some(Family::Rpm) {
            return Ok(outcome);
        }
    }
    // A package for no architecture installs on any of them; x86_64 stands for them all.
    let arch = arch.unwrap_or("x86_64");

    let targets: Vec<Target> = tables
        .iter()
        .filter(|t| family.is_none_or(|f| t.family == f))
        .filter_map(|t| {
            Some(Target {
                id: &t.id,
                arch: t.arch.get(arch)?,
            })
        })
        .collect();
    if targets.is_empty() {
        return Err(format!(
            "no distro table covers this format at architecture {arch}"
        ));
    }
    outcome.tables = tables
        .iter()
        .filter(|t| targets.iter().any(|target| target.id == t.id))
        .map(Table::reference)
        .collect();

    if let Some(family) = family {
        let wide = matches!(arch, "x86_64" | "aarch64" | "riscv64");
        deps::check(
            package,
            &binaries,
            family,
            wide,
            &targets,
            config,
            &mut outcome,
        );
        glibc::check_floor(package, &binaries, family, wide, &targets, &mut outcome);
    }
    if family == Some(Family::Rpm) {
        check_dirs(package, tables, arch, &mut outcome);
    }
    glibc::check_targets(&binaries, &targets, &mut outcome);

    outcome
        .findings
        .sort_by(|a, b| (a.code, &a.subject).cmp(&(b.code, &b.subject)));
    Ok(outcome)
}

/// SL301, and a note for the tables that cannot answer it.
fn check_dirs(package: &Package, tables: &[Table], arch: &str, outcome: &mut Outcome) {
    let found = dirs::check(&package.files, tables, arch);
    outcome.findings.extend(found.findings);
    let owns_any = package.files.iter().any(|f| f.kind == FileType::Dir);
    if owns_any && !found.unlisted.is_empty() {
        outcome.notes.push(format!(
            "SL301 not checked on {}: the table lists no directories",
            found.unlisted.join(", ")
        ));
    }
}

/// Up to three paths, for a message.
fn paths<'a>(files: impl IntoIterator<Item = &'a str>) -> String {
    let files: Vec<&str> = files.into_iter().collect();
    match files.len() {
        0..=3 => files.join(", "),
        n => format!("{} and {} more", files[..3].join(", "), n - 3),
    }
}
