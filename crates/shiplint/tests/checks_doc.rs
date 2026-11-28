//! `docs/CHECKS.md` has one section per code, and lists the dropped numbers.

use shiplint::Code;

const DOC: &str = include_str!("../../../docs/CHECKS.md");

#[test]
fn every_code_has_one_section() {
    let sections: Vec<&str> = DOC
        .lines()
        .filter_map(|l| l.strip_prefix("## SL"))
        .collect();
    let expected: Vec<String> = Code::ALL
        .iter()
        .map(|c| format!("{} {}", &c.as_str()[2..], c.slug()))
        .collect();
    assert_eq!(sections, expected);
}

#[test]
fn the_summary_table_gives_each_default_severity() {
    for code in Code::ALL {
        let start = format!("| [{code}](");
        let row = DOC.lines().find(|l| l.starts_with(&start));
        let cells: Vec<&str> = row.expect("a row").split('|').map(str::trim).collect();
        assert_eq!(cells[2], format!("`{}`", code.slug()), "{code}");
        assert_eq!(cells[3], code.default_severity().as_str(), "{code}");
    }
}

#[test]
fn dropped_numbers_are_listed_and_unused() {
    let dropped = DOC.split("## Dropped numbers").nth(1).expect("the section");
    for code in ["SL101", "SL102", "SL401"] {
        assert!(dropped.contains(&format!("| {code} |")), "{code}");
        assert_eq!(Code::parse(code), None);
    }
}
