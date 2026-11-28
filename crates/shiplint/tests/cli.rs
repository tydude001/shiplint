//! End-to-end exit codes of the binary (PLAN § 3.6).

use std::path::PathBuf;
use std::process::{Command, Output};

fn shiplint(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_shiplint"))
        .args(args)
        .output()
        .expect("run shiplint")
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn check_nonexistent_exits_2() {
    let o = shiplint(&["check", "/nonexistent"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(
        stderr(&o).contains("cannot read /nonexistent"),
        "{}",
        stderr(&o)
    );
    assert!(o.stdout.is_empty());
}

#[test]
fn check_a_directory_exits_2() {
    let o = shiplint(&["check", env!("CARGO_MANIFEST_DIR")]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("cannot read"), "{}", stderr(&o));
}

#[test]
fn check_unsupported_file_exits_2() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let o = shiplint(&["check", manifest.to_str().unwrap(), "--format", "json"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(
        stderr(&o).contains("format not supported"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn inspect_nonexistent_exits_2() {
    assert_eq!(
        shiplint(&["inspect", "/nonexistent"]).status.code(),
        Some(2)
    );
}

#[test]
fn usage_errors_exit_2() {
    assert_eq!(shiplint(&[]).status.code(), Some(2));
    assert_eq!(shiplint(&["check"]).status.code(), Some(2));
    assert_eq!(
        shiplint(&["check", "--fail-on", "fatal", "x"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        shiplint(&["inspect", "--format", "text", "x"])
            .status
            .code(),
        Some(2)
    );
}

#[test]
fn help_and_version_exit_0() {
    assert_eq!(shiplint(&["--help"]).status.code(), Some(0));
    assert_eq!(shiplint(&["--version"]).status.code(), Some(0));
}
