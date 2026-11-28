//! SL103, SL104 and SL105: libraries against declared relations.

use std::collections::{BTreeMap, BTreeSet};

use super::{Binary, Outcome, Target, paths};
use crate::config::Config;
use crate::declared::{self, Declared};
use crate::elf::Priority;
use crate::finding::{Code, Finding, Severity};
use crate::model::Package;
use crate::tables::Family;

/// The dynamic loader is part of glibc and is installed with `libc.so.6`.
fn is_loader(soname: &str) -> bool {
    (soname.starts_with("ld-") || soname.starts_with("ld64.")) && soname.contains(".so")
}

/// Libraries that come from a GPU driver, not from a dependency (rule 7). Vulkan ICDs are
/// `libvulkan_<driver>.so`; the loader, `libvulkan.so.1`, is not one.
fn is_driver(soname: &str) -> bool {
    [
        "libcuda.so",
        "libnvcuvid.so",
        "libnvidia-",
        "libGLX_nvidia.so",
        "libEGL_nvidia.so",
        "libvulkan_",
    ]
    .iter()
    .any(|prefix| soname.starts_with(prefix))
}

/// `libfoo.so.1` and `libfoo.so` both have the stem `libfoo.so`.
fn stem(soname: &str) -> &str {
    soname.find(".so").map_or(soname, |i| &soname[..i + 3])
}

struct Context<'a> {
    family: Family,
    targets: &'a [Target<'a>],
    /// The hard requirements outside any alternative: only their dependencies are followed.
    firm: Declared,
}

/// Where a soname is not covered.
struct Gap {
    targets: Vec<String>,
    /// No table has looked the soname up.
    unknown: bool,
}

impl Context<'_> {
    /// The targets where `declared` does not bring in `soname`, or `None` if it is covered
    /// everywhere. With `through_dependencies`, what the hard requirements pull in counts too
    /// (rule 6).
    fn gap(&self, soname: &str, declared: &Declared, through_dependencies: bool) -> Option<Gap> {
        let unversioned = soname == stem(soname);
        let direct = declared.sonames.contains(soname)
            || (unversioned && declared.sonames.iter().any(|s| stem(s) == soname));
        if direct {
            return None;
        }
        // For an unversioned name, any version of the library will do.
        let providers = |target: &Target| -> Option<Vec<String>> {
            let sonames = &target.arch.sonames;
            if !unversioned {
                return sonames.get(soname).cloned();
            }
            let mut found = None;
            for (_, packages) in sonames.iter().filter(|(n, _)| stem(n) == soname) {
                found.get_or_insert_with(Vec::new).extend(packages.clone());
            }
            found
        };
        let unknown = self.targets.iter().all(|t| providers(t).is_none());
        let mut targets = Vec::new();
        for target in self.targets {
            let Some(packages) = providers(target) else {
                // A deb can only be covered by the providing package, so without one the
                // question is open. It is asked only if no table can answer it.
                if self.family == Family::Rpm || unknown {
                    targets.push(target.id.to_owned());
                }
                continue;
            };
            let covered = if through_dependencies {
                let with_providers = |declared: &Declared| {
                    let mut names = declared.names.clone();
                    for soname in &declared.sonames {
                        if let Some(p) = target.arch.sonames.get(soname) {
                            names.extend(p.iter().cloned());
                        }
                    }
                    names
                };
                let named = with_providers(declared);
                let installed = target.arch.closure(&with_providers(&self.firm));
                packages.iter().any(|p| {
                    target.arch.satisfies_any(p, &named) || target.arch.satisfies_any(p, &installed)
                })
            } else {
                packages
                    .iter()
                    .any(|p| target.arch.satisfies_any(p, &declared.names))
            };
            if !covered {
                targets.push(target.id.to_owned());
            }
        }
        (!targets.is_empty()).then_some(Gap { targets, unknown })
    }

    /// A finding for a gap. `None` severity keeps the code's default.
    fn finding(
        &self,
        code: Code,
        soname: &str,
        what: &str,
        gap: Gap,
        severity: Option<Severity>,
    ) -> Finding {
        let mut severity = severity.unwrap_or(code.default_severity());
        let mut message = format!("{soname} {what}");
        if is_driver(soname) {
            severity = Severity::Info;
            message.push_str("; it comes from a GPU driver");
        } else if gap.unknown && self.family == Family::Deb {
            severity = Severity::Info;
            message.push_str("; no distro table says which package provides it");
        }
        message.push_str(&format!(" (not covered on {})", gap.targets.join(", ")));
        let mut finding = Finding::new(code, soname, message);
        finding.severity = severity;
        finding.targets = gap.targets;
        finding
    }
}

/// A library some binary asks for, and the paths of those binaries.
type Wanted = BTreeMap<String, BTreeSet<String>>;

fn add(wanted: &mut Wanted, soname: &str, path: &str) {
    wanted
        .entry(soname.to_owned())
        .or_default()
        .insert(path.to_owned());
}

pub(super) fn check(
    package: &Package,
    binaries: &[Binary],
    family: Family,
    wide: bool,
    targets: &[Target],
    config: &Config,
    outcome: &mut Outcome,
) {
    let r = &package.relations;
    let firm = declared::read_firm(family, wide, &[&r.requires, &r.pre_depends]);
    let context = Context {
        family,
        targets,
        firm,
    };
    let hard = declared::read(family, wide, &[&r.requires, &r.pre_depends]);
    let mut weak = hard.clone();
    weak.extend(&declared::read(family, wide, &[&r.recommends]));
    let mut suggested = weak.clone();
    suggested.extend(&declared::read(family, wide, &[&r.suggests]));

    // Libraries the package ships itself.
    let mut bundled: BTreeSet<&str> = package
        .files
        .iter()
        .filter_map(|f| f.path.rsplit('/').next())
        .collect();
    bundled.extend(binaries.iter().filter_map(|b| b.info.soname.as_deref()));
    let bundled_stems: BTreeSet<&str> = bundled.iter().map(|b| stem(b)).collect();
    let is_bundled = |soname: &str| {
        bundled.contains(soname) || (soname == stem(soname) && bundled_stems.contains(soname))
    };

    // SL103: DT_NEEDED, and the `required` entries of dlopen notes (rule 0).
    let mut needed = Wanted::new();
    // The other note entries, keyed by their preferred soname.
    let mut noted: BTreeMap<String, (Priority, Vec<String>, BTreeSet<String>)> = BTreeMap::new();
    // Every soname a note or DT_NEEDED already answers for (rules 0 and 5).
    let mut listed: BTreeSet<&str> = BTreeSet::new();
    for binary in binaries {
        let path = &binary.file.path;
        for soname in &binary.info.needed {
            listed.insert(soname);
            add(&mut needed, soname, path);
        }
        for note in &binary.info.notes {
            listed.extend(note.soname.iter().map(String::as_str));
            // Any one alternative is enough, so a declared or bundled one settles it.
            let declared_for = match note.priority {
                Priority::Required => &hard,
                Priority::Recommended => &weak,
                Priority::Suggested => &suggested,
            };
            if note.soname.iter().any(|s| {
                is_bundled(s)
                    || is_loader(s)
                    || context
                        .gap(s, declared_for, note.priority != Priority::Required)
                        .is_none()
            }) {
                continue;
            }
            let entry = noted
                .entry(note.soname[0].clone())
                .or_insert_with(|| (note.priority, note.soname.clone(), BTreeSet::new()));
            entry.0 = entry.0.min(note.priority);
            entry.2.insert(path.clone());
        }
    }

    for (soname, files) in &needed {
        if is_bundled(soname) || is_loader(soname) {
            continue;
        }
        if let Some(gap) = context.gap(soname, &hard, false) {
            let what = format!("is needed by {}", paths(files.iter().map(String::as_str)));
            let mut finding = context.finding(Code::SL103, soname, &what, gap, None);
            finding.evidence = files.iter().map(|f| format!("DT_NEEDED in {f}")).collect();
            outcome.findings.push(finding);
        }
    }

    let level = |severity: Severity| match config.dlopen.level {
        Some(level) if severity == Severity::Warning => level,
        _ => severity,
    };
    let mut dlopened: Vec<Finding> = Vec::new();

    for (soname, (priority, alternatives, files)) in &noted {
        if needed.contains_key(soname) {
            continue;
        }
        let (code, declared_for) = match priority {
            Priority::Required => (Code::SL103, &hard),
            Priority::Recommended => (Code::SL104, &weak),
            Priority::Suggested => (Code::SL104, &suggested),
        };
        let Some(gap) = context.gap(soname, declared_for, *priority != Priority::Required) else {
            continue;
        };
        let (word, severity) = match priority {
            Priority::Required => ("required", None),
            Priority::Recommended => ("recommended", Some(level(Severity::Warning))),
            Priority::Suggested => ("suggested", Some(Severity::Info)),
        };
        let what = format!(
            "is a {word} dlopen note of {}",
            paths(files.iter().map(String::as_str))
        );
        let mut finding = context.finding(code, soname, &what, gap, severity);
        finding.evidence = files
            .iter()
            .map(|f| format!("dlopen note ({word}: {}) in {f}", alternatives.join(", ")))
            .collect();
        if code == Code::SL104 {
            dlopened.push(finding);
        } else {
            outcome.findings.push(finding);
        }
    }

    // SL104 from strings: only binaries that import dlopen (rule 1).
    let mut found = Wanted::new();
    for binary in binaries.iter().filter(|b| b.info.imports_dlopen) {
        for soname in &binary.info.candidates {
            add(&mut found, soname, &binary.file.path);
        }
    }
    // Rule 4 looks at every name seen, before any is dropped.
    let versioned: BTreeSet<&str> = found
        .keys()
        .map(String::as_str)
        .chain(listed.iter().copied())
        .filter(|s| *s != stem(s))
        .map(stem)
        .collect();
    for (soname, files) in &found {
        let unversioned = soname == stem(soname);
        if (unversioned && versioned.contains(soname.as_str()))
            || listed.contains(soname.as_str())
            || is_bundled(soname)
            || is_loader(soname)
        {
            continue;
        }
        let Some(gap) = context.gap(soname, &weak, true) else {
            continue;
        };
        let (what, severity) = if unversioned {
            ("is named only without a version", Severity::Info)
        } else {
            ("is loaded at runtime", level(Severity::Warning))
        };
        let what = format!("{what} by {}", paths(files.iter().map(String::as_str)));
        let mut finding = context.finding(Code::SL104, soname, &what, gap, Some(severity));
        finding.evidence = files.iter().map(|f| format!("string in {f}")).collect();
        dlopened.push(finding);
    }

    for finding in dlopened {
        match config.waiver(&finding.subject) {
            Some(w) => outcome.notes.push(format!(
                "waived: SL104 {}: {}",
                finding.subject,
                w.reason.trim()
            )),
            None => outcome.findings.push(finding),
        }
    }

    // SL105: only rpm declares sonames.
    if family != Family::Rpm {
        return;
    }
    let named: BTreeSet<&str> = suggested
        .sonames
        .iter()
        .map(String::as_str)
        .filter(|soname| {
            binaries.iter().any(|b| {
                b.info.needed.iter().any(|n| n == soname)
                    || b.info
                        .notes
                        .iter()
                        .any(|n| n.soname.iter().any(|s| s == soname))
                    || b.info.mentions(&b.file.data, soname)
            })
        })
        .collect();
    let relations: [&[String]; 4] = [&r.requires, &r.pre_depends, &r.recommends, &r.suggests];
    for soname in declared::unused_sonames(wide, &relations, |s| named.contains(s)) {
        outcome.findings.push(Finding::new(
            Code::SL105,
            &soname,
            format!("{soname} is declared, but no binary in the package names it"),
        ));
    }
}
