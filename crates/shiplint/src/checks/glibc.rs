//! SL201 to SL204: the glibc version nodes the binaries need against the declared floor.

use std::collections::{BTreeMap, BTreeSet};

use super::{Binary, Outcome, Target};
use crate::declared::{self, Floors};
use crate::finding::{Code, Finding};
use crate::model::Package;
use crate::tables::Family;
use crate::version::Version;

/// Library -> version node -> `symbol in path`.
type Needs = BTreeMap<String, BTreeMap<String, BTreeSet<(String, String)>>>;

/// The glibc nodes the loader insists on. A weak symbol still counts when its version
/// requirement is not itself weak: the loader refuses to start without the node.
fn needs(binaries: &[Binary]) -> Needs {
    let mut out = Needs::new();
    for binary in binaries {
        for need in &binary.info.versions {
            if need.weak || !need.version.starts_with("GLIBC_") || need.version == "GLIBC_PRIVATE" {
                continue;
            }
            let uses = out
                .entry(need.library.clone())
                .or_default()
                .entry(need.version.clone())
                .or_default();
            let path = &binary.file.path;
            if need.symbols.is_empty() {
                uses.insert((String::new(), path.clone()));
            }
            for symbol in &need.symbols {
                uses.insert((symbol.clone(), path.clone()));
            }
        }
    }
    out
}

/// The newest numbered node needed from each library.
fn newest(needs: &Needs) -> BTreeMap<&str, (Version, &str)> {
    needs
        .iter()
        .filter_map(|(library, nodes)| {
            let newest = nodes
                .keys()
                .filter_map(|node| Some((Version::of_node(node)?, node.as_str())))
                .max()?;
            Some((library.as_str(), newest))
        })
        .collect()
}

/// The library with the newest need; of equals, the first by name.
fn leading<'a>(newest: &BTreeMap<&'a str, (Version, &'a str)>) -> Option<&'a str> {
    let top = newest.values().map(|(v, _)| v).max()?;
    newest
        .iter()
        .find(|(_, (v, _))| v == top)
        .map(|(library, _)| *library)
}

fn missing<'a>(needs: &'a Needs, target: &Target) -> Vec<(&'a str, &'a str)> {
    needs
        .iter()
        .flat_map(|(library, nodes)| nodes.keys().map(move |node| (library, node)))
        .filter(|(library, node)| !target.arch.has_node(library, node))
        .map(|(library, node)| (library.as_str(), node.as_str()))
        .collect()
}

/// Whether the package manager would accept the declared floor on this target.
fn installable(floors: &Floors, target: &Target) -> bool {
    let package_ok = match (&floors.package, Version::parse(&target.arch.glibc)) {
        (Some(floor), Some(glibc)) => *floor <= glibc,
        _ => true,
    };
    package_ok
        && floors
            .nodes
            .iter()
            .all(|(library, node)| target.arch.has_node(library, node))
}

/// The targets that accept the package but cannot run it.
fn broken_installs(floors: &Floors, needs: &Needs, targets: &[Target]) -> Vec<String> {
    targets
        .iter()
        .filter(|t| installable(floors, t) && !missing(needs, t).is_empty())
        .map(|t| t.id.to_owned())
        .collect()
}

/// `symbol@NODE (path)` for one node of one library.
fn evidence(needs: &Needs, library: &str, node: &str) -> Vec<String> {
    needs
        .get(library)
        .and_then(|nodes| nodes.get(node))
        .into_iter()
        .flatten()
        .map(|(symbol, path)| format!("{symbol}@{node} from {library} ({path})"))
        .collect()
}

fn symbols(needs: &Needs, library: &str, node: &str) -> String {
    let names: BTreeSet<&str> = needs
        .get(library)
        .and_then(|nodes| nodes.get(node))
        .into_iter()
        .flatten()
        .map(|(symbol, _)| symbol.as_str())
        .filter(|s| !s.is_empty())
        .collect();
    let mut out: Vec<&str> = names.iter().copied().take(3).collect();
    if names.len() > 3 {
        out.push("...");
    }
    if out.is_empty() {
        String::new()
    } else {
        format!(" for {}", out.join(", "))
    }
}

fn on(targets: &[String]) -> String {
    if targets.is_empty() {
        String::new()
    } else {
        format!("; it installs but cannot run on {}", targets.join(", "))
    }
}

/// SL201, SL202 and SL203.
pub(super) fn check_floor(
    package: &Package,
    binaries: &[Binary],
    family: Family,
    wide: bool,
    targets: &[Target],
    outcome: &mut Outcome,
) {
    let needs = needs(binaries);
    let newest = newest(&needs);
    let Some(top_library) = leading(&newest) else {
        return;
    };
    let r = &package.relations;
    let floors = declared::floors(family, wide, &[&r.requires, &r.pre_depends]);
    let broken = broken_installs(&floors, &needs, targets);

    let mut push = |code, library: &str, node: &str, targets: Vec<String>, message: String| {
        let mut finding = Finding::new(code, library, message);
        finding.targets = targets;
        finding.evidence = evidence(&needs, library, node);
        outcome.findings.push(finding);
    };

    if floors.is_empty() {
        let node = newest[top_library].1;
        let message = format!(
            "no glibc floor is declared, but {top_library} {node} is needed{}{}",
            symbols(&needs, top_library, node),
            on(&broken)
        );
        push(Code::SL201, top_library, node, broken.clone(), message);
        return;
    }

    let per_library = floors.per_library();
    let highest = floors.highest();
    for (library, (version, node)) in &newest {
        let covered = floors.package.as_ref().is_some_and(|f| f >= version)
            || per_library.get(library).is_some_and(|f| f >= version);
        if covered {
            continue;
        }
        let uses = symbols(&needs, library, node);
        match &highest {
            // Another library's floor is high enough in number. That only matters if some
            // target accepts the package and lacks a node of this library.
            Some(declared) if declared >= version => {
                let own = needs.get_key_value(*library);
                let own: Needs = own
                    .map(|(l, n)| (l.clone(), n.clone()))
                    .into_iter()
                    .collect();
                let lacking = broken_installs(&floors, &own, targets);
                if !lacking.is_empty() {
                    let message = format!(
                        "{library} {node} is needed{uses}, but the declared floor {declared} \
                         is on another library{}",
                        on(&lacking)
                    );
                    push(Code::SL203, library, node, lacking, message);
                }
            }
            Some(declared) => {
                let message = format!(
                    "the declared glibc floor {declared} is too low: {library} {node} is \
                     needed{uses}{}",
                    on(&broken)
                );
                push(Code::SL202, library, node, broken.clone(), message);
            }
            // Only unnumbered nodes were declared, so there is no floor to compare.
            None => {
                let message = format!(
                    "no numbered glibc floor is declared, but {library} {node} is needed{uses}{}",
                    on(&broken)
                );
                push(Code::SL201, library, node, broken.clone(), message);
            }
        }
    }
}

/// SL204.
pub(super) fn check_targets(binaries: &[Binary], targets: &[Target], outcome: &mut Outcome) {
    let needs = needs(binaries);
    let mut ids = Vec::new();
    // Every node that some target lacks, with those targets.
    let mut lacking: BTreeMap<(&str, &str), Vec<&str>> = BTreeMap::new();
    for target in targets {
        let missing = missing(&needs, target);
        if !missing.is_empty() {
            ids.push(target.id.to_owned());
        }
        for node in missing {
            lacking.entry(node).or_default().push(target.id);
        }
    }
    // The subject is the library of the newest node that is missing somewhere.
    let Some(&(library, node)) = lacking
        .keys()
        .max_by_key(|(library, node)| (Version::of_node(node), std::cmp::Reverse(*library)))
    else {
        return;
    };
    let message = format!(
        "the binaries cannot run on {}; the newest node missing is {library} {node}",
        ids.join(", ")
    );
    let mut finding = Finding::new(Code::SL204, library, message);
    finding.targets = ids;
    finding.evidence = lacking
        .iter()
        .flat_map(|((library, node), targets)| {
            let targets = targets.join(", ");
            evidence(&needs, library, node)
                .into_iter()
                .map(move |e| format!("{e}: missing on {targets}"))
        })
        .collect();
    outcome.findings.push(finding);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elf::{ElfInfo, VersionNeed};
    use crate::model::{ElfFile, Relations};
    use crate::report::Format;
    use crate::tables::ArchTable;

    #[test]
    fn sl203_names_only_a_library_whose_node_a_target_lacks() {
        let need = |library: &str, version: &str| VersionNeed {
            library: library.to_owned(),
            version: version.to_owned(),
            weak: false,
            symbols: Vec::new(),
        };
        let file = ElfFile {
            path: "/usr/bin/x".to_owned(),
            size: 0,
            sha256: String::new(),
            data: Default::default(),
        };
        let mut info = ElfInfo::default();
        info.versions = vec![
            need("ld-linux-x86-64.so.2", "GLIBC_2.3"),
            need("libm.so.6", "GLIBC_2.35"),
        ];
        // As on RHEL 9: libc has the 2.35 node, libm does not, the loader has its own.
        let nodes = [
            ("libc.so.6", "GLIBC_2.35"),
            ("libm.so.6", "GLIBC_2.29"),
            ("ld-linux-x86-64.so.2", "GLIBC_2.3"),
        ];
        let arch = ArchTable {
            glibc: "2.34".to_owned(),
            nodes: nodes
                .map(|(l, n)| (l.to_owned(), BTreeSet::from([n.to_owned()])))
                .into(),
            sonames: Default::default(),
            depends: Default::default(),
            provides: Default::default(),
        };
        let package = Package {
            format: Format::Rpm,
            arch: Some("x86_64".to_owned()),
            compression: "gzip".to_owned(),
            appimage: None,
            relations: Relations {
                requires: vec!["libc.so.6(GLIBC_2.35)(64bit)".to_owned()],
                ..Relations::default()
            },
            files: Vec::new(),
            elf: Vec::new(),
            desktop: Vec::new(),
        };
        let mut outcome = Outcome::default();
        check_floor(
            &package,
            &[Binary { file: &file, info }],
            Family::Rpm,
            true,
            &[Target {
                id: "backport",
                arch: &arch,
            }],
            &mut outcome,
        );
        let found: Vec<(Code, &str)> = outcome
            .findings
            .iter()
            .map(|f| (f.code, f.subject.as_str()))
            .collect();
        assert_eq!(found, [(Code::SL203, "libm.so.6")]);
        assert_eq!(outcome.findings[0].targets, ["backport"]);
    }
}
