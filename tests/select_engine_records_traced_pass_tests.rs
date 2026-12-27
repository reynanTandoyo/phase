//! Tests for the selection engine of `phase test-changed` (T-178): unit

#[path = "support/select_engine.rs"]
mod support;

use phase::select::engine::{Reason, TraceContext, select_traced, traced_inputs};
use phase::select::store::{PassStore, TracedPassInput};
use phase::select::trace::{DigestContext, Observation, digest_all, env_digest};
use phase::select::{FileUniverse, Project, TestUnit, digest};
use std::fs;
use std::path::Path;
use support::*;

// ---------------------------------------------------------------------------
// [test_select] global and ignore under tracing (DEC-053, T-238)
// ---------------------------------------------------------------------------

/// Records a traced pass of `tests/test_a.py` that read `reads` (and itself),
/// with the unit's inputs computed as the run computes them for the owner's
/// `user_ignore` and `user_global` entries.
#[allow(clippy::too_many_arguments)]
fn record_traced_reads(
    root: &Path,
    project: &Project,
    unit: &TestUnit,
    reads: &[&str],
    env: &str,
    store: &mut PassStore,
    user_ignore: &[String],
    user_global: &[String],
) {
    let uni = FileUniverse::from_git(root).unwrap();
    let mut observed = vec![Observation::Read("tests/test_a.py".to_string())];
    observed.extend(
        reads
            .iter()
            .map(|path| Observation::Read((*path).to_string())),
    );
    let ctx = DigestContext::new(root, &uni);
    let observations = digest_all(observed.iter(), &ctx).unwrap();
    store.record_traced_result(
        TracedPassInput {
            unit,
            toolchain: &project.toolchain,
            universe: &uni,
            observations,
            env: env.to_string(),
            untraceable: None,
            executable: None,
        },
        true,
        SHA_A,
        AT,
    );
    let mut record = store.get(&unit.id).unwrap().clone();
    record.inputs = traced_inputs(unit, &uni, user_ignore, user_global);
    record.digest = digest(&record.inputs, &record.toolchain);
    store.record_pass(&unit.id, record);
}

fn traced_selection(
    root: &Path,
    projects: &[Project],
    store: &PassStore,
    env: &str,
    user_ignore: &[String],
    user_global: &[String],
) -> phase::select::Selection {
    let uni = FileUniverse::from_git(root).unwrap();
    select_traced(
        projects,
        &uni,
        &ignore(),
        &[],
        store,
        false,
        TraceContext::new(root, env),
        user_ignore,
        user_global,
    )
    .unwrap()
}

fn traced_unit_and_project() -> (TestUnit, Vec<Project>) {
    let unit = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        files(&["tests/test_a.py", "src/used.py"]),
    );
    let projects = vec![py_project("", vec![unit.clone()], &[])];
    (unit, projects)
}

#[test]
fn traced_user_global_file_selects_the_unit_when_it_changes() {
    let (repo_dir, _outside_dir, _outside_file) = init_traced_repo();
    let root = repo_dir.path();
    fs::create_dir_all(root.join("config")).unwrap();
    fs::write(root.join("config/app.toml"), "a = 1\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "config"]);
    let (unit, projects) = traced_unit_and_project();
    let env = env_digest([("MODE", "test")]);
    let global = vec!["config/*.toml".to_string()];

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    record_traced_reads(
        root,
        &projects[0],
        &unit,
        &["src/used.py"],
        &env,
        &mut store,
        &[],
        &global,
    );

    // The unit never read config/app.toml; unchanged, it is skipped.
    let same = traced_selection(root, &projects, &store, &env, &[], &global);
    assert!(same.selected.is_empty(), "{:?}", same.selected);

    // Editing the global file selects the unit with the usual reason.
    fs::write(root.join("config/app.toml"), "a = 2\n").unwrap();
    let sel = traced_selection(root, &projects, &store, &env, &[], &global);
    assert_eq!(sel.selected_ids(), vec!["python:tests/test_a.py"]);
    assert_eq!(
        sel.selected[0].reason,
        Reason::Changed {
            paths: vec!["config/app.toml".to_string()],
            more: 0
        }
    );
}

#[test]
fn traced_user_ignore_keeps_a_changed_read_file_from_selecting_the_unit() {
    let (repo_dir, _outside_dir, _outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let (unit, projects) = traced_unit_and_project();
    let env = env_digest([("MODE", "test")]);
    let user_ignore = vec!["fixtures/".to_string()];

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    record_traced_reads(
        root,
        &projects[0],
        &unit,
        &["src/used.py", "fixtures/a.json"],
        &env,
        &mut store,
        &user_ignore,
        &[],
    );

    fs::write(root.join("fixtures/a.json"), "{\"changed\": true}\n").unwrap();

    // Ignored by the owner: the read does not count, the unit stays skipped.
    let ignored = traced_selection(root, &projects, &store, &env, &user_ignore, &[]);
    assert!(ignored.selected.is_empty(), "{:?}", ignored.selected);
    assert_eq!(ignored.skipped_ids(), vec!["python:tests/test_a.py"]);

    // Without the ignore entry the same edit selects the unit.
    let counted = traced_selection(root, &projects, &store, &env, &[], &[]);
    assert_eq!(counted.selected_ids(), vec!["python:tests/test_a.py"]);
}

#[test]
fn traced_unit_that_read_a_markdown_file_runs_when_it_changes() {
    let (repo_dir, _outside_dir, _outside_file) = init_traced_repo();
    let root = repo_dir.path();
    fs::write(root.join("README.md"), "# one\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "readme"]);
    let (unit, projects) = traced_unit_and_project();
    let env = env_digest([("MODE", "test")]);

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    record_traced_reads(
        root,
        &projects[0],
        &unit,
        &["src/used.py", "README.md"],
        &env,
        &mut store,
        &[],
        &[],
    );
    let same = traced_selection(root, &projects, &store, &env, &[], &[]);
    assert!(same.selected.is_empty(), "{:?}", same.selected);

    // The built-in *.md ignore does not apply to a traced unit.
    fs::write(root.join("README.md"), "# two\n").unwrap();
    let sel = traced_selection(root, &projects, &store, &env, &[], &[]);
    assert_eq!(sel.selected_ids(), vec!["python:tests/test_a.py"]);
    assert_eq!(
        sel.selected[0].reason,
        Reason::Changed {
            paths: vec!["README.md".to_string()],
            more: 0
        }
    );
}
