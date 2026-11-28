//! Payload decompressors. All of them are pure Rust.

use std::io::{self, Read};

use flate2::read::MultiGzDecoder;
use lzma_rust2::XzReader;
use ruzstd::decoding::{FrameDecoder, StreamingDecoder};

use super::{MAX_UNPACKED, Result, err};

/// Most memory an xz dictionary may ask for, in KiB.
const XZ_MEM_LIMIT_KIB: u32 = 256 << 10;

/// The compression a stream starts with, from its magic bytes.
pub fn sniff(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(&[0x1f, 0x8b]) {
        Some("gzip")
    } else if data.starts_with(b"\xfd7zXZ\0") {
        Some("xz")
    } else if data.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        Some("zstd")
    } else {
        None
    }
}

/// A reader of `data` decompressed with `compression`, bounded in length.
pub fn decoder<'a>(compression: &str, data: &'a [u8]) -> Result<Box<dyn Read + 'a>> {
    let inner: Box<dyn Read + 'a> = match compression {
        "none" => Box::new(data),
        "gzip" => Box::new(MultiGzDecoder::new(data)),
        "xz" => Box::new(XzReader::new_mem_limit(data, true, XZ_MEM_LIMIT_KIB)),
        "zstd" => Box::new(Zstd {
            rest: data,
            frame: None,
        }),
        other => return err(format!("unsupported compression: {other}")),
    };
    Ok(Box::new(Bounded {
        inner,
        left: MAX_UNPACKED,
    }))
}

/// Fails, rather than ending quietly, once more than `left` bytes come out.
struct Bounded<R> {
    inner: R,
    left: u64,
}

impl<R: Read> Read for Bounded<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.left = self
            .left
            .checked_sub(n as u64)
            .ok_or_else(|| invalid("the payload decompresses to too much data"))?;
        Ok(n)
    }
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

/// One or more zstd frames, with their checksums verified.
struct Zstd<'a> {
    rest: &'a [u8],
    frame: Option<StreamingDecoder<&'a [u8], FrameDecoder>>,
}

impl Read for Zstd<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let frame = match &mut self.frame {
                Some(frame) => frame,
                None if self.rest.is_empty() => return Ok(0),
                None => {
                    let next = StreamingDecoder::new(self.rest)
                        .map_err(|e| invalid(format!("zstd: {e}")))?;
                    self.frame.insert(next)
                }
            };
            let n = frame.read(buf)?;
            if n > 0 {
                return Ok(n);
            }
            let stored = frame.decoder.get_checksum_from_data();
            if stored.is_some() && stored != frame.decoder.get_calculated_checksum() {
                return Err(invalid("zstd: checksum mismatch"));
            }
            if let Some(done) = self.frame.take() {
                self.rest = done.into_inner();
            }
        }
    }
}
