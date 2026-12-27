//! Tests for the selection engine of `phase test-changed` (T-178): unit

#[path = "support/select_engine.rs"]
mod support;

use phase::select::engine::{MISSING_SELF_REASON, Reason, TraceContext, select_traced};
use phase::select::store::{PassRecord, PassStore, TracedPassInput};
use phase::select::trace::{DigestContext, Observation, digest_all, env_digest, env_snapshot};
use phase::select::{Deps, FileUniverse};
use std::collections::BTreeMap;
use std::fs;
use support::*;

#[test]
fn old_v3_pass_store_without_envs_loads_and_keeps_plain_env_changed_text() {
    let (repo_dir, _outside_dir, _outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let uni = FileUniverse::from_git(root).unwrap();
    let unit = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let projects = vec![py_project("", vec![unit.clone()], &[])];
    let blob = uni.blob("tests/test_a.py").unwrap();

    let store_dir = tempfile::tempdir().unwrap();
    let path = PassStore::path_in(store_dir.path());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let legacy_v3 = format!(
        r#"{{
  "version": 3,
  "units": {{
    "python:tests/test_a.py": {{
      "digest": "d",
      "toolchain": "Python 3.13.0",
      "inputs": {{}},
      "trace": {{
        "observations": [{{ "observation": {{ "read": "tests/test_a.py" }}, "digest": "{blob}" }}],
        "env": "legacy-pre-t340-env-digest"
      }},
      "at": "{AT}",
      "sha": "{SHA_A}"
    }}
  }}
}}"#
    );
    fs::write(&path, legacy_v3).unwrap();

    let store = PassStore::load(store_dir.path()).unwrap();
    assert!(store.get("python:tests/test_a.py").is_some());
    assert!(store.envs().is_empty());

    let now = env_snapshot([("PATH", "/usr/bin")]);
    let sel = select_traced(
        &projects,
        &uni,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::with_env(root, &now),
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(sel.selected_ids(), vec!["python:tests/test_a.py"]);
    assert_eq!(
        sel.selected[0].reason,
        Reason::EnvChanged {
            vars: Vec::new(),
            more: 0,
        }
    );
    assert_eq!(sel.selected[0].reason.to_string(), "environment changed");
}

#[test]
fn traced_untraceable_record_always_selects_unit() {
    let (repo_dir, _outside_dir, _outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let uni = FileUniverse::from_git(root).unwrap();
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
    let ctx = DigestContext::new(root, &uni);
    let observations = digest_all(
        [Observation::Read("tests/test_a.py".to_string())].iter(),
        &ctx,
    )
    .unwrap();
    store.record_traced_result(
        TracedPassInput {
            unit: &unit,
            toolchain: &projects[0].toolchain,
            universe: &uni,
            observations,
            env: env.clone(),
            untraceable: Some("child process could not be traced".to_string()),
            executable: None,
        },
        true,
        SHA_A,
        AT,
    );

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
        Reason::Untraceable("child process could not be traced".to_string())
    );
    assert_eq!(
        sel.selected[0].reason.to_string(),
        "always runs: child process could not be traced"
    );
}

#[test]
fn trace_without_units_own_file_or_executable_is_recorded_untraceable() {
    let (repo_dir, _outside_dir, _outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let uni = FileUniverse::from_git(root).unwrap();
    let env = env_digest([("MODE", "test")]);
    let ctx = DigestContext::new(root, &uni);

    // Python unit: trace only opened src/used.py, NOT tests/test_a.py.
    let py = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let projects = vec![py_project("", vec![py.clone()], &[])];
    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    let obs_without_self =
        digest_all([Observation::Read("src/used.py".to_string())].iter(), &ctx).unwrap();
    store.record_traced_result(
        TracedPassInput {
            unit: &py,
            toolchain: &projects[0].toolchain,
            universe: &uni,
            observations: obs_without_self,
            env: env.clone(),
            untraceable: None,
            executable: None,
        },
        true,
        SHA_A,
        AT,
    );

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
        Reason::Untraceable(MISSING_SELF_REASON.to_string())
    );
    assert_eq!(
        sel.selected[0].reason.to_string(),
        "always runs: the trace does not contain the unit itself"
    );

    // Rust unit: must contain its test executable as opened.
    let rust_unit = unit("rust:demo:test:a_tests", "", files(&["src/used.py"]));
    let rust_projects = vec![project("", vec![rust_unit.clone()], &[])];
    let exe_path = "target/debug/deps/a_tests-1234.exe";
    let mut rust_store = store_in(store_dir.path());

    // Missing executable -> untraceable.
    let rec_bad = PassRecord::from_traced(
        TracedPassInput {
            unit: &rust_unit,
            toolchain: &rust_projects[0].toolchain,
            universe: &uni,
            observations: BTreeMap::from([(
                Observation::Read("src/used.py".to_string()),
                uni.blob("src/used.py").unwrap().to_string(),
            )]),
            env: env.clone(),
            untraceable: None,
            executable: Some(exe_path),
        },
        SHA_A,
        AT,
    );
    assert_eq!(
        rec_bad.trace.as_ref().unwrap().untraceable.as_deref(),
        Some(MISSING_SELF_REASON)
    );

    // Executable present -> valid traced record.
    let exe_disk = root.join(exe_path);
    fs::create_dir_all(exe_disk.parent().unwrap()).unwrap();
    fs::write(&exe_disk, "bin").unwrap();
    // The executable is an untracked repository file now: digest it against a
    // universe that contains it, as selection will.
    let uni = FileUniverse::from_git(root).unwrap();
    let ctx = DigestContext::new(root, &uni);
    let exe_obs = digest_all([Observation::Read(exe_path.to_string())].iter(), &ctx).unwrap();
    rust_store.record_traced_result(
        TracedPassInput {
            unit: &rust_unit,
            toolchain: &rust_projects[0].toolchain,
            universe: &uni,
            observations: exe_obs,
            env: env.clone(),
            untraceable: None,
            executable: Some(exe_path),
        },
        true,
        SHA_A,
        AT,
    );
    let sel_rust = select_traced(
        &rust_projects,
        &uni,
        &ignore(),
        &[],
        &rust_store,
        false,
        TraceContext::new(root, &env),
        &[],
        &[],
    )
    .unwrap();
    assert!(sel_rust.selected.is_empty(), "{:?}", sel_rust.selected);
    assert_eq!(sel_rust.skipped_ids(), vec!["rust:demo:test:a_tests"]);

    // Changing a static dep of the traced Rust unit selects it.
    fs::write(root.join("src/used.py"), "X = 99\n").unwrap();
    let uni_changed = FileUniverse::from_git(root).unwrap();
    let sel_changed = select_traced(
        &rust_projects,
        &uni_changed,
        &ignore(),
        &[],
        &rust_store,
        false,
        TraceContext::new(root, &env),
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(sel_changed.selected_ids(), vec!["rust:demo:test:a_tests"]);
    assert_eq!(
        sel_changed.selected[0].reason,
        Reason::Changed {
            paths: vec!["src/used.py".to_string()],
            more: 0
        }
    );
}

#[test]
fn traced_git_ignored_file_rewritten_with_same_content_skips_and_different_content_selects() {
    let (repo_dir, _outside_dir, _outside_file) = init_traced_repo();
    let root = repo_dir.path();
    fs::write(root.join(".gitignore"), "build/\n").unwrap();
    git(root, &["add", ".gitignore"]);
    git(root, &["commit", "-q", "-m", "ignore build"]);

    let asset = root.join("build/unit_test_assets.bin");
    fs::create_dir_all(asset.parent().unwrap()).unwrap();
    fs::write(&asset, "asset-v1").unwrap();

    let unit = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let projects = vec![py_project("", vec![unit.clone()], &[])];
    let env = env_digest([("MODE", "test")]);
    let uni = FileUniverse::from_git(root).unwrap();
    assert!(uni.blob("build/unit_test_assets.bin").is_none());

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    let obs_list = [
        Observation::Read("tests/test_a.py".to_string()),
        Observation::Read("build/unit_test_assets.bin".to_string()),
    ];
    let ctx = DigestContext::new(root, &uni);
    let observations = digest_all(obs_list.iter(), &ctx).unwrap();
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

    // Rewritten with identical content and a new mtime: unit stays skipped.
    fs::write(&asset, "asset-v1").unwrap();
    bump_mtime(&asset, 2);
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

    // Rewritten with different content of the same length: unit is selected.
    fs::write(&asset, "asset-v2").unwrap();
    bump_mtime(&asset, 4);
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
            paths: vec!["build/unit_test_assets.bin".to_string()],
            more: 0
        }
    );
}
