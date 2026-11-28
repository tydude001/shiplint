//! SL103, SL105 and SL201 to SL204, and `shiplint check` end to end.

mod common;

use std::process::{Command, Output};

use common::{Package, deb_tables, elf_bytes, root, rpm_tables, run, run_with, tables};
use shiplint::config::Config;
use shiplint::{Code, Severity};

const LIBC_235: &str = "libc.so.6(GLIBC_2.35)(64bit)";
const LIBM_235: &str = "libm.so.6(GLIBC_2.35)(64bit)";

fn glibc_codes(run: &common::Run) -> Vec<(Code, &str)> {
    run.outcome
        .findings
        .iter()
        .filter(|f| matches!(f.code, Code::SL201 | Code::SL202 | Code::SL203))
        .map(|f| (f.code, f.subject.as_str()))
        .collect()
}

#[test]
fn sl103_reports_each_undeclared_dt_needed_but_not_the_loader() {
    let r = run(Package::rpm(&["floor"]));
    assert_eq!(
        r.of(Code::SL103),
        [
            ("libc.so.6", Severity::Error),
            ("libm.so.6", Severity::Error)
        ]
    );
    // A soname capability, with or without a version node, covers.
    let r = run(Package::rpm(&["floor"]).requires(&[LIBC_235, "libm.so.6()(64bit)"]));
    assert_eq!(r.of(Code::SL103), []);
    // The 32-bit form of a capability does not cover a 64-bit binary.
    let r = run(Package::rpm(&["floor"]).requires(&[LIBC_235, "libm.so.6"]));
    assert!(r.has(Code::SL103, "libm.so.6"));
    // Recommends is not a requirement.
    let r = run(Package::rpm(&["floor"]).recommends(&["libm.so.6()(64bit)"]));
    assert!(r.has(Code::SL103, "libm.so.6"));
    // A package name covers where the table says it provides the soname.
    let r = run(Package::rpm(&["floor"]).requires(&["glibc"]));
    assert_eq!(r.of(Code::SL103), []);
}

#[test]
fn sl103_for_a_deb_wants_the_providing_package() {
    let r = run(Package::deb(&["floor"]).requires(&["libc6 (>= 2.35)"]));
    assert_eq!(r.of(Code::SL103), []);
    let r = run(Package::deb(&["floor"]).requires(&["libx11-6"]));
    assert_eq!(
        r.targets(Code::SL103, "libm.so.6"),
        ["test-deb-new", "test-deb-old"]
    );
    // No table knows who provides this one, so a deb cannot be judged on it.
    let r = run(Package::deb(&["needs"]).requires(&["libc6"]));
    assert_eq!(r.of(Code::SL103), [("libfixturedep.so.1", Severity::Info)]);
    // An rpm can: the capability itself is missing.
    let r = run(Package::rpm(&["needs"]).requires(&["glibc"]));
    assert_eq!(r.of(Code::SL103), [("libfixturedep.so.1", Severity::Error)]);
}

#[test]
fn sl105_reports_declared_sonames_nothing_names() {
    let r = run(Package::rpm(&["coverage", "floor"])
        .requires(&[LIBC_235, "libm.so.6()(64bit)"])
        .recommends(&["libX11.so.6()(64bit)", "libXrandr.so.2()(64bit)"]));
    assert_eq!(r.of(Code::SL105), [("libXrandr.so.2", Severity::Info)]);
    // `XRandR` inside a longer word is not a mention.
    let r = run(Package::rpm(&["shape"]).recommends(&["libXrandr.so.2()(64bit)"]));
    assert!(r.has(Code::SL105, "libXrandr.so.2"));
    // A name the boundary rule skips still counts as a mention.
    let r = run(Package::rpm(&["shape"]).recommends(&["libleft.so.1()(64bit)"]));
    assert!(!r.has(Code::SL105, "libleft.so.1"));
}

#[test]
fn sl105_takes_one_named_branch_of_an_alternative_as_enough() {
    let named = "(libXrandr.so.2()(64bit) or libX11.so.6()(64bit))";
    let r = run(Package::rpm(&["coverage"]).requires(&[named]));
    assert_eq!(r.of(Code::SL105), []);
    let neither = "(libXrandr.so.2()(64bit) or libleft.so.1()(64bit))";
    let r = run(Package::rpm(&["coverage"]).recommends(&[neither]));
    assert_eq!(
        r.of(Code::SL105),
        [
            ("libXrandr.so.2", Severity::Info),
            ("libleft.so.1", Severity::Info)
        ]
    );
}

#[test]
fn sl201_no_floor_at_all() {
    let r = run(Package::rpm(&["floor"]).requires(&["libm.so.6()(64bit)"]));
    assert_eq!(glibc_codes(&r), [(Code::SL201, "libm.so.6")]);
    assert_eq!(r.targets(Code::SL201, "libm.so.6"), ["test-rpm-backport"]);
    let finding = r
        .outcome
        .findings
        .iter()
        .find(|f| f.code == Code::SL201)
        .unwrap();
    assert_eq!(
        finding.evidence,
        ["hypot@GLIBC_2.35 from libm.so.6 (/usr/lib/rules/floor)"]
    );
    let r = run(Package::deb(&["floor"]).requires(&["libc6"]));
    assert_eq!(glibc_codes(&r), [(Code::SL201, "libm.so.6")]);
}

#[test]
fn sl202_a_floor_below_the_need() {
    let r = run(Package::rpm(&["floor"]).requires(&["glibc >= 2.34"]));
    assert_eq!(glibc_codes(&r), [(Code::SL202, "libm.so.6")]);
    let r = run(Package::deb(&["floor"]).requires(&["libc6 (>= 2.34)"]));
    assert_eq!(glibc_codes(&r), [(Code::SL202, "libm.so.6")]);
    let r = run(Package::rpm(&["floor"]).requires(&["libc.so.6(GLIBC_2.34)(64bit)"]));
    assert_eq!(glibc_codes(&r), [(Code::SL202, "libm.so.6")]);
}

#[test]
fn sl202_counts_a_weak_symbol_whose_version_is_not_weak() {
    let r = run(Package::deb(&["weak239.so"]).requires(&["libc6 (>= 2.35)"]));
    assert_eq!(glibc_codes(&r), [(Code::SL202, "libc.so.6")]);
    let r = run(Package::deb(&["weak239.so"]).requires(&["libc6 (>= 2.39)"]));
    assert_eq!(glibc_codes(&r), []);
}

#[test]
fn a_weak_version_requirement_is_no_floor() {
    use object::read::elf::FileHeader as _;
    use object::{Endianness, elf};

    let mut data = elf_bytes("weak239.so");
    // Set VER_FLG_WEAK on the one vernaux entry.
    let flags = {
        let header = elf::FileHeader64::<Endianness>::parse(&*data).unwrap();
        let endian = header.endian().unwrap();
        let sections = header.sections(endian, &*data).unwrap();
        let (mut needs, _) = sections.gnu_verneed(endian, &*data).unwrap().unwrap();
        let (_, mut auxes) = needs.next().unwrap().unwrap();
        let aux = auxes.next().unwrap().unwrap();
        // vna_flags follows the 4-byte vna_hash.
        std::ptr::from_ref(aux) as usize - data.as_ptr() as usize + 4
    };
    let original = shiplint::elf::parse(&data).unwrap().unwrap();
    assert!(!original.versions[0].weak);
    data[flags] |= 2;
    let weak = shiplint::elf::parse(&data).unwrap().unwrap();
    assert!(weak.versions[0].weak);

    let mut package = Package::deb(&["weak239.so"]).requires(&["libc6 (>= 2.35)"]);
    package.0.elf[0].data = std::sync::Arc::new(data);
    let r = run(package);
    assert_eq!(glibc_codes(&r), []);
}

#[test]
fn sl203_a_floor_on_the_wrong_library() {
    let r = run(Package::rpm(&["floor"]).requires(&[LIBC_235]));
    assert_eq!(glibc_codes(&r), [(Code::SL203, "libm.so.6")]);
    assert_eq!(r.targets(Code::SL203, "libm.so.6"), ["test-rpm-backport"]);
    // Where no distro has the one node without the other, the declaration does no harm.
    let r = run_with(
        Package::rpm(&["floor"]).requires(&[LIBC_235]),
        &tables(&["test-rpm-new"]),
        &Config::default(),
    );
    assert_eq!(glibc_codes(&r), []);
}

#[test]
fn a_sufficient_floor_gives_no_sl2_error() {
    for requires in [
        &["glibc >= 2.35"][..],
        &[LIBC_235, LIBM_235],
        &["glibc >= 2.38"],
    ] {
        let r = run(Package::rpm(&["floor"]).requires(requires));
        assert_eq!(glibc_codes(&r), [], "{requires:?}");
    }
    let r = run(Package::deb(&["floor"]).requires(&["libc6 (>= 2.35)"]));
    assert_eq!(glibc_codes(&r), []);
}

#[test]
fn sl204_lists_the_targets_that_cannot_run_the_binaries() {
    // The floor is right, and SL204 still says where the binaries cannot go.
    let r = run(Package::rpm(&["floor"]).requires(&["glibc >= 2.35"]));
    assert_eq!(r.of(Code::SL204), [("libm.so.6", Severity::Info)]);
    assert_eq!(r.targets(Code::SL204, "libm.so.6"), ["test-rpm-backport"]);
    let finding = r.outcome.findings.iter().find(|f| f.code == Code::SL204);
    assert!(finding.unwrap().message.ends_with("libm.so.6 GLIBC_2.35"));
    let r = run(Package::deb(&["floor"]));
    assert_eq!(r.targets(Code::SL204, "libm.so.6"), ["test-deb-old"]);
}

#[test]
fn an_appimage_declares_nothing_and_gets_sl204_only() {
    let r = run(Package::appimage(&["floor", "loads"]));
    let codes: Vec<Code> = r.outcome.findings.iter().map(|f| f.code).collect();
    assert_eq!(codes, [Code::SL204]);
    assert_eq!(
        r.targets(Code::SL204, "libm.so.6"),
        ["test-deb-old", "test-rpm-backport"]
    );
}

#[test]
fn a_package_no_table_covers_is_an_error() {
    let mut package = Package::rpm(&["floor"]);
    package.0.arch = Some("aarch64".to_owned());
    // The binary is x86_64, so nothing in an aarch64 package can be checked.
    let err = shiplint::checks::run(&package.0, &rpm_tables(), &Config::default());
    assert!(err.unwrap_err().contains("another architecture"));

    // A broken binary beside a good one is noted, and alone it is an error.
    let mut package = Package::rpm(&["floor"]);
    let mut broken = package.0.elf[0].clone();
    broken.path = "/usr/lib/rules/broken".to_owned();
    broken.data = std::sync::Arc::new(b"\x7fELF".to_vec());
    package.0.elf.push(broken.clone());
    let outcome = shiplint::checks::run(&package.0, &rpm_tables(), &Config::default()).unwrap();
    assert!(outcome.notes[0].starts_with("/usr/lib/rules/broken: not checked"));
    package.0.elf = vec![broken];
    assert!(shiplint::checks::run(&package.0, &rpm_tables(), &Config::default()).is_err());

    let package = Package::rpm(&["floor"]);
    let err = shiplint::checks::run(&package.0, &deb_tables(), &Config::default());
    assert!(err.unwrap_err().contains("no distro table"));
}

fn shiplint(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_shiplint"))
        .current_dir(root())
        .args(args)
        .output()
        .expect("run shiplint")
}

/// `CODE subject severity` of every finding of a JSON run.
fn json_findings(o: &Output) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    v["artifacts"][0]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            let text = |key: &str| f[key].as_str().unwrap().to_owned();
            format!("{} {} {}", text("code"), text("subject"), text("severity"))
        })
        .collect()
}

#[test]
fn check_reports_the_rules_rpm() {
    let o = shiplint(&[
        "check",
        "fixtures/rules/pkg/rules.rpm",
        "--tables",
        "fixtures/tables",
        "--format",
        "json",
    ]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert_eq!(
        json_findings(&o),
        [
            "SL103 libm.so.6 error",
            "SL104 libX11-xcb.so.1 warning",
            "SL104 libxcb.so.1 warning",
            "SL105 libXrandr.so.2 info",
            "SL203 libm.so.6 error",
            "SL204 libm.so.6 info",
        ]
    );
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["artifacts"][0]["tables"][0]["id"], "test-rpm-backport");
    assert_eq!(v["artifacts"][0]["tables"][0]["date"], "2026-11-27");
    assert_eq!(v["artifacts"][0]["tables"].as_array().unwrap().len(), 3);
}

#[test]
fn check_reports_the_rules_deb_and_prints_the_table_dates() {
    let o = shiplint(&[
        "check",
        "fixtures/rules/pkg/rules.deb",
        "--tables",
        "fixtures/tables",
    ]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    let out = String::from_utf8_lossy(&o.stdout);
    let codes: Vec<&str> = out
        .lines()
        .filter_map(|l| l.split(' ').next().filter(|w| w.starts_with("SL")))
        .collect();
    assert_eq!(codes, ["SL104", "SL202", "SL204"], "{out}");
    assert!(
        out.ends_with("tables: test-deb-new (2026-11-27), test-deb-old (2026-11-27)\n"),
        "{out}"
    );
}

#[test]
fn check_takes_a_target_and_a_config() {
    let config = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("shiplint.toml");
    std::fs::write(
        &config,
        "[[waive]]\nsoname = \"libX11-xcb.so.1\"\nreason = \"test\"\n",
    )
    .unwrap();
    let args = [
        "check",
        "fixtures/rules/pkg/rules.deb",
        "--tables",
        "fixtures/tables",
        "--target",
        "test-deb-new",
        "--config",
        config.to_str().unwrap(),
        "--format",
        "json",
    ];
    let o = shiplint(&args);
    assert_eq!(json_findings(&o), ["SL202 libm.so.6 error"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("waived: SL104 libX11-xcb.so.1: test"));
}

#[test]
fn check_setup_errors_exit_2() {
    let rpm = "fixtures/rules/pkg/rules.rpm";
    for args in [
        &["check", rpm, "--tables", "/nonexistent"][..],
        &["check", rpm, "--tables", "fixtures/src"],
        &[
            "check",
            rpm,
            "--tables",
            "fixtures/tables",
            "--target",
            "no-such",
        ],
        &[
            "check",
            rpm,
            "--tables",
            "fixtures/tables",
            "--target",
            "test-deb-new",
        ],
        &[
            "check",
            rpm,
            "--tables",
            "fixtures/tables",
            "--config",
            "/nonexistent",
        ],
    ] {
        let o = shiplint(args);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {o:?}");
        assert!(o.stdout.is_empty(), "{args:?}");
    }
}

#[test]
fn a_clean_run_exits_0_and_names_the_tables() {
    // No `--tables`: the built-in ones.
    let o = shiplint(&["check", "fixtures/pkg/fixture.deb"]);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.starts_with(
            "0 findings (0 errors, 0 warnings, 0 info) in 1 artifact\n\
             tables: debian-12 ("
        ),
        "{out}"
    );
}

#[test]
fn json_of_a_clean_run_has_no_findings() {
    let o = shiplint(&["check", "fixtures/pkg/fixture.deb", "--format", "json"]);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["artifacts"][0]["findings"], serde_json::json!([]));
}

#[test]
fn a_target_picks_one_of_the_built_in_tables() {
    let rpm = "fixtures/pkg/fixture.rpm";
    let o = shiplint(&["check", rpm, "--target", "fedora-44", "--format", "json"]);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let tables = v["artifacts"][0]["tables"].as_array().unwrap();
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0]["id"], "fedora-44");

    let o = shiplint(&["check", rpm, "--target", "no-such"]);
    assert_eq!(o.status.code(), Some(2), "{o:?}");
    assert!(o.stdout.is_empty());
}

#[test]
fn every_inspect_fixture_can_be_checked() {
    for entry in std::fs::read_dir(root().join("fixtures/pkg")).unwrap() {
        let path = entry.unwrap().path();
        let o = shiplint(&[
            "check",
            path.to_str().unwrap(),
            "--tables",
            "fixtures/tables",
        ]);
        assert!(matches!(o.status.code(), Some(0 | 1)), "{path:?}: {o:?}");
        assert!(!String::from_utf8_lossy(&o.stderr).contains("panicked"));
    }
}

#[test]
fn damaged_binaries_never_crash_the_checks() {
    for name in ["notes", "floor", "weak239.so"] {
        let original = elf_bytes(name);
        let mut data = original.clone();
        for at in (0..data.len()).step_by(7) {
            data[at] ^= 1 << (at % 8);
            let _ = shiplint::elf::parse(&data);
            let end = (at + 4).min(data.len());
            data[at..end].fill(0xff);
            let _ = shiplint::elf::parse(&data);
            data[at..end].copy_from_slice(&original[at..end]);
            if at % 49 == 0 {
                let _ = shiplint::elf::parse(&data[..at]);
            }
        }
    }
}

#[test]
fn committed_rule_fixtures_match_their_sha256s() {
    let dir = root().join("fixtures/rules");
    let sums = std::fs::read_to_string(dir.join("SHA256SUMS")).unwrap();
    for line in sums.lines() {
        let (sha, file) = line.split_once("  ").unwrap();
        let data = std::fs::read(dir.join(file)).unwrap();
        assert_eq!(shiplint::unpack::sha256_hex(&data), sha, "{file}");
    }
    assert_eq!(sums.lines().count(), 14);
}
