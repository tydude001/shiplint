//! The normalized model every package format is unpacked into (PLAN § 3.1).

use std::sync::Arc;

use serde::Serialize;

use crate::report::Format;

/// Relations the package declares, in the package format's own syntax and declared order.
/// An AppImage declares none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Relations {
    pub requires: Vec<String>,
    pub pre_depends: Vec<String>,
    pub recommends: Vec<String>,
    pub suggests: Vec<String>,
    pub supplements: Vec<String>,
    pub enhances: Vec<String>,
    pub provides: Vec<String>,
    pub conflicts: Vec<String>,
    pub obsoletes: Vec<String>,
    pub breaks: Vec<String>,
    pub replaces: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FileType {
    File,
    Dir,
    Symlink,
    Char,
    Block,
    Fifo,
    Socket,
}

/// One path the package installs or carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileEntry {
    /// Absolute path. For an AppImage, `/` is the root of the AppDir.
    pub path: String,
    #[serde(rename = "type")]
    pub kind: FileType,
    /// Permission bits including setuid, setgid and sticky, as four octal digits.
    #[serde(serialize_with = "octal")]
    pub mode: u16,
    /// Size in bytes, for regular files only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Link target, for symlinks only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

fn octal<S: serde::Serializer>(mode: &u16, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&format!("{mode:04o}"))
}

/// A regular file that starts with the ELF magic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ElfFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    /// The whole file, for the checks. Not part of the JSON.
    #[serde(skip)]
    pub data: Arc<Vec<u8>>,
}

/// A regular file whose name ends in `.desktop`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DesktopFile {
    pub path: String,
    /// Invalid UTF-8 is replaced with U+FFFD.
    pub content: String,
}

/// Where the filesystem sits inside an AppImage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppImageRuntime {
    #[serde(rename = "type")]
    pub kind: u8,
    pub filesystem: String,
    pub offset: u64,
}

/// An unpacked artifact. Lists are sorted by path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Package {
    pub format: Format,
    pub arch: Option<String>,
    /// Compression of the payload: `gzip`, `xz`, `zstd` or `none`.
    pub compression: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub appimage: Option<AppImageRuntime>,
    pub relations: Relations,
    pub files: Vec<FileEntry>,
    pub elf: Vec<ElfFile>,
    pub desktop: Vec<DesktopFile>,
}
