//! `shiplint inspect` on the fixtures: golden JSON, format detection and hostile input.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use shiplint::unpack::{detect, sha256_hex, unpack};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The fixture packages' file names, sorted.
fn fixtures() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root().join("fixtures/pkg"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names.len(), 10, "{names:?}");
    names
}

fn read(name: &str) -> Vec<u8> {
    std::fs::read(root().join("fixtures/pkg").join(name)).unwrap()
}

/// Run from the repository root, so the `path` in the output is the same everywhere.
fn shiplint(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_shiplint"))
        .current_dir(root())
        .args(args)
        .output()
        .expect("run shiplint")
}

/// To regenerate after an intended change, run from the repository root, for each fixture:
/// `shiplint inspect fixtures/pkg/NAME > fixtures/golden/NAME.json`, then review the diff.
#[test]
fn fixtures_match_golden_json() {
    for name in fixtures() {
        let o = shiplint(&[
            "inspect",
            &format!("fixtures/pkg/{name}"),
            "--format",
            "json",
        ]);
        assert_eq!(
            o.status.code(),
            Some(0),
            "{name}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        let golden = root().join(format!("fixtures/golden/{name}.json"));
        let want = std::fs::read_to_string(&golden).unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout), want, "{name}");
    }
}

#[test]
fn committed_fixtures_match_their_sha256s() {
    let sums = std::fs::read_to_string(root().join("fixtures/SHA256SUMS")).unwrap();
    let mut listed = 0;
    for line in sums.lines() {
        let (sha, file) = line.split_once("  ").unwrap();
        let data = std::fs::read(root().join("fixtures").join(file)).unwrap();
        assert_eq!(sha256_hex(&data), sha, "{file}");
        listed += 1;
    }
    assert_eq!(listed, 13);
}

#[test]
fn the_extension_plays_no_part_in_detection() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let renamed = dir.join("an-rpm-named.deb");
    std::fs::write(&renamed, read("fixture.rpm")).unwrap();
    let o = shiplint(&["inspect", renamed.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let json: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(json["format"], "rpm");
}

#[test]
fn check_exits_0_when_the_only_finding_is_info() {
    let o = shiplint(&["check", "fixtures/pkg/fixture.rpm"]);
    // Its one finding is info, so the run exits 0.
    assert_eq!(o.status.code(), Some(0));
}

#[test]
fn a_broken_package_exits_2_without_a_panic_message() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    for name in fixtures() {
        let data = read(&name);
        let cut = dir.join(format!("cut-{name}"));
        std::fs::write(&cut, &data[..data.len() / 2]).unwrap();
        let o = shiplint(&["inspect", cut.to_str().unwrap()]);
        let stderr = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{name}: {stderr}");
        assert!(o.stdout.is_empty(), "{name}");
        assert!(stderr.contains("cannot unpack"), "{name}: {stderr}");
        assert!(!stderr.contains("panicked"), "{name}: {stderr}");
    }
}

/// Unpack damaged copies. The assertion is that every call returns: a crash, an abort on a
/// huge allocation or a hang fails the test run.
fn survives(data: &[u8]) {
    if let Some(format) = detect(data) {
        let _ = unpack(format, data);
    }
}

#[test]
fn truncated_input_never_crashes() {
    for name in fixtures() {
        let data = read(&name);
        for len in (0..data.len()).step_by(37) {
            survives(&data[..len]);
        }
    }
}

#[test]
fn corrupted_input_never_crashes() {
    for name in fixtures() {
        let original = read(&name);
        let mut data = original.clone();
        // Of an AppImage's runtime only the ELF header is parsed, so skip the rest of it.
        let runtime_end = shiplint::unpack::unpack(detect(&original).unwrap(), &original)
            .unwrap()
            .appimage
            .map_or(0, |a| a.offset as usize);
        let parsed = (0..data.len()).filter(|&at| at < 64 || at >= runtime_end);
        for at in parsed.step_by(5) {
            // One flipped bit, then a run of 0xff, which turns counts and sizes huge.
            data[at] ^= 1 << (at % 8);
            survives(&data);
            let end = (at + 4).min(data.len());
            data[at..end].fill(0xff);
            survives(&data);
            data[at..end].copy_from_slice(&original[at..end]);
        }
    }
}
