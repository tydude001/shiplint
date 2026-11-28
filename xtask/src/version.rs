//! Package version order, as rpm and dpkg define it. Several versions of a package can sit in
//! one repository, and only the newest goes into a table.

use std::cmp::Ordering;

/// rpm's `rpmvercmp`, for one of epoch, version or release.
pub fn rpmvercmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    // Everything but letters, digits, `~` and `^` only separates.
    fn skip(s: &[u8]) -> usize {
        s.iter()
            .position(|c| c.is_ascii_alphanumeric() || *c == b'~' || *c == b'^')
            .unwrap_or(s.len())
    }
    loop {
        a = &a[skip(a)..];
        b = &b[skip(b)..];
        // `~` sorts before anything, even the end; `^` after the end and before the rest.
        match (a.first(), b.first()) {
            (Some(b'~'), Some(b'~')) | (Some(b'^'), Some(b'^')) => {
                a = &a[1..];
                b = &b[1..];
                continue;
            }
            (Some(b'~'), _) => return Ordering::Less,
            (_, Some(b'~')) => return Ordering::Greater,
            (Some(b'^'), None) => return Ordering::Greater,
            (None, Some(b'^')) => return Ordering::Less,
            (Some(b'^'), _) => return Ordering::Less,
            (_, Some(b'^')) => return Ordering::Greater,
            (None, _) | (_, None) => return a.len().cmp(&b.len()),
            _ => {}
        }
        let numeric = a[0].is_ascii_digit();
        let run = |s: &[u8]| {
            s.iter()
                .position(|c| {
                    if numeric {
                        !c.is_ascii_digit()
                    } else {
                        !c.is_ascii_alphabetic()
                    }
                })
                .unwrap_or(s.len())
        };
        let (i, j) = (run(a), run(b));
        // A number is newer than a word.
        if j == 0 {
            return if numeric {
                Ordering::Greater
            } else {
                Ordering::Less
            };
        }
        let (mut x, mut y) = (&a[..i], &b[..j]);
        let order = if numeric {
            while x.first() == Some(&b'0') {
                x = &x[1..];
            }
            while y.first() == Some(&b'0') {
                y = &y[1..];
            }
            x.len().cmp(&y.len()).then_with(|| x.cmp(y))
        } else {
            x.cmp(y)
        };
        if order != Ordering::Equal {
            return order;
        }
        a = &a[i..];
        b = &b[j..];
    }
}

/// dpkg's order of one upstream version or revision.
fn dpkg_part(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    // `~`, then the end, then letters, then everything else.
    let rank = |c: Option<&u8>| match c {
        Some(b'~') => -1,
        None => 0,
        Some(c) if c.is_ascii_digit() => 0,
        Some(c) if c.is_ascii_alphabetic() => i32::from(*c),
        Some(c) => i32::from(*c) + 256,
    };
    while !a.is_empty() || !b.is_empty() {
        while a.first().is_some_and(|c| !c.is_ascii_digit())
            || b.first().is_some_and(|c| !c.is_ascii_digit())
        {
            let order = rank(a.first()).cmp(&rank(b.first()));
            if order != Ordering::Equal {
                return order;
            }
            a = a.get(1..).unwrap_or_default();
            b = b.get(1..).unwrap_or_default();
        }
        let digits = |s: &[u8]| {
            s.iter()
                .position(|c| !c.is_ascii_digit())
                .unwrap_or(s.len())
        };
        let (i, j) = (digits(a), digits(b));
        let trim = |s: &[u8]| s.iter().position(|c| *c != b'0').unwrap_or(s.len());
        let (x, y) = (&a[trim(&a[..i])..i], &b[trim(&b[..j])..j]);
        let order = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
        if order != Ordering::Equal {
            return order;
        }
        a = &a[i..];
        b = &b[j..];
    }
    Ordering::Equal
}

/// dpkg's order of `[epoch:]upstream[-revision]`.
pub fn dpkg_cmp(a: &str, b: &str) -> Ordering {
    fn split(v: &str) -> (u64, &str, &str) {
        let (epoch, rest) = v.split_once(':').unwrap_or(("0", v));
        let (upstream, revision) = rest.rsplit_once('-').unwrap_or((rest, ""));
        (epoch.parse().unwrap_or(0), upstream, revision)
    }
    let (a, b) = (split(a), split(b));
    a.0.cmp(&b.0)
        .then_with(|| dpkg_part(a.1, b.1))
        .then_with(|| dpkg_part(a.2, b.2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpm_order() {
        for (older, newer) in [
            ("1.0", "1.1"),
            ("1.9", "1.10"),
            ("2.34", "2.34.1"),
            ("1.0~rc1", "1.0"),
            ("1.0", "1.0^git1"),
            ("1.0^git1", "1.0.1"),
            ("1.0a", "1.0b"),
            ("1.a", "1.1"),
            ("290.el9", "290.el9_9"),
        ] {
            assert_eq!(rpmvercmp(older, newer), Ordering::Less, "{older} {newer}");
            assert_eq!(
                rpmvercmp(newer, older),
                Ordering::Greater,
                "{newer} {older}"
            );
        }
        assert_eq!(rpmvercmp("1.05", "1.5"), Ordering::Equal);
    }

    #[test]
    fn dpkg_order() {
        for (older, newer) in [
            ("1.0", "1.1"),
            ("1.9-1", "1.10-1"),
            ("2.36-9", "2.36-9+deb12u1"),
            ("2.36-9+deb12u9", "2.36-9+deb12u10"),
            ("1.0~rc1", "1.0"),
            ("9.9", "1:1.0"),
            ("1.0-1", "1.0-1ubuntu1"),
            ("1.0a", "1.0+"),
        ] {
            assert_eq!(dpkg_cmp(older, newer), Ordering::Less, "{older} {newer}");
            assert_eq!(dpkg_cmp(newer, older), Ordering::Greater, "{newer} {older}");
        }
        assert_eq!(dpkg_cmp("0:1.0", "1.0"), Ordering::Equal);
    }
}
