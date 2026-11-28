//! Unpacking an artifact into the [`Package`] model (PLAN § 3.2).
//!
//! The input is untrusted. Nothing is written to disk and nothing is executed: the artifact is
//! parsed in memory, under the limits below. Parsing runs in its own thread, so a panic in a
//! parser is reported as a malformed artifact.

mod appimage;
mod cpio;
mod deb;
mod decompress;
mod rpm;

use std::collections::BTreeMap;
use std::io::Read;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::model::{DesktopFile, ElfFile, FileEntry, FileType, Package};
use crate::report::Format;

/// Largest artifact that is read.
pub const MAX_INPUT: u64 = 1 << 30;
/// Most bytes a payload may decompress to.
const MAX_UNPACKED: u64 = 4 << 30;
/// Most bytes of ELF files kept in memory.
const MAX_ELF_TOTAL: u64 = 1 << 30;
/// Largest `.desktop` file, and the most for all of them together.
const MAX_DESKTOP: u64 = 1 << 20;
const MAX_DESKTOP_TOTAL: u64 = 16 << 20;
const MAX_FILES: usize = 100_000;
const MAX_PATH: usize = 4096;

/// Name of the parsing thread. The binary's panic hook stays quiet for it.
pub const THREAD_NAME: &str = "unpack";

/// Why an artifact could not be unpacked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnpackError(pub String);

impl std::fmt::Display for UnpackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UnpackError {}

impl From<std::io::Error> for UnpackError {
    fn from(e: std::io::Error) -> Self {
        UnpackError(e.to_string())
    }
}

type Result<T> = std::result::Result<T, UnpackError>;

fn err<T>(msg: impl Into<String>) -> Result<T> {
    Err(UnpackError(msg.into()))
}

/// Detect the format from magic bytes. The file name plays no part.
pub fn detect(data: &[u8]) -> Option<Format> {
    if data.starts_with(&[0xed, 0xab, 0xee, 0xdb]) {
        Some(Format::Rpm)
    } else if data.starts_with(b"!<arch>\ndebian-binary") {
        Some(Format::Deb)
    } else if data.starts_with(b"\x7fELF") && data.get(8..10) == Some(b"AI") {
        Some(Format::AppImage)
    } else {
        None
    }
}

/// Unpack an artifact of a detected format.
pub fn unpack(format: Format, data: &[u8]) -> Result<Package> {
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new()
            .name(THREAD_NAME.to_owned())
            .stack_size(32 << 20)
            .spawn_scoped(scope, || match format {
                Format::Rpm => rpm::unpack(data),
                Format::Deb => deb::unpack(data),
                Format::AppImage => appimage::unpack(data),
            })?;
        thread
            .join()
            .unwrap_or_else(|_| err("malformed artifact: the parser could not read it"))
    })
}

/// Lowercase hex SHA-256.
pub fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Turn a path from a package into an absolute path. `None` is the root itself.
fn normalize(raw: &[u8]) -> Result<Option<String>> {
    if raw.len() > MAX_PATH {
        return err("a path is too long");
    }
    if raw.contains(&0) {
        return err("a path contains a NUL byte");
    }
    let raw = String::from_utf8_lossy(raw);
    let mut out = String::with_capacity(raw.len() + 1);
    for part in raw.split('/') {
        match part {
            "" | "." => {}
            ".." => return err(format!("a path contains `..`: {raw}")),
            _ => {
                out.push('/');
                out.push_str(part);
            }
        }
    }
    Ok((!out.is_empty()).then_some(out))
}

/// What the content of a regular file is kept as.
#[derive(Debug, Clone)]
enum Content {
    Elf { data: Arc<Vec<u8>>, sha256: String },
    Desktop(String),
    Other,
}

/// Collects entries from a format reader and enforces the limits.
#[derive(Default)]
struct Collector {
    files: BTreeMap<String, (FileEntry, Content)>,
    elf_total: u64,
    desktop_total: u64,
}

impl Collector {
    /// Read the content of the regular file at `path`, keeping it only if the model needs it.
    /// `size` is the declared length; a different length is an error.
    fn content(&mut self, path: &str, size: u64, reader: &mut dyn Read) -> Result<Content> {
        let mut reader = reader.take(size);
        let mut head = Vec::with_capacity(4);
        (&mut reader).take(4).read_to_end(&mut head)?;
        let is_elf = head == b"\x7fELF";
        let is_desktop = !is_elf && path.ends_with(".desktop");
        if is_elf {
            self.elf_total = self.elf_total.saturating_add(size);
            if self.elf_total > MAX_ELF_TOTAL {
                return err("the ELF files are too large");
            }
        } else if is_desktop {
            self.desktop_total = self.desktop_total.saturating_add(size);
            if size > MAX_DESKTOP || self.desktop_total > MAX_DESKTOP_TOTAL {
                return err(format!("{path}: the .desktop files are too large"));
            }
        }
        let mut data = head;
        let read = if is_elf || is_desktop {
            reader.read_to_end(&mut data)?;
            data.len() as u64
        } else {
            data.len() as u64 + std::io::copy(&mut reader, &mut std::io::sink())?
        };
        if read != size {
            return err(format!("{path}: the file is truncated"));
        }
        Ok(if is_elf {
            let sha256 = sha256_hex(&data);
            Content::Elf {
                data: Arc::new(data),
                sha256,
            }
        } else if is_desktop {
            Content::Desktop(String::from_utf8_lossy(&data).into_owned())
        } else {
            Content::Other
        })
    }

    /// Add one entry. A later entry for the same path replaces the earlier one.
    fn add(&mut self, entry: FileEntry, content: Content) -> Result<()> {
        self.files.insert(entry.path.clone(), (entry, content));
        if self.files.len() > MAX_FILES {
            return err("too many files");
        }
        Ok(())
    }

    fn get(&self, path: &str) -> Option<&(FileEntry, Content)> {
        self.files.get(path)
    }

    fn finish(self, package: &mut Package) {
        for (path, (entry, content)) in self.files {
            if entry.kind == FileType::File {
                match content {
                    Content::Elf { data, sha256 } => package.elf.push(ElfFile {
                        path,
                        size: data.len() as u64,
                        sha256,
                        data,
                    }),
                    Content::Desktop(content) => {
                        package.desktop.push(DesktopFile { path, content })
                    }
                    Content::Other => {}
                }
            }
            package.files.push(entry);
        }
    }
}

fn empty_package(format: Format) -> Package {
    Package {
        format,
        arch: None,
        compression: String::new(),
        appimage: None,
        relations: Default::default(),
        files: Vec::new(),
        elf: Vec::new(),
        desktop: Vec::new(),
    }
}

/// The file type and permission bits of a Unix mode word.
fn split_mode(mode: u32) -> Result<(FileType, u16)> {
    let kind = match mode & 0o170000 {
        0o100000 => FileType::File,
        0o040000 => FileType::Dir,
        0o120000 => FileType::Symlink,
        0o020000 => FileType::Char,
        0o060000 => FileType::Block,
        0o010000 => FileType::Fifo,
        0o140000 => FileType::Socket,
        _ => return err(format!("unknown file type in mode {mode:o}")),
    };
    Ok((kind, (mode & 0o7777) as u16))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_normalized() {
        assert_eq!(normalize(b"./usr/bin/x").unwrap().unwrap(), "/usr/bin/x");
        assert_eq!(normalize(b"/usr//share/").unwrap().unwrap(), "/usr/share");
        assert_eq!(normalize(b"./").unwrap(), None);
        assert!(normalize(b"./usr/../../etc/passwd").is_err());
        assert!(normalize(b"a\0b").is_err());
        assert!(normalize(&[b'a'; MAX_PATH + 1]).is_err());
    }

    #[test]
    fn short_content_is_an_error() {
        let mut c = Collector::default();
        assert!(c.content("/x", 10, &mut &b"abc"[..]).is_err());
        assert!(c.content("/x", 3, &mut &b"abc"[..]).is_ok());
    }

    #[test]
    fn oversized_declarations_are_refused_before_reading() {
        let mut c = Collector::default();
        assert!(
            c.content("/x.desktop", MAX_DESKTOP + 1, &mut &b"[Desktop"[..])
                .is_err()
        );
        assert!(
            c.content("/x", MAX_ELF_TOTAL + 1, &mut &b"\x7fELF"[..])
                .is_err()
        );
    }

    #[test]
    fn format_comes_from_magic() {
        assert_eq!(detect(&[0xed, 0xab, 0xee, 0xdb, 3, 0]), Some(Format::Rpm));
        assert_eq!(detect(b"!<arch>\ndebian-binary   "), Some(Format::Deb));
        assert_eq!(detect(b"!<arch>\nfoo.o/          "), None);
        assert_eq!(
            detect(b"\x7fELF\x02\x01\x01\0AI\x02"),
            Some(Format::AppImage)
        );
        assert_eq!(detect(b"\x7fELF\x02\x01\x01\0\0\0\0"), None);
        assert_eq!(detect(b""), None);
    }
}
