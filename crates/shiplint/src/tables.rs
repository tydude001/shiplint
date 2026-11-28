//! Distro tables (PLAN § 3.4): what each target distro provides, one TOML file per distro.
//! The files in `data/distros/` are built into the tool ([`built_in`]); [`load_dir`] reads
//! others in their place.
//!
//! ```toml
//! id = "example-rpm"            # shown in findings
//! family = "rpm"                # "rpm" or "deb": which artifacts it applies to
//! date = "2026-01-01"           # when the file was generated
//! revision = "repomd 123"       # the metadata it was generated from
//!
//! [arch.x86_64]                 # rpm spelling: x86_64, aarch64, riscv64
//! glibc = "2.34"                # version of the glibc package (libc6 on deb)
//!
//! [arch.x86_64.nodes]           # glibc version nodes each library provides
//! "libc.so.6" = ["GLIBC_2.2.5", "GLIBC_2.34", "GLIBC_2.35"]
//! "libm.so.6" = ["GLIBC_2.2.5"]
//!
//! [arch.x86_64.sonames]         # watched soname -> the packages that provide it
//! "libX11.so.6" = ["libX11"]
//! "libfoo.so.1" = []            # looked up, and nothing provides it
//!
//! [arch.x86_64.depends]         # package -> packages it always pulls in
//! libX11 = ["libxcb"]
//!
//! [arch.x86_64.provides]        # package -> virtual names it also satisfies
//! libasound2t64 = ["libasound2"]
//!
//! [dirs.x86_64]                 # rpm only: directory the filesystem package owns -> mode
//! "/usr/share/mime" = "0755"
//! ```
//!
//! `nodes` must list `libc.so.6` and `libm.so.6`, the two a distro can backport apart from
//! each other. For another glibc library with no list, a node counts as present when its
//! version is at most `glibc`. A soname with no key in `sonames` was not looked up, which is
//! not the same as an empty list. A table with no `dirs` says nothing about base
//! directories. `depends` holds hard, unconditional dependencies, resolved
//! to package names; alternatives and weak dependencies are left out. Where several packages
//! satisfy one, it names the distro's standard one, or is left out if none can be told
//! (PLAN § 3.4). `libcurl` and `libcurl-minimal` both list only what the two of them share,
//! since either one may be installed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::report::TableRef;
use crate::version::Version;

const MAX_TABLE: u64 = 16 << 20;
macro_rules! built_in {
    ($($id:literal),* $(,)?) => {
        &[$((
            concat!($id, ".toml"),
            include_str!(concat!("../../../data/distros/", $id, ".toml")),
        )),*]
    };
}
/// The generated tables, as they were when the tool was built. A test holds this list to the
/// files in the directory.
const BUILT_IN: &[(&str, &str)] = built_in![
    "debian-12",
    "debian-13",
    "fedora-43",
    "fedora-44",
    "leap-15.6",
    "leap-16.0",
    "rocky-10",
    "rocky-8",
    "rocky-9",
    "tumbleweed",
    "ubuntu-22.04",
    "ubuntu-24.04",
    "ubuntu-26.04",
];
/// The libraries whose version nodes every table lists.
const REQUIRED_NODES: [&str; 2] = ["libc.so.6", "libm.so.6"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    Rpm,
    Deb,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Table {
    pub id: String,
    pub family: Family,
    pub date: String,
    pub revision: String,
    pub arch: BTreeMap<String, ArchTable>,
    /// By architecture, like `arch`: each directory the `filesystem` package owns, with its
    /// mode. SL301 asks this; deb tables have none.
    #[serde(default)]
    pub dirs: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchTable {
    pub glibc: String,
    pub nodes: BTreeMap<String, BTreeSet<String>>,
    #[serde(default)]
    pub sonames: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub depends: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub provides: BTreeMap<String, Vec<String>>,
}

impl Table {
    pub fn reference(&self) -> TableRef {
        TableRef {
            id: self.id.clone(),
            date: self.date.clone(),
        }
    }

    pub fn parse(text: &str) -> Result<Table, String> {
        let table: Table = toml::from_str(text).map_err(|e| e.to_string())?;
        for (name, arch) in &table.arch {
            if Version::parse(&arch.glibc).is_none() {
                return Err(format!("arch {name}: `glibc` is not a version"));
            }
            for library in REQUIRED_NODES {
                if !arch.nodes.contains_key(library) {
                    return Err(format!("arch {name}: no version nodes for {library}"));
                }
            }
        }
        Ok(table)
    }
}

impl ArchTable {
    /// Whether `library` provides the version node here.
    pub fn has_node(&self, library: &str, node: &str) -> bool {
        match self.nodes.get(library) {
            Some(nodes) => nodes.contains(node),
            None => match (Version::of_node(node), Version::parse(&self.glibc)) {
                (Some(node), Some(glibc)) => node <= glibc,
                _ => true,
            },
        }
    }

    /// Whether `package` satisfies a requirement on `name`.
    fn satisfies(&self, package: &str, name: &str) -> bool {
        package == name
            || self
                .provides
                .get(package)
                .is_some_and(|v| v.iter().any(|v| v == name))
    }

    /// Whether any of `names` is satisfied by `package`.
    pub fn satisfies_any(&self, package: &str, names: &BTreeSet<String>) -> bool {
        names.iter().any(|name| self.satisfies(package, name))
    }

    /// `names`, every package that satisfies one of them, and all they pull in.
    pub fn closure(&self, names: &BTreeSet<String>) -> BTreeSet<String> {
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut queue: Vec<String> = names.iter().cloned().collect();
        while let Some(name) = queue.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            // A virtual name is resolved to the packages that provide it.
            for (package, virtuals) in &self.provides {
                if virtuals.contains(&name) {
                    queue.push(package.clone());
                }
            }
            if let Some(depends) = self.depends.get(&name) {
                queue.extend(depends.iter().cloned());
            }
        }
        seen
    }
}

/// Why the tables could not be loaded.
#[derive(Debug)]
pub struct TableError {
    pub path: PathBuf,
    pub message: String,
}

impl std::fmt::Display for TableError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.message)
    }
}

/// The tables built into the tool, sorted by id.
pub fn built_in() -> Result<Vec<Table>, TableError> {
    let mut tables = Vec::with_capacity(BUILT_IN.len());
    for (file, text) in BUILT_IN {
        tables.push(Table::parse(text).map_err(|message| TableError {
            path: PathBuf::from(file),
            message,
        })?);
    }
    tables.sort_by(|a: &Table, b| a.id.cmp(&b.id));
    Ok(tables)
}

/// Every `*.toml` file in `dir`, sorted by id.
pub fn load_dir(dir: &Path) -> Result<Vec<Table>, TableError> {
    let fail = |path: &Path, message: String| TableError {
        path: path.to_owned(),
        message,
    };
    let mut tables: Vec<Table> = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| fail(dir, e.to_string()))? {
        let path = entry.map_err(|e| fail(dir, e.to_string()))?.path();
        if path.extension().is_none_or(|e| e != "toml") {
            continue;
        }
        let meta = std::fs::metadata(&path).map_err(|e| fail(&path, e.to_string()))?;
        if !meta.is_file() || meta.len() > MAX_TABLE {
            return Err(fail(&path, "not a table file".to_owned()));
        }
        let text = std::fs::read_to_string(&path).map_err(|e| fail(&path, e.to_string()))?;
        let table = Table::parse(&text).map_err(|e| fail(&path, e))?;
        if tables.iter().any(|t| t.id == table.id) {
            return Err(fail(&path, format!("a second table with id {}", table.id)));
        }
        tables.push(table);
    }
    if tables.is_empty() {
        return Err(fail(dir, "no *.toml tables".to_owned()));
    }
    tables.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(tables)
}
