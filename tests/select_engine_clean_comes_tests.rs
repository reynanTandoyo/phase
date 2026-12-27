//! Tests for the selection engine of `phase test-changed` (T-178): unit

#[path = "support/select_engine.rs"]
mod support;

use phase::select::store::{PassRecord, PassStore};
use phase::select::{FileUniverse, id_path, is_ignored, is_source_file};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use support::*;

#[test]
fn a_missing_or_corrupt_store_is_empty() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(PassStore::load(tmp.path()).unwrap().is_empty());
    let path = PassStore::path_in(tmp.path());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "{ not json").unwrap();
    assert!(PassStore::load(tmp.path()).unwrap().is_empty());
    fs::write(&path, r#"{"version": 999, "units": {}}"#).unwrap();
    assert!(PassStore::load(tmp.path()).unwrap().is_empty());
}

#[test]
fn saving_keeps_records_another_run_wrote() {
    let tmp = tempfile::tempdir().unwrap();
    let record = |sha: &str| PassRecord {
        digest: "d".to_string(),
        toolchain: "t".to_string(),
        inputs: BTreeMap::new(),
        trace: None,
        at: AT.to_string(),
        sha: sha.to_string(),
    };
    let mut first = PassStore::load(tmp.path()).unwrap();
    first.record_pass("x", record(SHA_A));
    first.record_pass("gone", record(SHA_A));
    first.save().unwrap();

    let mut one = PassStore::load(tmp.path()).unwrap();
    let mut two = PassStore::load(tmp.path()).unwrap();
    one.record_pass("from-one", record(SHA_A));
    two.record_pass("from-two", record(SHA_B));
    two.record_fail("gone");
    one.save().unwrap();
    two.save().unwrap();

    let merged = PassStore::load(tmp.path()).unwrap();
    let ids: Vec<&str> = merged.records().keys().map(String::as_str).collect();
    assert_eq!(ids, vec!["from-one", "from-two", "x"]);
    assert!(merged.is_failed("gone"));
    assert!(!merged.is_failed("x"));
}

#[test]
fn an_old_pass_store_without_failed_field_loads() {
    let tmp = tempfile::tempdir().unwrap();
    let path = PassStore::path_in(tmp.path());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let legacy = format!(
        r#"{{"version": 3, "units": {{"u": {{"digest": "d", "toolchain": "t", "inputs": {{}}, "at": "{AT}", "sha": "{SHA_A}"}}}}}}"#
    );
    fs::write(&path, legacy).unwrap();

    let store = PassStore::load(tmp.path()).unwrap();
    assert!(store.get("u").is_some());
    assert!(store.failed().is_empty());
    assert!(!store.is_failed("u"));
}

#[test]
fn ignore_defaults_cover_markdown_and_clean_ignore() {
    let patterns = ignore();
    assert!(is_ignored("README.md", &patterns));
    assert!(is_ignored("docs/guide/intro.md", &patterns));
    assert!(is_ignored("TODO.md", &patterns));
    assert!(is_ignored("DOSSIER/assumptions/ASM-001.yaml", &patterns));
    assert!(!is_ignored("src/lib.rs", &patterns));
    assert!(!is_ignored("tests/fixtures/TODO.txt", &patterns));
    // clean_ignore entries are anchored at the root, as clean_ignore is.
    assert!(!is_ignored("sub/DOSSIER/x.yaml", &patterns));
}

#[test]
fn source_files_and_id_paths() {
    assert!(is_source_file("src/lib.rs"));
    assert!(is_source_file("pkg/mod.py"));
    assert!(is_source_file("web/App.TSX"));
    assert!(is_source_file("lib/main.dart"));
    assert!(!is_source_file("tests/fixtures/data.json"));
    assert!(!is_source_file("Cargo.toml"));
    assert!(!is_source_file(".rs"));
    assert!(!is_source_file("Makefile"));

    assert_eq!(id_path("tests/my test.py"), "tests/my%20test.py");
    assert_eq!(id_path("a%b\tc"), "a%25b%09c");
    assert!(!id_path("a b\nc").chars().any(char::is_whitespace));
}

#[test]
fn the_universe_comes_from_git_contents() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    git(root, &["config", "core.autocrlf", "false"]);
    fs::write(root.join(".gitignore"), "target/\n").unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/clean.rs"), "clean\n").unwrap();
    fs::write(root.join("src/edit.rs"), "before\n").unwrap();
    fs::write(root.join("src/gone.rs"), "gone\n").unwrap();
    fs::write(root.join("my file.txt"), "spaced\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "init"]);

    fs::write(root.join("src/edit.rs"), "after\n").unwrap();
    fs::remove_file(root.join("src/gone.rs")).unwrap();
    fs::write(root.join("new.rs"), "new\n").unwrap();
    fs::create_dir_all(root.join("target")).unwrap();
    fs::write(root.join("target/out.rs"), "ignored\n").unwrap();

    let uni = FileUniverse::from_git(root).unwrap();
    let paths: BTreeSet<&str> = uni.iter().map(|(p, _)| p).collect();
    let expected: BTreeSet<&str> = [
        ".gitignore",
        "my file.txt",
        "new.rs",
        "src/clean.rs",
        "src/edit.rs",
    ]
    .into_iter()
    .collect();
    assert_eq!(paths, expected);

    let hash = |text: &str| {
        let file = root.join("hash-input.tmp");
        fs::write(&file, text).unwrap();
        let id = git(root, &["hash-object", "--no-filters", "hash-input.tmp"]);
        fs::remove_file(file).unwrap();
        id
    };
    assert_eq!(uni.blob("src/clean.rs").unwrap(), hash("clean\n"));
    assert_eq!(uni.blob("src/edit.rs").unwrap(), hash("after\n"));
    assert_eq!(uni.blob("new.rs").unwrap(), hash("new\n"));
    assert_eq!(uni.blob("my file.txt").unwrap(), hash("spaced\n"));
    assert!(uni.blob("src/gone.rs").is_none());

    // Reverting the edit gives back the committed blob id.
    fs::write(root.join("src/edit.rs"), "before\n").unwrap();
    let reverted = FileUniverse::from_git(root).unwrap();
    assert_eq!(reverted.blob("src/edit.rs").unwrap(), hash("before\n"));
    assert_eq!(reverted.blob("src/clean.rs"), uni.blob("src/clean.rs"));
}
