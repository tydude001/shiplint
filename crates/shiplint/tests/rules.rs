//! The § 3.3 dlopen rules, one at a time, on the ELF fixtures and the test tables.

mod common;

use common::{Package, Run, run, run_with, tables};
use shiplint::config::Config;
use shiplint::{Code, Severity};

/// `(subject, severity)` of the SL104 findings.
fn dlopen(run: &Run) -> Vec<(&str, Severity)> {
    run.of(Code::SL104)
}

fn warn(soname: &str) -> (&str, Severity) {
    (soname, Severity::Warning)
}

fn info(soname: &str) -> (&str, Severity) {
    (soname, Severity::Info)
}

#[test]
fn rule_0_required_notes_are_checked_like_dt_needed() {
    let r = run(Package::rpm(&["notes"]));
    assert!(
        r.of(Code::SL103)
            .contains(&("libnoterequired.so.1", Severity::Error))
    );
    assert!(dlopen(&r).iter().all(|(s, _)| *s != "libnoterequired.so.1"));

    // Recommends is not enough for a required library.
    let r = run(Package::rpm(&["notes"]).recommends(&["libnoterequired.so.1()(64bit)"]));
    assert!(r.has(Code::SL103, "libnoterequired.so.1"));
    let r = run(Package::rpm(&["notes"]).requires(&["libnoterequired.so.1()(64bit)"]));
    assert!(!r.has(Code::SL103, "libnoterequired.so.1"));
}

#[test]
fn rule_0_other_notes_are_checked_against_recommends_and_suggests() {
    let r = run(Package::rpm(&["notes"]));
    // One finding for the pair of alternatives, and one for the name only in .rodata: a
    // binary with notes still runs the other layers.
    assert_eq!(
        dlopen(&r),
        [
            warn("libnoterec.so.2"),
            info("libnotesug.so.3"),
            warn("libnotlisted.so.4"),
        ]
    );

    // Either alternative satisfies the entry, and a suggestion may be only suggested.
    let r = run(Package::rpm(&["notes"])
        .recommends(&["libnoterec.so.1()(64bit)"])
        .suggests(&["libnotesug.so.3()(64bit)"]));
    assert_eq!(dlopen(&r), [warn("libnotlisted.so.4")]);

    // A recommended library that is only suggested is still reported.
    let r = run(Package::rpm(&["notes"]).suggests(&["libnoterec.so.2()(64bit)"]));
    assert!(r.has(Code::SL104, "libnoterec.so.2"));
}

#[test]
fn rule_1_a_binary_without_dlopen_gets_no_sl104() {
    let r = run(Package::rpm(&["nodlopen"]));
    assert_eq!(dlopen(&r), []);
}

#[test]
fn rule_2_only_rodata_and_data_rel_ro_are_scanned() {
    // `libindynstr.so.9` is in .dynstr (the run path), `libinother.so.1` in a section of
    // its own.
    let r = run(Package::rpm(&["sections"]));
    assert_eq!(
        dlopen(&r),
        [warn("libinrelro.so.1"), warn("libinrodata.so.1")]
    );
}

#[test]
fn rule_3_names_need_the_library_shape_and_boundaries() {
    let r = run(Package::rpm(&["shape"]));
    assert_eq!(
        dlopen(&r),
        [
            warn("libglib-2.0.so.0"),
            warn("libgtk-3.so.0"),
            // `geometrylibleft.so.1` and `my_libunder.so.1`: no boundary on the left.
            warn("libleft.so.1"),
            warn("libright.so.1"),
            warn("libstdc++.so.6"),
            warn("libunder.so.1"),
        ]
    );
}

#[test]
fn rule_4_unversioned_names_are_dropped_or_info() {
    let r = run(Package::rpm(&["unversioned"]));
    assert_eq!(dlopen(&r), [warn("libboth.so.2"), info("libonly.so")]);
}

#[test]
fn rule_5_sonames_in_any_dt_needed_are_dropped() {
    // `loads` names the library that `needs` links to.
    let alone = run(Package::rpm(&["loads"]));
    assert_eq!(
        dlopen(&alone),
        [warn("libfixturedep.so.1"), warn("libplugin.so.1")]
    );

    let both = run(Package::rpm(&["loads", "needs"]));
    assert_eq!(dlopen(&both), [warn("libplugin.so.1")]);
    assert!(both.has(Code::SL103, "libfixturedep.so.1"));

    // A library the package ships needs no declaration at all.
    let shipped = run(Package::rpm(&["loads", "needs", "libfixturedep.so.1"]));
    assert!(!shipped.has(Code::SL103, "libfixturedep.so.1"));
    assert_eq!(dlopen(&shipped), [warn("libplugin.so.1")]);
}

#[test]
fn rule_6_dependencies_of_a_declared_soname_cover() {
    let package = || Package::rpm(&["coverage"]).requires(&["libX11.so.6()(64bit)"]);
    // libX11 pulls in libxcb on this table, and not libX11-xcb.
    let r = run_with(package(), &tables(&["test-rpm-new"]), &Config::default());
    assert_eq!(dlopen(&r), [warn("libX11-xcb.so.1")]);

    // A recommendation covers what it provides itself, and not what that pulls in.
    let r = run_with(
        Package::rpm(&["coverage"]).recommends(&["libX11.so.6()(64bit)"]),
        &tables(&["test-rpm-new"]),
        &Config::default(),
    );
    assert_eq!(dlopen(&r), [warn("libX11-xcb.so.1"), warn("libxcb.so.1")]);

    // On a table where it pulls in nothing, libxcb is reported for that distro only.
    let r = run_with(
        package(),
        &tables(&["test-rpm-new", "test-rpm-renamed"]),
        &Config::default(),
    );
    assert_eq!(dlopen(&r), [warn("libX11-xcb.so.1"), warn("libxcb.so.1")]);
    assert_eq!(r.targets(Code::SL104, "libxcb.so.1"), ["test-rpm-renamed"]);

    // The chain is followed from a declared package name too, as every deb declares.
    let r = run_with(
        Package::deb(&["coverage"]).requires(&["libx11-xcb1"]),
        &tables(&["test-deb-new"]),
        &Config::default(),
    );
    assert_eq!(dlopen(&r), []);
}

#[test]
fn rule_7_driver_libraries_are_info() {
    let r = run(Package::rpm(&["driver"]));
    assert_eq!(
        dlopen(&r),
        [
            info("libcuda.so.1"),
            info("libnvcuvid.so.1"),
            info("libnvidia-encode.so.1"),
            warn("libvulkan.so.1"),
            info("libvulkan_radeon.so"),
        ]
    );
    // A raised level does not raise them.
    let config = Config::parse("[dlopen]\nlevel = \"error\"\n").unwrap();
    let r = run_with(Package::rpm(&["driver"]), &common::rpm_tables(), &config);
    assert!(dlopen(&r).contains(&info("libcuda.so.1")));
    assert!(dlopen(&r).contains(&("libvulkan.so.1", Severity::Error)));
}

#[test]
fn a_project_can_raise_the_level_or_waive_a_soname() {
    let config = Config::parse(
        "[dlopen]\nlevel = \"error\"\n\
         [[waive]]\nsoname = \"libplugin.so.1\"\nreason = \"optional plugin\"\n",
    )
    .unwrap();
    let r = run_with(Package::rpm(&["loads"]), &common::rpm_tables(), &config);
    assert_eq!(dlopen(&r), [("libfixturedep.so.1", Severity::Error)]);
    assert_eq!(
        r.outcome.notes,
        ["waived: SL104 libplugin.so.1: optional plugin"]
    );
}
