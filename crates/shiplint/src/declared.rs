//! Reading declared relations in the package format's own syntax.

use std::collections::{BTreeMap, BTreeSet};

use crate::tables::Family;
use crate::version::Version;

/// What one set of relations asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Declared {
    /// Sonames asked for as rpm capabilities, such as `libm.so.6()(64bit)`.
    pub sonames: BTreeSet<String>,
    /// Package names (or virtual names) asked for.
    pub names: BTreeSet<String>,
}

impl Declared {
    pub fn extend(&mut self, other: &Declared) {
        self.sonames.extend(other.sonames.iter().cloned());
        self.names.extend(other.names.iter().cloned());
    }
}

/// The glibc floor the hard requirements declare.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Floors {
    /// From `glibc >= V` or `libc6 (>= V)`: covers every glibc library.
    pub package: Option<Version>,
    /// From `libm.so.6(GLIBC_V)(64bit)`: covers that library only.
    pub nodes: BTreeSet<(String, String)>,
}

impl Floors {
    pub fn is_empty(&self) -> bool {
        self.package.is_none() && self.nodes.is_empty()
    }

    /// The newest version declared per library by a node capability.
    pub fn per_library(&self) -> BTreeMap<&str, Version> {
        let mut out: BTreeMap<&str, Version> = BTreeMap::new();
        for (library, node) in &self.nodes {
            if let Some(v) = Version::of_node(node) {
                let slot = out.entry(library).or_insert_with(|| v.clone());
                if *slot < v {
                    *slot = v;
                }
            }
        }
        out
    }

    /// The newest version declared anywhere.
    pub fn highest(&self) -> Option<Version> {
        self.per_library()
            .into_values()
            .chain(self.package.clone())
            .max()
    }
}

fn is_soname(name: &str) -> bool {
    (name.starts_with("lib") || name.starts_with("ld"))
        && name.find(".so").is_some_and(|i| {
            name[i + 3..]
                .bytes()
                .all(|b| b == b'.' || b.is_ascii_digit())
        })
}

/// An rpm capability that names a soname: `libx.so.1()(64bit)`, `libc.so.6(GLIBC_2.34)(64bit)`,
/// and the 32-bit forms without `(64bit)`. Returns the soname, the version node and whether it
/// is a 64-bit capability.
fn capability(name: &str) -> Option<(&str, Option<&str>, bool)> {
    let (name, wide) = match name.strip_suffix("(64bit)") {
        Some(rest) => (rest, true),
        None => (name, false),
    };
    let (soname, node) = match name.split_once('(') {
        Some((soname, rest)) => (soname, Some(rest.strip_suffix(')')?)),
        None => (name, None),
    };
    is_soname(soname).then_some((soname, node.filter(|n| !n.is_empty()), wide))
}

/// The operands of a boolean dependency that can count, as separate dependencies.
///
/// Any alternative of `or` counts, and every part of `and` and `with`. A dependency under
/// `if` or `unless` is not always there, so none of it counts. With `firm`, none of an `or`
/// counts either.
fn boolean_operands<'a>(dep: &'a str, out: &mut Vec<&'a str>, depth: usize, firm: bool) {
    let Some(inner) = dep.strip_prefix('(').and_then(|d| d.strip_suffix(')')) else {
        out.push(dep);
        return;
    };
    if depth > 8 {
        return;
    }
    let Some((alternative, operands)) = split_boolean(inner) else {
        return;
    };
    if firm && alternative {
        return;
    }
    for operand in operands {
        boolean_operands(operand, out, depth + 1, firm);
    }
}

/// One level of a boolean dependency, without its outer parentheses: whether it is an `or`,
/// and the operands that can count. `None` under `if` or `unless`.
fn split_boolean(inner: &str) -> Option<(bool, Vec<&str>)> {
    // Split at spaces outside parentheses.
    let (mut level, mut from) = (0usize, 0);
    let mut words = Vec::new();
    for (i, c) in inner.char_indices() {
        match c {
            '(' => level += 1,
            ')' => level = level.saturating_sub(1),
            ' ' if level == 0 => {
                words.push(&inner[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    words.push(&inner[from..]);
    if words.iter().any(|w| matches!(*w, "if" | "unless")) {
        return None;
    }
    let alternative = words.contains(&"or");
    let mut operands = Vec::new();
    let mut skip = false;
    for word in words {
        match word {
            "or" | "and" | "with" => skip = false,
            "without" => break,
            // The version after an operator is not an operand.
            "<" | "<=" | "=" | ">=" | ">" => skip = true,
            "" => {}
            _ if skip => skip = false,
            _ => operands.push(word),
        }
    }
    Some((alternative, operands))
}

/// The sonames an rpm's relations declare and have no use for, where `named` says whether the
/// package names a soname. A branch of an `or` that names none of them is excused when another
/// branch of it names one. A soname declared more than once is returned if any of its
/// declarations is without a use.
pub fn unused_sonames(
    wide: bool,
    relations: &[&[String]],
    named: impl Fn(&str) -> bool,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for dep in relations.iter().flat_map(|list| list.iter()) {
        unused_in(dep, wide, &named, &mut out, 0);
    }
    out
}

fn unused_in(
    dep: &str,
    wide: bool,
    named: &dyn Fn(&str) -> bool,
    out: &mut BTreeSet<String>,
    depth: usize,
) {
    let Some(inner) = dep.strip_prefix('(').and_then(|d| d.strip_suffix(')')) else {
        out.extend(sonames_of(dep, wide).into_iter().filter(|s| !named(s)));
        return;
    };
    if depth > 8 {
        return;
    }
    let Some((alternative, mut operands)) = split_boolean(inner) else {
        return;
    };
    let used = |operand: &&str| sonames_of(operand, wide).iter().any(|s| named(s));
    if alternative && operands.iter().any(used) {
        operands.retain(used);
    }
    for operand in operands {
        unused_in(operand, wide, named, out, depth + 1);
    }
}

/// The sonames one rpm dependency, plain or boolean, can ask for.
fn sonames_of(dep: &str, wide: bool) -> BTreeSet<String> {
    read(Family::Rpm, wide, &[&[dep.to_owned()]]).sonames
}

/// Read a list of relations. `wide` says whether the package's architecture is 64-bit, where
/// only `(64bit)` capabilities count.
pub fn read(family: Family, wide: bool, relations: &[&[String]]) -> Declared {
    select(family, wide, relations, false)
}

/// Like [`read`], without the branches of an alternative: what is installed for certain.
pub fn read_firm(family: Family, wide: bool, relations: &[&[String]]) -> Declared {
    select(family, wide, relations, true)
}

fn select(family: Family, wide: bool, relations: &[&[String]], firm: bool) -> Declared {
    let mut out = Declared::default();
    for dep in relations.iter().flat_map(|list| list.iter()) {
        match family {
            Family::Rpm => {
                let mut operands = Vec::new();
                boolean_operands(dep, &mut operands, 0, firm);
                for operand in operands {
                    let name = operand.split_whitespace().next().unwrap_or_default();
                    match capability(name) {
                        Some((soname, _, bits)) => {
                            if bits == wide {
                                out.sonames.insert(soname.to_owned());
                            }
                        }
                        None => {
                            out.names.insert(name.to_owned());
                        }
                    }
                }
            }
            Family::Deb => {
                if firm && dep.contains('|') {
                    continue;
                }
                for alternative in dep.split('|') {
                    if let Some(name) = deb_name(alternative) {
                        out.names.insert(name.to_owned());
                    }
                }
            }
        }
    }
    out
}

fn deb_name(alternative: &str) -> Option<&str> {
    alternative
        .trim()
        .split([' ', '(', '[', ':'])
        .next()
        .filter(|s| !s.is_empty())
}

/// The glibc floor in the hard requirements.
pub fn floors(family: Family, wide: bool, relations: &[&[String]]) -> Floors {
    let mut out = Floors::default();
    let mut package = |version: Option<Version>| {
        if version > out.package {
            out.package = version;
        }
    };
    for dep in relations.iter().flat_map(|list| list.iter()) {
        match family {
            Family::Rpm => {
                let mut words = dep.split_whitespace();
                let name = words.next().unwrap_or_default();
                if name == "glibc" {
                    if matches!(words.next(), Some(">=" | ">" | "=")) {
                        package(words.next().and_then(Version::parse));
                    }
                } else if let Some((soname, Some(node), bits)) = capability(name)
                    && bits == wide
                    && node.starts_with("GLIBC_")
                {
                    out.nodes.insert((soname.to_owned(), node.to_owned()));
                }
            }
            Family::Deb => {
                // An alternative to libc6 would make the floor optional.
                if dep.contains('|') || deb_name(dep) != Some("libc6") {
                    continue;
                }
                let constraint = dep
                    .split_once('(')
                    .and_then(|(_, rest)| rest.split_once(')'))
                    .map(|(inside, _)| inside.trim());
                if let Some(c) = constraint {
                    let version = [">=", ">>", "="]
                        .iter()
                        .find_map(|op| c.strip_prefix(op))
                        .and_then(|v| Version::parse(v.trim()));
                    package(version);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn set(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn rpm_relations_split_into_sonames_and_names() {
        let deps = strings(&[
            "glibc >= 2.35",
            "libc.so.6(GLIBC_2.34)(64bit)",
            "libm.so.6()(64bit)",
            "ld-linux-x86-64.so.2()(64bit)",
            "libold.so.1",
            "(vulkan-loader or libglvnd-egl)",
            "(libvulkan.so.1()(64bit) or libEGL.so.1()(64bit))",
            "(pkg-a >= 1.2 and (pkg-b or pkg-c))",
            "(extra if base)",
            "(kept without dropped)",
        ]);
        let d = read(Family::Rpm, true, &[&deps]);
        assert_eq!(
            d.sonames,
            set(&[
                "ld-linux-x86-64.so.2",
                "libEGL.so.1",
                "libc.so.6",
                "libm.so.6",
                "libvulkan.so.1",
            ])
        );
        assert_eq!(
            d.names,
            set(&[
                "glibc",
                "kept",
                "libglvnd-egl",
                "pkg-a",
                "pkg-b",
                "pkg-c",
                "vulkan-loader",
            ])
        );
        // On a 32-bit package the bare form is the one that counts.
        let d = read(Family::Rpm, false, &[&deps]);
        assert_eq!(d.sonames, set(&["libold.so.1"]));
    }

    #[test]
    fn deb_relations_give_every_alternative() {
        let deps = strings(&[
            "libc6 (>= 2.35)",
            "libvulkan1 | libegl1",
            "libx11-6:amd64 [amd64]",
        ]);
        let d = read(Family::Deb, true, &[&deps]);
        assert_eq!(
            d.names,
            set(&["libc6", "libegl1", "libvulkan1", "libx11-6"])
        );
        assert!(d.sonames.is_empty());
    }

    #[test]
    fn a_branch_of_an_alternative_is_not_firm() {
        let rpm = strings(&[
            "plain",
            "(either or other)",
            "(kept and (left or right))",
            "libm.so.6()(64bit)",
        ]);
        let d = read_firm(Family::Rpm, true, &[&rpm]);
        assert_eq!(d.names, set(&["kept", "plain"]));
        assert_eq!(d.sonames, set(&["libm.so.6"]));
        let deb = strings(&["libc6 (>= 2.35)", "libvulkan1 | libegl1"]);
        let d = read_firm(Family::Deb, true, &[&deb]);
        assert_eq!(d.names, set(&["libc6"]));
    }

    fn unused(deps: &[&str], named: &[&str]) -> BTreeSet<String> {
        unused_sonames(true, &[&strings(deps)], |s| named.contains(&s))
    }

    #[test]
    fn one_named_branch_of_an_alternative_excuses_the_others() {
        let deps = ["(liba.so.1()(64bit) or libb.so.1()(64bit) or libc.so.6()(64bit))"];
        assert_eq!(unused(&deps, &["libb.so.1"]), set(&[]));
        assert_eq!(unused(&deps, &["liba.so.1", "libc.so.6"]), set(&[]));
        assert_eq!(
            unused(&deps, &[]),
            set(&["liba.so.1", "libb.so.1", "libc.so.6"])
        );
        // A package name as a branch names no soname.
        let deps = ["(some-loader or liba.so.1()(64bit))"];
        assert_eq!(unused(&deps, &[]), set(&["liba.so.1"]));
    }

    #[test]
    fn an_alternative_excuses_other_branches_only() {
        let deps = ["((liba.so.1()(64bit) and libb.so.1()(64bit)) or libc.so.6()(64bit))"];
        assert_eq!(unused(&deps, &["libc.so.6"]), set(&[]));
        // The rest of the named branch is still asked about.
        assert_eq!(unused(&deps, &["liba.so.1"]), set(&["libb.so.1"]));
        // An alternative inside a conjunction excuses nothing outside itself.
        let deps = ["(libx.so.1()(64bit) and (liba.so.1()(64bit) or libb.so.1()(64bit)))"];
        assert_eq!(unused(&deps, &["liba.so.1"]), set(&["libx.so.1"]));
        // Nor does it excuse a declaration of its own outside it.
        let deps = [
            "libb.so.1()(64bit)",
            "(liba.so.1()(64bit) or libb.so.1()(64bit))",
        ];
        assert_eq!(unused(&deps, &["liba.so.1"]), set(&["libb.so.1"]));
    }

    #[test]
    fn floors_come_from_the_package_or_a_node() {
        let rpm = strings(&[
            "glibc >= 2.34",
            "glibc",
            "libc.so.6(GLIBC_2.35)(64bit)",
            "libc.so.6(GLIBC_2.2.5)(64bit)",
            "libm.so.6()(64bit)",
        ]);
        let f = floors(Family::Rpm, true, &[&rpm]);
        assert_eq!(f.package, Version::parse("2.34"));
        assert_eq!(
            f.per_library().into_iter().collect::<Vec<_>>(),
            [("libc.so.6", Version::parse("2.35").unwrap())]
        );
        assert_eq!(f.highest(), Version::parse("2.35"));

        let deb = floors(Family::Deb, true, &[&strings(&["libc6 (>= 2.35)"])]);
        assert_eq!(deb.package, Version::parse("2.35"));
        for none in ["libc6", "libc6 (<< 3)", "libc6 (>= 2.35) | musl"] {
            assert!(floors(Family::Deb, true, &[&strings(&[none])]).is_empty());
        }
    }
}
