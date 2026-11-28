//! Dotted numeric versions, as glibc and its version nodes use them.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(Vec<u32>);

impl Version {
    /// The leading `N.N...` of a package version, so `2.34-1.el9` and `1:2.34` are 2.34.
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.split_once(':').map_or(s, |(_, rest)| rest);
        let end = s
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(s.len());
        let mut parts = s[..end]
            .trim_end_matches('.')
            .split('.')
            .map(|p| p.parse().ok())
            .collect::<Option<Vec<u32>>>()?;
        while parts.len() > 1 && parts.last() == Some(&0) {
            parts.pop();
        }
        Some(Version(parts))
    }

    /// The version of a `GLIBC_N.N` node. `None` for nodes such as `GLIBC_ABI_DT_RELR`.
    pub fn of_node(node: &str) -> Option<Version> {
        let rest = node.strip_prefix("GLIBC_")?;
        if !rest.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
            return None;
        }
        Version::parse(rest)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, part) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(".")?;
            }
            write!(f, "{part}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(v("2.4") < v("2.35"));
        assert!(v("2.2.5") < v("2.3"));
        assert_eq!(v("2.34-290.el9_9"), v("2.34"));
        assert_eq!(v("1:2.36-9+deb12u1"), v("2.36"));
        assert_eq!(v("2.34.0"), v("2.34"));
        assert_eq!(v("2.35").to_string(), "2.35");
        assert_eq!(Version::parse("x"), None);
        assert_eq!(Version::of_node("GLIBC_2.35"), Some(v("2.35")));
        assert_eq!(Version::of_node("GLIBC_ABI_DT_RELR"), None);
        assert_eq!(Version::of_node("GLIBCXX_3.4"), None);
    }
}
