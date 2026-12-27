//! Tests for the selection engine of `phase test-changed` (T-178): unit

#[path = "support/select_engine.rs"]
mod support;

use phase::select::engine::{Reason, TraceContext, select_traced};
use phase::select::store::{PassStore, STORE_VERSION};
use phase::select::trace::env_digest;
use phase::select::{Deps, FileUniverse, select};
use std::fs;
use support::*;

#[test]
fn old_version_stores_load_as_empty_and_select_everything() {
    assert_eq!(STORE_VERSION, 4);
    let tmp = tempfile::tempdir().unwrap();
    let path = PassStore::path_in(tmp.path());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    for old_version in [1_u32, 2_u32] {
        let legacy = format!(
            r#"{{"version": {old_version}, "units": {{"rust:demo:test:a_tests": {{"digest": "d", "toolchain": "rustc 1.89.0 (29483883e 2025-08-04)", "inputs": {{}}, "at": "{AT}", "sha": "{SHA_A}"}}}}, "failed": ["rust:demo:test:b_tests"]}}"#
        );
        fs::write(&path, legacy).unwrap();

        let store = PassStore::load(tmp.path()).unwrap();
        assert!(store.is_empty(), "version {old_version}");
        assert!(store.records().is_empty(), "version {old_version}");
        assert!(store.failed().is_empty(), "version {old_version}");

        let selection = select(
            &base_projects(),
            &universe(&base_universe()),
            &ignore(),
            &[],
            &store,
            false,
        );
        assert_eq!(selection.selected.len(), 3);
        assert!(selection.skipped.is_empty());
        assert!(
            selection
                .selected
                .iter()
                .all(|c| c.reason == Reason::New { since: None })
        );
    }
}

#[test]
fn traced_pass_store_round_trips_through_its_file() {
    let (repo_dir, _outside_dir, outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let unit = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let project = py_project("", vec![unit.clone()], &[]);
    let env = env_digest([("MODE", "test")]);

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = PassStore::load(store_dir.path()).unwrap();
    record_traced_py_pass(root, &outside_file, &project, &unit, &env, &mut store);
    store.save().unwrap();

    let loaded = PassStore::load(store_dir.path()).unwrap();
    assert_eq!(loaded.records(), store.records());
    let rec = loaded.get("python:tests/test_a.py").unwrap();
    let traced = rec.trace.as_ref().expect("traced pass");
    assert_eq!(traced.env, env);
    assert!(traced.untraceable.is_none());
    assert_eq!(traced.observations.len(), 5);

    let text = fs::read_to_string(store.path()).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["version"], STORE_VERSION);
}

#[test]
fn traced_unit_skips_when_nothing_changed_and_ignores_unobserved_project_files() {
    let (repo_dir, _outside_dir, outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let unit = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let projects = vec![py_project("", vec![unit.clone()], &["docs/data.txt"])];
    let env = env_digest([("MODE", "test")]);

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    let (uni, _) =
        record_traced_py_pass(root, &outside_file, &projects[0], &unit, &env, &mut store);

    // Nothing changed: skipped.
    let sel = select_traced(
        &projects,
        &uni,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::new(root, &env),
        &[],
        &[],
    )
    .unwrap();
    assert!(sel.selected.is_empty(), "{:?}", sel.selected);
    assert_eq!(sel.skipped_ids(), vec!["python:tests/test_a.py"]);
    assert_eq!(
        sel.skipped[0].reason.to_string(),
        "unchanged since it passed at aaaaaaaa"
    );

    // Editing an unobserved source file and an unobserved global/unknown-kind
    // file does NOT select a traced unit, even when its static Deps is Global.
    fs::write(root.join("src/unused.py"), "Y = 2\n").unwrap();
    fs::write(root.join("docs/data.txt"), "edited\n").unwrap();
    let uni2 = FileUniverse::from_git(root).unwrap();
    let sel2 = select_traced(
        &projects,
        &uni2,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::new(root, &env),
        &[],
        &[],
    )
    .unwrap();
    assert!(sel2.selected.is_empty(), "{:?}", sel2.selected);
    assert_eq!(sel2.skipped_ids(), vec!["python:tests/test_a.py"]);
}

#[test]
fn traced_changed_read_file_selects_unit() {
    let (repo_dir, _outside_dir, outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let unit = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let projects = vec![py_project("", vec![unit.clone()], &[])];
    let env = env_digest([("MODE", "test")]);

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    record_traced_py_pass(root, &outside_file, &projects[0], &unit, &env, &mut store);

    fs::write(root.join("src/used.py"), "X = 2\n").unwrap();
    let uni = FileUniverse::from_git(root).unwrap();
    let sel = select_traced(
        &projects,
        &uni,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::new(root, &env),
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(sel.selected_ids(), vec!["python:tests/test_a.py"]);
    assert_eq!(
        sel.selected[0].reason,
        Reason::Changed {
            paths: vec!["src/used.py".to_string()],
            more: 0
        }
    );
}

#[test]
fn traced_changed_listed_folder_selects_unit() {
    let (repo_dir, _outside_dir, outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let unit = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let projects = vec![py_project("", vec![unit.clone()], &[])];
    let env = env_digest([("MODE", "test")]);

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    record_traced_py_pass(root, &outside_file, &projects[0], &unit, &env, &mut store);

    fs::write(root.join("fixtures/b.json"), "{}\n").unwrap();
    let uni = FileUniverse::from_git(root).unwrap();
    let sel = select_traced(
        &projects,
        &uni,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::new(root, &env),
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(sel.selected_ids(), vec!["python:tests/test_a.py"]);
    assert_eq!(
        sel.selected[0].reason,
        Reason::Changed {
            paths: vec!["fixtures".to_string()],
            more: 0
        }
    );
}

#[test]
fn traced_missing_path_that_now_exists_selects_unit() {
    let (repo_dir, _outside_dir, outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let unit = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let projects = vec![py_project("", vec![unit.clone()], &[])];
    let env = env_digest([("MODE", "test")]);

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    record_traced_py_pass(root, &outside_file, &projects[0], &unit, &env, &mut store);

    fs::write(root.join("config.local.json"), "{\"debug\": true}\n").unwrap();
    let uni = FileUniverse::from_git(root).unwrap();
    let sel = select_traced(
        &projects,
        &uni,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::new(root, &env),
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(sel.selected_ids(), vec!["python:tests/test_a.py"]);
    assert_eq!(
        sel.selected[0].reason,
        Reason::Changed {
            paths: vec!["config.local.json".to_string()],
            more: 0
        }
    );
}

#[test]
fn traced_changed_outside_repo_file_selects_unit() {
    let (repo_dir, _outside_dir, outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let unit = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let projects = vec![py_project("", vec![unit.clone()], &[])];
    let env = env_digest([("MODE", "test")]);

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    let (uni, abs_outside) =
        record_traced_py_pass(root, &outside_file, &projects[0], &unit, &env, &mut store);

    fs::write(&outside_file, "v2-longer-content\n").unwrap();
    let sel = select_traced(
        &projects,
        &uni,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::new(root, &env),
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(sel.selected_ids(), vec!["python:tests/test_a.py"]);
    assert_eq!(
        sel.selected[0].reason,
        Reason::Changed {
            paths: vec![abs_outside],
            more: 0
        }
    );
}

#[test]
fn traced_changed_env_selects_unit() {
    let (repo_dir, _outside_dir, outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let unit = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let projects = vec![py_project("", vec![unit.clone()], &[])];
    let env1 = env_digest([("MODE", "test")]);
    let env2 = env_digest([("MODE", "prod")]);

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    let (uni, _) =
        record_traced_py_pass(root, &outside_file, &projects[0], &unit, &env1, &mut store);

    let sel = select_traced(
        &projects,
        &uni,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::new(root, &env2),
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(sel.selected_ids(), vec!["python:tests/test_a.py"]);
    assert_eq!(
        sel.selected[0].reason,
        Reason::EnvChanged {
            vars: Vec::new(),
            more: 0
        }
    );
    assert_eq!(sel.selected[0].reason.to_string(), "environment changed");
}
