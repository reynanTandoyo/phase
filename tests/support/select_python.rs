//! Shared helpers of the `select_python_*` tests.

#![allow(dead_code)]

use phase::select::python::PythonGraph;
use phase::select::{Deps, FileUniverse, Project, StackGraph, TestUnit};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

/// Writes `files` into `root` and returns a [`FileUniverse`] containing them.
pub fn write_project(root: &Path, files: &[(&str, &str)]) -> FileUniverse {
    let mut entries = Vec::with_capacity(files.len());
    for (idx, (rel, content)) in files.iter().enumerate() {
        let full = root.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&full, content).unwrap();
        entries.push(((*rel).to_string(), format!("blob-{idx}")));
    }
    FileUniverse::from_entries(entries)
}

pub fn graph() -> PythonGraph {
    PythonGraph::default().with_toolchain("Python 3.12.0")
}

pub fn unit_by_id<'a>(project: &'a Project, id: &str) -> &'a TestUnit {
    project
        .units
        .iter()
        .find(|u| u.id == id)
        .unwrap_or_else(|| panic!("missing unit {id} in {:?}", project.units))
}

pub fn deps_set(unit: &TestUnit) -> BTreeSet<String> {
    match &unit.deps {
        Deps::Files(files) => files.clone(),
        Deps::Global => panic!("expected Deps::Files for {}, got Deps::Global", unit.id),
    }
}

// ---------------------------------------------------------------------------
// Test files that only pytest knows (T-355, DEC-081)
// ---------------------------------------------------------------------------

pub fn write_repo(files: &[(&str, &str)]) -> (TempDir, FileUniverse) {
    let dir = TempDir::new().unwrap();
    let uni = write_project(dir.path(), files);
    (dir, uni)
}

pub fn requests_for(
    files: &[(&str, &str)],
    runner: Option<&str>,
) -> BTreeMap<String, BTreeMap<String, String>> {
    let (dir, uni) = write_repo(files);
    PythonGraph::new(Vec::new(), runner.map(str::to_string))
        .with_toolchain("Python 3.12.0")
        .list_requests(&uni, dir.path())
        .unwrap()
        .into_iter()
        .map(|req| (req.dir, req.inputs))
        .collect()
}
