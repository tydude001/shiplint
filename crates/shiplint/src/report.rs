//! The report model, its text and JSON renderers, and the exit code.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::finding::{Finding, Severity};

/// Bumped whenever the JSON shape changes incompatibly.
pub const SCHEMA_VERSION: u32 = 1;

/// The tool that wrote a report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    pub version: String,
}

impl Tool {
    pub fn current() -> Self {
        Tool {
            name: env!("CARGO_PKG_NAME").to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
        }
    }
}

/// The artifact's container format, detected from magic bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Rpm,
    Deb,
    AppImage,
}

/// A distro table used for a run: its id and the date it was generated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableRef {
    pub id: String,
    pub date: String,
}

/// Findings for one artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactReport {
    pub path: String,
    pub sha256: String,
    pub format: Format,
    pub arch: Option<String>,
    pub tables: Vec<TableRef>,
    pub findings: Vec<Finding>,
}

/// A whole run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub schema_version: u32,
    pub tool: Tool,
    pub artifacts: Vec<ArtifactReport>,
}

impl Report {
    pub fn new(artifacts: Vec<ArtifactReport>) -> Self {
        Report {
            schema_version: SCHEMA_VERSION,
            tool: Tool::current(),
            artifacts,
        }
    }

    pub fn findings(&self) -> impl Iterator<Item = &Finding> {
        self.artifacts.iter().flat_map(|a| a.findings.iter())
    }

    /// Exit code per PLAN § 3.6: 1 if any finding is at or above `fail_on`, else 0.
    /// Exit code 2 (unreadable artifact, usage error) never comes from a report.
    pub fn exit_code(&self, fail_on: Severity) -> u8 {
        u8::from(self.findings().any(|f| f.severity >= fail_on))
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("report serializes")
    }

    /// One `CODE slug path: message` line per finding, grouped by artifact, then a count.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        let (mut errors, mut warnings, mut infos) = (0usize, 0usize, 0usize);
        for artifact in &self.artifacts {
            for f in &artifact.findings {
                let _ = writeln!(
                    out,
                    "{} {} {}: {}",
                    f.code, f.slug, artifact.path, f.message
                );
                match f.severity {
                    Severity::Error => errors += 1,
                    Severity::Warning => warnings += 1,
                    Severity::Info => infos += 1,
                }
            }
        }
        let total = errors + warnings + infos;
        let _ = writeln!(
            out,
            "{total} finding{} ({errors} error{}, {warnings} warning{}, {infos} info) in {} artifact{}",
            plural(total),
            plural(errors),
            plural(warnings),
            self.artifacts.len(),
            plural(self.artifacts.len()),
        );
        out
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finding::Code;
    use serde_json::Value;

    fn sample() -> Report {
        let mut glibc = Finding::new(
            Code::SL203,
            "libm.so.6",
            "GLIBC_2.35 floor declared on libc",
        );
        glibc.targets = vec!["rocky-9".into()];
        glibc.evidence = vec!["hypot@GLIBC_2.35".into(), "hypotf@GLIBC_2.35".into()];
        Report::new(vec![
            ArtifactReport {
                path: "a.rpm".into(),
                sha256: "00".repeat(32),
                format: Format::Rpm,
                arch: Some("x86_64".into()),
                tables: vec![TableRef {
                    id: "rocky-9".into(),
                    date: "2026-11-27".into(),
                }],
                findings: vec![
                    glibc,
                    Finding::new(Code::SL104, "libX11-xcb.so.1", "loaded at runtime"),
                ],
            },
            ArtifactReport {
                path: "b.AppImage".into(),
                sha256: "11".repeat(32),
                format: Format::AppImage,
                arch: None,
                tables: vec![],
                findings: vec![Finding::new(Code::SL105, "libXrandr.so.2", "not used")],
            },
        ])
    }

    fn keys(v: &Value) -> Vec<&str> {
        let mut k: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        k.sort_unstable();
        k
    }

    #[test]
    fn json_round_trips() {
        let r = sample();
        let back: Report = serde_json::from_str(&r.to_json()).unwrap();
        assert_eq!(back, r);
    }

    #[test]
    fn json_field_names_match_plan() {
        let v: Value = serde_json::from_str(&sample().to_json()).unwrap();
        assert_eq!(keys(&v), ["artifacts", "schema_version", "tool"]);
        assert_eq!(v["schema_version"], SCHEMA_VERSION);
        assert_eq!(keys(&v["tool"]), ["name", "version"]);
        assert_eq!(v["tool"]["name"], "shiplint");

        let a = &v["artifacts"][0];
        assert_eq!(
            keys(a),
            ["arch", "findings", "format", "path", "sha256", "tables"]
        );
        assert_eq!(a["format"], "rpm");
        assert_eq!(v["artifacts"][1]["format"], "appimage");
        assert_eq!(v["artifacts"][1]["arch"], Value::Null);
        assert_eq!(keys(&a["tables"][0]), ["date", "id"]);

        let f = &a["findings"][0];
        assert_eq!(
            keys(f),
            [
                "code", "evidence", "message", "severity", "slug", "subject", "targets"
            ]
        );
        assert_eq!(f["code"], "SL203");
        assert_eq!(f["slug"], "glibc-floor-wrong-lib");
        assert_eq!(f["severity"], "error");
        assert_eq!(f["subject"], "libm.so.6");
        assert_eq!(f["targets"][0], "rocky-9");
        assert_eq!(f["evidence"][1], "hypotf@GLIBC_2.35");
    }

    #[test]
    fn exit_code_follows_fail_on() {
        // sample() has one error, one warning, one info.
        let r = sample();
        assert_eq!(r.exit_code(Severity::Error), 1);
        assert_eq!(r.exit_code(Severity::Warning), 1);
        assert_eq!(r.exit_code(Severity::Info), 1);

        let mut warn_only = sample();
        warn_only.artifacts[0].findings.remove(0);
        assert_eq!(warn_only.exit_code(Severity::Error), 0);
        assert_eq!(warn_only.exit_code(Severity::Warning), 1);
        assert_eq!(warn_only.exit_code(Severity::Info), 1);

        let mut info_only = warn_only.clone();
        info_only.artifacts[0].findings.clear();
        assert_eq!(info_only.exit_code(Severity::Error), 0);
        assert_eq!(info_only.exit_code(Severity::Warning), 0);
        assert_eq!(info_only.exit_code(Severity::Info), 1);

        assert_eq!(Report::new(vec![]).exit_code(Severity::Info), 0);
    }

    #[test]
    fn text_lists_findings_by_artifact_then_count() {
        let text = sample().to_text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            [
                "SL203 glibc-floor-wrong-lib a.rpm: GLIBC_2.35 floor declared on libc",
                "SL104 dlopen-undeclared a.rpm: loaded at runtime",
                "SL105 declared-unused b.AppImage: not used",
                "3 findings (1 error, 1 warning, 1 info) in 2 artifacts",
            ]
        );
    }

    #[test]
    fn text_with_no_findings_is_just_the_count() {
        let mut r = sample();
        r.artifacts.truncate(1);
        r.artifacts[0].findings.clear();
        assert_eq!(
            r.to_text(),
            "0 findings (0 errors, 0 warnings, 0 info) in 1 artifact\n"
        );
    }
}
