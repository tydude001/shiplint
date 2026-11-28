//! The library names a set of packages asks for, to keep the watch list complete.

use std::collections::BTreeSet;
use std::path::PathBuf;

use shiplint::{elf, unpack};

pub fn run(artifacts: &[PathBuf]) -> Result<(), String> {
    let mut sonames = BTreeSet::new();
    let mut declared = BTreeSet::new();
    for path in artifacts {
        let fail = |e: String| format!("{}: {e}", path.display());
        let data = std::fs::read(path).map_err(|e| fail(e.to_string()))?;
        let format = unpack::detect(&data).ok_or_else(|| fail("unknown format".to_owned()))?;
        let package = unpack::unpack(format, &data).map_err(|e| fail(e.to_string()))?;
        let r = &package.relations;
        for list in [&r.requires, &r.pre_depends, &r.recommends, &r.suggests] {
            declared.extend(list.iter().cloned());
        }
        for file in &package.elf {
            let Some(info) = elf::parse(&file.data).map_err(fail)? else {
                continue;
            };
            sonames.extend(info.needed);
            sonames.extend(info.notes.into_iter().flat_map(|n| n.soname));
            if info.imports_dlopen {
                sonames.extend(info.candidates);
            }
        }
    }
    println!("# sonames needed or loaded");
    for soname in sonames {
        println!("{soname}");
    }
    println!("# declared relations");
    for relation in declared {
        println!("{relation}");
    }
    Ok(())
}
