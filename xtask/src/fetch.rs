//! Downloads, with curl, into a cache outside the repository. Everything that comes from a
//! mirror is untrusted: it is only parsed, and each file a signed or primary index names is
//! checked against the checksum given there. Signatures are not verified; the indexes are
//! trusted as far as HTTPS to the distribution's own host.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256, Sha512};

/// Says what this is and nothing about who runs it.
const USER_AGENT: &str = "shiplint-data";
/// Larger than any index or package fetched here.
const MAX_DOWNLOAD: &str = "1073741824";
/// Most bytes read from one decompressed index.
const MAX_INDEX: u64 = 8 << 30;

pub struct Fetcher {
    cache: PathBuf,
    offline: bool,
}

#[derive(Clone, Copy)]
pub enum Checksum<'a> {
    Sha256(&'a str),
    Sha512(&'a str),
}

impl Checksum<'_> {
    fn hex(&self) -> &str {
        match self {
            Checksum::Sha256(h) | Checksum::Sha512(h) => h,
        }
    }

    fn matches(&self, path: &Path) -> Result<bool, String> {
        fn digest<D: Digest>(path: &Path) -> std::io::Result<String> {
            let mut file = File::open(path)?;
            let mut hash = D::new();
            let mut block = vec![0; 1 << 16];
            loop {
                let n = file.read(&mut block)?;
                if n == 0 {
                    break;
                }
                hash.update(&block[..n]);
            }
            Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
        }
        let found = match self {
            Checksum::Sha256(_) => digest::<Sha256>(path),
            Checksum::Sha512(_) => digest::<Sha512>(path),
        };
        let found = found.map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(found.eq_ignore_ascii_case(self.hex()))
    }
}

/// A path inside a repository, as an index spells it: relative, and nothing but a path.
pub fn safe_path(path: &str) -> Result<&str, String> {
    let ok = !path.is_empty()
        && !path.starts_with(['/', '-'])
        && path.split('/').all(|part| part != "..")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-+~%^".contains(&b));
    ok.then_some(path)
        .ok_or_else(|| format!("unexpected path in an index: {path:?}"))
}

impl Fetcher {
    pub fn new(cache: PathBuf, offline: bool) -> Result<Fetcher, String> {
        std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
        Ok(Fetcher { cache, offline })
    }

    fn download(&self, url: &str, to: &Path, redirects: &str) -> Result<(), String> {
        let part = to.with_extension("part");
        let status = Command::new("curl")
            .args(["--disable", "--fail", "--silent", "--show-error"])
            .args(["--location", "--retry", "3", "--connect-timeout", "30"])
            .args(["--speed-limit", "1000", "--speed-time", "120"])
            .args(["--proto", "=https", "--proto-redir", redirects])
            .args(["--max-filesize", MAX_DOWNLOAD, "--user-agent", USER_AGENT])
            .arg("--output")
            .arg(&part)
            .arg("--")
            .arg(url)
            .status()
            .map_err(|e| format!("cannot run curl: {e}"))?;
        if !status.success() {
            return Err(format!("cannot fetch {url}"));
        }
        std::fs::rename(&part, to).map_err(|e| format!("{}: {e}", to.display()))
    }

    /// An index that changes in place, such as `repomd.xml`: fetched on every run.
    pub fn index(&self, url: &str) -> Result<String, String> {
        let name: String = url
            .trim_start_matches("https://")
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let path = self.cache.join(name);
        if !(self.offline && path.exists()) {
            self.download(url, &path, "=https")?;
        }
        std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// A file that nothing gives a checksum for, such as a release's list of checksums.
    pub fn unpinned(&self, url: &str, to: &Path) -> Result<(), String> {
        self.download(url, to, "=https")
    }

    /// A file kept under a name the caller chose, from HTTPS only. It is fetched if it is not
    /// there, and its checksum is checked on every call.
    pub fn pinned(&self, url: &str, to: &Path, checksum: Checksum) -> Result<(), String> {
        if !to.exists() {
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            self.download(url, to, "=https")?;
        }
        if !checksum.matches(to)? {
            return Err(format!(
                "{}: the checksum does not match the pinned one",
                to.display()
            ));
        }
        Ok(())
    }

    /// A file with a known checksum: fetched once. A mirror may redirect to plain HTTP,
    /// since the checksum is what is trusted.
    pub fn file(&self, url: &str, checksum: Checksum) -> Result<PathBuf, String> {
        let hex = checksum.hex();
        if hex.len() < 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("{url}: not a checksum: {hex:?}"));
        }
        let path = self.cache.join(&hex[..64]);
        if path.exists() && checksum.matches(&path)? {
            return Ok(path);
        }
        self.download(url, &path, "=http,https")?;
        if !checksum.matches(&path)? {
            let _ = std::fs::remove_file(&path);
            return Err(format!("{url}: the checksum does not match the index"));
        }
        Ok(path)
    }
}

/// Read an index, decompressing by its magic bytes.
pub fn open(path: &Path) -> Result<Box<dyn Read>, String> {
    let fail = |e: String| format!("{}: {e}", path.display());
    let mut magic = [0; 6];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .map_err(|e| fail(e.to_string()))?;
    let file = BufReader::new(File::open(path).map_err(|e| fail(e.to_string()))?);
    let reader: Box<dyn Read> = match magic {
        [0x1f, 0x8b, ..] => Box::new(flate2::bufread::MultiGzDecoder::new(file)),
        [0x28, 0xb5, 0x2f, 0xfd, ..] => Box::new(
            ruzstd::decoding::StreamingDecoder::new(file).map_err(|e| fail(e.to_string()))?,
        ),
        [0xfd, b'7', b'z', b'X', b'Z', 0] => Box::new(lzma_rust2::XzReader::new(file, true)),
        _ => Box::new(file),
    };
    Ok(Box::new(reader.take(MAX_INDEX)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_paths_stay_inside_the_repository() {
        assert!(safe_path("repodata/ab12-primary.xml.zst").is_ok());
        assert!(safe_path("pool/main/g/glibc/libc6_2.36-9+deb12u1_amd64.deb").is_ok());
        for bad in ["", "/etc/x", "a/../b", "https://x/y", "-o", "a b", "a?b"] {
            assert!(safe_path(bad).is_err(), "{bad}");
        }
    }
}
