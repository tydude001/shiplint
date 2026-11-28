//! deb: an `ar` archive holding `control.tar.*` and `data.tar.*`.

use std::io::Read;

use super::{
    Collector, Content, MAX_FILES, MAX_PATH, Result, decompress, empty_package, err, normalize,
};
use crate::model::{FileEntry, FileType, Package, Relations};
use crate::report::Format;

const MAX_CONTROL: u64 = 1 << 20;
const MAX_PAX: u64 = 64 << 10;

/// Check member sizes before the `ar` crate allocates from them.
fn check_ar(data: &[u8]) -> Result<()> {
    let bad = || super::UnpackError("the ar archive is malformed".to_owned());
    let number = |bytes: &[u8]| -> Option<usize> {
        std::str::from_utf8(bytes).ok()?.trim_end().parse().ok()
    };
    let mut at = 8;
    while at < data.len() {
        let header = data.get(at..at + 60).ok_or_else(bad)?;
        let size = number(&header[48..58]).ok_or_else(bad)?;
        // A deb uses plain short names: no GNU name table and no BSD long names.
        if header.starts_with(b"//") || header.starts_with(b"#1/") {
            return Err(bad());
        }
        if size > data.len() - at - 60 {
            return Err(bad());
        }
        at += 60 + size + size % 2;
    }
    Ok(())
}

/// The compression of a `*.tar*` member, from its name.
fn tar_compression(name: &str, stem: &str) -> Option<&'static str> {
    match name.strip_prefix(stem)? {
        "" => Some("none"),
        ".gz" => Some("gzip"),
        ".xz" => Some("xz"),
        ".zst" => Some("zstd"),
        ".bz2" => Some("bzip2"),
        ".lzma" => Some("lzma"),
        _ => None,
    }
}

/// One tar member with its long names resolved.
struct Member<'a> {
    name: Vec<u8>,
    link: Vec<u8>,
    kind: tar::EntryType,
    mode: u32,
    size: u64,
    body: &'a mut dyn Read,
}

fn extension(reader: &mut dyn Read, size: u64, max: u64) -> Result<Vec<u8>> {
    if size > max {
        return err("an extended tar header is too large");
    }
    let mut out = Vec::new();
    reader.read_to_end(&mut out)?;
    Ok(out)
}

fn until_nul(mut bytes: Vec<u8>) -> Vec<u8> {
    if let Some(end) = bytes.iter().position(|&b| b == 0) {
        bytes.truncate(end);
    }
    bytes
}

/// Walk a tar stream. Long-name and pax headers are read here, with a size limit.
fn walk_tar(reader: &mut dyn Read, mut visit: impl FnMut(Member<'_>) -> Result<()>) -> Result<()> {
    let mut archive = tar::Archive::new(reader);
    let (mut long_name, mut long_link) = (None, None);
    let mut count = 0usize;
    for entry in archive.entries()?.raw(true) {
        let mut entry = entry?;
        count += 1;
        if count > 4 * MAX_FILES {
            return err("too many tar members");
        }
        let kind = entry.header().entry_type();
        let size = entry.header().entry_size()?;
        if kind.is_gnu_longname() {
            long_name = Some(until_nul(extension(&mut entry, size, MAX_PATH as u64 + 1)?));
        } else if kind.is_gnu_longlink() {
            long_link = Some(until_nul(extension(&mut entry, size, MAX_PATH as u64 + 1)?));
        } else if kind.is_pax_local_extensions() {
            let records = extension(&mut entry, size, MAX_PAX)?;
            for record in tar::PaxExtensions::new(&records) {
                let record = record?;
                match record.key_bytes() {
                    b"path" => long_name = Some(record.value_bytes().to_vec()),
                    b"linkpath" => long_link = Some(record.value_bytes().to_vec()),
                    b"size" => return err("pax size records are not supported"),
                    _ => {}
                }
            }
        } else if kind.is_pax_global_extensions() {
            continue;
        } else {
            let name = long_name
                .take()
                .unwrap_or_else(|| entry.path_bytes().into_owned());
            let link = long_link
                .take()
                .or_else(|| entry.link_name_bytes().map(|l| l.into_owned()))
                .unwrap_or_default();
            let mode = entry.header().mode()?;
            visit(Member {
                name,
                link,
                kind,
                mode,
                size,
                body: &mut entry,
            })?;
        }
    }
    Ok(())
}

/// The fields of a control stanza, with continuation lines joined by one space.
fn control_fields(text: &str) -> Vec<(String, String)> {
    let mut fields: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        if line.starts_with([' ', '\t']) {
            if let Some((_, value)) = fields.last_mut() {
                value.push(' ');
                value.push_str(line.trim());
            }
        } else if let Some((name, value)) = line.split_once(':') {
            fields.push((name.to_ascii_lowercase(), value.trim().to_owned()));
        } else if line.trim().is_empty() && !fields.is_empty() {
            break;
        }
    }
    fields
}

fn apply_control(text: &str, package: &mut Package) {
    let mut r = Relations::default();
    for (name, value) in control_fields(text) {
        let list = match name.as_str() {
            "architecture" => {
                package.arch = Some(value);
                continue;
            }
            "depends" => &mut r.requires,
            "pre-depends" => &mut r.pre_depends,
            "recommends" => &mut r.recommends,
            "suggests" => &mut r.suggests,
            "enhances" => &mut r.enhances,
            "provides" => &mut r.provides,
            "conflicts" => &mut r.conflicts,
            "breaks" => &mut r.breaks,
            "replaces" => &mut r.replaces,
            _ => continue,
        };
        // Alternatives (`a | b`) stay one entry.
        *list = value
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
    }
    package.relations = r;
}

fn read_control(compression: &str, data: &[u8]) -> Result<String> {
    let mut reader = decompress::decoder(compression, data)?;
    let mut control = None;
    walk_tar(&mut reader, |m| {
        if normalize(&m.name)?.as_deref() == Some("/control") && m.kind.is_file() {
            if m.size > MAX_CONTROL {
                return err("the control file is too large");
            }
            let mut text = Vec::new();
            m.body.read_to_end(&mut text)?;
            control = Some(String::from_utf8_lossy(&text).into_owned());
        }
        Ok(())
    })?;
    std::io::copy(&mut reader, &mut std::io::sink())?;
    control.map_or_else(|| err("control.tar has no control file"), Ok)
}

fn read_data(compression: &str, data: &[u8], package: &mut Package) -> Result<()> {
    let mut reader = decompress::decoder(compression, data)?;
    let mut collector = Collector::default();
    walk_tar(&mut reader, |m| {
        let Some(path) = normalize(&m.name)? else {
            return Ok(());
        };
        let mode = (m.mode & 0o7777) as u16;
        let entry = |kind, size, target| FileEntry {
            path: path.clone(),
            kind,
            mode,
            size,
            target,
        };
        use tar::EntryType as T;
        let (entry, content) = match m.kind {
            T::Regular | T::Continuous => {
                let content = collector.content(&path, m.size, m.body)?;
                (entry(FileType::File, Some(m.size), None), content)
            }
            // A hard link installs as a regular file sharing the target's inode.
            T::Link => {
                let target = normalize(&m.link)?.unwrap_or_default();
                let Some((first, content)) = collector.get(&target) else {
                    return err(format!("{path}: hard link to a file that is not there"));
                };
                if first.kind != FileType::File {
                    return err(format!("{path}: hard link to a non-file"));
                }
                let linked = FileEntry {
                    path: path.clone(),
                    ..first.clone()
                };
                (linked, content.clone())
            }
            T::Symlink => {
                let target = String::from_utf8_lossy(&m.link).into_owned();
                (entry(FileType::Symlink, None, Some(target)), Content::Other)
            }
            T::Directory => (entry(FileType::Dir, None, None), Content::Other),
            T::Char => (entry(FileType::Char, None, None), Content::Other),
            T::Block => (entry(FileType::Block, None, None), Content::Other),
            T::Fifo => (entry(FileType::Fifo, None, None), Content::Other),
            other => {
                return err(format!(
                    "{path}: unsupported tar member type {:?}",
                    other.as_byte() as char
                ));
            }
        };
        collector.add(entry, content)
    })?;
    // Reading to the end makes the decompressor verify its checksum.
    std::io::copy(&mut reader, &mut std::io::sink())?;
    collector.finish(package);
    Ok(())
}

pub fn unpack(data: &[u8]) -> Result<Package> {
    check_ar(data)?;
    let mut package = empty_package(Format::Deb);
    let (mut control, mut payload) = (false, false);
    let mut archive = ar::Archive::new(data);
    while let Some(entry) = archive.next_entry() {
        let mut entry = entry?;
        let name = String::from_utf8_lossy(entry.header().identifier())
            .trim_end_matches('/')
            .to_owned();
        let control_kind = tar_compression(&name, "control.tar");
        let data_kind = tar_compression(&name, "data.tar");
        if control_kind.is_none() && data_kind.is_none() {
            continue;
        }
        let mut member = Vec::new();
        entry.read_to_end(&mut member)?;
        if let Some(compression) = control_kind {
            if std::mem::replace(&mut control, true) {
                return err("two control.tar members");
            }
            apply_control(&read_control(compression, &member)?, &mut package);
        } else if let Some(compression) = data_kind {
            if std::mem::replace(&mut payload, true) {
                return err("two data.tar members");
            }
            package.compression = compression.to_owned();
            read_data(compression, &member, &mut package)?;
        }
    }
    if !control || !payload {
        return err("a deb needs both control.tar and data.tar");
    }
    Ok(package)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tar_of(build: impl FnOnce(&mut tar::Builder<Vec<u8>>)) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        build(&mut builder);
        builder.into_inner().unwrap()
    }

    fn header(kind: tar::EntryType, name: &str, size: u64) -> tar::Header {
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(kind);
        h.set_mode(0o755);
        h.set_size(size);
        // Written directly: the builder refuses the `..` that one test needs.
        h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        h.set_cksum();
        h
    }

    fn unpack_data(tar: &[u8]) -> Result<Package> {
        let mut package = empty_package(Format::Deb);
        read_data("none", tar, &mut package)?;
        Ok(package)
    }

    #[test]
    fn hard_links_copy_their_target() {
        let tar = tar_of(|b| {
            let h = header(tar::EntryType::Regular, "./usr/a", 4);
            b.append(&h, &b"\x7fELF"[..]).unwrap();
            let mut h = header(tar::EntryType::Link, "./usr/b", 0);
            h.set_link_name("./usr/a").unwrap();
            h.set_cksum();
            b.append(&h, std::io::empty()).unwrap();
        });
        let p = unpack_data(&tar).unwrap();
        assert_eq!(p.files.len(), 2);
        assert_eq!(p.files[1].kind, FileType::File);
        assert_eq!(p.files[1].size, Some(4));
        assert_eq!(p.elf.len(), 2);
        assert_eq!(p.elf[0].sha256, p.elf[1].sha256);
    }

    #[test]
    fn a_path_leaving_the_root_is_refused() {
        let tar = tar_of(|b| {
            let h = header(tar::EntryType::Regular, "./../escape", 0);
            b.append(&h, std::io::empty()).unwrap();
        });
        assert!(unpack_data(&tar).unwrap_err().0.contains(".."));
    }

    #[test]
    fn an_oversized_long_name_is_refused() {
        let name = vec![b'a'; MAX_PATH + 2];
        let tar = tar_of(|b| {
            let h = header(
                tar::EntryType::GNULongName,
                "././@LongLink",
                name.len() as u64,
            );
            b.append(&h, &name[..]).unwrap();
        });
        assert!(unpack_data(&tar).is_err());
    }

    #[test]
    fn ar_sizes_are_checked() {
        let mut a = b"!<arch>\n".to_vec();
        a.extend(b"debian-binary   0           0     0     100644  9999999999`\n");
        assert!(check_ar(&a).is_err());
        assert!(check_ar(b"!<arch>\n").is_ok());
    }

    #[test]
    fn control_fields_fold_and_split() {
        let mut p = empty_package(Format::Deb);
        apply_control(
            "Package: x\nArchitecture: amd64\nDepends: libc6 (>= 2.35),\n libx11-6 | libx11\n\
             Description: y\n Depends: not a field\n",
            &mut p,
        );
        assert_eq!(p.arch.as_deref(), Some("amd64"));
        assert_eq!(
            p.relations.requires,
            ["libc6 (>= 2.35)", "libx11-6 | libx11"]
        );
    }
}
