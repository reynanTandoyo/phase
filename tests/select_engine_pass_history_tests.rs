//! Tests for the selection engine of `phase test-changed` (T-178): unit

#[path = "support/select_engine.rs"]
mod support;

use phase::select::engine::{NoHistoryBase, Reason, TraceContext, select_since, select_traced_in};
use phase::select::store::{PassStore, TracedPassInput};
use phase::select::trace::{ABS_PREFIX, DigestContext, Observation, digest_all, env_digest};
use phase::select::{Deps, FileUniverse, Stack, TestUnit};
use std::fs;
use std::path::Path;
use support::*;

// ------------------------------------------------- no pass history (DEC-054)

fn base_with(paths: &[&str]) -> NoHistoryBase {
    NoHistoryBase::new(SHA_A, paths.iter().map(|p| (*p).to_string()))
}

fn select_no_history(
    store: &PassStore,
    base: Option<&NoHistoryBase>,
) -> phase::select::engine::Selection {
    select_since(
        &base_projects(),
        &universe(&base_universe()),
        &ignore(),
        &[],
        store,
        false,
        base,
    )
}

#[test]
fn a_unit_without_history_and_without_a_changed_input_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let store = store_in(tmp.path());
    // Only ignored files changed (a doc, the TODO file, the dossier).
    let base = base_with(&["README.md", "TODO.md", "DOSSIER/decisions/DEC-001.yaml"]);
    let selection = select_no_history(&store, Some(&base));
    assert!(
        selection.selected.is_empty(),
        "{:?}",
        selection.selected_ids()
    );
    assert_eq!(selection.skipped.len(), 3);
    for choice in &selection.skipped {
        assert_eq!(
            choice.reason,
            Reason::NoHistoryUnchanged {
                since: SHA_A.to_string()
            }
        );
        assert_eq!(
            choice.reason.to_string(),
            "no history, unchanged since aaaaaaaa"
        );
        assert!(!choice.reason.selects());
    }
}

#[test]
fn a_unit_without_history_runs_when_an_input_changed_since_the_base() {
    let tmp = tempfile::tempdir().unwrap();
    let store = store_in(tmp.path());
    let base = base_with(&["src/a.rs"]);
    let selection = select_no_history(&store, Some(&base));
    // a_tests imports src/a.rs; all_tests depends on its whole project; b_tests
    // does neither.
    assert_eq!(
        selection.selected_ids(),
        vec!["rust:demo:test:a_tests", "rust:demo:test:all_tests"]
    );
    assert_eq!(selection.skipped_ids(), vec!["rust:demo:test:b_tests"]);
    let a = selection.get("rust:demo:test:a_tests").unwrap();
    assert_eq!(
        a.reason,
        Reason::New {
            since: Some(SHA_A.to_string())
        }
    );
    assert_eq!(a.reason.to_string(), "new, changed since aaaaaaaa");
}

#[test]
fn a_changed_manifest_selects_every_unit_without_history() {
    let tmp = tempfile::tempdir().unwrap();
    let store = store_in(tmp.path());
    let base = base_with(&["Cargo.lock"]);
    let selection = select_no_history(&store, Some(&base));
    assert_eq!(selection.selected.len(), 3);
    assert!(selection.skipped.is_empty());
}

#[test]
fn a_changed_test_file_selects_only_its_unit() {
    let tmp = tempfile::tempdir().unwrap();
    let store = store_in(tmp.path());
    let base = base_with(&["tests/b_tests.rs"]);
    let selection = select_no_history(&store, Some(&base));
    assert_eq!(
        selection.selected_ids(),
        vec!["rust:demo:test:all_tests", "rust:demo:test:b_tests"]
    );
}

#[test]
fn a_failed_unit_runs_even_without_a_changed_input() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    store.record_fail("rust:demo:test:b_tests");
    let base = base_with(&["README.md"]);
    let selection = select_no_history(&store, Some(&base));
    assert_eq!(selection.selected_ids(), vec!["rust:demo:test:b_tests"]);
    assert_eq!(
        selection.get("rust:demo:test:b_tests").unwrap().reason,
        Reason::Failed
    );
    assert_eq!(selection.skipped.len(), 2);
}

#[test]
fn without_a_change_set_a_unit_without_history_is_new() {
    let tmp = tempfile::tempdir().unwrap();
    let store = store_in(tmp.path());
    let selection = select_no_history(&store, None);
    assert_eq!(selection.selected.len(), 3);
    for choice in &selection.selected {
        assert_eq!(choice.reason, Reason::New { since: None });
        assert_eq!(choice.reason.to_string(), "new");
    }
}

#[test]
fn a_unit_with_history_ignores_the_change_set() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = base_projects();
    let uni = universe(&base_universe());
    pass_all(&projects, &uni, &mut store, SHA_B);
    // The change set names src/a.rs, but the inputs are unchanged since the
    // pass: DEC-044 decides, not the change set.
    let base = base_with(&["src/a.rs"]);
    let selection = select_no_history(&store, Some(&base));
    assert!(selection.selected.is_empty());
    assert!(
        selection
            .skipped
            .iter()
            .all(|c| matches!(c.reason, Reason::Unchanged { .. }))
    );
}

#[test]
fn all_selects_every_unit_whatever_the_change_set() {
    let tmp = tempfile::tempdir().unwrap();
    let store = store_in(tmp.path());
    let base = base_with(&["README.md"]);
    let selection = select_since(
        &base_projects(),
        &universe(&base_universe()),
        &ignore(),
        &[],
        &store,
        true,
        Some(&base),
    );
    assert_eq!(selection.selected.len(), 3);
    assert!(selection.selected.iter().all(|c| c.reason == Reason::All));
}

#[test]
fn the_test_file_of_a_unit_outside_its_project_folder_is_found_in_its_trace() {
    let mut outside = unit("js:shared/x.check.ts", "apps/web", files(&[]));
    outside.stack = Stack::Js;
    outside.run.target = "../../shared/x.check.ts".to_string();
    assert_eq!(
        phase::select::engine::unit_test_file(&outside).as_deref(),
        Some("shared/x.check.ts")
    );
    let read = [Observation::Read("shared/x.check.ts".to_string())];
    assert!(phase::select::engine::trace_contains_unit(
        &outside, &read, None
    ));
}

// ---------------------------------------------------------------------------
// One look-up per path for all units (T-381)
// ---------------------------------------------------------------------------

#[test]
fn units_that_share_paths_look_each_one_up_once() {
    let (repo_dir, outside_dir, outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let outside = outside_dir.path();
    let abs = |path: &Path| format!("{ABS_PREFIX}{}", path.display());
    let own_file = outside.join("own.cfg");
    let missing = outside.join("missing.cfg");
    fs::write(&own_file, "own\n").unwrap();

    // Twenty units share a file, a folder and a missing path outside git; the
    // first one also reads a file of its own.
    let units: Vec<TestUnit> = (0..20)
        .map(|index| {
            py_unit(
                &format!("python:tests/test_a.py::{index:02}"),
                "",
                "tests/test_a.py",
                Deps::Global,
            )
        })
        .collect();
    let projects = vec![py_project("", units.clone(), &[])];
    let env = env_digest([("MODE", "test")]);
    let uni = FileUniverse::from_git(root).unwrap();
    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    for (index, unit) in units.iter().enumerate() {
        let mut list = vec![
            Observation::Read("tests/test_a.py".to_string()),
            Observation::Read(abs(&outside_file)),
            Observation::Listed(abs(outside)),
            Observation::Absent(abs(&missing)),
        ];
        if index == 0 {
            list.push(Observation::Read(abs(&own_file)));
        }
        let observations = digest_all(list.iter(), &DigestContext::new(root, &uni)).unwrap();
        store.record_traced_result(
            TracedPassInput {
                unit,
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
    }

    // The selected units with the changed paths, after exactly `lookups`.
    let run = |lookups: usize| -> Vec<(String, Vec<String>)> {
        let ctx = DigestContext::new(root, &uni);
        let selection = select_traced_in(
            &projects,
            &ignore(),
            &[],
            &store,
            false,
            TraceContext::new(root, &env),
            &[],
            &[],
            None,
            &ctx,
        )
        .unwrap();
        assert_eq!(ctx.lookups(), lookups);
        assert_eq!(selection.selected.len() + selection.skipped.len(), 20);
        selection
            .selected
            .into_iter()
            .map(|choice| match choice.reason {
                Reason::Changed { paths, more: 0 } => (choice.id, paths),
                other => panic!("{other:?}"),
            })
            .collect()
    };
    // The shared file, the folder, the missing path and the own file.
    assert!(run(4).is_empty());

    // A changed file of one unit selects that unit alone.
    fs::write(&own_file, "own, changed\n").unwrap();
    assert_eq!(run(4), vec![(units[0].id.clone(), vec![abs(&own_file)])]);
    fs::remove_file(&own_file).unwrap();

    // A removed file changes its unit, and the listing changes them all.
    let gone = run(4);
    assert_eq!(gone.len(), 20);
    assert_eq!(gone[0].1, vec![abs(outside), abs(&own_file)]);
    assert_eq!(gone[1].1, vec![abs(outside)]);

    // A new file where a unit looked for one selects every unit.
    fs::write(&own_file, "own\n").unwrap();
    fs::write(&missing, "now here\n").unwrap();
    let new = run(4);
    assert_eq!(new.len(), 20);
    assert!(
        new.iter()
            .all(|(_, paths)| paths == &vec![abs(outside), abs(&missing)]),
        "{new:?}"
    );

    // A changed shared file selects every unit.
    fs::remove_file(&missing).unwrap();
    fs::write(&outside_file, "v2, longer\n").unwrap();
    let shared = run(4);
    assert_eq!(shared.len(), 20);
    assert!(
        shared
            .iter()
            .all(|(_, paths)| paths == &vec![abs(&outside_file)]),
        "{shared:?}"
    );
}
