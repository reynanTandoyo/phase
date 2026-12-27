//! Shared helpers of the `select_js_*` tests.

#![allow(dead_code)]

use phase::select::js::JsGraph;
use phase::select::{Deps, FileUniverse, Project, StackGraph};
use std::collections::BTreeSet;
use std::fs;

pub const NODE: &str = "node v22.11.0";

/// A fake but content-dependent blob id.
pub fn blob(content: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in content.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Writes `files` into a new temporary directory and returns it with the
/// matching universe.
pub fn repo(files: &[(&str, &str)]) -> (tempfile::TempDir, FileUniverse) {
    let dir = tempfile::tempdir().unwrap();
    for (path, content) in files {
        let full = dir.path().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(&full, content).unwrap();
    }
    let universe = FileUniverse::from_entries(
        files
            .iter()
            .map(|(path, content)| ((*path).to_string(), blob(content))),
    );
    (dir, universe)
}

pub fn discover(files: &[(&str, &str)]) -> Vec<Project> {
    let (dir, universe) = repo(files);
    JsGraph::with_toolchain(NODE)
        .discover(&universe, dir.path())
        .unwrap()
}

pub fn unit_deps<'a>(projects: &'a [Project], test: &str) -> &'a Deps {
    let id = format!("js:{test}");
    projects
        .iter()
        .flat_map(|project| project.units.iter())
        .find(|unit| unit.id == id)
        .map(|unit| &unit.deps)
        .unwrap_or_else(|| panic!("no unit {id}"))
}

pub fn deps(projects: &[Project], test: &str) -> BTreeSet<String> {
    match unit_deps(projects, test) {
        Deps::Files(files) => files.clone(),
        Deps::Global => panic!("{test} is Global, expected exact files"),
    }
}

pub fn is_global(projects: &[Project], test: &str) -> bool {
    matches!(unit_deps(projects, test), Deps::Global)
}

pub fn project<'a>(projects: &'a [Project], dir: &str) -> &'a Project {
    projects
        .iter()
        .find(|project| project.dir == dir)
        .unwrap_or_else(|| panic!("no project {dir:?}"))
}

pub fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|p| (*p).to_string()).collect()
}

pub const PKG: &str = r#"{ "name": "demo", "devDependencies": { "vitest": "^2.0.0" } }"#;

/// `(project directory, unit id, target)` of every unit.
pub fn units(projects: &[Project]) -> Vec<(&str, &str, &str)> {
    projects
        .iter()
        .flat_map(|project| &project.units)
        .map(|unit| {
            (
                unit.project_dir.as_str(),
                unit.id.as_str(),
                unit.run.target.as_str(),
            )
        })
        .collect()
}
