//! Severities, check codes and findings.

use std::fmt;

use serde::{Deserialize, Serialize};

/// How serious a finding is. Ordered: `Info < Warning < Error`.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    clap::ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Error => "error",
        }
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A check code. Codes are never renumbered or reused: SL101, SL102 and SL401 were dropped
/// before the first release, and stay unused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(into = "&'static str", try_from = "String")]
pub enum Code {
    SL103,
    SL104,
    SL105,
    SL201,
    SL202,
    SL203,
    SL204,
    SL301,
}

impl Code {
    /// Every code, in numeric order.
    pub const ALL: [Code; 8] = [
        Code::SL103,
        Code::SL104,
        Code::SL105,
        Code::SL201,
        Code::SL202,
        Code::SL203,
        Code::SL204,
        Code::SL301,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Code::SL103 => "SL103",
            Code::SL104 => "SL104",
            Code::SL105 => "SL105",
            Code::SL201 => "SL201",
            Code::SL202 => "SL202",
            Code::SL203 => "SL203",
            Code::SL204 => "SL204",
            Code::SL301 => "SL301",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Code::SL103 => "needed-undeclared",
            Code::SL104 => "dlopen-undeclared",
            Code::SL105 => "declared-unused",
            Code::SL201 => "glibc-floor-missing",
            Code::SL202 => "glibc-floor-too-low",
            Code::SL203 => "glibc-floor-wrong-lib",
            Code::SL204 => "glibc-target-unsupported",
            Code::SL301 => "owns-base-dir",
        }
    }

    pub fn default_severity(self) -> Severity {
        match self {
            Code::SL103 | Code::SL201 | Code::SL202 | Code::SL203 | Code::SL301 => Severity::Error,
            Code::SL104 => Severity::Warning,
            Code::SL105 | Code::SL204 => Severity::Info,
        }
    }

    /// Look a code up by its `SLnnn` form or by its slug.
    pub fn parse(s: &str) -> Option<Code> {
        Code::ALL
            .into_iter()
            .find(|c| c.as_str() == s || c.slug() == s)
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<Code> for &'static str {
    fn from(c: Code) -> Self {
        c.as_str()
    }
}

impl TryFrom<String> for Code {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        Code::parse(&s).ok_or_else(|| format!("unknown check code `{s}`"))
    }
}

/// One problem found in an artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub code: Code,
    pub slug: String,
    pub severity: Severity,
    /// What the finding is about: a soname, a directory or a file.
    pub subject: String,
    pub message: String,
    /// Target distro ids the finding applies to.
    pub targets: Vec<String>,
    /// Supporting detail, such as the symbols behind a glibc version node.
    pub evidence: Vec<String>,
}

impl Finding {
    /// A finding at the code's default severity, with no targets or evidence.
    pub fn new(code: Code, subject: impl Into<String>, message: impl Into<String>) -> Self {
        Finding {
            code,
            slug: code.slug().to_owned(),
            severity: code.default_severity(),
            subject: subject.into(),
            message: message.into(),
            targets: Vec::new(),
            evidence: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn severity_is_ordered() {
        assert!(Severity::Info < Severity::Warning);
        assert!(Severity::Warning < Severity::Error);
    }

    #[test]
    fn severity_serializes_lowercase() {
        for (s, name) in [
            (Severity::Info, "info"),
            (Severity::Warning, "warning"),
            (Severity::Error, "error"),
        ] {
            assert_eq!(serde_json::to_string(&s).unwrap(), format!("\"{name}\""));
            assert_eq!(s.to_string(), name);
        }
    }

    #[test]
    fn codes_are_unique_and_sorted() {
        let mut codes: Vec<_> = Code::ALL.iter().map(|c| c.as_str()).collect();
        let mut slugs: Vec<_> = Code::ALL.iter().map(|c| c.slug()).collect();
        assert!(codes.windows(2).all(|w| w[0] < w[1]), "ALL is not in order");
        codes.dedup();
        slugs.sort_unstable();
        slugs.dedup();
        assert_eq!(codes.len(), Code::ALL.len());
        assert_eq!(slugs.len(), Code::ALL.len());
    }

    #[test]
    fn code_parses_from_code_or_slug() {
        for c in Code::ALL {
            assert_eq!(Code::parse(c.as_str()), Some(c));
            assert_eq!(Code::parse(c.slug()), Some(c));
        }
        assert_eq!(Code::parse("SL999"), None);
        assert!(serde_json::from_str::<Code>("\"SL999\"").is_err());
    }

    #[test]
    fn code_serializes_as_its_code_string() {
        assert_eq!(serde_json::to_string(&Code::SL203).unwrap(), "\"SL203\"");
        assert_eq!(
            serde_json::from_str::<Code>("\"SL203\"").unwrap(),
            Code::SL203
        );
    }

    #[test]
    fn new_finding_takes_slug_and_default_severity() {
        let f = Finding::new(Code::SL104, "libX11-xcb.so.1", "loaded at runtime");
        assert_eq!(f.slug, "dlopen-undeclared");
        assert_eq!(f.severity, Severity::Warning);
        assert!(f.targets.is_empty() && f.evidence.is_empty());
    }
}
