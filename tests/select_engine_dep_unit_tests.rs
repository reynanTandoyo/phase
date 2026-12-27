//! Tests for the selection engine of `phase test-changed` (T-178): unit

#[path = "support/select_engine.rs"]
mod support;

use phase::select::engine::Reason;
use phase::select::select;
use support::*;

#[test]
fn every_unit_is_new_without_a_pass_record() {
    let tmp = tempfile::tempdir().unwrap();
    let store = store_in(tmp.path());
    let selection = select(
        &base_projects(),
        &universe(&base_universe()),
        &ignore(),
        &[],
        &store,
        false,
    );
    assert_eq!(
        selection.selected_ids(),
        vec![
            "rust:demo:test:a_tests",
            "rust:demo:test:all_tests",
            "rust:demo:test:b_tests"
        ]
    );
    assert!(selection.skipped.is_empty());
    for choice in &selection.selected {
        assert_eq!(choice.reason, Reason::New { since: None });
        assert_eq!(choice.reason.to_string(), "new");
    }
}

#[test]
fn unchanged_units_are_skipped_with_the_pass_sha() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = base_projects();
    let uni = universe(&base_universe());
    pass_all(&projects, &uni, &mut store, SHA_A);

    let selection = select(&projects, &uni, &ignore(), &[], &store, false);
    assert!(selection.selected.is_empty());
    assert_eq!(selection.skipped.len(), 3);
    for choice in &selection.skipped {
        assert_eq!(
            choice.reason.to_string(),
            "unchanged since it passed at aaaaaaaa"
        );
        assert!(!choice.reason.selects());
    }
}

#[test]
fn a_new_commit_with_equal_content_still_skips() {
    // Content, not history: a pass recorded at another commit counts.
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = base_projects();
    let uni = universe(&base_universe());
    pass_all(&projects, &uni, &mut store, SHA_B);
    assert!(selected(&projects, &uni, &store).is_empty());
}

#[test]
fn one_changed_dep_selects_only_the_units_with_that_dep() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = base_projects();
    let mut map = base_universe();
    pass_all(&projects, &universe(&map), &mut store, SHA_A);

    map.insert("src/a.rs".to_string(), "a2".to_string());
    let selection = select(&projects, &universe(&map), &ignore(), &[], &store, false);
    assert_eq!(
        selection.selected_ids(),
        vec!["rust:demo:test:a_tests", "rust:demo:test:all_tests"]
    );
    assert_eq!(selection.skipped_ids(), vec!["rust:demo:test:b_tests"]);
    let a = selection.get("rust:demo:test:a_tests").unwrap();
    assert_eq!(a.reason.to_string(), "changed: src/a.rs");
}

#[test]
fn a_shared_dep_selects_every_unit_that_lists_it() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = base_projects();
    let mut map = base_universe();
    pass_all(&projects, &universe(&map), &mut store, SHA_A);

    map.insert("src/lib.rs".to_string(), "lib2".to_string());
    assert_eq!(selected(&projects, &universe(&map), &store).len(), 3);
}

#[test]
fn a_global_unit_is_selected_on_any_project_file_change() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = base_projects();
    let mut map = base_universe();
    pass_all(&projects, &universe(&map), &mut store, SHA_A);

    map.insert("src/b.rs".to_string(), "b2".to_string());
    assert_eq!(
        selected(&projects, &universe(&map), &store),
        vec!["rust:demo:test:all_tests", "rust:demo:test:b_tests"]
    );

    // A source file of another stack is an input of every unit (T-192): the
    // exact units cannot know what runs it.
    let mut map = base_universe();
    map.insert("scripts/tool.py".to_string(), "py2".to_string());
    assert_eq!(selected(&projects, &universe(&map), &store).len(), 3);

    // A new source file of the project's own stack that no unit reaches
    // selects only the Global unit.
    let mut map = base_universe();
    map.insert("src/c.rs".to_string(), "c1".to_string());
    assert_eq!(
        selected(&projects, &universe(&map), &store),
        vec!["rust:demo:test:all_tests"]
    );
}

#[test]
fn a_changed_unknown_kind_file_selects_every_unit_of_its_project() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = base_projects();
    let mut map = base_universe();
    pass_all(&projects, &universe(&map), &mut store, SHA_A);

    map.insert("tests/fixtures/data.json".to_string(), "fx2".to_string());
    let selection = select(&projects, &universe(&map), &ignore(), &[], &store, false);
    assert_eq!(selection.selected.len(), 3);
    for choice in &selection.selected {
        assert_eq!(
            choice.reason.to_string(),
            "changed: tests/fixtures/data.json"
        );
    }

    // A new asset counts the same way.
    let mut map = base_universe();
    map.insert("assets/logo.png".to_string(), "png1".to_string());
    assert_eq!(selected(&projects, &universe(&map), &store).len(), 3);
}

#[test]
fn a_changed_global_file_selects_every_unit_of_its_project() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = base_projects();
    let mut map = base_universe();
    pass_all(&projects, &universe(&map), &mut store, SHA_A);

    map.insert("Cargo.lock".to_string(), "l2".to_string());
    assert_eq!(selected(&projects, &universe(&map), &store).len(), 3);
}

#[test]
fn an_ignored_file_selects_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = base_projects();
    let mut map = base_universe();
    pass_all(&projects, &universe(&map), &mut store, SHA_A);

    map.insert("README.md".to_string(), "r2".to_string());
    map.insert("TODO.md".to_string(), "todo2".to_string());
    map.insert(
        "DOSSIER/decisions/DEC-001.yaml".to_string(),
        "d2".to_string(),
    );
    map.insert("docs/new-guide.md".to_string(), "g1".to_string());
    map.remove("DOSSIER/decisions/DEC-001.yaml");
    assert!(selected(&projects, &universe(&map), &store).is_empty());
}

#[test]
fn an_explicit_dep_counts_even_when_it_matches_the_ignore_list() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = vec![project(
        "",
        vec![
            unit("rust:demo:doc", "", files(&["src/lib.rs", "README.md"])),
            unit("rust:demo:test:a_tests", "", files(&["src/a.rs"])),
        ],
        &[],
    )];
    let mut map = base_universe();
    pass_all(&projects, &universe(&map), &mut store, SHA_A);

    map.insert("README.md".to_string(), "r2".to_string());
    assert_eq!(
        selected(&projects, &universe(&map), &store),
        vec!["rust:demo:doc"]
    );
}

#[test]
fn a_change_reverted_to_the_old_content_selects_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = base_projects();
    let mut map = base_universe();
    pass_all(&projects, &universe(&map), &mut store, SHA_A);

    map.insert("src/a.rs".to_string(), "a2".to_string());
    assert!(!selected(&projects, &universe(&map), &store).is_empty());
    map.insert("src/a.rs".to_string(), "a1".to_string());
    assert!(selected(&projects, &universe(&map), &store).is_empty());
}

#[test]
fn a_deleted_dep_selects_the_unit() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = base_projects();
    let mut map = base_universe();
    pass_all(&projects, &universe(&map), &mut store, SHA_A);

    map.remove("src/b.rs");
    let selection = select(&projects, &universe(&map), &ignore(), &[], &store, false);
    assert_eq!(
        selection.selected_ids(),
        vec!["rust:demo:test:all_tests", "rust:demo:test:b_tests"]
    );
    assert_eq!(
        selection.get("rust:demo:test:b_tests").unwrap().reason,
        Reason::Changed {
            paths: vec!["src/b.rs".to_string()],
            more: 0
        }
    );
}

#[test]
fn a_failed_unit_stays_selected_until_it_passes() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = base_projects();
    let uni = universe(&base_universe());
    pass_all(&projects, &uni, &mut store, SHA_A);

    let all = select(&projects, &uni, &ignore(), &[], &store, true);
    let b = all.get("rust:demo:test:b_tests").unwrap();
    store.record_result(b, false, SHA_B, AT);
    assert!(store.get("rust:demo:test:b_tests").is_none());
    assert!(store.is_failed("rust:demo:test:b_tests"));

    for _ in 0..2 {
        let selection = select(&projects, &uni, &ignore(), &[], &store, false);
        assert_eq!(selection.selected_ids(), vec!["rust:demo:test:b_tests"]);
        assert_eq!(selection.selected[0].reason, Reason::Failed);
        assert_eq!(selection.selected[0].reason.to_string(), "failed last run");
    }

    // --all still wins over Reason::Failed.
    let all_again = select(&projects, &uni, &ignore(), &[], &store, true);
    assert_eq!(
        all_again.get("rust:demo:test:b_tests").unwrap().reason,
        Reason::All
    );

    let again = select(&projects, &uni, &ignore(), &[], &store, false);
    store.record_result(&again.selected[0], true, SHA_B, AT);
    assert!(!store.is_failed("rust:demo:test:b_tests"));
    assert!(selected(&projects, &uni, &store).is_empty());
}

#[test]
fn all_selects_every_unit() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = base_projects();
    let uni = universe(&base_universe());
    pass_all(&projects, &uni, &mut store, SHA_A);

    let selection = select(&projects, &uni, &ignore(), &[], &store, true);
    assert_eq!(selection.selected.len(), 3);
    assert!(selection.skipped.is_empty());
    assert!(selection.selected.iter().all(|c| c.reason == Reason::All));
}

#[test]
fn a_different_toolchain_selects_every_unit_of_the_project() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let mut projects = base_projects();
    let uni = universe(&base_universe());
    pass_all(&projects, &uni, &mut store, SHA_A);

    projects[0].toolchain = "rustc 1.90.0 (1159e78c4 2025-09-14)".to_string();
    let selection = select(&projects, &uni, &ignore(), &[], &store, false);
    assert_eq!(selection.selected.len(), 3);
    for choice in &selection.selected {
        assert_eq!(choice.reason, Reason::ToolchainChanged);
        assert_eq!(choice.reason.to_string(), "toolchain changed");
    }
}

#[test]
fn changed_reasons_name_three_paths_and_count_the_rest() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = base_projects();
    let mut map = base_universe();
    pass_all(&projects, &universe(&map), &mut store, SHA_A);

    for path in [
        "src/a.rs",
        "src/b.rs",
        "src/lib.rs",
        "Cargo.toml",
        "Cargo.lock",
    ] {
        map.insert(path.to_string(), format!("{path}-v2"));
    }
    let selection = select(&projects, &universe(&map), &ignore(), &[], &store, false);
    let all = selection.get("rust:demo:test:all_tests").unwrap();
    assert_eq!(
        all.reason.to_string(),
        "changed: Cargo.lock, Cargo.toml, src/a.rs, and 2 more"
    );
    let a = selection.get("rust:demo:test:a_tests").unwrap();
    assert_eq!(
        a.reason.to_string(),
        "changed: Cargo.lock, Cargo.toml, src/a.rs, and 1 more"
    );
}

#[test]
fn order_and_reasons_are_stable() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = base_projects();
    let mut map = base_universe();
    pass_all(&projects, &universe(&map), &mut store, SHA_A);
    map.insert("src/a.rs".to_string(), "a2".to_string());

    let first = select(&projects, &universe(&map), &ignore(), &[], &store, false);
    let mut reversed = projects.clone();
    reversed[0].units.reverse();
    for _ in 0..3 {
        assert_eq!(
            select(&projects, &universe(&map), &ignore(), &[], &store, false),
            first
        );
        assert_eq!(
            select(&reversed, &universe(&map), &ignore(), &[], &store, false),
            first
        );
    }
    let ids: Vec<&str> = first.selected_ids();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    assert_eq!(ids, sorted);
}
