//! AppImage type 2: an ELF runtime followed by a filesystem image, read with `backhand`.
//!
//! The filesystem starts where the runtime's section header table ends. Only squashfs is read.
//! The runtime is never executed.

use std::cell::Cell;
use std::collections::HashSet;
use std::io::{Cursor, Read};

use backhand::compression::{CompressionAction, Compressor};
use backhand::kind::Kind;
use backhand::v4::inode::{Inode, InodeInner};
use backhand::{
    BackhandError, FilesystemCompressor, FilesystemReader, InnerNode, Squashfs, SuperBlock,
};

use super::{
    Collector, Content, MAX_FILES, MAX_PATH, MAX_UNPACKED, Result, UnpackError, decompress,
    empty_package, err, normalize,
};
use crate::model::{AppImageRuntime, FileEntry, FileType, Package};
use crate::report::Format;

/// Most bytes of filesystem metadata that are decompressed.
const MAX_METADATA: u64 = 64 << 20;
const MAX_DEPTH: usize = 128;
/// Most path bytes over all entries.
const MAX_PATH_TOTAL: u64 = 64 << 20;
/// The largest squashfs block.
const MAX_BLOCK: u64 = 1 << 20;

thread_local! {
    /// Bytes the decompressor may still produce on this thread.
    static BUDGET: Cell<u64> = const { Cell::new(0) };
}

/// `backhand`'s decompression hook, with pure-Rust decoders and size limits.
struct Decoders;

static DECODERS: Decoders = Decoders;

impl CompressionAction for Decoders {
    type Error = BackhandError;
    type Compressor = Compressor;
    type FilesystemCompressor = FilesystemCompressor;
    type SuperBlock = SuperBlock;

    fn decompress(
        &self,
        bytes: &[u8],
        out: &mut Vec<u8>,
        compressor: Compressor,
    ) -> std::result::Result<(), BackhandError> {
        let bad = || BackhandError::CorruptedOrInvalidSquashfs;
        let start = out.len();
        // squashfs "gzip" blocks are zlib streams.
        let reader: Box<dyn Read + '_> = match compressor {
            Compressor::Gzip => Box::new(flate2::read::ZlibDecoder::new(bytes)),
            Compressor::Xz => decompress::decoder("xz", bytes).map_err(|_| bad())?,
            Compressor::Zstd => decompress::decoder("zstd", bytes).map_err(|_| bad())?,
            _ => return Err(bad()),
        };
        reader
            .take(MAX_BLOCK + 1)
            .read_to_end(out)
            .map_err(|_| bad())?;
        let produced = (out.len() - start) as u64;
        let left = BUDGET.get().checked_sub(produced);
        BUDGET.set(left.unwrap_or(0));
        if produced > MAX_BLOCK || left.is_none() {
            return Err(bad());
        }
        Ok(())
    }

    fn compress(
        &self,
        _bytes: &[u8],
        _fc: FilesystemCompressor,
        _block_size: u32,
    ) -> std::result::Result<Vec<u8>, BackhandError> {
        Err(BackhandError::CorruptedOrInvalidSquashfs)
    }
}

/// The runtime's machine name and the offset where its section header table ends.
fn runtime(data: &[u8]) -> Result<(Option<String>, usize)> {
    let bad = || UnpackError("the AppImage runtime's ELF header is malformed".to_owned());
    let header = data.get(..64).ok_or_else(bad)?;
    let wide = match header[4] {
        1 => false,
        2 => true,
        _ => return Err(bad()),
    };
    let little = match header[5] {
        1 => true,
        2 => false,
        _ => return Err(bad()),
    };
    let number = |at: usize, len: usize| -> u64 {
        let bytes = &header[at..at + len];
        let fold = |acc: u64, b: &u8| (acc << 8) | u64::from(*b);
        if little {
            bytes.iter().rev().fold(0, fold)
        } else {
            bytes.iter().fold(0, fold)
        }
    };
    let machine = match number(18, 2) {
        3 => Some("i386"),
        40 => Some("arm"),
        62 => Some("x86_64"),
        183 => Some("aarch64"),
        243 if wide => Some("riscv64"),
        _ => None,
    };
    let (shoff, shentsize, shnum) = if wide {
        (number(40, 8), number(58, 2), number(60, 2))
    } else {
        (number(32, 4), number(46, 2), number(48, 2))
    };
    let end = shoff.checked_add(shentsize * shnum).ok_or_else(bad)?;
    if shoff == 0 || shnum == 0 || end >= data.len() as u64 {
        return Err(bad());
    }
    Ok((machine.map(str::to_owned), end as usize))
}

fn squashfs_error(e: BackhandError) -> UnpackError {
    UnpackError(format!("squashfs: {e}"))
}

/// The location of a directory's listing: block, offset in the block, and length.
fn listing(inode: &Inode) -> Option<(u64, usize, usize)> {
    match &inode.inner {
        InodeInner::BasicDirectory(d) => Some((
            u64::from(d.block_index),
            usize::from(d.block_offset),
            usize::from(d.file_size),
        )),
        InodeInner::ExtendedDirectory(d) => Some((
            u64::from(d.block_index),
            usize::from(d.block_offset),
            d.file_size as usize,
        )),
        _ => None,
    }
}

/// Walk the directory table without recursion before `backhand` walks it with recursion, so
/// that a crafted image cannot exhaust the stack or memory through depth or fan-out.
fn check_tree(fs: &Squashfs<'_>) -> Result<()> {
    let bad = || UnpackError("squashfs: bad directory table".to_owned());
    let (blocks, table) = &fs.dir_blocks;
    let mut seen = HashSet::from([fs.root_inode.header.inode_number]);
    let mut stack = vec![(&fs.root_inode, 0usize, 0usize)];
    let (mut entries, mut path_total) = (0usize, 0u64);
    while let Some((inode, depth, path_len)) = stack.pop() {
        let (block, offset, size) = listing(inode).ok_or_else(bad)?;
        if size < 4 {
            continue;
        }
        let start = *blocks.get(&block).ok_or_else(bad)? as usize + offset;
        let mut rest = table
            .get(start..)
            .and_then(|t| t.get(..size - 3))
            .ok_or_else(bad)?;
        while rest.len() >= 12 {
            let word = |at: usize| {
                u32::from_le_bytes([rest[at], rest[at + 1], rest[at + 2], rest[at + 3]])
            };
            let (count, base) = (word(0), word(8));
            if count >= 256 {
                return Err(bad());
            }
            rest = &rest[12..];
            for _ in 0..=count {
                let half = |at: usize| -> Result<u16> {
                    let b = rest.get(at..at + 2).ok_or_else(bad)?;
                    Ok(u16::from_le_bytes([b[0], b[1]]))
                };
                let delta = half(2)? as i16;
                let kind = half(4)?;
                let name_len = usize::from(half(6)?) + 1;
                rest = rest.get(8 + name_len..).ok_or_else(bad)?;
                entries += 1;
                let child_len = path_len + 1 + name_len;
                path_total += child_len as u64;
                if entries > MAX_FILES || child_len > MAX_PATH || path_total > MAX_PATH_TOTAL {
                    return err("squashfs: too many files or too long paths");
                }
                // 1 and 8 are the basic and extended directory types.
                if kind == 1 || kind == 8 {
                    let number =
                        u32::try_from(i64::from(base) + i64::from(delta)).map_err(|_| bad())?;
                    let child = fs.inodes.get(&number).ok_or_else(bad)?;
                    if depth >= MAX_DEPTH || !seen.insert(child.header.inode_number) {
                        return err("squashfs: directories nest too deeply or repeat");
                    }
                    stack.push((child, depth + 1, child_len));
                }
            }
        }
    }
    Ok(())
}

pub fn unpack(data: &[u8]) -> Result<Package> {
    match data.get(10) {
        Some(2) => {}
        Some(n) => return err(format!("AppImage type {n} is not supported")),
        None => return err("the AppImage is truncated"),
    }
    let (arch, offset) = runtime(data)?;
    let image = &data[offset..];
    if image.starts_with(b"DWARFS") {
        return err("the AppImage holds a DwarFS image, which is not supported");
    }
    if !image.starts_with(b"hsqs") {
        return err("no squashfs image follows the AppImage runtime");
    }
    // The compressor id is at byte 20 of the superblock.
    let compression = match image.get(20..22) {
        Some([1, 0]) => "gzip",
        Some([4, 0]) => "xz",
        Some([6, 0]) => "zstd",
        _ => return err("squashfs: unsupported compression"),
    };

    let mut package = empty_package(Format::AppImage);
    package.arch = arch;
    package.compression = compression.to_owned();
    package.appimage = Some(AppImageRuntime {
        kind: 2,
        filesystem: "squashfs".to_owned(),
        offset: offset as u64,
    });

    BUDGET.set(MAX_METADATA);
    let squashfs = Squashfs::from_reader_with_offset_and_kind(
        Cursor::new(data),
        offset as u64,
        Kind::new_v4(&DECODERS),
    )
    .map_err(squashfs_error)?;
    check_tree(&squashfs)?;
    let fs: FilesystemReader<'_> = squashfs.into_filesystem_reader().map_err(squashfs_error)?;

    BUDGET.set(MAX_UNPACKED);
    let mut collector = Collector::default();
    let mut declared = 0u64;
    for node in fs.files() {
        let Some(path) = normalize(node.fullpath.as_os_str().as_encoded_bytes())? else {
            continue;
        };
        let mode = node.header.permissions & 0o7777;
        let mut content = Content::Other;
        let (kind, size, target) = match &node.inner {
            InnerNode::File(file) => {
                let size = file.file_len() as u64;
                declared = declared.saturating_add(size);
                if declared > MAX_UNPACKED {
                    return err("the files are too large");
                }
                let handle = fs.file(file);
                let mut reader = handle.reader_checked().map_err(squashfs_error)?;
                // Only the start is read unless the file is one the model keeps.
                content = peek_content(&mut collector, &path, size, &mut reader)?;
                (FileType::File, Some(size), None)
            }
            InnerNode::Symlink(link) => (
                FileType::Symlink,
                None,
                Some(link.link.to_string_lossy().into_owned()),
            ),
            InnerNode::Dir(_) => (FileType::Dir, None, None),
            InnerNode::CharacterDevice(_) => (FileType::Char, None, None),
            InnerNode::BlockDevice(_) => (FileType::Block, None, None),
            InnerNode::NamedPipe => (FileType::Fifo, None, None),
            InnerNode::Socket => (FileType::Socket, None, None),
        };
        collector.add(
            FileEntry {
                path,
                kind,
                mode,
                size,
                target,
            },
            content,
        )?;
    }
    collector.finish(&mut package);
    Ok(package)
}

/// Read a file's content only if it is an ELF or `.desktop` file, so that other files are not
/// decompressed beyond their first block.
fn peek_content(
    collector: &mut Collector,
    path: &str,
    size: u64,
    reader: &mut dyn Read,
) -> Result<Content> {
    let mut head = Vec::with_capacity(4);
    (&mut *reader).take(4).read_to_end(&mut head)?;
    if head != b"\x7fELF" && !path.ends_with(".desktop") {
        return Ok(Content::Other);
    }
    let mut whole = head.as_slice().chain(reader);
    collector.content(path, size, &mut whole)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_offset_is_the_end_of_the_section_headers() {
        let mut elf = vec![0u8; 400];
        elf[..6].copy_from_slice(b"\x7fELF\x02\x01");
        elf[18] = 62;
        elf[40] = 100; // e_shoff
        elf[58] = 64; // e_shentsize
        elf[60] = 3; // e_shnum
        assert_eq!(runtime(&elf).unwrap(), (Some("x86_64".to_owned()), 292));
        elf[60] = 200;
        assert!(runtime(&elf).is_err());
        assert!(runtime(&elf[..32]).is_err());
    }
}
