//! SL301: an rpm that owns a directory the target distro's `filesystem` package owns.

use crate::finding::{Code, Finding};
use crate::model::{FileEntry, FileType};
use crate::tables::{Family, Table};

/// What SL301 found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dirs {
    pub findings: Vec<Finding>,
    /// The rpm tables that have `arch` and list no directories, so they were not asked.
    pub unlisted: Vec<String>,
}

/// Check the directories an rpm owns against every rpm table that has `arch`.
pub fn check(files: &[FileEntry], tables: &[Table], arch: &str) -> Dirs {
    let mut out = Dirs::default();
    let mut owners = Vec::new();
    for table in tables {
        if table.family != Family::Rpm || !table.arch.contains_key(arch) {
            continue;
        }
        match table.dirs.get(arch).filter(|dirs| !dirs.is_empty()) {
            Some(dirs) => owners.push((table.id.as_str(), dirs)),
            None => out.unlisted.push(table.id.clone()),
        }
    }
    for file in files.iter().filter(|f| f.kind == FileType::Dir) {
        let mode = format!("{:04o}", file.mode);
        let found: Vec<(&str, &String)> = owners
            .iter()
            .filter_map(|(id, dirs)| Some((*id, dirs.get(&file.path)?)))
            .collect();
        if found.is_empty() {
            continue;
        }
        let targets: Vec<String> = found.iter().map(|(id, _)| (*id).to_owned()).collect();
        let differ: Vec<&str> = found
            .iter()
            .filter(|(_, theirs)| **theirs != mode)
            .map(|(id, _)| *id)
            .collect();
        let mut message = format!(
            "{} is owned by the filesystem package on {}",
            file.path,
            targets.join(", ")
        );
        if !differ.is_empty() {
            message.push_str(&format!(
                "; its mode differs from {mode} on {}",
                differ.join(", ")
            ));
        }
        let mut finding = Finding::new(Code::SL301, file.path.clone(), message);
        finding.evidence = found
            .iter()
            .map(|(id, theirs)| format!("mode {mode} in the package, {theirs} on {id}"))
            .collect();
        finding.targets = targets;
        out.findings.push(finding);
    }
    out
}
