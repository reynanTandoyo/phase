//! Tests for the selection engine of `phase test-changed` (T-178): unit

#[path = "support/select_engine.rs"]
mod support;

use phase::select::engine::{Reason, TraceContext, select_traced};
use phase::select::store::TracedPassInput;
use phase::select::trace::{
    DigestContext, MAX_CONTENT_HASH_BYTES, Observation, digest_all, env_digest,
};
use phase::select::{Deps, FileUniverse};
use std::fs;
use support::*;

#[test]
fn traced_outside_file_rewritten_with_same_content_skips_and_different_content_selects() {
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

    // Rewritten with the same content ("v1\n") and a new mtime: skipped.
    fs::write(&outside_file, "v1\n").unwrap();
    bump_mtime(&outside_file, 2);
    let sel_same = select_traced(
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
    assert!(sel_same.selected.is_empty(), "{:?}", sel_same.selected);
    assert_eq!(sel_same.skipped_ids(), vec!["python:tests/test_a.py"]);

    // Rewritten with different content of the same length ("v2\n"): selected.
    fs::write(&outside_file, "v2\n").unwrap();
    bump_mtime(&outside_file, 4);
    let sel_diff = select_traced(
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
    assert_eq!(sel_diff.selected_ids(), vec!["python:tests/test_a.py"]);
    assert_eq!(
        sel_diff.selected[0].reason,
        Reason::Changed {
            paths: vec![abs_outside],
            more: 0
        }
    );
}

#[test]
fn traced_file_above_size_limit_with_new_mtime_selects_unit() {
    let (repo_dir, _outside_dir, _outside_file) = init_traced_repo();
    let root = repo_dir.path();
    fs::write(root.join(".gitignore"), "build/\n").unwrap();
    git(root, &["add", ".gitignore"]);
    git(root, &["commit", "-q", "-m", "ignore build"]);

    let huge = root.join("build/huge.bin");
    fs::create_dir_all(huge.parent().unwrap()).unwrap();
    fs::File::create(&huge)
        .unwrap()
        .set_len(MAX_CONTENT_HASH_BYTES + 1)
        .unwrap();

    let unit = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let projects = vec![py_project("", vec![unit.clone()], &[])];
    let env = env_digest([("MODE", "test")]);
    let uni = FileUniverse::from_git(root).unwrap();

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    let obs_list = [
        Observation::Read("tests/test_a.py".to_string()),
        Observation::Read("build/huge.bin".to_string()),
    ];
    let ctx = DigestContext::new(root, &uni);
    let observations = digest_all(obs_list.iter(), &ctx).unwrap();
    assert!(!observations[&Observation::Read("build/huge.bin".to_string())].contains(":sha256:"));
    store.record_traced_result(
        TracedPassInput {
            unit: &unit,
            toolchain: &projects[0].toolchain,
            universe: &uni,
            observations,
            env: env.clone(),
            untraceable: None,
            executable: None,
        },
        true,
        SHA_A,
        AT,
    );

    // Same mtime: skipped without hashing.
    let sel_same = select_traced(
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
    assert!(sel_same.selected.is_empty(), "{:?}", sel_same.selected);

    // New mtime on a file above the size limit: selected.
    bump_mtime(&huge, 2);
    let sel_new_mtime = select_traced(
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
    assert_eq!(sel_new_mtime.selected_ids(), vec!["python:tests/test_a.py"]);
    assert_eq!(
        sel_new_mtime.selected[0].reason,
        Reason::Changed {
            paths: vec!["build/huge.bin".to_string()],
            more: 0
        }
    );
}
