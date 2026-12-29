#[path = "support/select_rust_run.rs"]
mod support;

use phase::runner::Echo;
use phase::select::rust_run::{RustRunner, count_tests_run, doc_inputs};
use phase::select::{Deps, FileUniverse, TestUnit};
use std::collections::BTreeSet;
use std::path::Path;
use support::*;
use tempfile::TempDir;

/// A workspace in `ws/` whose member `app` uses the package `shared/` beside
/// it. The member `other` has a build script and nothing uses it.
fn write_doc_workspace(root: &Path) -> FileUniverse {
    let manifest = |name: &str, rest: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{rest}")
    };
    let files = [
        (
            "ws/Cargo.toml",
            "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"other\"]\n".to_string(),
        ),
        ("ws/docs/deep/guide.md", "text\n".to_string()),
        (
            "ws/app/Cargo.toml",
            manifest(
                "app",
                "\n[dependencies]\nshared = { path = \"../../shared\" }\n",
            ),
        ),
        ("ws/app/src/lib.rs", String::new()),
        ("ws/other/Cargo.toml", manifest("other", "")),
        ("ws/other/build.rs", "fn main() {}\n".to_string()),
        ("ws/other/src/lib.rs", String::new()),
        ("shared/Cargo.toml", manifest("shared", "")),
        ("shared/src/lib.rs", String::new()),
        ("README.md", "text\n".to_string()),
    ];
    for (path, content) in &files {
        write_file(root, path, content);
    }
    FileUniverse::from_entries(files.iter().map(|(path, _)| (*path, "blob")))
}

// ------------------------------------- doc units (T-357)

#[test]
fn the_number_of_doc_tests_is_added_up() {
    assert_eq!(
        count_tests_run("\nrunning 0 tests\n\ntest result: ok.\n"),
        Some(0)
    );
    assert_eq!(
        count_tests_run("running 2 tests\r\ntest a ... ok\r\n\r\nrunning 1 test\r\n"),
        Some(3)
    );
    assert_eq!(count_tests_run(""), None);
    assert_eq!(
        count_tests_run("running many tests\nrunning 3 testers\n"),
        None
    );
}

#[test]
fn a_run_says_how_many_doc_tests_ran() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_feature_demo(root);
    let doc = make_unit("rust:demo:doc", "doc", "demo", "");
    let project = demo_project(vec![doc.clone()]);
    let count = |args: &[String]| {
        let (results, findings) = RustRunner::new(args.to_vec())
            .run_with_findings(root, &project, &[&doc], Echo::Silent)
            .unwrap();
        assert!(results[0].passed);
        findings.doc_tests.get(&doc.id).copied()
    };
    assert_eq!(count(&[]), Some(0));
    assert_eq!(count(&["--all-features".to_string()]), Some(1));
}

#[test]
fn doc_inputs_hold_the_workspace_and_the_packages_beside_it() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let universe = write_doc_workspace(root);
    let mut app = make_unit("rust:app:doc", "doc", "app", "");
    app.deps = Deps::Files(BTreeSet::from(["ignored/notes.md".to_string()]));
    let other = make_unit("rust:other:doc", "doc", "other", "");
    let mut project = demo_project(vec![app.clone(), other.clone()]);
    project.dir = "ws".to_string();
    let inputs = |unit: &TestUnit, universe: &FileUniverse, count| {
        doc_inputs(root, &project, unit, universe, &[], count)
    };

    let found = inputs(&app, &universe, Some(0)).unwrap();
    assert_eq!(found.manifest, "ws/app/Cargo.toml");
    let mut files: BTreeSet<String> = universe
        .iter()
        .map(|(path, _)| path.to_string())
        .filter(|path| path != "README.md" && path != "ws/other/Cargo.toml")
        .collect();
    files.insert("ignored/notes.md".to_string());
    files.insert("ws/Cargo.lock".to_string());
    assert_eq!(found.files, files);
    assert!(found.files.contains("ws/other/src/lib.rs"));
    assert!(!found.files.contains("ws/other/Cargo.toml"));
    let folders = ["shared", "shared/src", "ws/app", "ws/app/src"];
    assert_eq!(found.folders, folders.map(str::to_string).into());
    let searched = ["ws", "ws/docs", "ws/docs/deep", "ws/other", "ws/other/src"];
    assert_eq!(found.searched, searched.map(str::to_string).into());
    assert!(has_file(&found.config.absent, "ws/.cargo/config.toml"));

    // Everything phase cannot be sure of.
    let why = |unit: &TestUnit, universe: &FileUniverse, count| {
        inputs(unit, universe, count).expect_err("the unit always runs")
    };
    assert!(why(&app, &universe, Some(1)).contains("ran 1 doc test,"));
    assert!(why(&app, &universe, None).contains("did not say"));
    assert!(why(&other, &universe, Some(0)).contains("build script of `other`"));
    let mut global = app.clone();
    global.deps = Deps::Global;
    assert!(why(&global, &universe, Some(0)).contains("not all known"));
    let unlisted = FileUniverse::from_entries(
        universe
            .iter()
            .filter(|(path, _)| !path.starts_with("shared/")),
    );
    assert!(why(&app, &unlisted, Some(0)).contains("shared/Cargo.toml"));

    // The build script of a package it uses counts too.
    write_file(root, "shared/build.rs", "fn main() {}\n");
    assert!(why(&app, &universe, Some(0)).contains("build script of `shared`"));
}
