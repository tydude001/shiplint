//! SL301 against hand-made tables and through `shiplint check`, and the facts the generated
//! tables must hold for it.

mod common;

use std::process::Command;

use common::{Package, root, run_with};
use shiplint::config::Config;
use shiplint::model::{FileEntry, FileType};
use shiplint::tables::{Table, built_in};
use shiplint::{Code, Severity, checks::dirs};

/// A hand-made rpm table whose `filesystem` owns these directories.
fn table(id: &str, dirs: &str) -> Table {
    Table::parse(&format!(
        r#"
        id = "{id}"
        family = "rpm"
        date = "2026-01-01"
        revision = "hand-made test data"

        [arch.x86_64]
        glibc = "2.40"
        [arch.x86_64.nodes]
        "libc.so.6" = []
        "libm.so.6" = []

        [dirs.x86_64]
        {dirs}
        "#
    ))
    .unwrap()
}

fn tables() -> Vec<Table> {
    vec![
        table("one", "\"/usr/share/mime\" = \"0755\""),
        table(
            "two",
            "\"/usr/share/mime\" = \"0555\"\n\"/usr/share\" = \"0755\"",
        ),
    ]
}

fn entry(path: &str, kind: FileType, mode: u16) -> FileEntry {
    FileEntry {
        path: path.to_owned(),
        kind,
        mode,
        size: None,
        target: None,
    }
}

fn owned() -> [FileEntry; 3] {
    [
        entry("/usr/share", FileType::File, 0o755),
        entry("/usr/share/mime", FileType::Dir, 0o755),
        entry("/usr/share/doc/app", FileType::Dir, 0o755),
    ]
}

#[test]
fn owning_a_directory_of_filesystem_is_sl301() {
    let out = dirs::check(&owned(), &tables(), "x86_64");
    assert_eq!(out.findings.len(), 1, "{out:?}");
    let finding = &out.findings[0];
    assert_eq!(finding.subject, "/usr/share/mime");
    assert_eq!(finding.severity, Severity::Error);
    // The same mode is still shared ownership, and the message says where the mode differs.
    assert_eq!(finding.targets, ["one", "two"]);
    assert!(
        finding
            .message
            .ends_with("its mode differs from 0755 on two"),
        "{}",
        finding.message
    );
    assert!(out.unlisted.is_empty());
}

#[test]
fn a_table_that_lists_no_directories_is_named() {
    let out = dirs::check(&owned(), &[table("bare", "")], "x86_64");
    assert_eq!((out.findings.len(), out.unlisted), (0, vec!["bare".into()]));
}

#[test]
fn an_rpm_with_no_binary_is_still_asked_and_a_deb_never() {
    let mut rpm = Package::rpm(&[]);
    rpm.0.files = owned().to_vec();
    rpm.0.arch = Some("noarch".to_owned());
    let run = run_with(rpm, &tables(), &Config::default());
    assert_eq!(run.of(Code::SL301), [("/usr/share/mime", Severity::Error)]);
    assert_eq!(run.outcome.tables.len(), 2);

    let mut deb = Package::deb(&[]);
    deb.0.files = owned().to_vec();
    let run = run_with(deb, &tables(), &Config::default());
    assert_eq!(run.outcome.findings, []);
}

#[test]
fn check_reports_the_mime_rpm_on_the_distros_whose_filesystem_owns_the_directories() {
    let o = Command::new(env!("CARGO_BIN_EXE_shiplint"))
        .current_dir(root())
        .args(["check", "fixtures/pkg/fixture-mime.rpm", "--format", "json"])
        .output()
        .expect("run shiplint");
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let findings = v["artifacts"][0]["findings"].as_array().unwrap();
    let subjects: Vec<&str> = findings
        .iter()
        .map(|f| f["subject"].as_str().unwrap())
        .collect();
    assert_eq!(subjects, ["/usr/share/mime", "/usr/share/mime/packages"]);
    for finding in findings {
        assert_eq!(finding["code"], "SL301");
        assert_eq!(
            finding["targets"],
            serde_json::json!(["leap-15.6", "leap-16.0", "tumbleweed"])
        );
    }
}

/// What the lab found on real installs (`docs/PLAN.md` § 1, B4).
#[test]
fn the_built_in_tables_know_who_owns_the_mime_directories() {
    let tables = built_in().unwrap();
    let dirs = |id: &str| &tables.iter().find(|t| t.id == id).unwrap().dirs["x86_64"];
    assert_eq!(dirs("tumbleweed")["/usr/share/mime"], "0555");
    assert_eq!(dirs("tumbleweed")["/usr/share/mime/packages"], "0555");
    assert!(!dirs("fedora-44").contains_key("/usr/share/mime"));
}
