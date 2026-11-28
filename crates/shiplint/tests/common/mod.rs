//! Packages built in memory around the ELF fixtures in `fixtures/rules/elf/`.

#![allow(dead_code)] // each test binary uses its own part

use std::path::{Path, PathBuf};
use std::sync::Arc;

use shiplint::checks::{self, Outcome};
use shiplint::config::Config;
use shiplint::model::{ElfFile, FileEntry, FileType, Relations};
use shiplint::report::Format;
use shiplint::tables::{Table, load_dir};
use shiplint::unpack::sha256_hex;
use shiplint::{Code, Severity};

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn elf_bytes(name: &str) -> Vec<u8> {
    std::fs::read(root().join("fixtures/rules/elf").join(name)).unwrap()
}

/// The test tables with these ids.
pub fn tables(ids: &[&str]) -> Vec<Table> {
    let mut all = load_dir(&root().join("fixtures/tables")).unwrap();
    all.retain(|t| ids.contains(&t.id.as_str()));
    assert_eq!(all.len(), ids.len(), "{ids:?}");
    all
}

pub fn rpm_tables() -> Vec<Table> {
    tables(&["test-rpm-backport", "test-rpm-new", "test-rpm-renamed"])
}

pub fn deb_tables() -> Vec<Table> {
    tables(&["test-deb-new", "test-deb-old"])
}

pub struct Package(pub shiplint::model::Package);

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

impl Package {
    fn new(format: Format, arch: &str, elf: &[&str]) -> Package {
        let mut package = shiplint::model::Package {
            format,
            arch: Some(arch.to_owned()),
            compression: "none".to_owned(),
            appimage: None,
            relations: Relations::default(),
            files: Vec::new(),
            elf: Vec::new(),
            desktop: Vec::new(),
        };
        for name in elf {
            let data = elf_bytes(name);
            let path = format!("/usr/lib/rules/{name}");
            package.files.push(FileEntry {
                path: path.clone(),
                kind: FileType::File,
                mode: 0o755,
                size: Some(data.len() as u64),
                target: None,
            });
            package.elf.push(ElfFile {
                path,
                size: data.len() as u64,
                sha256: sha256_hex(&data),
                data: Arc::new(data),
            });
        }
        Package(package)
    }

    pub fn rpm(elf: &[&str]) -> Package {
        Package::new(Format::Rpm, "x86_64", elf)
    }

    pub fn deb(elf: &[&str]) -> Package {
        Package::new(Format::Deb, "amd64", elf)
    }

    pub fn appimage(elf: &[&str]) -> Package {
        Package::new(Format::AppImage, "x86_64", elf)
    }

    pub fn requires(mut self, list: &[&str]) -> Package {
        self.0.relations.requires = strings(list);
        self
    }

    pub fn recommends(mut self, list: &[&str]) -> Package {
        self.0.relations.recommends = strings(list);
        self
    }

    pub fn suggests(mut self, list: &[&str]) -> Package {
        self.0.relations.suggests = strings(list);
        self
    }
}

pub struct Run {
    pub outcome: Outcome,
}

impl Run {
    /// `(subject, severity)` of one code's findings, sorted by subject.
    pub fn of(&self, code: Code) -> Vec<(&str, Severity)> {
        self.outcome
            .findings
            .iter()
            .filter(|f| f.code == code)
            .map(|f| (f.subject.as_str(), f.severity))
            .collect()
    }

    pub fn has(&self, code: Code, subject: &str) -> bool {
        self.of(code).iter().any(|(s, _)| *s == subject)
    }

    pub fn targets(&self, code: Code, subject: &str) -> &[String] {
        &self
            .outcome
            .findings
            .iter()
            .find(|f| f.code == code && f.subject == subject)
            .unwrap_or_else(|| panic!("no {code} {subject}: {:?}", self.outcome.findings))
            .targets
    }
}

pub fn run_with(package: Package, tables: &[Table], config: &Config) -> Run {
    Run {
        outcome: checks::run(&package.0, tables, config).unwrap(),
    }
}

/// Against the test tables of the package's family.
pub fn run(package: Package) -> Run {
    let tables = match package.0.format {
        Format::Rpm => rpm_tables(),
        Format::Deb => deb_tables(),
        _ => load_dir(&root().join("fixtures/tables")).unwrap(),
    };
    run_with(package, &tables, &Config::default())
}
