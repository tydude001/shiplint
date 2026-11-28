//! RPM: header tags through the `rpm` crate, then the cpio payload.
//!
//! The header is the file list. The payload only supplies file contents.

use std::collections::{HashMap, HashSet};

use rpm::{Dependency, DependencyFlags, IndexTag, PackageMetadata};

use super::{
    Collector, Content, MAX_FILES, Result, UnpackError, cpio, decompress, empty_package, err,
    normalize, split_mode,
};
use crate::model::{FileEntry, FileType, Package, Relations};
use crate::report::Format;

const LEAD: usize = 96;
const MAX_HEADER_ENTRIES: u64 = 1 << 16;
const MAX_HEADER_STORE: u64 = 64 << 20;
const GHOST: u32 = 1 << 6;

/// Check the sizes and offsets of the header at `start` before the `rpm` crate allocates from
/// them. Returns where the header ends.
fn check_header(data: &[u8], start: usize) -> Result<usize> {
    let bad = || UnpackError("the RPM header is malformed".to_owned());
    let word = |at: usize| -> Result<u64> {
        let bytes = data.get(at..at + 4).ok_or_else(bad)?;
        Ok(u64::from(u32::from_be_bytes(
            bytes.try_into().map_err(|_| bad())?,
        )))
    };
    if data.get(start..start + 3) != Some(&[0x8e, 0xad, 0xe8]) {
        return Err(bad());
    }
    let (entries, store) = (word(start + 8)?, word(start + 12)?);
    if entries > MAX_HEADER_ENTRIES || store > MAX_HEADER_STORE {
        return Err(bad());
    }
    let index = start + 16;
    let end = index + (entries * 16 + store) as usize;
    if end > data.len() {
        return Err(bad());
    }
    let mut total = 0u64;
    for i in 0..entries as usize {
        let at = index + i * 16;
        let (kind, offset, count) = (word(at + 4)?, word(at + 8)?, word(at + 12)?);
        let width = match kind {
            3 => 2,
            4 => 4,
            5 => 8,
            _ => 1,
        };
        let length = count.checked_mul(width).ok_or_else(bad)?;
        if offset > store || length > store - offset {
            return Err(bad());
        }
        total = total.saturating_add(length);
    }
    if total > 4 * MAX_HEADER_STORE {
        return Err(bad());
    }
    Ok(end)
}

fn rpm_error(e: rpm::Error) -> UnpackError {
    UnpackError(format!("RPM header: {e}"))
}

/// A list tag, empty when the package does not carry it.
fn optional<T>(value: std::result::Result<Vec<T>, rpm::Error>) -> Result<Vec<T>> {
    match value {
        Ok(v) => Ok(v),
        Err(rpm::Error::TagNotFound(_)) => Ok(Vec::new()),
        Err(e) => Err(rpm_error(e)),
    }
}

/// `name`, or `name op version`, as `rpm -qp` prints it.
fn dependency(d: &Dependency) -> String {
    let mut op = String::new();
    for (flag, sign) in [
        (DependencyFlags::LESS, '<'),
        (DependencyFlags::GREATER, '>'),
        (DependencyFlags::EQUAL, '='),
    ] {
        if d.flags.contains(flag) {
            op.push(sign);
        }
    }
    if op.is_empty() || d.version.is_empty() {
        d.name.clone()
    } else {
        format!("{} {op} {}", d.name, d.version)
    }
}

fn dependencies(list: std::result::Result<Vec<Dependency>, rpm::Error>) -> Result<Vec<String>> {
    Ok(list.map_err(rpm_error)?.iter().map(dependency).collect())
}

struct Listed {
    entry: FileEntry,
    ghost: bool,
}

/// The file list, from the header.
fn file_list(meta: &PackageMetadata) -> Result<Vec<Listed>> {
    let h = &meta.header;
    if h.entry_is_present(IndexTag::RPMTAG_OLDFILENAMES) {
        return err("RPM header: the pre-4.0 file list is not supported");
    }
    let bases = optional(h.get_entry_data_as_string_array(IndexTag::RPMTAG_BASENAMES))?;
    if bases.is_empty() {
        return Ok(Vec::new());
    }
    if bases.len() > MAX_FILES {
        return err("too many files");
    }
    let dirs = optional(h.get_entry_data_as_string_array(IndexTag::RPMTAG_DIRNAMES))?;
    let dir_index = optional(h.get_entry_data_as_u32_array(IndexTag::RPMTAG_DIRINDEXES))?;
    let modes = optional(h.get_entry_data_as_u16_array(IndexTag::RPMTAG_FILEMODES))?;
    let links = optional(h.get_entry_data_as_string_array(IndexTag::RPMTAG_FILELINKTOS))?;
    let flags = optional(h.get_entry_data_as_u32_array(IndexTag::RPMTAG_FILEFLAGS))?;
    let sizes = if h.entry_is_present(IndexTag::RPMTAG_LONGFILESIZES) {
        optional(h.get_entry_data_as_u64_array(IndexTag::RPMTAG_LONGFILESIZES))?
    } else {
        optional(h.get_entry_data_as_u32_array(IndexTag::RPMTAG_FILESIZES))?
            .into_iter()
            .map(u64::from)
            .collect()
    };
    let n = bases.len();
    if [
        dir_index.len(),
        modes.len(),
        links.len(),
        flags.len(),
        sizes.len(),
    ] != [n; 5]
    {
        return err("RPM header: the file tags differ in length");
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let Some(dir) = dirs.get(dir_index[i] as usize) else {
            return err("RPM header: bad directory index");
        };
        let raw = format!("{dir}{}", bases[i]);
        let Some(path) = normalize(raw.as_bytes())? else {
            continue;
        };
        let (kind, mode) = split_mode(u32::from(modes[i]))?;
        out.push(Listed {
            entry: FileEntry {
                path,
                kind,
                mode,
                size: (kind == FileType::File).then_some(sizes[i]),
                target: (kind == FileType::Symlink).then(|| links[i].to_owned()),
            },
            ghost: flags[i] & GHOST != 0,
        });
    }
    Ok(out)
}

pub fn unpack(data: &[u8]) -> Result<Package> {
    let signature_end = check_header(data, LEAD)?;
    check_header(data, signature_end.next_multiple_of(8))?;
    let mut payload = data;
    let meta = PackageMetadata::parse(&mut payload).map_err(rpm_error)?;

    let mut package = empty_package(Format::Rpm);
    package.arch = Some(meta.get_arch().map_err(rpm_error)?.to_owned());
    package.relations = Relations {
        requires: dependencies(meta.get_requires())?,
        recommends: dependencies(meta.get_recommends())?,
        suggests: dependencies(meta.get_suggests())?,
        supplements: dependencies(meta.get_supplements())?,
        enhances: dependencies(meta.get_enhances())?,
        provides: dependencies(meta.get_provides())?,
        conflicts: dependencies(meta.get_conflicts())?,
        obsoletes: dependencies(meta.get_obsoletes())?,
        ..Relations::default()
    };

    let listed = file_list(&meta)?;
    let by_path: HashMap<&str, usize> = listed
        .iter()
        .enumerate()
        .map(|(i, l)| (l.entry.path.as_str(), i))
        .collect();

    let compression = decompress::sniff(payload).unwrap_or("none");
    package.compression = compression.to_owned();

    let mut collector = Collector::default();
    let mut contents: HashMap<usize, Content> = HashMap::new();
    let mut seen: HashSet<usize> = HashSet::new();
    // Hard links share an inode, and only the last member of the set carries the data.
    let mut waiting: HashMap<u32, Vec<usize>> = HashMap::new();
    if !listed.is_empty() {
        let mut reader = decompress::decoder(compression, payload)?;
        cpio::read(&mut reader, |member, body| {
            let Some(path) = normalize(&member.name)? else {
                return Ok(());
            };
            let Some(&i) = by_path.get(path.as_str()) else {
                return Ok(());
            };
            let Some(size) = listed[i].entry.size else {
                return Ok(());
            };
            if member.size == 0 && size > 0 && member.nlink > 1 {
                waiting.entry(member.ino).or_default().push(i);
                return Ok(());
            }
            if member.size != size {
                return err(format!("{path}: header and payload sizes differ"));
            }
            if !seen.insert(i) {
                return err(format!("{path}: twice in the payload"));
            }
            let content = collector.content(&path, size, body)?;
            if member.nlink > 1 {
                for other in waiting.remove(&member.ino).unwrap_or_default() {
                    seen.insert(other);
                    contents.insert(other, content.clone());
                }
            }
            contents.insert(i, content);
            Ok(())
        })?;
        // Reading to the end makes the decompressor verify its checksum.
        std::io::copy(&mut reader, &mut std::io::sink())?;
    }

    for (i, l) in listed.iter().enumerate() {
        if !l.ghost && l.entry.size.is_some_and(|s| s > 0) && !seen.contains(&i) {
            return err(format!("{}: missing from the payload", l.entry.path));
        }
    }
    for (i, l) in listed.iter().enumerate() {
        let content = contents.remove(&i).unwrap_or(Content::Other);
        collector.add(l.entry.clone(), content)?;
    }
    collector.finish(&mut package);
    Ok(package)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(entries: u32, store: u32, index: &[[u32; 4]]) -> Vec<u8> {
        let mut out = vec![0x8e, 0xad, 0xe8, 1, 0, 0, 0, 0];
        out.extend(entries.to_be_bytes());
        out.extend(store.to_be_bytes());
        for e in index {
            for word in e {
                out.extend(word.to_be_bytes());
            }
        }
        out.resize(out.len() + store.min(64) as usize, 0);
        out
    }

    #[test]
    fn header_sizes_are_checked_before_parsing() {
        assert!(check_header(&header(1, 8, &[[1000, 4, 0, 2]]), 0).is_ok());
        // A count that would make the parser reserve gigabytes.
        assert!(check_header(&header(1, 8, &[[1000, 4, 0, u32::MAX]]), 0).is_err());
        // An offset outside the store.
        assert!(check_header(&header(1, 8, &[[1000, 6, 9, 1]]), 0).is_err());
        assert!(check_header(&header(u32::MAX, 8, &[]), 0).is_err());
        assert!(check_header(&header(0, u32::MAX, &[]), 0).is_err());
        assert!(check_header(b"short", 0).is_err());
    }

    #[test]
    fn dependencies_print_like_rpm() {
        let d = |flags, version: &str| Dependency {
            name: "libc".to_owned(),
            flags,
            version: version.to_owned(),
        };
        assert_eq!(dependency(&d(DependencyFlags::ANY, "")), "libc");
        assert_eq!(dependency(&d(DependencyFlags::GE, "2.35")), "libc >= 2.35");
        assert_eq!(dependency(&d(DependencyFlags::LE, "3")), "libc <= 3");
        assert_eq!(dependency(&d(DependencyFlags::EQUAL, "1-1")), "libc = 1-1");
    }
}
