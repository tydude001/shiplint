//! apt repositories: `Release`, `Packages`, `Contents` and the libc6 package itself.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read};

use object::Endianness;
use object::elf;
use object::read::elf::FileHeader;
use shiplint::report::Format;
use shiplint::unpack;

use crate::fetch::{self, Checksum, Fetcher, safe_path};
use crate::sources::DebRepo;
use crate::table::{ArchData, Dirs, Entry, Universe, Watch};
use crate::version::dpkg_cmp;

type Nodes = BTreeMap<String, BTreeSet<String>>;

/// The `Date` and the SHA256 list of a `Release` file.
fn release(text: &str) -> (String, BTreeMap<String, String>) {
    let mut date = String::new();
    let mut sums = BTreeMap::new();
    let mut in_sums = false;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("Date:") {
            date = value.trim().to_owned();
        }
        if !line.starts_with(' ') {
            in_sums = line.trim_end() == "SHA256:";
        } else if in_sums
            && let [sum, _size, path] = line.split_whitespace().collect::<Vec<_>>()[..]
        {
            sums.insert(path.to_owned(), sum.to_owned());
        }
    }
    (date, sums)
}

#[derive(Debug, Default)]
struct Deb {
    version: String,
    entry: Entry,
    /// Where the newest version can be fetched.
    url: String,
    sha256: String,
}

/// The name in one dependency, without its version constraint or architecture.
fn name(dependency: &str) -> &str {
    dependency
        .trim()
        .split([' ', '(', '[', ':'])
        .next()
        .unwrap_or_default()
}

/// Keep the newest version of every package in a `Packages` index.
fn packages(
    input: impl BufRead,
    mirror: &str,
    newest: &mut BTreeMap<String, Deb>,
) -> Result<(), String> {
    let mut package = String::new();
    let mut deb = Deb::default();
    let mut lines = input.lines();
    loop {
        let line = lines.next().transpose().map_err(|e| e.to_string())?;
        let end = line.is_none();
        let line = line.unwrap_or_default();
        if line.trim().is_empty() {
            let done = std::mem::take(&mut deb);
            let name = std::mem::take(&mut package);
            if !name.is_empty()
                && newest
                    .get(&name)
                    .is_none_or(|old| dpkg_cmp(&done.version, &old.version) == Ordering::Greater)
            {
                newest.insert(name, done);
            }
            if end {
                return Ok(());
            }
            continue;
        }
        let Some((field, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match field {
            "Package" => package = value.to_owned(),
            "Version" => deb.version = value.to_owned(),
            // A dependency with alternatives brings in no one package for sure.
            "Depends" | "Pre-Depends" => deb.entry.requires.extend(
                value
                    .split(',')
                    .filter(|d| !d.contains('|'))
                    .map(|d| name(d).to_owned())
                    .filter(|d| !d.is_empty()),
            ),
            "Provides" => deb.entry.provides.extend(
                value
                    .split(',')
                    .map(|d| name(d).to_owned())
                    .filter(|d| !d.is_empty()),
            ),
            "Filename" => deb.url = format!("{mirror}/{}", safe_path(value)?),
            "SHA256" => deb.sha256 = value.to_owned(),
            _ => {}
        }
    }
}

fn triplet(arch: &str) -> Result<&'static str, String> {
    match arch {
        "x86_64" => Ok("x86_64-linux-gnu"),
        "aarch64" => Ok("aarch64-linux-gnu"),
        "riscv64" => Ok("riscv64-linux-gnu"),
        other => Err(format!("no multiarch directory for {other}")),
    }
}

fn deb_arch(arch: &str) -> &str {
    match arch {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    }
}

/// The file name of a path that is directly in a directory the loader searches.
fn library<'a>(path: &'a str, triplet: &str) -> Option<&'a str> {
    let path = path.trim_start_matches(['.', '/']);
    let (dir, file) = path.rsplit_once('/')?;
    let dir = dir.strip_prefix("usr/").unwrap_or(dir);
    let searched = matches!(dir, "lib" | "lib64")
        || dir.strip_prefix("lib/").is_some_and(|rest| rest == triplet);
    searched.then_some(file)
}

/// Add the packages that ship a watched soname, from a `Contents` index.
fn contents(
    mut input: impl BufRead,
    triplet: &str,
    sonames: &mut BTreeMap<String, BTreeSet<String>>,
) -> Result<(), String> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if input
            .read_until(b'\n', &mut line)
            .map_err(|e| format!("Contents: {e}"))?
            == 0
        {
            return Ok(());
        }
        let Ok(line) = std::str::from_utf8(&line) else {
            continue;
        };
        // The path may hold spaces; the package list after it cannot.
        let Some((path, owners)) = line.trim_end().rsplit_once([' ', '\t']) else {
            continue;
        };
        let Some(packages) = library(path.trim_end(), triplet).and_then(|f| sonames.get_mut(f))
        else {
            continue;
        };
        packages.extend(
            owners
                .split(',')
                .filter_map(|o| o.rsplit('/').next())
                .map(str::to_owned),
        );
    }
}

/// The `GLIBC_*` versions a shared object defines, from `.gnu.version_d`, and its soname.
fn verdef<E: FileHeader<Endian = Endianness>>(
    data: &[u8],
    nodes: &mut Nodes,
) -> Result<(), String> {
    let bad = |e: object::read::Error| format!("malformed ELF in libc6: {e}");
    let Some(soname) = shiplint::elf::parse(data)?.and_then(|i| i.soname) else {
        return Ok(());
    };
    let header = E::parse(data).map_err(bad)?;
    let endian = header.endian().map_err(bad)?;
    let sections = header.sections(endian, data).map_err(bad)?;
    let Some((mut defs, link)) = sections.gnu_verdef(endian, data).map_err(bad)? else {
        return Ok(());
    };
    let strings = sections.strings(endian, data, link).map_err(bad)?;
    while let Some((_, mut auxes)) = defs.next().map_err(bad)? {
        // The first auxiliary entry is the definition's own name; the others its parents.
        if let Some(aux) = auxes.next().map_err(bad)? {
            let version = aux.name(endian, strings).map_err(bad)?;
            if version.starts_with(b"GLIBC_") {
                nodes
                    .entry(soname.clone())
                    .or_default()
                    .insert(String::from_utf8_lossy(version).into_owned());
            }
        }
    }
    Ok(())
}

/// The version nodes of every library in a libc6 package.
fn libc_nodes(data: &[u8], triplet: &str) -> Result<Nodes, String> {
    let package = unpack::unpack(Format::Deb, data).map_err(|e| e.to_string())?;
    let mut nodes = Nodes::new();
    for file in &package.elf {
        if library(&file.path, triplet).is_none() {
            continue;
        }
        match file.data.get(4) {
            Some(2) => verdef::<elf::FileHeader64<Endianness>>(&file.data, &mut nodes)?,
            _ => return Err(format!("{}: not a 64-bit library", file.path)),
        }
    }
    Ok(nodes)
}

/// One architecture's section, and the dates of the suites it came from.
pub fn arch(
    repos: &[DebRepo],
    arch: &str,
    watch: &Watch,
    fetcher: &Fetcher,
) -> Result<(ArchData, Dirs, Vec<String>), String> {
    let triplet = triplet(arch)?;
    let deb_arch = deb_arch(arch);
    let mut newest = BTreeMap::new();
    let mut sonames: BTreeMap<String, BTreeSet<String>> = watch
        .sonames
        .iter()
        .map(|s| (s.clone(), BTreeSet::new()))
        .collect();
    let mut revisions = Vec::new();
    for repo in repos {
        let base = format!("{}/dists/{}", repo.mirror, repo.suite);
        let (date, sums) = release(&fetcher.index(&format!("{base}/Release"))?);
        let ports = repo.mirror.ends_with("-ports");
        let note = if ports { "ports " } else { "" };
        revisions.push(format!("{note}{} Release {date}", repo.suite));
        // The first of the compressions the suite offers. A suite may have no file at all:
        // an -updates suite with nothing in a component lists none or an empty one.
        let fetch = |stem: &str| -> Result<Option<std::path::PathBuf>, String> {
            for ext in [".xz", ".gz"] {
                let path = format!("{stem}{ext}");
                let Some(sum) = sums.get(&path) else {
                    continue;
                };
                let (dir, _) = path.rsplit_once('/').unwrap_or(("", &path));
                let dir = if dir.is_empty() {
                    base.clone()
                } else {
                    format!("{base}/{dir}")
                };
                // By hash, so that a publish during the run cannot mix two states.
                let url = format!("{dir}/by-hash/SHA256/{sum}");
                return fetcher.file(&url, Checksum::Sha256(sum)).map(Some);
            }
            Ok(None)
        };
        for component in repo.components {
            let stem = format!("{component}/binary-{deb_arch}/Packages");
            let path = fetch(&stem)?.ok_or_else(|| format!("{}: no {stem}", repo.suite))?;
            packages(
                BufReader::new(fetch::open(&path)?),
                repo.mirror,
                &mut newest,
            )?;
        }
        let stems: Vec<String> = if repo.contents_per_component {
            repo.components
                .iter()
                .map(|c| format!("{c}/Contents-{deb_arch}"))
                .collect()
        } else {
            vec![format!("Contents-{deb_arch}")]
        };
        for stem in stems {
            match fetch(&stem)? {
                Some(path) => contents(BufReader::new(fetch::open(&path)?), triplet, &mut sonames)?,
                // The release suite always has one; a later suite may not yet.
                None if repo.suite.contains('-') => {}
                None => return Err(format!("{}: no {stem}", repo.suite)),
            }
        }
    }

    let libc = newest.get("libc6").ok_or("no libc6 package")?;
    let path = fetcher.file(&libc.url, Checksum::Sha256(&libc.sha256))?;
    let mut data = Vec::new();
    std::fs::File::open(&path)
        .and_then(|mut f| f.read_to_end(&mut data))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let nodes = libc_nodes(&data, triplet)?;
    let version = libc.version.clone();

    // Contents also covers components that are not enabled by default.
    for providers in sonames.values_mut() {
        providers.retain(|p| newest.contains_key(p));
    }
    let universe = Universe::new(newest.into_iter().map(|(n, d)| (n, d.entry)).collect());
    Ok((
        ArchData::new(&universe, watch, version, nodes, sonames),
        Dirs::new(),
        revisions,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_lists_the_sha256s() {
        let (date, sums) = release(
            "Suite: x\nDate: Sat, 01 Jan 2026 00:00:00 UTC\nMD5Sum:\n aa 1 main/f\n\
             SHA256:\n bb 2 main/f\n cc 3 Contents-amd64.gz\nAcquire-By-Hash: yes\n",
        );
        assert_eq!(date, "Sat, 01 Jan 2026 00:00:00 UTC");
        assert_eq!(sums["main/f"], "bb");
        assert_eq!(sums.len(), 2);
    }

    #[test]
    fn packages_keeps_the_newest_and_drops_alternatives() {
        let index = "Package: a\nVersion: 1.10-1\nPre-Depends: p\n\
                     Depends: libc6 (>= 2.34), x | y, z:any\nProvides: v (= 1), w\n\
                     Filename: pool/a_1.10.deb\nSHA256: ff\n\n\
                     Package: a\nVersion: 1.9-1\nDepends: old\n";
        let mut newest = BTreeMap::new();
        packages(index.as_bytes(), "https://m", &mut newest).unwrap();
        let a = &newest["a"];
        assert_eq!(a.version, "1.10-1");
        assert_eq!(a.entry.requires, ["p", "libc6", "z"]);
        assert_eq!(a.entry.provides, ["v", "w"]);
        assert_eq!(a.url, "https://m/pool/a_1.10.deb");
    }

    #[test]
    fn contents_counts_only_directories_the_loader_searches() {
        let index = "usr/lib/x86_64-linux-gnu/libX11.so.6    libs/libx11-6\n\
                     lib/x86_64-linux-gnu/libc.so.6 libs/libc6,universe/libs/other\n\
                     usr/lib/debug/libX11.so.6 libs/dbg\n\
                     usr/x86_64-linux-gnu/lib/libX11.so.6 libs/cross\n\
                     usr/lib/i386-linux-gnu/libX11.so.6 libs/i386\n";
        let mut sonames = BTreeMap::from([
            ("libX11.so.6".to_owned(), BTreeSet::new()),
            ("libc.so.6".to_owned(), BTreeSet::new()),
        ]);
        contents(index.as_bytes(), "x86_64-linux-gnu", &mut sonames).unwrap();
        assert_eq!(sonames["libX11.so.6"], ["libx11-6".to_owned()].into());
        assert_eq!(
            sonames["libc.so.6"],
            ["libc6".to_owned(), "other".to_owned()].into()
        );
    }
}
