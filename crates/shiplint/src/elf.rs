//! What the checks read from one ELF file: `DT_NEEDED`, the glibc version nodes it asks for,
//! `.note.dlopen` notes and the strings in its read-only data (PLAN § 3.3).
//!
//! The input is untrusted. Nothing is executed or loaded; the file is only parsed.

use std::collections::{BTreeMap, BTreeSet};

use object::Endianness;
use object::elf;
use object::read::elf::{Dyn as _, FileHeader, SectionHeader as _, Sym as _};
use serde::Deserialize;

/// Note type of a dlopen note, owner `FDO` (UAPI.12).
const NT_FDO_DLOPEN_METADATA: u32 = 0x407c_0c0a;
const MAX_NOTE: usize = 64 << 10;
const MAX_NOTE_ENTRIES: usize = 1024;
const MAX_NEEDED: usize = 4096;
const MAX_VERSIONS: usize = 4096;
/// Longest library name that is matched in read-only data.
const MAX_NAME: usize = 128;
/// Most distinct library names kept from one file.
const MAX_CANDIDATES: usize = 4096;

/// The sections that are searched for library names. Never `.dynstr`, `.symtab` or `.strtab`,
/// which hold symbol names.
const SCANNED: [&[u8]; 2] = [b".rodata", b".data.rel.ro"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    Required,
    /// What a parser assumes when a note gives no priority.
    #[default]
    Recommended,
    Suggested,
}

/// One entry of a dlopen note.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DlopenNote {
    /// Alternative sonames, the most preferred first.
    pub soname: Vec<String>,
    #[serde(default)]
    pub priority: Priority,
}

/// A symbol version the file requires from a library, from `.gnu.version_r`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionNeed {
    pub library: String,
    pub version: String,
    /// `VER_FLG_WEAK`: the loader starts the program without it.
    pub weak: bool,
    /// The imported symbols bound to this version, sorted.
    pub symbols: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ElfInfo {
    /// Architecture name as rpm spells it, when it is one the tables can hold.
    pub arch: Option<&'static str>,
    pub needed: Vec<String>,
    pub soname: Option<String>,
    pub versions: Vec<VersionNeed>,
    /// Whether `dlopen` is an imported symbol.
    pub imports_dlopen: bool,
    pub notes: Vec<DlopenNote>,
    /// Library-name shaped strings found in `.rodata` and `.data.rel.ro`.
    pub candidates: BTreeSet<String>,
    /// The contents of those sections, as ranges into the file.
    scanned: Vec<(usize, usize)>,
}

impl ElfInfo {
    /// Whether the exact bytes of `soname`, or its unversioned name, appear in read-only data.
    /// Unlike the candidate scan this does not have to decide where a name starts: it only
    /// ever stops a declared library from being reported as unused.
    pub fn mentions(&self, data: &[u8], soname: &str) -> bool {
        let stem = soname.find(".so").map(|i| &soname[..i + 3]);
        self.scanned.iter().any(|&(start, end)| {
            let section = &data[start..end];
            contains_name(section, soname.as_bytes())
                || stem.is_some_and(|s| contains_name(section, s.as_bytes()))
        })
    }
}

/// `needle` occurs and no further version number follows it.
fn contains_name(haystack: &[u8], needle: &[u8]) -> bool {
    let mut from = 0;
    while let Some(at) = find(&haystack[from..], needle) {
        let end = from + at + needle.len();
        let more = match haystack.get(end) {
            Some(b'.') => haystack.get(end + 1).is_some_and(u8::is_ascii_digit),
            Some(c) => c.is_ascii_digit() && needle.last().is_some_and(u8::is_ascii_digit),
            None => false,
        };
        if !more {
            return true;
        }
        from += at + 1;
    }
    false
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    let first = *needle.first()?;
    let mut from = 0;
    loop {
        let at = from + haystack[from..].iter().position(|&b| b == first)?;
        if haystack[at..].starts_with(needle) {
            return Some(at);
        }
        from = at + 1;
    }
}

fn word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// If a library name can be read from the `lib` at `start`, where it begins and ends.
///
/// The shape is `lib<name>.so<.N...>`. There is no boundary on the left: Rust literals are not
/// NUL-terminated, so a name often follows another word directly. On the right, a versioned
/// name ends with its last number, whatever follows. An unversioned name must not run on into
/// more of a word. The name begins at `start` or at a later `lib` (see [`name_start`]).
fn match_name(data: &[u8], start: usize) -> Option<(usize, usize)> {
    if !data[start..].starts_with(b"lib") {
        return None;
    }
    let at = |i: usize| data.get(i).copied().unwrap_or(0);
    let mut i = start + 3;
    while i - start <= MAX_NAME {
        if i > start + 3 && data[i..].starts_with(b".so") {
            let mut end = i + 3;
            let mut versioned = false;
            while at(end) == b'.' && at(end + 1).is_ascii_digit() {
                end += 2;
                while at(end).is_ascii_digit() && end - start <= MAX_NAME {
                    end += 1;
                }
                versioned = true;
                if end - start > MAX_NAME {
                    return None;
                }
            }
            let runs_on = word(at(end))
                || matches!(at(end), b'-' | b'+')
                || (at(end) == b'.' && word(at(end + 1)));
            if versioned || !runs_on {
                return Some((start + name_start(&data[start..i]), end));
            }
        }
        let c = at(i);
        // A dot belongs to the name only in a version such as `libglib-2.0`.
        if word(c) || matches!(c, b'-' | b'+') || (c == b'.' && at(i + 1).is_ascii_digit()) {
            i += 1;
        } else {
            return None;
        }
    }
    None
}

/// Where the name starts in `name`, which begins with `lib` and stops before `.so`.
///
/// A literal that holds `lib` can sit right before a name, as in `libloadinglibEGL`. So a
/// later `lib` starts the name over when a letter follows it, unless it is part of a word of
/// the name itself: after `-`, `_` or `+` (`libfoo-library`), or as `glib` at the start of a
/// word (`libglibmm`, `libfoo-glibc`).
fn name_start(name: &[u8]) -> usize {
    let separator = |c: u8| matches!(c, b'-' | b'_' | b'+');
    (3..name.len().saturating_sub(3))
        .rev()
        .find(|&i| {
            let glib = name[i - 1] == b'g' && (i == 4 || separator(name[i - 2]));
            name[i..].starts_with(b"lib")
                && name[i + 3].is_ascii_alphabetic()
                && !separator(name[i - 1])
                && !glib
        })
        .unwrap_or(0)
}

/// Every library name in a block of read-only data.
fn scan(data: &[u8], out: &mut BTreeSet<String>) -> Result<(), String> {
    let mut i = 0;
    while let Some(at) = find(&data[i..], b"lib") {
        let start = i + at;
        match match_name(data, start) {
            Some((begin, end)) => {
                out.insert(String::from_utf8_lossy(&data[begin..end]).into_owned());
                if out.len() > MAX_CANDIDATES {
                    return Err("too many library names in the read-only data".to_owned());
                }
                i = end;
            }
            None => i = start + 1,
        }
    }
    Ok(())
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The entries of one dlopen note's payload, a NUL-terminated JSON array.
fn dlopen_notes(desc: &[u8]) -> Result<Vec<DlopenNote>, String> {
    if desc.len() > MAX_NOTE {
        return Err("a dlopen note is too large".to_owned());
    }
    let json = desc.split(|&b| b == 0).next().unwrap_or_default();
    let notes: Vec<DlopenNote> =
        serde_json::from_slice(json).map_err(|e| format!("a dlopen note is not valid: {e}"))?;
    if notes.iter().any(|n| n.soname.is_empty()) {
        return Err("a dlopen note names no soname".to_owned());
    }
    Ok(notes)
}

/// Parse an executable or shared object. `Ok(None)` for other ELF types, such as an object
/// file, which has nothing the loader would resolve.
pub fn parse(data: &[u8]) -> Result<Option<ElfInfo>, String> {
    match data.get(4) {
        Some(1) => parse_class::<elf::FileHeader32<Endianness>>(data),
        Some(2) => parse_class::<elf::FileHeader64<Endianness>>(data),
        _ => Err("not an ELF file".to_owned()),
    }
}

fn parse_class<E: FileHeader<Endian = Endianness>>(data: &[u8]) -> Result<Option<ElfInfo>, String> {
    let bad = |e: object::read::Error| format!("malformed ELF: {e}");
    let header = E::parse(data).map_err(bad)?;
    let endian = header.endian().map_err(bad)?;
    let kind = header.e_type(endian);
    if kind != elf::ET_EXEC && kind != elf::ET_DYN {
        return Ok(None);
    }
    let wide = data[4] == 2;
    let mut info = ElfInfo {
        arch: match header.e_machine(endian) {
            elf::EM_386 => Some("i686"),
            elf::EM_ARM => Some("armv7hl"),
            elf::EM_X86_64 => Some("x86_64"),
            elf::EM_AARCH64 => Some("aarch64"),
            elf::EM_RISCV if wide => Some("riscv64"),
            _ => None,
        },
        ..ElfInfo::default()
    };
    let sections = header.sections(endian, data).map_err(bad)?;
    if sections.is_empty() {
        return Err("no section headers".to_owned());
    }

    if let Some((entries, link)) = sections.dynamic(endian, data).map_err(bad)? {
        let strings = sections.strings(endian, data, link).map_err(bad)?;
        for entry in entries {
            let tag = entry.d_tag(endian);
            if tag == elf::DT_NULL {
                break;
            }
            if tag != elf::DT_NEEDED && tag != elf::DT_SONAME {
                continue;
            }
            let value: u64 = entry.d_val(endian).into();
            let name = u32::try_from(value)
                .ok()
                .and_then(|v| strings.get(v).ok())
                .ok_or("malformed ELF: bad string in the dynamic section")?;
            if tag == elf::DT_SONAME {
                info.soname = Some(text(name));
            } else {
                if info.needed.len() == MAX_NEEDED {
                    return Err("too many DT_NEEDED entries".to_owned());
                }
                info.needed.push(text(name));
            }
        }
    }

    // Version index -> position in `info.versions`.
    let mut by_index: BTreeMap<u16, usize> = BTreeMap::new();
    if let Some((mut needs, link)) = sections.gnu_verneed(endian, data).map_err(bad)? {
        let strings = sections.strings(endian, data, link).map_err(bad)?;
        while let Some((need, mut auxes)) = needs.next().map_err(bad)? {
            let library = text(need.file(endian, strings).map_err(bad)?);
            while let Some(aux) = auxes.next().map_err(bad)? {
                if info.versions.len() == MAX_VERSIONS {
                    return Err("too many version requirements".to_owned());
                }
                by_index.insert(aux.vna_other.get(endian).0 & 0x7fff, info.versions.len());
                info.versions.push(VersionNeed {
                    library: library.clone(),
                    version: text(aux.name(endian, strings).map_err(bad)?),
                    weak: aux.vna_flags.get(endian).0 & elf::VER_FLG_WEAK.0 != 0,
                    symbols: Vec::new(),
                });
            }
        }
    }

    let symbols = sections
        .symbols(endian, data, elf::SHT_DYNSYM)
        .map_err(bad)?;
    let versyms = sections.gnu_versym(endian, data).map_err(bad)?;
    let mut bound: Vec<BTreeSet<String>> = vec![BTreeSet::new(); info.versions.len()];
    for (index, symbol) in symbols.enumerate() {
        if !symbol.is_undefined(endian) {
            continue;
        }
        let Ok(name) = symbol.name(endian, symbols.strings()) else {
            continue;
        };
        if name == b"dlopen" {
            info.imports_dlopen = true;
        }
        let version = versyms
            .and_then(|(v, _)| v.get(index.0))
            .and_then(|v| by_index.get(&(v.0.get(endian).0 & 0x7fff)));
        if let Some(&i) = version {
            bound[i].insert(text(name));
        }
    }
    for (need, symbols) in info.versions.iter_mut().zip(bound) {
        need.symbols = symbols.into_iter().collect();
    }

    for section in sections.iter() {
        if let Some(mut notes) = section.notes(endian, data).map_err(bad)? {
            while let Some(note) = notes.next().map_err(bad)? {
                if note.name() == b"FDO" && note.n_type(endian).0 == NT_FDO_DLOPEN_METADATA {
                    info.notes.extend(dlopen_notes(note.desc())?);
                    if info.notes.len() > MAX_NOTE_ENTRIES {
                        return Err("too many dlopen note entries".to_owned());
                    }
                }
            }
        }
        let name = sections.section_name(endian, section).map_err(bad)?;
        if SCANNED.contains(&name)
            && section.sh_type(endian) != elf::SHT_NOBITS
            && let Some((offset, size)) = section.file_range(endian)
        {
            let range = usize::try_from(offset)
                .ok()
                .zip(usize::try_from(size).ok())
                .and_then(|(start, size)| Some((start, start.checked_add(size)?)))
                .filter(|&(_, end)| end <= data.len())
                .ok_or("malformed ELF: a section lies outside the file")?;
            scan(&data[range.0..range.1], &mut info.candidates)?;
            info.scanned.push(range);
        }
    }
    Ok(Some(info))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(data: &[u8]) -> Vec<String> {
        let mut out = BTreeSet::new();
        scan(data, &mut out).unwrap();
        out.into_iter().collect()
    }

    #[test]
    fn names_have_the_library_shape() {
        assert_eq!(names(b"libX11.so.6"), ["libX11.so.6"]);
        assert_eq!(names(b"\0libgtk-3.so.0\0"), ["libgtk-3.so.0"]);
        assert_eq!(names(b" libglib-2.0.so.0"), ["libglib-2.0.so.0"]);
        assert_eq!(names(b"/libstdc++.so.6"), ["libstdc++.so.6"]);
        assert_eq!(names(b"(libfoo.so.1.2.3)"), ["libfoo.so.1.2.3"]);
        assert_eq!(names(b"cannot load libfoo.so."), ["libfoo.so"]);
        for no in [
            &b"XRandR geometryXRandR"[..],
            b"lib.so.1",
            b"libfoo",
            b"libfoo.software",
            b"libfoo.so_x",
            b"libfoo.so.conf",
            b"libfoo bar.so",
        ] {
            assert_eq!(names(no), [""; 0], "{}", String::from_utf8_lossy(no));
        }
    }

    #[test]
    fn a_name_needs_a_boundary_on_both_sides() {
        // Nothing is required on the left: the literal before can end in any character.
        assert_eq!(names(b"geometrylibfoo.so.1"), ["libfoo.so.1"]);
        assert_eq!(names(b"my_libfoo.so.1"), ["libfoo.so.1"]);
        assert_eq!(names(b"x9libfoo.so.1"), ["libfoo.so.1"]);
        // The next Rust literal starts right after the number.
        assert_eq!(names(b"libfoo.so.1Could not load"), ["libfoo.so.1"]);
        assert_eq!(names(b"libfoo.soCould not load"), [""; 0]);
    }

    #[test]
    fn packed_literals_do_not_join_a_name() {
        // As found in a release binary.
        assert_eq!(
            names(b"/usr/lib/x86_64-linux-gnulibXi.so.6libX11-xcb.so.1libX11-xcb.soXGet"),
            ["libX11-xcb.so.1", "libXi.so.6"]
        );
        // A literal before the name that holds `lib` itself.
        assert_eq!(names(b"libloadinglibEGL.so.1"), ["libEGL.so.1"]);
        assert_eq!(names(b"XliblibX11.so.6"), ["libX11.so.6"]);
        assert_eq!(names(b"libdirlibfoo.so"), ["libfoo.so"]);
        // A `lib` inside a name stays inside it.
        for name in [
            "libglib-2.0.so.0",
            "libglibmm-2.4.so.1",
            "libjson-glib-1.0.so.0",
            "libfoo-glibc.so.1",
            "libfoo_library.so.1",
            "libzlib.so.1",
            "libtaglib.so",
        ] {
            assert_eq!(names(name.as_bytes()), [name]);
        }
    }

    #[test]
    fn mentions_ignore_the_left_boundary_but_not_the_version() {
        assert!(contains_name(b"rsorlibX11.so.6next", b"libX11.so.6"));
        assert!(!contains_name(b"libX11.so.65", b"libX11.so.6"));
        assert!(!contains_name(b"libX11.so.6.1", b"libX11.so.6"));
        assert!(!contains_name(b"libX11.so.6", b"libX11.so"));
        assert!(contains_name(b"libX11.so\0", b"libX11.so"));
        assert!(!contains_name(b"geometryXRandR", b"libXrandr.so"));
    }

    #[test]
    fn note_payloads_parse_with_the_default_priority() {
        let notes = dlopen_notes(
            b"[{\"soname\":[\"liba.so.2\",\"liba.so.1\"],\"feature\":\"a\"},\
              {\"soname\":[\"libb.so.1\"],\"priority\":\"required\"}]\0\0\0",
        )
        .unwrap();
        assert_eq!(notes[0].priority, Priority::Recommended);
        assert_eq!(notes[0].soname, ["liba.so.2", "liba.so.1"]);
        assert_eq!(notes[1].priority, Priority::Required);
        assert!(dlopen_notes(b"[{\"soname\":[]}]\0").is_err());
        assert!(dlopen_notes(b"not json\0").is_err());
    }

    #[test]
    fn junk_is_an_error_not_a_panic() {
        assert!(parse(b"\x7fELF").is_err());
        assert!(parse(b"\x7fELF\x02\x01\x01junk").is_err());
        assert!(parse(&[0x7f; 200]).is_err());
    }
}
