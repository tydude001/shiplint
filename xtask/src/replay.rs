//! `cargo xtask replay` (PLAN § 5): fetch the pinned artifacts, rebuild the PR packages, run
//! the tool on each one and compare its findings with the rows of the corpus file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Deserialize;
use shiplint::{Code, Finding, Report, Severity};

use crate::fetch::{Checksum, Fetcher, safe_path};

/// The image of `corpus/Containerfile`, which has `rpm2cpio` and `cpio`.
const IMAGE: &str = "localhost/shiplint-reference";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Corpus {
    artifact: Vec<Artifact>,
    nfpm: Nfpm,
    repack: Vec<Repack>,
    case: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Artifact {
    /// The release's page.
    release: String,
    file: String,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nfpm {
    url: String,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Repack {
    name: String,
    /// The release file whose contents are packaged again.
    base: String,
    /// `owner/name` on GitHub.
    repository: String,
    /// The pull request the commit belongs to, for the reader.
    #[allow(dead_code)]
    pull: u32,
    commit: String,
    nfpm_yaml_sha256: String,
    postinst_sha256: String,
}

/// One row of PLAN § 5.2.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    row: String,
    /// The results directory the expectations come from.
    source: String,
    artifacts: Vec<String>,
    /// Codes for which `expect` and `unsettled` are the whole answer.
    #[serde(default)]
    complete: Vec<Code>,
    #[serde(default)]
    expect: Vec<Pattern>,
    #[serde(default)]
    forbid: Vec<Pattern>,
    #[serde(default)]
    unsettled: Vec<Pattern>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pattern {
    code: Code,
    /// Any subject when absent.
    subject: Option<String>,
    /// Any severity when absent.
    severity: Option<Severity>,
}

impl Pattern {
    fn names(&self, finding: &Finding) -> bool {
        self.code == finding.code && self.subject.as_ref().is_none_or(|s| *s == finding.subject)
    }

    fn subject(&self) -> &str {
        self.subject.as_deref().unwrap_or("(any subject)")
    }
}

impl Case {
    /// Whether the row says anything about one of these codes.
    fn concerns(&self, codes: &BTreeSet<Code>) -> bool {
        self.complete.iter().any(|c| codes.contains(c))
            || [&self.expect, &self.forbid, &self.unsettled]
                .into_iter()
                .flatten()
                .any(|p| codes.contains(&p.code))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Mismatch {
    code: Code,
    subject: String,
    expected: String,
    got: String,
    /// The rows that say so, each with its source.
    rows: Vec<String>,
}

#[derive(Debug, Default)]
struct Verdict {
    mismatches: Vec<Mismatch>,
    /// Code, subject and what the tool said about it.
    unsettled: Vec<(Code, String, Option<Severity>)>,
    unasserted: Vec<(Code, String, Severity)>,
}

impl Verdict {
    fn mismatch(&mut self, code: Code, subject: &str, expected: &str, got: String, case: &Case) {
        let row = format!("{} [{}]", case.row, case.source);
        let same = self
            .mismatches
            .iter_mut()
            .find(|m| m.code == code && m.subject == subject);
        match same {
            Some(m) => {
                if !m.rows.contains(&row) {
                    m.rows.push(row);
                }
            }
            None => self.mismatches.push(Mismatch {
                code,
                subject: subject.to_owned(),
                expected: expected.to_owned(),
                got,
                rows: vec![row],
            }),
        }
    }
}

/// Compare one artifact's findings with every row that names it (PLAN § 5).
fn compare(cases: &[&Case], findings: &[Finding], codes: &BTreeSet<Code>) -> Verdict {
    let mut verdict = Verdict::default();
    let selected = |p: &&Pattern| codes.contains(&p.code);
    let got = |f: &Finding| format!("{} {} at {}", f.code, f.subject, f.severity);

    for case in cases {
        for pattern in case.expect.iter().filter(selected) {
            let found: Vec<&Finding> = findings.iter().filter(|f| pattern.names(f)).collect();
            let expected = match pattern.severity {
                Some(severity) => format!("present at {severity}"),
                None => "present".to_owned(),
            };
            if found.is_empty() {
                let absent = "absent".to_owned();
                verdict.mismatch(pattern.code, pattern.subject(), &expected, absent, case);
            }
            for f in found {
                if pattern.severity.is_some_and(|s| s != f.severity) {
                    verdict.mismatch(f.code, &f.subject, &expected, got(f), case);
                }
            }
        }
        for pattern in case.forbid.iter().filter(selected) {
            for f in findings.iter().filter(|f| pattern.names(f)) {
                verdict.mismatch(f.code, &f.subject, "absent", got(f), case);
            }
        }
    }

    let any = |list: fn(&Case) -> &Vec<Pattern>, f: &Finding| {
        cases.iter().any(|c| list(c).iter().any(|p| p.names(f)))
    };
    for f in findings.iter().filter(|f| codes.contains(&f.code)) {
        if any(|c| &c.expect, f) || any(|c| &c.forbid, f) {
            // Judged above. A forbidden finding in a complete code is reported once.
            if let Some(case) = cases
                .iter()
                .find(|c| c.complete.contains(&f.code) && !any(|c| &c.expect, f))
            {
                verdict.mismatch(f.code, &f.subject, "absent", got(f), case);
            }
        } else if any(|c| &c.unsettled, f) {
            // Listed below.
        } else if let Some(case) = cases.iter().find(|c| c.complete.contains(&f.code)) {
            verdict.mismatch(f.code, &f.subject, "absent", got(f), case);
        } else {
            verdict
                .unasserted
                .push((f.code, f.subject.clone(), f.severity));
        }
    }

    for pattern in cases.iter().flat_map(|c| &c.unsettled).filter(selected) {
        let seen = findings.iter().find(|f| pattern.names(f));
        verdict.unsettled.push((
            pattern.code,
            pattern.subject().to_owned(),
            seen.map(|f| f.severity),
        ));
    }
    verdict
}

/// The codes `--only` selects: each word is a code or the start of one.
fn select(only: &[String]) -> Result<BTreeSet<Code>, String> {
    let mut codes = BTreeSet::new();
    if only.is_empty() {
        codes.extend(Code::ALL);
    }
    for word in only {
        let matched: Vec<Code> = Code::ALL
            .into_iter()
            .filter(|c| !word.is_empty() && c.as_str().starts_with(word.as_str()))
            .collect();
        if matched.is_empty() {
            return Err(format!("--only {word}: no check code starts with this"));
        }
        codes.extend(matched);
    }
    Ok(codes)
}

struct Paths {
    repo: PathBuf,
    cache: PathBuf,
}

/// The directory a release's files are kept in, and the URL they come from.
fn release_dir(cache: &Path, release: &str) -> Result<(PathBuf, String), String> {
    let bad = || format!("not a release page: {release}");
    let (project, tag) = release.split_once("/releases/tag/").ok_or_else(bad)?;
    let app = project.rsplit('/').next().ok_or_else(bad)?;
    let dir = format!("{app}-{}", tag.trim_start_matches('v'));
    safe_path(&dir)?;
    Ok((
        cache.join(dir),
        format!("{project}/releases/download/{tag}"),
    ))
}

/// A release file, checked against the release's `SHA256SUMS.txt` and the pinned sha256.
fn release_file(fetcher: &Fetcher, cache: &Path, a: &Artifact) -> Result<PathBuf, String> {
    safe_path(&a.file)?;
    let (dir, base) = release_dir(cache, &a.release)?;
    let sums = dir.join("SHA256SUMS.txt");
    if !sums.exists() {
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        fetcher.unpinned(&format!("{base}/SHA256SUMS.txt"), &sums)?;
    }
    let listed = std::fs::read_to_string(&sums).map_err(|e| format!("{}: {e}", sums.display()))?;
    let listed = listed.lines().find_map(|line| {
        let (sha, file) = line.split_once(char::is_whitespace)?;
        (file.trim_start().trim_start_matches('*') == a.file).then_some(sha)
    });
    if !listed.is_some_and(|sha| sha.eq_ignore_ascii_case(&a.sha256)) {
        return Err(format!(
            "{}: SHA256SUMS.txt does not give the pinned sha256",
            a.file
        ));
    }
    let path = dir.join(&a.file);
    fetcher.pinned(
        &format!("{base}/{}", a.file),
        &path,
        Checksum::Sha256(&a.sha256),
    )?;
    Ok(path)
}

pub(crate) fn run_quietly(command: &mut Command, what: &str) -> Result<(), String> {
    let out = command
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{what}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let last: Vec<&str> = err.lines().rev().take(3).collect();
    Err(format!(
        "{what} failed: {}",
        last.into_iter().rev().collect::<Vec<_>>().join(" / ")
    ))
}

/// Build one PR package in a container with no network.
fn repack(
    fetcher: &Fetcher,
    paths: &Paths,
    nfpm: &Nfpm,
    r: &Repack,
    base: &Path,
) -> Result<PathBuf, String> {
    // The name becomes a directory in the cache.
    safe_path(&r.name.replace('@', "-"))?;
    if r.name.contains('/') {
        return Err(format!("{}: not a repack name", r.name));
    }
    safe_path(&r.repository)?;
    if !r.commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("{}: not a commit: {}", r.name, r.commit));
    }
    let inputs = paths.cache.join("repack-inputs");
    let tarball = inputs.join(format!("nfpm-{}.tar.gz", nfpm.sha256));
    fetcher.pinned(&nfpm.url, &tarball, Checksum::Sha256(&nfpm.sha256))?;
    let source = format!(
        "https://raw.githubusercontent.com/{}/{}/packaging/linux",
        r.repository, r.commit
    );
    let mut files = Vec::new();
    for (file, sha256) in [
        ("nfpm.yaml", &r.nfpm_yaml_sha256),
        ("postinst.sh", &r.postinst_sha256),
    ] {
        let path = inputs.join(format!("{sha256}-{file}"));
        fetcher.pinned(&format!("{source}/{file}"), &path, Checksum::Sha256(sha256))?;
        files.push((file, path));
    }

    // `<app>-<version>@<commit>`.
    let (app, version) = r
        .name
        .split_once('@')
        .and_then(|(n, _)| n.rsplit_once('-'))
        .ok_or_else(|| format!("{}: not <app>-<version>@<commit>", r.name))?;
    let out = paths.cache.join("repack").join(&r.name);
    let package = out.join("package.rpm");
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    if package.exists() {
        std::fs::remove_file(&package).map_err(|e| format!("{}: {e}", package.display()))?;
    }
    let mount =
        |from: &Path, to: &str, mode: &str| format!("--volume={}:{to}:{mode}", from.display());
    let mut command = Command::new("podman");
    command
        .args(["run", "--rm", "--network=none", "--arch=amd64"])
        .args(["--security-opt", "label=disable"])
        .arg(mount(base, "/in/base.rpm", "ro"))
        .arg(mount(&tarball, "/in/nfpm.tar.gz", "ro"));
    for (file, path) in &files {
        command.arg(mount(path, &format!("/in/{file}"), "ro"));
    }
    command
        .arg(mount(
            &paths.repo.join("corpus/repack.sh"),
            "/repack.sh",
            "ro",
        ))
        .arg(mount(&out, "/out", "rw"))
        .args([IMAGE, "bash", "/repack.sh", app, version]);
    run_quietly(&mut command, &format!("repack {}", r.name))?;
    Ok(package)
}

/// Run the built tool on one artifact.
fn check(tool: &Path, artifact: &Path) -> Result<Vec<Finding>, String> {
    let out = Command::new(tool)
        .args(["check", "--format", "json"])
        .arg(artifact)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{}: {e}", tool.display()))?;
    if !matches!(out.status.code(), Some(0 | 1)) {
        return Err(format!(
            "shiplint failed on {}: {}",
            artifact.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let report: Report = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("{}: unreadable report: {e}", artifact.display()))?;
    Ok(report
        .artifacts
        .into_iter()
        .flat_map(|a| a.findings)
        .collect())
}

/// Build a release binary of the tool, for the host or for `triple`.
pub(crate) fn build_tool(repo: &Path, triple: Option<&str>) -> Result<PathBuf, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command.args(["build", "--release", "--quiet", "--package", "shiplint"]);
    if let Some(triple) = triple {
        command.args(["--target", triple]);
    }
    let status = command
        .current_dir(repo)
        .stdin(Stdio::null())
        .status()
        .map_err(|e| format!("cannot run cargo: {e}"))?;
    if !status.success() {
        return Err("cannot build shiplint".to_owned());
    }
    // This binary is <target>/<profile>/xtask.
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let target = me.parent().and_then(Path::parent);
    let tool = target
        .map(|t| match triple {
            Some(triple) => t.join(triple).join("release/shiplint"),
            None => t.join("release/shiplint"),
        })
        .filter(|t| t.is_file());
    tool.ok_or_else(|| "cannot find the built shiplint".to_owned())
}

fn load(corpus: &Path) -> Result<Corpus, String> {
    let text = std::fs::read_to_string(corpus).map_err(|e| format!("{}: {e}", corpus.display()))?;
    toml::from_str(&text).map_err(|e| format!("{}: {e}", corpus.display()))
}

fn paths(cache: Option<PathBuf>) -> Result<Paths, String> {
    let cache = cache
        .or_else(|| std::env::var_os("SHIPLINT_CORPUS").map(PathBuf::from))
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache/shiplint-corpus"))
        })
        .ok_or("no cache directory: pass --cache")?;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("no repository directory")?
        .to_owned();
    Ok(Paths { repo, cache })
}

/// Build the image that the PR packages are rebuilt in.
fn build_image(repo: &Path) -> Result<(), String> {
    let dir = repo.join("corpus");
    let mut command = Command::new("podman");
    command
        .args(["build", "--quiet", "--arch=amd64", "--tag", IMAGE, "--file"])
        .arg(dir.join("Containerfile"))
        .arg(&dir);
    run_quietly(&mut command, "podman build")
}

impl Corpus {
    fn release(&self, fetcher: &Fetcher, cache: &Path, file: &str) -> Result<PathBuf, String> {
        let a = self.artifact.iter().find(|a| a.file == file);
        let a = a.ok_or_else(|| format!("{file}: not pinned in the corpus file"))?;
        release_file(fetcher, cache, a)
    }
}

/// Every artifact of the corpus, fetched or rebuilt.
pub(crate) struct Inputs {
    pub repo: PathBuf,
    pub cache: PathBuf,
    /// Releases and then repacks, in corpus order, relative to `cache`.
    pub artifacts: Vec<PathBuf>,
}

pub(crate) fn inputs(corpus: &Path, cache: Option<PathBuf>) -> Result<Inputs, String> {
    let corpus = load(corpus)?;
    let paths = paths(cache)?;
    let fetcher = Fetcher::new(paths.cache.clone(), false)?;
    let release = |file: &str| corpus.release(&fetcher, &paths.cache, file);
    let mut artifacts = Vec::new();
    for a in &corpus.artifact {
        artifacts.push(release(&a.file)?);
    }
    if !corpus.repack.is_empty() {
        build_image(&paths.repo)?;
    }
    for r in &corpus.repack {
        let base = release(&r.base)?;
        artifacts.push(repack(&fetcher, &paths, &corpus.nfpm, r, &base)?);
    }
    let artifacts = artifacts
        .iter()
        .map(|a| a.strip_prefix(&paths.cache).map(Path::to_owned))
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    Ok(Inputs {
        repo: paths.repo,
        cache: paths.cache,
        artifacts,
    })
}

pub fn run(only: &[String], corpus: &Path, cache: Option<PathBuf>) -> Result<(), String> {
    let codes = select(only)?;
    let corpus = load(corpus)?;
    let paths = paths(cache)?;
    let fetcher = Fetcher::new(paths.cache.clone(), false)?;

    let cases: Vec<&Case> = corpus.case.iter().filter(|c| c.concerns(&codes)).collect();
    // Every artifact a selected row names, with the rows that name it, in row order.
    let mut names: Vec<&str> = Vec::new();
    let mut rows_of: BTreeMap<&str, Vec<&Case>> = BTreeMap::new();
    for case in &cases {
        for name in &case.artifacts {
            let rows = rows_of.entry(name).or_default();
            if rows.is_empty() {
                names.push(name);
            }
            rows.push(case);
        }
    }

    let tool = build_tool(&paths.repo, None)?;
    if names
        .iter()
        .any(|n| corpus.repack.iter().any(|r| r.name == *n))
    {
        build_image(&paths.repo)?;
    }

    let release = |file: &str| corpus.release(&fetcher, &paths.cache, file);

    let mut unavailable: BTreeMap<&str, String> = BTreeMap::new();
    let mut verdicts: Vec<(&str, Verdict)> = Vec::new();
    for name in &names {
        let path = match corpus.repack.iter().find(|r| r.name == *name) {
            Some(r) => {
                release(&r.base).and_then(|base| repack(&fetcher, &paths, &corpus.nfpm, r, &base))
            }
            None => release(name),
        };
        match path {
            Ok(path) => {
                // A tool that cannot read a corpus artifact is a failure, not a missing row.
                let findings = check(&tool, &path)?;
                let verdict = compare(&rows_of[name], &findings, &codes);
                println!(
                    "{} {name}: {} mismatches",
                    if verdict.mismatches.is_empty() {
                        "ok      "
                    } else {
                        "MISMATCH"
                    },
                    verdict.mismatches.len()
                );
                verdicts.push((name, verdict));
            }
            Err(e) => {
                println!("MISSING  {name}: {e}");
                unavailable.insert(name, e);
            }
        }
    }

    println!("\nrows:");
    let mut rows_unavailable = 0;
    for case in &cases {
        let missing = case
            .artifacts
            .iter()
            .filter(|a| unavailable.contains_key(a.as_str()))
            .count();
        let wrong = verdicts
            .iter()
            .filter(|(name, v)| {
                case.artifacts.iter().any(|a| a == name)
                    && v.mismatches
                        .iter()
                        .any(|m| m.rows.contains(&format!("{} [{}]", case.row, case.source)))
            })
            .count();
        rows_unavailable += usize::from(missing > 0);
        let total = case.artifacts.len();
        let state = if missing > 0 {
            format!("unavailable for {missing} of {total}")
        } else if wrong > 0 {
            format!("mismatch on {wrong} of {total}")
        } else {
            format!("ok on {total}")
        };
        println!("  {state}: {} [{}]", case.row, case.source);
    }

    println!("\nmismatches:");
    let mut mismatches = 0;
    for (name, verdict) in &verdicts {
        for m in &verdict.mismatches {
            mismatches += 1;
            println!(
                "  {name}: {} {}: expected {}, got {}",
                m.code, m.subject, m.expected, m.got
            );
            for row in &m.rows {
                println!("      row: {row}");
            }
        }
    }

    println!("\nunsettled (counted apart, never a pass):");
    let mut unsettled = 0;
    for (name, verdict) in &verdicts {
        for (code, subject, seen) in &verdict.unsettled {
            unsettled += 1;
            let seen = seen.map_or("not reported".to_owned(), |s| format!("reported at {s}"));
            println!("  {name}: {code} {subject}: {seen}");
        }
    }

    println!("\nunasserted (no row asks):");
    let mut unasserted = 0;
    for (name, verdict) in &verdicts {
        for (code, subject, severity) in &verdict.unasserted {
            unasserted += 1;
            println!("  {name}: {code} {subject} at {severity}");
        }
    }

    println!(
        "\n{} rows, {} artifacts run, {mismatches} mismatches, {unsettled} unsettled, \
         {unasserted} unasserted, {rows_unavailable} rows unavailable",
        cases.len(),
        verdicts.len(),
    );
    if mismatches > 0 || rows_unavailable > 0 {
        return Err("the replay does not pass".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(code: Code, subject: &str) -> Pattern {
        Pattern {
            code,
            subject: Some(subject.to_owned()),
            severity: None,
        }
    }

    fn finding(code: Code, subject: &str) -> Finding {
        Finding::new(code, subject, "test")
    }

    fn all() -> BTreeSet<Code> {
        Code::ALL.into_iter().collect()
    }

    fn subjects(v: &Verdict) -> Vec<&str> {
        v.mismatches.iter().map(|m| m.subject.as_str()).collect()
    }

    #[test]
    fn an_absent_expected_finding_is_a_mismatch() {
        let case = Case {
            expect: vec![pattern(Code::SL103, "liba.so.1")],
            ..Case::default()
        };
        assert_eq!(subjects(&compare(&[&case], &[], &all())), ["liba.so.1"]);
        let found = [finding(Code::SL103, "liba.so.1")];
        assert!(compare(&[&case], &found, &all()).mismatches.is_empty());
    }

    #[test]
    fn a_finding_beyond_a_complete_list_is_a_mismatch_and_beyond_others_unasserted() {
        let found = [finding(Code::SL104, "libb.so.1")];
        let complete = Case {
            complete: vec![Code::SL104],
            ..Case::default()
        };
        assert_eq!(
            subjects(&compare(&[&complete], &found, &all())),
            ["libb.so.1"]
        );
        let narrow = Case {
            forbid: vec![pattern(Code::SL104, "libc.so.1")],
            ..Case::default()
        };
        let v = compare(&[&narrow], &found, &all());
        assert!(v.mismatches.is_empty());
        assert_eq!(v.unasserted.len(), 1);
    }

    #[test]
    fn rows_on_one_artifact_add_up() {
        let complete = Case {
            row: "complete".to_owned(),
            complete: vec![Code::SL104],
            ..Case::default()
        };
        let forbids = Case {
            row: "forbids".to_owned(),
            forbid: vec![pattern(Code::SL104, "libx.so.1")],
            ..Case::default()
        };
        let allows = Case {
            expect: vec![pattern(Code::SL104, "liby.so.1")],
            unsettled: vec![pattern(Code::SL104, "libz.so.1")],
            ..Case::default()
        };
        let found = [
            finding(Code::SL104, "libx.so.1"),
            finding(Code::SL104, "liby.so.1"),
            finding(Code::SL104, "libz.so.1"),
        ];
        let v = compare(&[&complete, &forbids, &allows], &found, &all());
        // One mismatch, naming both rows that rule it out.
        assert_eq!(subjects(&v), ["libx.so.1"]);
        assert_eq!(v.mismatches[0].rows.len(), 2);
        assert_eq!(
            v.unsettled,
            [(Code::SL104, "libz.so.1".to_owned(), Some(Severity::Warning))]
        );
        assert!(v.unasserted.is_empty());
    }

    #[test]
    fn an_expected_severity_is_compared() {
        let case = Case {
            expect: vec![Pattern {
                severity: Some(Severity::Info),
                ..pattern(Code::SL104, "libcuda.so.1")
            }],
            ..Case::default()
        };
        let found = [finding(Code::SL104, "libcuda.so.1")];
        assert_eq!(
            subjects(&compare(&[&case], &found, &all())),
            ["libcuda.so.1"]
        );
    }

    #[test]
    fn only_selects_codes_by_prefix_and_refuses_unknown_ones() {
        let only =
            |words: &[&str]| select(&words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>());
        let codes = only(&["SL103", "SL2"]).unwrap();
        assert_eq!(
            codes.into_iter().collect::<Vec<_>>(),
            [
                Code::SL103,
                Code::SL201,
                Code::SL202,
                Code::SL203,
                Code::SL204
            ]
        );
        assert!(only(&["SL9"]).is_err());
        assert_eq!(
            only(&["SL301"]).unwrap().into_iter().collect::<Vec<_>>(),
            [Code::SL301]
        );
        // No `--only` selects every code.
        assert_eq!(only(&[]).unwrap(), all());
    }

    #[test]
    fn the_corpus_file_is_whole() {
        let text = include_str!("../../corpus/corpus.toml");
        let corpus: Corpus = toml::from_str(text).unwrap();
        let known: BTreeSet<&str> = corpus
            .artifact
            .iter()
            .map(|a| a.file.as_str())
            .chain(corpus.repack.iter().map(|r| r.name.as_str()))
            .collect();
        for case in &corpus.case {
            for name in &case.artifacts {
                assert!(known.contains(name.as_str()), "{name} in {}", case.row);
            }
        }
        for r in &corpus.repack {
            assert!(known.contains(r.base.as_str()), "{}", r.base);
        }
    }
}
