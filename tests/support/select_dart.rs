//! Shared helpers of the `select_dart_*` tests.

#![allow(dead_code)]

use phase::select::{FileUniverse, Project, TestUnit};
use std::fs;
use std::path::Path;

pub const DART_TC: &str = "Dart SDK version: 3.7.0";

pub const FLUTTER_TC: &str = "Flutter 3.29.0";

pub fn write_files(root: &Path, files: &[(&str, &str)]) -> FileUniverse {
    let mut entries = Vec::with_capacity(files.len());
    for (idx, (rel, content)) in files.iter().enumerate() {
        let full = root.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&full, content).expect("write test file");
        entries.push(((*rel).to_string(), format!("blob{idx}")));
    }
    FileUniverse::from_entries(entries)
}

pub fn find_unit<'a>(project: &'a Project, id: &str) -> &'a TestUnit {
    project
        .units
        .iter()
        .find(|u| u.id == id)
        .unwrap_or_else(|| panic!("unit {id} not found"))
}

pub fn vec_str(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}
