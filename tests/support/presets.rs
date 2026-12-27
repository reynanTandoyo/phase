//! Shared helpers of the `presets_*` tests.

#![allow(dead_code)]

use std::fs;
use std::path::Path;

pub fn default_clean_ignore() -> Vec<String> {
    vec![
        "TODO.md".to_owned(),
        "TODO-archive.md".to_owned(),
        "DOSSIER/".to_owned(),
    ]
}

pub fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

pub fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}
