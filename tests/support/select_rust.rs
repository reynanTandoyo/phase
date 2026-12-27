//! Shared helpers of the `select_rust_*` tests.

#![allow(dead_code)]

use phase::select::rust::RustGraph;
use phase::select::{Deps, FileUniverse, Project, StackGraph, TestUnit};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

/// Writes `(rel_path, content)` files under `root` and returns a `FileUniverse`
/// containing every written file.
pub fn write_crate(root: &Path, files: &[(&str, &str)]) -> FileUniverse {
    let mut entries = Vec::with_capacity(files.len());
    for (rel, content) in files {
        let full = root.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&full, content).unwrap();
        entries.push(((*rel).to_string(), format!("blob:{rel}")));
    }
    FileUniverse::from_entries(entries)
}

pub fn discover_one(root: &Path, files: &[(&str, &str)]) -> Project {
    let universe = write_crate(root, files);
    let projects = RustGraph::default().discover(&universe, root).unwrap();
    assert_eq!(projects.len(), 1, "expected 1 project, got {projects:?}");
    projects.into_iter().next().unwrap()
}

pub fn find_unit<'a>(project: &'a Project, id: &str) -> &'a TestUnit {
    project
        .units
        .iter()
        .find(|u| u.id == id)
        .unwrap_or_else(|| {
            let ids: Vec<&str> = project.units.iter().map(|u| u.id.as_str()).collect();
            panic!("unit {id:?} not found; available: {ids:?}");
        })
}

pub fn expect_files(unit: &TestUnit) -> &BTreeSet<String> {
    match &unit.deps {
        Deps::Files(files) => files,
        Deps::Global => panic!("expected Deps::Files for {}, got Deps::Global", unit.id),
    }
}

pub fn package_manifest(name: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n")
}

// ------------------------------------- [test_select] rust_args (T-327)

pub fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(ToString::to_string).collect()
}

// ----------------- bins, examples, benches and required-features (T-353)

pub fn unit_ids(project: &Project) -> Vec<&str> {
    project.units.iter().map(|unit| unit.id.as_str()).collect()
}

pub const SELF_DEPENDENCY: &str =
    "[dev-dependencies]\napp = { path = \".\", features = [\"outer\"] }\n";
