//! From a distribution's packages to one table in the format of `shiplint::tables`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use shiplint::tables::Table;

use crate::fetch::Fetcher;
use crate::sources::{self, Distro, Source};
use crate::{deb, rpm};

/// Directory the `filesystem` package owns -> mode. Empty for deb.
pub type Dirs = BTreeMap<String, String>;

/// The `dirs` section of every architecture that has one, after what [`render`] wrote.
fn render_dirs(out: &mut String, arches: &BTreeMap<&str, Dirs>) {
    for (arch, dirs) in arches.iter().filter(|(_, dirs)| !dirs.is_empty()) {
        let _ = writeln!(out, "\n[dirs.{arch}]");
        for (dir, mode) in dirs {
            let _ = writeln!(out, "{} = {}", quote(dir), quote(mode));
        }
    }
}

/// What the tables are limited to (PLAN § 3.4).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Watch {
    /// Sonames that are looked up.
    pub sonames: BTreeSet<String>,
    /// Package or virtual names that packages declare, whose dependencies are followed
    /// even where they provide no watched soname.
    #[serde(default)]
    pub packages: BTreeSet<String>,
}

/// One package, as far as the tables care.
#[derive(Debug, Default, Clone)]
pub struct Entry {
    /// Virtual names and capabilities it provides, and for rpm the files it lists.
    pub provides: Vec<String>,
    /// Hard, unconditional requirements with a single alternative.
    pub requires: Vec<String>,
}

/// The newest version of every package of one distro at one architecture.
#[derive(Debug, Default)]
pub struct Universe {
    pub packages: BTreeMap<String, Entry>,
    /// Provided name -> the packages that provide it.
    providers: BTreeMap<String, BTreeSet<String>>,
}

impl Universe {
    pub fn new(packages: BTreeMap<String, Entry>) -> Universe {
        let mut providers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (name, entry) in &packages {
            for provided in &entry.provides {
                providers
                    .entry(provided.clone())
                    .or_default()
                    .insert(name.clone());
            }
        }
        Universe {
            packages,
            providers,
        }
    }

    pub fn providers(&self, name: &str) -> impl Iterator<Item = &String> {
        self.providers.get(name).into_iter().flatten()
    }

    /// The package a requirement on `name` is taken to bring in: the package of that name,
    /// its only provider, or the [`standard`] one of several.
    fn resolve(&self, name: &str) -> Resolved<'_> {
        if let Some((name, _)) = self.packages.get_key_value(name) {
            return Resolved::Package(name);
        }
        let providers: Vec<&str> = self.providers(name).map(String::as_str).collect();
        match providers[..] {
            [] => Resolved::Nothing,
            [only] => Resolved::Package(only),
            _ => match standard(name, &providers) {
                Some(package) => Resolved::Package(package),
                None => Resolved::Choice(providers),
            },
        }
    }

    /// The packages among `roots` that installing `from` brings in, through any chain of
    /// packages that are not roots themselves. A dependency left out because no provider of
    /// it is the standard one is added to `dropped`, as the package and its providers.
    fn depends<'a>(
        &'a self,
        from: &'a str,
        roots: &BTreeSet<String>,
        dropped: &mut BTreeSet<(&'a str, Vec<&'a str>)>,
    ) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let mut seen: BTreeSet<&str> = BTreeSet::from([from]);
        let mut queue = vec![from];
        while let Some(package) = queue.pop() {
            let Some(entry) = self.packages.get(package) else {
                continue;
            };
            for requirement in &entry.requires {
                // What the package provides itself pulls in nothing else.
                if entry.provides.contains(requirement) {
                    continue;
                }
                let next = match self.resolve(requirement) {
                    Resolved::Package(next) => next,
                    Resolved::Choice(providers) => {
                        dropped.insert((package, providers));
                        continue;
                    }
                    Resolved::Nothing => continue,
                };
                if !seen.insert(next) {
                    continue;
                }
                if roots.contains(next) {
                    found.insert(next.to_owned());
                } else {
                    queue.push(next);
                }
            }
        }
        found
    }
}

/// A library built twice, in full and with less in it. Either build satisfies a requirement
/// on the library, so which one is installed cannot be told from the metadata (PLAN § 3.4).
const VARIANTS: [[&str; 2]; 1] = [["libcurl", "libcurl-minimal"]];

/// Every package that `from` leads to in `depends`, not counting or going through `variants`.
fn reached(
    depends: &BTreeMap<String, BTreeSet<String>>,
    from: &str,
    variants: [&str; 2],
) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut queue = vec![from];
    while let Some(package) = queue.pop() {
        for next in depends.get(package).into_iter().flatten() {
            if !variants.contains(&next.as_str()) && seen.insert(next.clone()) {
                queue.push(next);
            }
        }
    }
    seen
}

/// Give both builds only what either one is sure to bring in.
fn keep_what_variants_share(depends: &mut BTreeMap<String, BTreeSet<String>>, variants: [&str; 2]) {
    let [first, second] = variants.map(|v| reached(depends, v, variants));
    let shared: BTreeSet<String> = first.intersection(&second).cloned().collect();
    for variant in variants {
        if shared.is_empty() {
            depends.remove(variant);
        } else {
            depends.insert(variant.to_owned(), shared.clone());
        }
    }
}

/// What one requirement resolves to.
enum Resolved<'a> {
    Package(&'a str),
    /// Several packages satisfy it, and none is the standard one.
    Choice(Vec<&'a str>),
    Nothing,
}

/// The name the library package rules of openSUSE and Debian give the package of the soname
/// in an rpm capability: `libz.so.1()(64bit)` is `libz1`, and `libglib-2.0.so.0` is
/// `libglib-2_0-0`. `None` for anything that is not a versioned soname.
fn library_package(capability: &str) -> Option<String> {
    let soname = capability.split('(').next().unwrap_or_default();
    let (stem, version) = soname.split_once(".so.")?;
    if !stem.starts_with("lib")
        || !version.starts_with(|c: char| c.is_ascii_digit())
        || !version.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        return None;
    }
    let dash = if stem.ends_with(|c: char| c.is_ascii_digit()) {
        "-"
    } else {
        ""
    };
    Some(format!("{stem}{dash}{version}").replace('.', "_"))
}

/// The distro's standard package among several that satisfy `requirement` (PLAN § 3.4).
/// Only names decide, in this order:
///
/// 1. the provider with the [`library_package`] name of the required soname, such as `libz1`
///    over `libz-ng-compat1`;
/// 2. the provider whose name all the others extend with `-`, such as `libgcc_s1` over
///    `libgcc_s1-gcc13`, or `libcurl` over `libcurl-minimal`.
///
/// Otherwise there is none.
fn standard<'a>(requirement: &str, providers: &[&'a str]) -> Option<&'a str> {
    let named = library_package(requirement);
    let by_soname = providers.iter().find(|p| named.as_deref() == Some(**p));
    let base = || {
        providers.iter().find(|base| {
            providers.iter().all(|other| {
                other == *base
                    || other
                        .strip_prefix(**base)
                        .is_some_and(|rest| rest.starts_with('-'))
            })
        })
    };
    by_soname.or_else(base).copied()
}

/// Whether a provided name could be written in a package's dependency list.
fn is_virtual_name(name: &str) -> bool {
    !name.contains(['(', '/', ' ', '=']) && !name.contains(".so")
}

/// One `[arch.*]` section.
#[derive(Debug, Default)]
pub struct ArchData {
    pub glibc: String,
    pub nodes: BTreeMap<String, BTreeSet<String>>,
    pub sonames: BTreeMap<String, BTreeSet<String>>,
    pub depends: BTreeMap<String, BTreeSet<String>>,
    pub provides: BTreeMap<String, BTreeSet<String>>,
}

impl ArchData {
    /// `sonames` has a key for every watched soname.
    pub fn new(
        universe: &Universe,
        watch: &Watch,
        glibc: String,
        nodes: BTreeMap<String, BTreeSet<String>>,
        sonames: BTreeMap<String, BTreeSet<String>>,
    ) -> ArchData {
        let mut roots: BTreeSet<String> = sonames.values().flatten().cloned().collect();
        for name in &watch.packages {
            if universe.packages.contains_key(name) {
                roots.insert(name.clone());
            }
            roots.extend(universe.providers(name).cloned());
        }
        // Both builds are needed to tell what they share.
        let built_twice: Vec<[&str; 2]> = VARIANTS
            .into_iter()
            .filter(|v| v.iter().all(|p| universe.packages.contains_key(*p)))
            .filter(|v| v.iter().any(|p| roots.contains(*p)))
            .collect();
        for variant in built_twice.iter().flatten() {
            roots.insert((*variant).to_owned());
        }
        let mut depends = BTreeMap::new();
        let mut provides = BTreeMap::new();
        let mut dropped = BTreeSet::new();
        for root in &roots {
            let pulled = universe.depends(root, &roots, &mut dropped);
            if !pulled.is_empty() {
                depends.insert(root.clone(), pulled);
            }
            let virtuals: BTreeSet<String> = universe
                .packages
                .get(root)
                .into_iter()
                .flat_map(|e| &e.provides)
                .filter(|v| *v != root && is_virtual_name(v))
                .cloned()
                .collect();
            if !virtuals.is_empty() {
                provides.insert(root.clone(), virtuals);
            }
        }
        for variants in built_twice {
            keep_what_variants_share(&mut depends, variants);
        }
        // Several capabilities of one library name the same providers: one case.
        if !dropped.is_empty() {
            eprintln!(
                "  dependencies left out, no standard package among the providers: {}",
                dropped.len()
            );
        }
        ArchData {
            glibc,
            nodes,
            sonames,
            depends,
            provides,
        }
    }
}

fn quote(s: &str) -> String {
    toml::Value::String(s.to_owned()).to_string()
}

fn list(items: &BTreeSet<String>) -> String {
    let items: Vec<String> = items.iter().map(|i| quote(i)).collect();
    format!("[{}]", items.join(", "))
}

fn render(
    distro: &Distro,
    date: &str,
    revision: &str,
    arches: &BTreeMap<&str, ArchData>,
) -> String {
    let family = match distro.source {
        Source::Rpm(_) => "rpm",
        Source::Deb(_) => "deb",
    };
    let mut out = String::from(
        "# Generated by `cargo xtask data` from public repository metadata. Do not edit.\n",
    );
    let _ = writeln!(out, "id = {}", quote(distro.id));
    let _ = writeln!(out, "family = {}", quote(family));
    let _ = writeln!(out, "date = {}", quote(date));
    let _ = writeln!(out, "revision = {}", quote(revision));
    for (arch, data) in arches {
        let _ = writeln!(out, "\n[arch.{arch}]\nglibc = {}", quote(&data.glibc));
        for (section, map) in [
            ("nodes", &data.nodes),
            ("sonames", &data.sonames),
            ("depends", &data.depends),
            ("provides", &data.provides),
        ] {
            let _ = writeln!(out, "\n[arch.{arch}.{section}]");
            for (key, values) in map {
                let _ = writeln!(out, "{} = {}", quote(key), list(values));
            }
        }
    }
    out
}

/// Everything but the date, so that unchanged metadata leaves the file alone.
fn undated(text: &str) -> Vec<&str> {
    text.lines().filter(|l| !l.starts_with("date = ")).collect()
}

fn today() -> Result<String, String> {
    let out = Command::new("date")
        .arg("+%F")
        .output()
        .map_err(|e| format!("cannot run date: {e}"))?;
    let date = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (out.status.success() && date.len() == 10)
        .then_some(date)
        .ok_or_else(|| "cannot read today's date: pass --date".to_owned())
}

fn default_cache() -> Result<PathBuf, String> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .ok_or("no home directory: pass --cache")?;
    Ok(base.join("shiplint-data"))
}

fn build(
    distro: &Distro,
    watch: &Watch,
    fetcher: &Fetcher,
    date: &str,
    out: &Path,
) -> Result<(), String> {
    let mut arches = BTreeMap::new();
    let mut dirs = BTreeMap::new();
    let mut revisions: Vec<String> = Vec::new();
    for arch in distro.arches {
        eprintln!("{}: {arch}", distro.id);
        let (data, owned, revision) = match &distro.source {
            Source::Rpm(repos) => rpm::arch(&repos(arch), arch, watch, fetcher),
            Source::Deb(repos) => deb::arch(&repos(arch), arch, watch, fetcher),
        }
        .map_err(|e| format!("{} {arch}: {e}", distro.id))?;
        // Indexes that all architectures share, such as a deb Release file, appear once.
        for part in revision {
            if !revisions.contains(&part) {
                revisions.push(part);
            }
        }
        arches.insert(*arch, data);
        dirs.insert(*arch, owned);
    }
    let path = out.join(format!("{}.toml", distro.id));
    let mut text = render(distro, date, &revisions.join("; "), &arches);
    render_dirs(&mut text, &dirs);
    Table::parse(&text).map_err(|e| format!("{}: the table is not valid: {e}", distro.id))?;
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    if undated(&old) == undated(&text) {
        eprintln!("{}: unchanged", distro.id);
        return Ok(());
    }
    std::fs::write(&path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    eprintln!(
        "{}: wrote {} ({} bytes)",
        distro.id,
        path.display(),
        text.len()
    );
    Ok(())
}

/// Build the tables. A distro that fails keeps its old file, and the others are still built.
pub fn data(
    only: &[String],
    watch: &Path,
    out: &Path,
    cache: Option<PathBuf>,
    date: Option<String>,
    offline: bool,
) -> Result<(), String> {
    let text = std::fs::read_to_string(watch).map_err(|e| format!("{}: {e}", watch.display()))?;
    let watch: Watch = toml::from_str(&text).map_err(|e| format!("{}: {e}", watch.display()))?;
    let distros = sources::all();
    if let Some(id) = only.iter().find(|id| !distros.iter().any(|d| d.id == **id)) {
        return Err(format!("no distro has the id {id}"));
    }
    let fetcher = Fetcher::new(cache.map_or_else(default_cache, Ok)?, offline)?;
    let date = date.map_or_else(today, Ok)?;
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut failed = Vec::new();
    for distro in distros
        .iter()
        .filter(|d| only.is_empty() || only.iter().any(|id| id == d.id))
    {
        if let Err(e) = build(distro, &watch, &fetcher, &date, out) {
            eprintln!("xtask: error: {e}");
            failed.push(distro.id);
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!("not built: {}", failed.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(provides: &[&str], requires: &[&str]) -> Entry {
        let own = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
        Entry {
            provides: own(provides),
            requires: own(requires),
        }
    }

    pub fn universe() -> Universe {
        Universe::new(BTreeMap::from(
            [
                (
                    "a",
                    entry(&["libA.so.1()(64bit)", "virt-a"], &["mid", "either"]),
                ),
                (
                    "mid",
                    entry(&[], &["libB.so.1()(64bit)", "libA.so.1()(64bit)"]),
                ),
                ("b", entry(&["libB.so.1()(64bit)"], &["c-virtual"])),
                ("c", entry(&["c-virtual"], &["b"])),
                ("one", entry(&["either"], &[])),
                ("two", entry(&["either"], &[])),
            ]
            .map(|(n, e)| (n.to_owned(), e)),
        ))
    }

    #[test]
    fn dependencies_reach_through_packages_off_the_watch_list() {
        let watch = Watch {
            sonames: BTreeSet::new(),
            packages: BTreeSet::from(["c".to_owned()]),
        };
        let set = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        let sonames = BTreeMap::from([
            ("libA.so.1".to_owned(), set(&["a"])),
            ("libB.so.1".to_owned(), set(&["b"])),
            ("libnone.so.1".to_owned(), set(&[])),
        ]);
        let data = ArchData::new(&universe(), &watch, "2.40".into(), BTreeMap::new(), sonames);
        // `either` has two providers, so neither is pulled in for sure.
        assert_eq!(data.depends["a"], set(&["b"]));
        assert_eq!(data.depends["b"], set(&["c"]));
        assert_eq!(data.depends["c"], set(&["b"]));
        assert_eq!(data.provides["a"], set(&["virt-a"]));
        assert!(!data.depends.contains_key("mid"));
    }

    #[test]
    fn the_standard_provider_is_chosen_by_name() {
        for (requirement, providers, want) in [
            (
                "libz.so.1()(64bit)",
                &["libz-ng-compat1", "libz1"][..],
                Some("libz1"),
            ),
            (
                "libglib-2.0.so.0()(64bit)",
                &["glib2-stage1-devel", "libglib-2_0-0"],
                Some("libglib-2_0-0"),
            ),
            (
                "libgcc_s.so.1(GCC_3.0)(64bit)",
                &["libgcc_s1", "libgcc_s1-gcc13", "libgcc_s1-gcc14"],
                Some("libgcc_s1"),
            ),
            (
                "libcurl.so.4()(64bit)",
                &["libcurl", "libcurl-minimal"],
                Some("libcurl"),
            ),
            // A suffix is no variant, and a longer name without `-` is another package.
            (
                "pulseaudio-daemon",
                &["pipewire-pulseaudio", "pulseaudio"],
                None,
            ),
            ("python(abi)", &["python3", "python3.9"], None),
            ("libGL.so.1()(64bit)", &["libglvnd", "primus"], None),
        ] {
            assert_eq!(standard(requirement, providers), want, "{requirement}");
        }
    }

    #[test]
    fn a_standard_provider_keeps_the_edge_and_a_choice_is_counted() {
        let universe = Universe::new(BTreeMap::from(
            [
                ("a", entry(&[], &["libz.so.1()(64bit)", "either"])),
                ("libz1", entry(&["libz.so.1()(64bit)"], &[])),
                ("libz-ng-compat1", entry(&["libz.so.1()(64bit)"], &[])),
                ("one", entry(&["either"], &[])),
                ("two", entry(&["either"], &[])),
            ]
            .map(|(n, e)| (n.to_owned(), e)),
        ));
        let roots = ["a", "libz1", "libz-ng-compat1", "one", "two"]
            .map(String::from)
            .into();
        let mut dropped = BTreeSet::new();
        let pulled = universe.depends("a", &roots, &mut dropped);
        assert_eq!(pulled, ["libz1".to_owned()].into());
        assert_eq!(dropped, [("a", vec!["one", "two"])].into());
    }

    #[test]
    fn a_library_built_twice_brings_only_what_both_builds_do() {
        let universe = Universe::new(BTreeMap::from(
            [
                ("app", entry(&[], &["libcurl.so.4()(64bit)"])),
                (
                    "libcurl",
                    entry(&["libcurl.so.4()(64bit)"], &["libidn", "libpsl", "tls"]),
                ),
                (
                    "libcurl-minimal",
                    entry(&["libcurl", "libcurl.so.4()(64bit)"], &["helper", "tls"]),
                ),
                // Reached by the full build directly and by the other one through this.
                ("helper", entry(&[], &["libidn"])),
                ("libidn", entry(&[], &[])),
                ("libpsl", entry(&[], &[])),
                ("tls", entry(&[], &[])),
            ]
            .map(|(n, e)| (n.to_owned(), e)),
        ));
        let set = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        let watch = Watch {
            sonames: BTreeSet::new(),
            packages: set(&["app", "libidn", "libpsl", "tls"]),
        };
        // Only the full build is watched, and the other one is still compared with it.
        let sonames = BTreeMap::from([("libcurl.so.4".to_owned(), set(&["libcurl"]))]);
        let data = ArchData::new(&universe, &watch, "2.40".into(), BTreeMap::new(), sonames);
        assert_eq!(data.depends["app"], set(&["libcurl"]));
        for build in ["libcurl", "libcurl-minimal"] {
            assert_eq!(data.depends[build], set(&["libidn", "tls"]), "{build}");
        }
    }

    #[test]
    fn a_rendered_table_is_one_the_tool_reads() {
        let set = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        let data = ArchData {
            glibc: "2.34-1".into(),
            nodes: BTreeMap::from([
                ("libc.so.6".to_owned(), set(&["GLIBC_2.34"])),
                ("libm.so.6".to_owned(), set(&["GLIBC_2.2.5"])),
            ]),
            sonames: BTreeMap::from([("libstdc++.so.6".to_owned(), set(&[]))]),
            depends: BTreeMap::new(),
            provides: BTreeMap::from([("g++".to_owned(), set(&["c++-compiler"]))]),
        };
        let distro = &sources::all()[0];
        let text = render(
            distro,
            "2026-01-01",
            "r",
            &BTreeMap::from([("x86_64", data)]),
        );
        let table = Table::parse(&text).unwrap();
        assert_eq!(table.id, distro.id);
        assert!(table.arch["x86_64"].sonames["libstdc++.so.6"].is_empty());
        assert_eq!(
            undated(&text),
            undated(&text.replace("2026-01-01", "2027-01-01"))
        );
    }
}
