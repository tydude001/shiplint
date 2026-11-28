//! The `newc` cpio stream inside an RPM payload.

use std::io::{self, Read};

use super::{MAX_PATH, Result, err};

/// One cpio member's header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub name: Vec<u8>,
    pub ino: u32,
    pub nlink: u32,
    pub size: u64,
}

const HEADER: usize = 110;

fn padding(len: u64) -> u64 {
    (4 - len % 4) % 4
}

fn skip(reader: &mut dyn Read, n: u64) -> Result<()> {
    if io::copy(&mut reader.take(n), &mut io::sink())? != n {
        return err("the cpio payload is truncated");
    }
    Ok(())
}

/// Call `visit` for each member with a reader over its data. Data `visit` leaves unread is
/// skipped. The stream must end with the `TRAILER!!!` member.
pub fn read(
    reader: &mut dyn Read,
    mut visit: impl FnMut(Member, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    loop {
        let mut header = [0u8; HEADER];
        reader.read_exact(&mut header)?;
        if &header[..6] != b"070701" && &header[..6] != b"070702" {
            return err("the RPM payload is not a newc cpio stream");
        }
        let field = |i: usize| -> Result<u32> {
            let bytes = &header[6 + i * 8..14 + i * 8];
            std::str::from_utf8(bytes)
                .ok()
                .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
                .and_then(|s| u32::from_str_radix(s, 16).ok())
                .map_or_else(|| err("bad number in a cpio header"), Ok)
        };
        let (ino, nlink, size, name_size) = (field(0)?, field(4)?, field(6)?, field(11)?);
        let name_size = name_size as usize;
        if name_size == 0 || name_size > MAX_PATH + 1 {
            return err("bad name length in a cpio header");
        }
        let mut name = vec![0; name_size];
        reader.read_exact(&mut name)?;
        if name.pop() != Some(0) {
            return err("unterminated name in a cpio header");
        }
        skip(reader, padding((HEADER + name_size) as u64))?;
        if name == b"TRAILER!!!" {
            return Ok(());
        }
        let size = u64::from(size);
        let mut data = reader.take(size);
        visit(
            Member {
                name,
                ino,
                nlink,
                size,
            },
            &mut data,
        )?;
        let unread = data.limit();
        skip(reader, unread + padding(size))?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(name: &str, ino: u32, data: &[u8]) -> Vec<u8> {
        let mut fields = [0u32; 13];
        fields[0] = ino;
        fields[4] = 1;
        fields[6] = data.len() as u32;
        fields[11] = name.len() as u32 + 1;
        let mut out = b"070701".to_vec();
        for f in fields {
            out.extend(format!("{f:08x}").bytes());
        }
        out.extend(name.bytes());
        out.push(0);
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
        out
    }

    fn names(stream: &[u8]) -> Result<Vec<String>> {
        let mut seen = Vec::new();
        read(&mut &stream[..], |m, _unread| {
            seen.push(String::from_utf8_lossy(&m.name).into_owned());
            Ok(())
        })?;
        Ok(seen)
    }

    #[test]
    fn reads_members_and_skips_unread_data() {
        let mut stream = member("./a", 1, b"hello");
        stream.extend(member("./b", 2, b""));
        stream.extend(member("TRAILER!!!", 0, b""));
        assert_eq!(names(&stream).unwrap(), ["./a", "./b"]);
    }

    #[test]
    fn a_stream_without_a_trailer_is_an_error() {
        let stream = member("./a", 1, b"hello");
        assert!(names(&stream).is_err());
        assert!(names(&stream[..stream.len() - 4]).is_err());
        assert!(names(&[b'0'; 200]).is_err());
    }
}
