//! The generated tables in `data/distros/`, against the facts recorded in PLAN § 3.4.

use std::path::Path;

use shiplint::tables::{Table, built_in, load_dir};

fn committed() -> Vec<Table> {
    load_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/distros")).unwrap()
}

#[test]
fn every_target_distro_has_a_table() {
    let ids: Vec<String> = committed().into_iter().map(|t| t.id).collect();
    assert_eq!(
        ids,
        [
            "debian-12",
            "debian-13",
            "fedora-43",
            "fedora-44",
            "leap-15.6",
            "leap-16.0",
            "rocky-10",
            "rocky-8",
            "rocky-9",
            "tumbleweed",
            "ubuntu-22.04",
            "ubuntu-24.04",
            "ubuntu-26.04",
        ]
    );
}

#[test]
fn the_built_in_tables_are_the_committed_ones() {
    let all = |tables: Vec<Table>| format!("{tables:?}");
    assert_eq!(all(built_in().unwrap()), all(committed()));
}

#[test]
fn rocky_9_backports_glibc_2_35_in_libc_and_not_in_libm() {
    let tables = committed();
    let rocky = tables.iter().find(|t| t.id == "rocky-9").unwrap();
    let arch = &rocky.arch["x86_64"];
    assert!(arch.glibc.starts_with("2.34-"), "{}", arch.glibc);
    assert!(arch.has_node("libc.so.6", "GLIBC_2.35"));
    assert!(!arch.has_node("libm.so.6", "GLIBC_2.35"));
}

#[test]
fn leap_16_0_package_names_match_the_checked_mapping() {
    let tables = committed();
    let leap = tables.iter().find(|t| t.id == "leap-16.0").unwrap();
    let arch = &leap.arch["x86_64"];
    for (soname, package) in [
        ("libxkbcommon-x11.so.0", "libxkbcommon-x11-0"),
        ("libX11-xcb.so.1", "libX11-xcb1"),
        ("libEGL.so.1", "libglvnd"),
        ("libasound.so.2", "libasound2"),
    ] {
        assert_eq!(arch.sonames[soname], [package], "{soname}");
    }
}
