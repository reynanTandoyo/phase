//! Integration tests for the Python import graph (T-182).

#[path = "support/select_python.rs"]
mod support;

use phase::select::python::python_version_command;
use phase::select::{Deps, FileUniverse, PassStore, StackGraph, select};
use std::collections::BTreeMap;
use support::*;

#[test]
fn unresolved_local_becomes_global_and_third_party_is_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    let uni = write_project(
        tmp.path(),
        &[
            ("pyproject.toml", "[project]\nname = 'res'\n"),
            ("pkg/__init__.py", ""),
            ("pkg/real.py", "OK = True\n"),
            (
                "tests/test_third_party.py",
                "import os\nimport json\nimport requests\nfrom pkg import real\n",
            ),
            (
                "tests/test_missing_local.py",
                "import pkg.generated_at_runtime\n",
            ),
        ],
    );

    let projects = graph().discover(&uni, tmp.path()).unwrap();
    let third = unit_by_id(&projects[0], "python:tests/test_third_party.py");
    let third_deps = deps_set(third);
    assert!(third_deps.contains("pkg/__init__.py"));
    assert!(third_deps.contains("pkg/real.py"));

    let missing = unit_by_id(&projects[0], "python:tests/test_missing_local.py");
    assert_eq!(missing.deps, Deps::Global);
}

#[test]
fn global_files_toolchain_commands_and_engine_selection() {
    let tmp = tempfile::tempdir().unwrap();
    let files = [
        ("pyproject.toml", "[project]\nname = 'app'\n"),
        ("uv.lock", "version = 1\n"),
        ("requirements.txt", "pytest\n"),
        ("requirements-dev.txt", "ruff\n"),
        ("pkg/__init__.py", ""),
        ("pkg/a.py", "A = 1\n"),
        ("pkg/b.py", "B = 2\n"),
        ("tests/test_a.py", "from pkg import a\n"),
        ("tests/test_b.py", "from pkg import b\n"),
    ];
    let uni = write_project(tmp.path(), &files);
    let projects = graph().discover(&uni, tmp.path()).unwrap();
    let project = &projects[0];

    for g in [
        "pyproject.toml",
        "uv.lock",
        "requirements.txt",
        "requirements-dev.txt",
    ] {
        assert!(
            project.global_files.contains(g),
            "missing global file {g} in {:?}",
            project.global_files
        );
    }

    // Verify toolchain command derivation.
    assert_eq!(
        python_version_command(None, true),
        vec!["uv", "run", "python", "--version"]
    );
    assert_eq!(
        python_version_command(None, false),
        vec!["python", "--version"]
    );
    assert_eq!(
        python_version_command(Some("poetry run pytest -q"), false),
        vec!["poetry", "run", "python", "--version"]
    );
    assert_eq!(
        python_version_command(Some("python3 -m pytest"), false),
        vec!["python3", "--version"]
    );

    // End-to-end check with the selection engine: changing pkg/a.py selects only test_a.py.
    let mut store = PassStore::empty(tmp.path().join("passes.json"));
    let initial = select(&projects, &uni, &[], &[], &store, true);
    for choice in &initial.selected {
        store.record_result(choice, true, "11111111", "2026-12-16T21:00:00Z");
    }

    let mut modified: BTreeMap<String, String> = uni
        .iter()
        .map(|(p, b)| (p.to_string(), b.to_string()))
        .collect();
    modified.insert("pkg/a.py".to_string(), "blob-changed".to_string());
    let uni2 = FileUniverse::from_entries(modified.clone());
    let sel = select(&projects, &uni2, &[], &[], &store, false);
    assert_eq!(sel.selected_ids(), vec!["python:tests/test_a.py"]);
    assert_eq!(sel.skipped_ids(), vec!["python:tests/test_b.py"]);

    // Changing a global file selects every test in the project.
    modified.insert(
        "pkg/a.py".to_string(),
        uni.blob("pkg/a.py").unwrap().to_string(),
    );
    modified.insert("uv.lock".to_string(), "lock-v2".to_string());
    let uni3 = FileUniverse::from_entries(modified);
    let sel_global = select(&projects, &uni3, &[], &[], &store, false);
    assert_eq!(
        sel_global.selected_ids(),
        vec!["python:tests/test_a.py", "python:tests/test_b.py"]
    );
}
