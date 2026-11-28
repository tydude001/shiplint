//! The code, slug and default severity of every check must match the table in
//! `docs/PLAN.md` § 2.

use shiplint::{Code, Severity};

const PLAN: &str = include_str!("../../../docs/PLAN.md");

fn plan_rows() -> Vec<(String, String, String)> {
    PLAN.lines()
        .filter(|l| l.starts_with("| SL"))
        .map(|l| {
            let cells: Vec<&str> = l.trim_matches('|').split('|').map(str::trim).collect();
            assert_eq!(cells.len(), 3, "unexpected row shape: {l}");
            (
                cells[0].to_owned(),
                cells[1].trim_matches('`').to_owned(),
                cells[2].to_owned(),
            )
        })
        .collect()
}

#[test]
fn code_table_matches_plan() {
    let rows = plan_rows();
    assert_eq!(rows.len(), 8, "the plan's check table has 8 rows");
    let ours: Vec<(String, String, String)> = Code::ALL
        .iter()
        .map(|c| {
            (
                c.as_str().to_owned(),
                c.slug().to_owned(),
                c.default_severity().to_string(),
            )
        })
        .collect();
    assert_eq!(ours, rows);
}

#[test]
fn plan_severities_are_known() {
    for (_, _, sev) in plan_rows() {
        assert!(
            ["error", "warning", "info"].contains(&sev.as_str()),
            "unknown severity {sev}"
        );
    }
    assert_eq!(Code::SL103.default_severity(), Severity::Error);
}
