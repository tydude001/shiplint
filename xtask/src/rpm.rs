//! rpm-md repositories: `repomd.xml` and `primary.xml`.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use shiplint::model::FileType;
use shiplint::report::Format;
use shiplint::unpack;

use crate::fetch::{self, Checksum, Fetcher, safe_path};
use crate::sources::RpmRepo;
use crate::table::{ArchData, Dirs, Entry, Universe, Watch};
use crate::version::rpmvercmp;

fn attr(element: &BytesStart, name: &str) -> Result<Option<String>, String> {
    let Some(attr) = element.try_get_attribute(name).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let value = attr.unescape_value().map_err(|e| e.to_string())?;
    Ok(Some(value.into_owned()))
}

/// What `repomd.xml` says about the primary index.
#[derive(Debug, Default, PartialEq)]
struct Repomd {
    revision: String,
    href: String,
    checksum_type: String,
    checksum: String,
}

fn repomd(text: &str) -> Result<Repomd, String> {
    let mut reader = Reader::from_str(text);
    let mut out = Repomd::default();
    let (mut primary, mut tag) = (false, Vec::new());
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => {
                tag = e.name().as_ref().to_vec();
                if tag == b"data" {
                    primary = attr(&e, "type")?.as_deref() == Some("primary");
                } else if primary && tag == b"checksum" {
                    out.checksum_type = attr(&e, "type")?.unwrap_or_default();
                }
            }
            Event::Empty(e) if primary && e.name().as_ref() == b"location" => {
                out.href = attr(&e, "href")?.unwrap_or_default();
            }
            Event::Text(t) => {
                let text = String::from_utf8_lossy(&t).trim().to_owned();
                if tag == b"revision" && !text.is_empty() {
                    out.revision = text;
                } else if primary && tag == b"checksum" && !text.is_empty() {
                    out.checksum = text;
                }
            }
            Event::End(e) => {
                if e.name().as_ref() == b"data" {
                    primary = false;
                }
                tag.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if out.href.is_empty() || out.checksum.is_empty() {
        return Err("repomd.xml names no primary index".to_owned());
    }
    Ok(out)
}

#[derive(Debug, Default)]
struct Rpm {
    name: String,
    arch: String,
    epoch: String,
    version: String,
    release: String,
    source: String,
    entry: Entry,
    /// The package file: its path in the repository, and its checksum.
    href: String,
    checksum_type: String,
    checksum: String,
    /// The repository `href` is relative to.
    base: String,
}

impl Rpm {
    fn cmp_evr(&self, other: &Rpm) -> Ordering {
        let epoch = |e: &str| e.parse::<u64>().unwrap_or(0);
        epoch(&self.epoch)
            .cmp(&epoch(&other.epoch))
            .then_with(|| rpmvercmp(&self.version, &other.version))
            .then_with(|| rpmvercmp(&self.release, &other.release))
    }
}

/// A requirement that is always there and has no alternative: rich dependencies and what
/// rpm itself provides are left out.
fn hard(requirement: &str) -> bool {
    !(requirement.starts_with('(')
        || requirement.starts_with("rpmlib(")
        || requirement.starts_with("config("))
}

/// Keep the newest of every package built for `arch`.
fn primary(
    input: impl BufRead,
    arch: &str,
    newest: &mut BTreeMap<String, Rpm>,
) -> Result<(), String> {
    #[derive(PartialEq, Clone, Copy)]
    enum List {
        None,
        Provides,
        Requires,
    }
    let mut reader = Reader::from_reader(input);
    let mut buffer = Vec::new();
    let mut package: Option<Rpm> = None;
    let mut list = List::None;
    let mut text = String::new();
    let mut complete = false;
    loop {
        buffer.clear();
        let event = reader
            .read_event_into(&mut buffer)
            .map_err(|e| format!("primary.xml: {e}"))?;
        let (element, empty) = match &event {
            Event::Start(e) => (Some(e), false),
            Event::Empty(e) => (Some(e), true),
            _ => (None, false),
        };
        if let Some(e) = element {
            text.clear();
            let tag = e.name();
            if tag.as_ref() == b"package" {
                package = Some(Rpm::default());
            }
            let Some(p) = package.as_mut() else { continue };
            match tag.as_ref() {
                b"version" => {
                    p.epoch = attr(e, "epoch")?.unwrap_or_default();
                    p.version = attr(e, "ver")?.unwrap_or_default();
                    p.release = attr(e, "rel")?.unwrap_or_default();
                }
                b"checksum" => p.checksum_type = attr(e, "type")?.unwrap_or_default(),
                b"location" => p.href = attr(e, "href")?.unwrap_or_default(),
                b"rpm:provides" if !empty => list = List::Provides,
                b"rpm:requires" if !empty => list = List::Requires,
                b"rpm:entry" => {
                    let name = attr(e, "name")?.unwrap_or_default();
                    match list {
                        List::Provides => p.entry.provides.push(name),
                        List::Requires if hard(&name) => p.entry.requires.push(name),
                        _ => {}
                    }
                }
                _ => {}
            }
            continue;
        }
        match &event {
            Event::Text(t) => text.push_str(&String::from_utf8_lossy(t)),
            Event::GeneralRef(r) => {
                // Only the entities XML defines itself can be in these fields.
                text.push(match &**r {
                    b"amp" => '&',
                    b"lt" => '<',
                    b"gt" => '>',
                    b"quot" => '"',
                    b"apos" => '\'',
                    _ => '\u{fffd}',
                });
            }
            Event::End(e) => {
                if e.name().as_ref() == b"metadata" {
                    complete = true;
                }
                if let Some(p) = package.as_mut() {
                    match e.name().as_ref() {
                        b"name" => p.name = text.trim().to_owned(),
                        b"arch" => p.arch = text.trim().to_owned(),
                        b"checksum" => p.checksum = text.trim().to_owned(),
                        b"rpm:sourcerpm" => p.source = text.trim().to_owned(),
                        // File requirements, such as `/bin/sh`, resolve to these.
                        b"file" => p.entry.provides.push(text.trim().to_owned()),
                        b"rpm:provides" | b"rpm:requires" => list = List::None,
                        _ => {}
                    }
                }
                text.clear();
                if e.name().as_ref() == b"package"
                    && let Some(p) = package.take()
                    && (p.arch == arch || p.arch == "noarch")
                    && newest
                        .get(&p.name)
                        .is_none_or(|old| p.cmp_evr(old) == Ordering::Greater)
                {
                    newest.insert(p.name.clone(), p);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    complete
        .then_some(())
        .ok_or_else(|| "primary.xml is cut short".to_owned())
}

/// The soname and node of a capability such as `libm.so.6(GLIBC_2.35)(64bit)`.
fn node(capability: &str) -> Option<(&str, &str)> {
    let (soname, node) = capability.strip_suffix(")(64bit)")?.split_once('(')?;
    (soname.contains(".so") && node.starts_with("GLIBC_")).then_some((soname, node))
}

type Nodes = BTreeMap<String, BTreeSet<String>>;

fn table(packages: BTreeMap<String, Rpm>, arch: &str, watch: &Watch) -> Result<ArchData, String> {
    let glibc = packages.get("glibc").ok_or("no glibc package")?;
    let version = format!("{}-{}", glibc.version, glibc.release);
    // Every package built from the glibc source, for the libraries split off from it.
    let mut nodes = Nodes::new();
    for p in packages.values() {
        if p.arch != arch || !p.source.starts_with("glibc-") {
            continue;
        }
        for (library, node) in p.entry.provides.iter().filter_map(|c| node(c)) {
            nodes
                .entry(library.to_owned())
                .or_default()
                .insert(node.to_owned());
        }
    }
    let universe = Universe::new(packages.into_iter().map(|(n, p)| (n, p.entry)).collect());
    let sonames = watch
        .sonames
        .iter()
        .map(|soname| {
            let capability = format!("{soname}()(64bit)");
            let providers = universe.providers(&capability);
            (soname.clone(), providers.cloned().collect())
        })
        .collect();
    Ok(ArchData::new(&universe, watch, version, nodes, sonames))
}

/// The directories one `filesystem` package owns, with their modes.
fn owned_dirs(data: &[u8]) -> Result<Dirs, String> {
    let package = unpack::unpack(Format::Rpm, data).map_err(|e| format!("filesystem: {e}"))?;
    let dirs: Dirs = package
        .files
        .into_iter()
        .filter(|f| f.kind == FileType::Dir)
        .map(|f| (f.path, format!("{:04o}", f.mode)))
        .collect();
    if dirs.is_empty() {
        return Err("filesystem: owns no directory".to_owned());
    }
    Ok(dirs)
}

/// Where a package file is. Leap 16.0 names its files from beside the repository, as
/// `../<arch>/<file>`; one such step is followed and no more.
fn location(base: &str, href: &str) -> Result<String, String> {
    let (base, href) = match href.strip_prefix("../") {
        Some(rest) => {
            let parent = base.rsplit_once('/').map(|(parent, _)| parent);
            (
                parent.ok_or_else(|| format!("no directory above {base}"))?,
                rest,
            )
        }
        None => (base, href),
    };
    Ok(format!("{base}/{}", safe_path(href)?))
}

/// Fetch the newest `filesystem` package and read the directories it owns.
fn filesystem(packages: &BTreeMap<String, Rpm>, fetcher: &Fetcher) -> Result<Dirs, String> {
    let p = packages.get("filesystem").ok_or("no filesystem package")?;
    let checksum = match p.checksum_type.as_str() {
        "sha256" => Checksum::Sha256(&p.checksum),
        "sha512" => Checksum::Sha512(&p.checksum),
        other => return Err(format!("filesystem: checksum type {other}")),
    };
    let path = fetcher.file(&location(&p.base, &p.href)?, checksum)?;
    let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    owned_dirs(&data)
}

/// One architecture's section, and the revisions of the repositories it came from.
pub fn arch(
    repos: &[RpmRepo],
    arch: &str,
    watch: &Watch,
    fetcher: &Fetcher,
) -> Result<(ArchData, Dirs, Vec<String>), String> {
    let mut packages: BTreeMap<String, Rpm> = BTreeMap::new();
    let mut revisions = Vec::new();
    for repo in repos {
        let md = repomd(&fetcher.index(&format!("{}/repodata/repomd.xml", repo.url))?)?;
        let checksum = match md.checksum_type.as_str() {
            "sha256" => Checksum::Sha256(&md.checksum),
            "sha512" => Checksum::Sha512(&md.checksum),
            other => return Err(format!("{}: checksum type {other}", repo.name)),
        };
        let url = format!("{}/{}", repo.url, safe_path(&md.href)?);
        let path = fetcher.file(&url, checksum)?;
        primary(BufReader::new(fetch::open(&path)?), arch, &mut packages)
            .map_err(|e| format!("{}: {e}", repo.name))?;
        // What this repository added or replaced is relative to it.
        for p in packages.values_mut().filter(|p| p.base.is_empty()) {
            p.base.clone_from(&repo.url);
        }
        // A repository shared by all architectures gives the same line for each of them.
        let shared = !repo.url.split('/').any(|part| part == arch);
        let prefix = if shared {
            String::new()
        } else {
            format!("{arch} ")
        };
        // A revision need not change with the content (Rocky's is the release), so the
        // checksum of the index is named too.
        let short = md.checksum.get(..12).unwrap_or(&md.checksum);
        revisions.push(format!(
            "{prefix}{} repomd {} primary {short}",
            repo.name, md.revision
        ));
    }
    let dirs = filesystem(&packages, fetcher)?;
    Ok((table(packages, arch, watch)?, dirs, revisions))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, arch: &str, rel: &str, provides: &str) -> String {
        format!(
            "<package type=\"rpm\"><name>{name}</name><arch>{arch}</arch>\
             <version epoch=\"0\" ver=\"2.34\" rel=\"{rel}\"/><format>\
             <rpm:sourcerpm>glibc-2.34-{rel}.src.rpm</rpm:sourcerpm>\
             <rpm:provides>{provides}</rpm:provides>\
             <rpm:requires><rpm:entry name=\"rpmlib(X)\" flags=\"LE\"/>\
             <rpm:entry name=\"(a if b)\"/><rpm:entry name=\"basesystem\"/></rpm:requires>\
             <file>/usr/bin/a&amp;b</file></format></package>"
        )
    }

    fn entry(name: &str) -> String {
        format!("<rpm:entry name=\"{name}\"/>")
    }

    #[test]
    fn the_newest_package_of_the_architecture_makes_the_table() {
        let old = entry("libm.so.6(GLIBC_2.99)(64bit)");
        let new = [
            "libc.so.6()(64bit)",
            "libc.so.6(GLIBC_2.35)(64bit)",
            "libc.so.6(GLIBC_ABI_DT_RELR)(64bit)",
            "libm.so.6(GLIBC_2.2.5)(64bit)",
        ]
        .map(entry)
        .concat();
        let xml = format!(
            "<metadata>{}{}{}</metadata>",
            package("glibc", "x86_64", "290.el9_9", &new),
            package("glibc", "x86_64", "29.el9", &old),
            package("glibc", "i686", "999.el9", &old),
        );
        let mut packages = BTreeMap::new();
        primary(xml.as_bytes(), "x86_64", &mut packages).unwrap();
        assert_eq!(packages["glibc"].entry.requires, ["basesystem"]);
        assert!(
            packages["glibc"]
                .entry
                .provides
                .contains(&"/usr/bin/a&b".to_owned())
        );
        let watch = Watch {
            sonames: ["libc.so.6", "libz.so.1"].map(String::from).into(),
            packages: BTreeSet::new(),
        };
        let data = table(packages, "x86_64", &watch).unwrap();
        assert_eq!(data.glibc, "2.34-290.el9_9");
        assert_eq!(data.nodes["libc.so.6"].len(), 2);
        assert_eq!(data.nodes["libm.so.6"], ["GLIBC_2.2.5".to_owned()].into());
        assert_eq!(data.sonames["libc.so.6"], ["glibc".to_owned()].into());
        assert!(data.sonames["libz.so.1"].is_empty());

        let cut = &xml[..xml.len() - 5];
        assert!(primary(cut.as_bytes(), "x86_64", &mut BTreeMap::new()).is_err());
    }

    #[test]
    fn a_package_may_be_named_from_beside_the_repository_and_no_further() {
        let base = "https://m/oss/x86_64";
        assert_eq!(
            location(base, "Packages/a.rpm").unwrap(),
            "https://m/oss/x86_64/Packages/a.rpm"
        );
        assert_eq!(
            location(base, "../noarch/a.rpm").unwrap(),
            "https://m/oss/noarch/a.rpm"
        );
        assert!(location(base, "../../a.rpm").is_err());
        assert!(location(base, "/a.rpm").is_err());
    }

    #[test]
    fn repomd_names_the_primary_index() {
        let md = repomd(
            "<repomd><revision>7</revision><data type=\"filelists\">\
             <checksum type=\"sha256\">no</checksum><location href=\"no\"/></data>\
             <data type=\"primary\"><checksum type=\"sha256\">ab</checksum>\
             <open-checksum type=\"sha256\">cd</open-checksum>\
             <location href=\"repodata/ab-primary.xml.gz\"/></data></repomd>",
        )
        .unwrap();
        assert_eq!(md.revision, "7");
        assert_eq!(md.checksum, "ab");
        assert_eq!(md.href, "repodata/ab-primary.xml.gz");
    }
}
