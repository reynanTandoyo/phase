//! Tests for the selection engine of `phase test-changed` (T-178): unit
//! inputs, digests, the pass store and the fixed selection rules, with
//! hand-built projects and a fake file universe, plus the universe built
//! from a real git checkout.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use phase::select::engine::{
    MISSING_SELF_REASON, NoHistoryBase, Reason, TraceContext, changed_paths, select_since,
    select_traced, select_traced_in, traced_inputs,
};
use phase::select::store::{PassRecord, PassStore, STORE_VERSION, TracedPassInput};
use phase::select::trace::{
    ABS_PREFIX, DigestContext, MAX_CONTENT_HASH_BYTES, Observation, digest_all, env_digest,
    env_snapshot, env_snapshot_for,
};
use phase::select::{
    Deps, FileUniverse, Project, RunSpec, Stack, TestUnit, default_ignore, digest, id_path,
    is_ignored, is_source_file, select, unit_inputs,
};

const SHA_A: &str = "aaaaaaaa11111111aaaaaaaa11111111aaaaaaaa";
const SHA_B: &str = "bbbbbbbb22222222bbbbbbbb22222222bbbbbbbb";
const AT: &str = "2026-12-16T20:00:00Z";

fn files(paths: &[&str]) -> Deps {
    Deps::Files(paths.iter().map(|p| (*p).to_string()).collect())
}

fn unit(id: &str, project_dir: &str, deps: Deps) -> TestUnit {
    TestUnit {
        id: id.to_string(),
        stack: Stack::Rust,
        project_dir: project_dir.to_string(),
        run: RunSpec {
            kind: "test".to_string(),
            package: "demo".to_string(),
            target: id.to_string(),
            args: Vec::new(),
        },
        deps,
    }
}

fn project(dir: &str, units: Vec<TestUnit>, global: &[&str]) -> Project {
    Project {
        dir: dir.to_string(),
        stack: Stack::Rust,
        units,
        global_files: global.iter().map(|p| (*p).to_string()).collect(),
        toolchain: "rustc 1.89.0 (29483883e 2025-08-04)".to_string(),
        left_out_targets: Vec::new(),
    }
}

/// The standard fake repository: one Rust project at the root.
fn base_universe() -> BTreeMap<String, String> {
    [
        ("Cargo.toml", "c1"),
        ("Cargo.lock", "l1"),
        ("src/lib.rs", "lib1"),
        ("src/a.rs", "a1"),
        ("src/b.rs", "b1"),
        ("tests/a_tests.rs", "ta1"),
        ("tests/b_tests.rs", "tb1"),
        ("tests/all_tests.rs", "tall1"),
        ("tests/fixtures/data.json", "fx1"),
        ("README.md", "r1"),
        ("TODO.md", "todo1"),
        ("DOSSIER/decisions/DEC-001.yaml", "d1"),
        ("scripts/tool.py", "py1"),
    ]
    .into_iter()
    .map(|(p, b)| (p.to_string(), b.to_string()))
    .collect()
}

fn universe(map: &BTreeMap<String, String>) -> FileUniverse {
    FileUniverse::from_entries(map.clone())
}

fn base_projects() -> Vec<Project> {
    vec![project(
        "",
        vec![
            unit(
                "rust:demo:test:b_tests",
                "",
                files(&["src/lib.rs", "src/b.rs", "tests/b_tests.rs"]),
            ),
            unit(
                "rust:demo:test:a_tests",
                "",
                files(&["src/lib.rs", "src/a.rs", "tests/a_tests.rs"]),
            ),
            unit("rust:demo:test:all_tests", "", Deps::Global),
        ],
        &["Cargo.toml", "Cargo.lock"],
    )]
}

fn ignore() -> Vec<String> {
    default_ignore(&["TODO.md".to_string(), "DOSSIER/".to_string()])
}

fn store_in(dir: &Path) -> PassStore {
    PassStore::empty(dir.join("test-select").join("passes.json"))
}

/// Selects everything and records every unit as passed at `sha`.
fn pass_all(projects: &[Project], universe: &FileUniverse, store: &mut PassStore, sha: &str) {
    let selection = select(projects, universe, &ignore(), &[], store, true);
    for choice in &selection.selected {
        store.record_result(choice, true, sha, AT);
    }
}

fn selected(projects: &[Project], universe: &FileUniverse, store: &PassStore) -> Vec<String> {
    select(projects, universe, &ignore(), &[], store, false)
        .selected
        .iter()
        .map(|c| c.id.clone())
        .collect()
}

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

#[test]
fn units_of_a_separate_project_are_not_touched() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let separate = strings(&["crates/one/", "crates/two"]);
    let projects = vec![
        project(
            "crates/one",
            vec![unit("rust:one:test:t", "crates/one", Deps::Global)],
            &["crates/one/Cargo.toml"],
        ),
        project(
            "crates/two",
            vec![unit("rust:two:test:t", "crates/two", Deps::Global)],
            &["crates/two/Cargo.toml"],
        ),
    ];
    let mut map: BTreeMap<String, String> = [
        ("crates/one/Cargo.toml", "o1"),
        ("crates/one/src/lib.rs", "ol1"),
        ("crates/one/data.bin", "od1"),
        ("crates/two/Cargo.toml", "t1"),
        ("crates/two/src/lib.rs", "tl1"),
        ("crates/onex/data.bin", "x1"),
    ]
    .into_iter()
    .map(|(p, b)| (p.to_string(), b.to_string()))
    .collect();
    pass_all_with(&projects, &universe(&map), &separate, &mut store, SHA_A);

    map.insert("crates/one/data.bin".to_string(), "od2".to_string());
    assert_eq!(
        selected_with(&projects, &universe(&map), &separate, &store),
        vec!["rust:one:test:t"]
    );
    let mut map2 = map.clone();
    map2.insert("crates/one/data.bin".to_string(), "od1".to_string());
    // A sibling directory that only shares a name prefix is outside both
    // folders, so neither project takes it.
    map2.insert("crates/onex/data.bin".to_string(), "x2".to_string());
    assert!(selected_with(&projects, &universe(&map2), &separate, &store).is_empty());
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

fn pass_all_with(
    projects: &[Project],
    universe: &FileUniverse,
    separate: &[String],
    store: &mut PassStore,
    sha: &str,
) {
    let selection = select(projects, universe, &ignore(), separate, store, true);
    for choice in &selection.selected {
        store.record_result(choice, true, sha, AT);
    }
}

fn selected_with(
    projects: &[Project],
    universe: &FileUniverse,
    separate: &[String],
    store: &PassStore,
) -> Vec<String> {
    select(projects, universe, &ignore(), separate, store, false)
        .selected
        .iter()
        .map(|c| c.id.clone())
        .collect()
}

fn dart_project(dir: &str, units: Vec<TestUnit>) -> Project {
    Project {
        dir: dir.to_string(),
        stack: Stack::Dart,
        units,
        global_files: [format!("{dir}/pubspec.yaml")].into_iter().collect(),
        toolchain: "Dart SDK 3.9.0".to_string(),
        left_out_targets: Vec::new(),
    }
}

fn dart_unit(id: &str, dir: &str, deps: Deps) -> TestUnit {
    TestUnit {
        stack: Stack::Dart,
        ..unit(id, dir, deps)
    }
}

/// A Dart package in `app/` that calls Rust code in `native/` through FFI,
/// plus a Rust file outside both.
fn ffi_universe() -> BTreeMap<String, String> {
    [
        ("app/pubspec.yaml", "p1"),
        ("app/lib/main.dart", "m1"),
        ("app/lib/unused.dart", "u1"),
        ("app/test/main_test.dart", "t1"),
        ("native/Cargo.toml", "nc1"),
        ("native/src/lib.rs", "nl1"),
        ("tools/gen.py", "g1"),
    ]
    .into_iter()
    .map(|(p, b)| (p.to_string(), b.to_string()))
    .collect()
}

fn ffi_projects() -> Vec<Project> {
    vec![dart_project(
        "app",
        vec![dart_unit(
            "dart:app:test:main_test",
            "app",
            files(&["app/lib/main.dart", "app/test/main_test.dart"]),
        )],
    )]
}

#[test]
fn a_rust_file_selects_every_unit_of_a_dart_project_in_the_same_repo() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = ffi_projects();
    let mut map = ffi_universe();
    pass_all(&projects, &universe(&map), &mut store, SHA_A);
    assert!(selected(&projects, &universe(&map), &store).is_empty());

    map.insert("native/src/lib.rs".to_string(), "nl2".to_string());
    let selection = select(&projects, &universe(&map), &ignore(), &[], &store, false);
    assert_eq!(selection.selected_ids(), vec!["dart:app:test:main_test"]);
    assert_eq!(
        selection.selected[0].reason.to_string(),
        "changed: native/src/lib.rs"
    );

    // So does a source file of any other stack, and a new one.
    let mut map = ffi_universe();
    map.insert("tools/gen.py".to_string(), "g2".to_string());
    assert_eq!(selected(&projects, &universe(&map), &store).len(), 1);
    let mut map = ffi_universe();
    map.insert("native/src/extra.rs".to_string(), "e1".to_string());
    assert_eq!(selected(&projects, &universe(&map), &store).len(), 1);
}

#[test]
fn a_file_outside_the_project_dir_selects_its_units() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = ffi_projects();
    let mut map = ffi_universe();
    pass_all(&projects, &universe(&map), &mut store, SHA_A);

    // A data file and a Dart file of another package, both outside `app/`.
    map.insert("native/Cargo.toml".to_string(), "nc2".to_string());
    assert_eq!(selected(&projects, &universe(&map), &store).len(), 1);
    let mut map = ffi_universe();
    map.insert("other/lib/x.dart".to_string(), "x1".to_string());
    assert_eq!(selected(&projects, &universe(&map), &store).len(), 1);

    // Ignored files outside the project still select nothing.
    let mut map = ffi_universe();
    map.insert("docs/guide.md".to_string(), "d1".to_string());
    assert!(selected(&projects, &universe(&map), &store).is_empty());

    let inputs = unit_inputs(
        &projects[0],
        &projects[0].units[0],
        &universe(&ffi_universe()),
        &ignore(),
        &[],
    );
    assert!(inputs.contains_key("native/src/lib.rs"));
    assert!(inputs.contains_key("tools/gen.py"));
}

#[test]
fn the_projects_own_unreached_source_file_selects_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let projects = ffi_projects();
    let mut map = ffi_universe();
    pass_all(&projects, &universe(&map), &mut store, SHA_A);

    // `unused.dart` lies in the project and is of its stack: only the graph
    // (Deps) can make it an input, and no unit lists it.
    map.insert("app/lib/unused.dart".to_string(), "u2".to_string());
    map.insert("app/lib/brand_new.dart".to_string(), "b1".to_string());
    assert!(selected(&projects, &universe(&map), &store).is_empty());
    let inputs = unit_inputs(
        &projects[0],
        &projects[0].units[0],
        &universe(&map),
        &ignore(),
        &[],
    );
    assert!(!inputs.contains_key("app/lib/unused.dart"));
    assert!(inputs.contains_key("app/lib/main.dart"));

    // A listed one does select the unit.
    map.insert("app/lib/main.dart".to_string(), "m2".to_string());
    assert_eq!(selected(&projects, &universe(&map), &store).len(), 1);
}

#[test]
fn a_separate_folder_stops_both_directions() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let separate = strings(&["native/"]);
    let mut map = ffi_universe();
    map.insert("native/test/ffi_test.rs".to_string(), "nt1".to_string());
    let projects = vec![
        dart_project(
            "app",
            vec![dart_unit(
                "dart:app:test:main_test",
                "app",
                files(&["app/lib/main.dart", "app/test/main_test.dart"]),
            )],
        ),
        project(
            "native",
            vec![unit(
                "rust:native:test:ffi_test",
                "native",
                files(&["native/src/lib.rs", "native/test/ffi_test.rs"]),
            )],
            &["native/Cargo.toml"],
        ),
    ];
    pass_all_with(&projects, &universe(&map), &separate, &mut store, SHA_A);

    // Outside the folder -> inside: the Dart project ignores the Rust folder.
    let mut changed = map.clone();
    changed.insert("native/src/lib.rs".to_string(), "nl2".to_string());
    changed.insert("native/data.bin".to_string(), "nd1".to_string());
    assert_eq!(
        selected_with(&projects, &universe(&changed), &separate, &store),
        vec!["rust:native:test:ffi_test"]
    );

    // Inside the folder -> outside: the Rust project ignores everything else.
    let mut changed = map.clone();
    changed.insert("tools/gen.py".to_string(), "g2".to_string());
    changed.insert("app/pubspec.yaml".to_string(), "p2".to_string());
    assert_eq!(
        selected_with(&projects, &universe(&changed), &separate, &store),
        vec!["dart:app:test:main_test"]
    );

    // Graph deps and global files always stay, even across the line.
    let crossing = vec![project(
        "native",
        vec![unit(
            "rust:native:test:ffi_test",
            "native",
            files(&["native/src/lib.rs", "shared/schema.json"]),
        )],
        &["native/Cargo.toml", "shared/global.json"],
    )];
    let mut map = ffi_universe();
    map.insert("shared/schema.json".to_string(), "s1".to_string());
    map.insert("shared/global.json".to_string(), "sg1".to_string());
    let mut store = store_in(tmp.path());
    pass_all_with(&crossing, &universe(&map), &separate, &mut store, SHA_A);
    for path in ["shared/schema.json", "shared/global.json"] {
        let mut changed = map.clone();
        changed.insert(path.to_string(), "changed".to_string());
        assert_eq!(
            selected_with(&crossing, &universe(&changed), &separate, &store),
            vec!["rust:native:test:ffi_test"],
            "{path}"
        );
    }
    let mut changed = map.clone();
    changed.insert("tools/gen.py".to_string(), "g2".to_string());
    assert!(selected_with(&crossing, &universe(&changed), &separate, &store).is_empty());
}

#[test]
fn a_separate_folder_does_not_hide_files_for_projects_on_the_same_side() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = store_in(tmp.path());
    let separate = strings(&["native/"]);
    let projects = ffi_projects();
    let mut map = ffi_universe();
    pass_all_with(&projects, &universe(&map), &separate, &mut store, SHA_A);

    // `tools/` and `app/` are both outside `native/`: still inputs.
    map.insert("tools/gen.py".to_string(), "g2".to_string());
    assert_eq!(
        selected_with(&projects, &universe(&map), &separate, &store).len(),
        1
    );
}

#[test]
fn unit_inputs_collect_deps_global_files_and_unknown_kinds() {
    let projects = base_projects();
    let uni = universe(&base_universe());
    let a = &projects[0].units[1];
    let inputs = unit_inputs(&projects[0], a, &uni, &ignore(), &[]);
    let paths: Vec<&str> = inputs.keys().map(String::as_str).collect();
    assert_eq!(
        paths,
        vec![
            "Cargo.lock",
            "Cargo.toml",
            "scripts/tool.py",
            "src/a.rs",
            "src/lib.rs",
            "tests/a_tests.rs",
            "tests/fixtures/data.json"
        ]
    );
    assert_eq!(inputs["src/a.rs"], "a1");

    let global = &projects[0].units[2];
    let inputs = unit_inputs(&projects[0], global, &uni, &ignore(), &[]);
    assert!(inputs.contains_key("scripts/tool.py"));
    assert!(inputs.contains_key("src/b.rs"));
    assert!(!inputs.contains_key("README.md"));
    assert!(!inputs.contains_key("TODO.md"));
    assert!(!inputs.contains_key("DOSSIER/decisions/DEC-001.yaml"));
}

#[test]
fn digest_depends_on_paths_blobs_and_toolchain_only() {
    let inputs: BTreeMap<String, String> = [("a.rs", "1"), ("b.rs", "2")]
        .into_iter()
        .map(|(p, b)| (p.to_string(), b.to_string()))
        .collect();
    let d = digest(&inputs, "rustc 1");
    assert_eq!(d.len(), 64);
    assert!(d.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(d, digest(&inputs.clone(), "rustc 1"));
    assert_ne!(d, digest(&inputs, "rustc 2"));

    let mut other = inputs.clone();
    other.insert("b.rs".to_string(), "3".to_string());
    assert_ne!(d, digest(&other, "rustc 1"));

    let mut renamed = BTreeMap::new();
    renamed.insert("a.rs".to_string(), "1".to_string());
    renamed.insert("c.rs".to_string(), "2".to_string());
    assert_ne!(d, digest(&renamed, "rustc 1"));

    // A path with a space cannot pose as a path plus a blob.
    let mut spaced = BTreeMap::new();
    spaced.insert("a b".to_string(), "c".to_string());
    let mut plain = BTreeMap::new();
    plain.insert("a".to_string(), "b c".to_string());
    assert_ne!(digest(&spaced, ""), digest(&plain, ""));
}

#[test]
fn changed_paths_lists_added_modified_and_removed() {
    let old: BTreeMap<String, String> = [("a", "1"), ("b", "1"), ("c", "1")]
        .into_iter()
        .map(|(p, b)| (p.to_string(), b.to_string()))
        .collect();
    let new: BTreeMap<String, String> = [("a", "1"), ("b", "2"), ("d", "1")]
        .into_iter()
        .map(|(p, b)| (p.to_string(), b.to_string()))
        .collect();
    assert_eq!(changed_paths(&old, &new), vec!["b", "c", "d"]);
    assert!(changed_paths(&old, &old).is_empty());
}

#[test]
fn the_pass_store_round_trips_through_its_file() {
    let tmp = tempfile::tempdir().unwrap();
    let projects = base_projects();
    let uni = universe(&base_universe());
    let mut store = PassStore::load(tmp.path()).unwrap();
    assert!(store.is_empty());
    assert_eq!(
        store.path(),
        tmp.path().join("test-select").join("passes.json")
    );
    pass_all(&projects, &uni, &mut store, SHA_A);
    assert!(store.is_dirty());
    store.save().unwrap();
    assert!(!store.is_dirty());

    let loaded = PassStore::load(tmp.path()).unwrap();
    assert_eq!(loaded.records(), store.records());
    let record = loaded.get("rust:demo:test:a_tests").unwrap();
    assert_eq!(record.sha, SHA_A);
    assert_eq!(record.at, AT);
    assert_eq!(record.inputs["src/a.rs"], "a1");
    assert!(selected(&projects, &uni, &loaded).is_empty());

    let text = fs::read_to_string(store.path()).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["version"], STORE_VERSION);
    assert!(json["units"]["rust:demo:test:a_tests"]["digest"].is_string());
}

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
        r#"{{"version": {STORE_VERSION}, "units": {{"u": {{"digest": "d", "toolchain": "t", "inputs": {{}}, "at": "{AT}", "sha": "{SHA_A}"}}}}}}"#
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

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Phase Test",
            "-c",
            "user.email=phase@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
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

// ---------------------------------------------------------------------------
// Pass store v2 and traced selection (M25, T-199)
// ---------------------------------------------------------------------------

fn py_unit(id: &str, project_dir: &str, test_file: &str, deps: Deps) -> TestUnit {
    TestUnit {
        id: id.to_string(),
        stack: Stack::Python,
        project_dir: project_dir.to_string(),
        run: RunSpec {
            kind: "file".to_string(),
            package: String::new(),
            target: test_file.to_string(),
            args: Vec::new(),
        },
        deps,
    }
}

fn py_project(dir: &str, units: Vec<TestUnit>, global: &[&str]) -> Project {
    Project {
        dir: dir.to_string(),
        stack: Stack::Python,
        units,
        global_files: global.iter().map(|p| (*p).to_string()).collect(),
        toolchain: "Python 3.13.0".to_string(),
        left_out_targets: Vec::new(),
    }
}

fn init_traced_repo() -> (tempfile::TempDir, tempfile::TempDir, std::path::PathBuf) {
    let repo_dir = tempfile::tempdir().unwrap();
    let root = repo_dir.path();
    git(root, &["init", "-q"]);
    git(root, &["config", "core.autocrlf", "false"]);
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("tests")).unwrap();
    fs::create_dir_all(root.join("fixtures")).unwrap();
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("src/used.py"), "X = 1\n").unwrap();
    fs::write(root.join("src/unused.py"), "Y = 1\n").unwrap();
    fs::write(root.join("tests/test_a.py"), "import used\n").unwrap();
    fs::write(root.join("fixtures/a.json"), "{}\n").unwrap();
    fs::write(root.join("docs/data.txt"), "note\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "init"]);

    let outside_dir = tempfile::tempdir().unwrap();
    let outside_file = outside_dir.path().join("external.cfg");
    fs::write(&outside_file, "v1\n").unwrap();

    (repo_dir, outside_dir, outside_file)
}

fn record_traced_py_pass(
    root: &Path,
    outside_file: &Path,
    project: &Project,
    unit: &TestUnit,
    env: &str,
    store: &mut PassStore,
) -> (FileUniverse, String) {
    let uni = FileUniverse::from_git(root).unwrap();
    let abs_outside = format!("{ABS_PREFIX}{}", outside_file.display());
    let obs_list = [
        Observation::Read("tests/test_a.py".to_string()),
        Observation::Read("src/used.py".to_string()),
        Observation::Listed("fixtures".to_string()),
        Observation::Absent("config.local.json".to_string()),
        Observation::Read(abs_outside.clone()),
    ];
    let ctx = DigestContext::new(root, &uni);
    let observations = digest_all(obs_list.iter(), &ctx).unwrap();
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
    (uni, abs_outside)
}

#[test]
fn old_version_stores_load_as_empty_and_select_everything() {
    assert_eq!(STORE_VERSION, 3);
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

#[test]
fn traced_changed_session_variables_select_nothing() {
    let (repo_dir, _outside_dir, outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let unit = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let projects = vec![py_project("", vec![unit.clone()], &[])];

    let snap1 = env_snapshot([
        ("PATH", "/usr/bin"),
        ("MODE", "test"),
        ("CLAUDE_CODE_SESSION_ID", "s1"),
        ("CLAUDECODE", "1"),
        ("AI_AGENT", "claude"),
        ("ORCA_AGENT_SESSION_ID", "o1"),
        ("ANTIGRAVITY_SESSION", "ag1"),
        ("GEMINI_CLI_SESSION_ID", "g1"),
        ("CODEX_SESSION", "c1"),
        ("TODO_AGENT", "a1"),
        ("TODO_SESSION", "ts1"),
        ("DOSSIER_AGENT", "d1"),
        ("SHLVL", "1"),
        ("PWD", "/one"),
        ("OLDPWD", "/zero"),
        ("_", "/bin/a"),
        ("EFC_1", "1"),
        ("CHROME_CRASHPAD_PIPE_NAME", "pipe-1"),
        ("WT_SESSION", "wt-1"),
        ("WT_PROFILE_ID", "prof-1"),
        ("TERM_SESSION_ID", "term-1"),
        ("VSCODE_IPC_HOOK", "/tmp/1"),
        ("SESSIONNAME", "Console"),
        ("FPS_BROWSER_APP_PROFILE_STRING", "IE1"),
    ]);
    let snap2 = env_snapshot([
        ("PATH", "/usr/bin"),
        ("MODE", "test"),
        ("claude_code_session_id", "s2"),
        ("CLAUDECODE", "2"),
        ("ai_agent", "codex"),
        ("ORCA_WORKTREE", "wt-2"),
        ("antigravity_mode", "xhigh"),
        ("GEMINI_CLI", "2"),
        ("codex_thread_id", "c2"),
        ("todo_agent", "a2"),
        ("TODO_SESSION", "ts2"),
        ("dossier_agent", "d2"),
        ("SHLVL", "5"),
        ("PWD", "/two"),
        ("OLDPWD", "/one"),
        ("_", "/bin/b"),
        ("EFC_999", "9"),
        ("chrome_crashpad_pipe_name", "pipe-2"),
        ("wt_session", "wt-2"),
        ("WT_PROFILE_ID", "prof-2"),
        ("TERM_SESSION_ID", "term-2"),
        ("VSCODE_GIT_ASKPASS", "/tmp/2"),
        ("sessionname", "RDP-Tcp#1"),
        ("FPS_BROWSER_USER_PROFILE_STRING", "Default2"),
    ]);

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    store.record_env(&snap1);
    let (uni, _) = record_traced_py_pass(
        root,
        &outside_file,
        &projects[0],
        &unit,
        &snap1.digest,
        &mut store,
    );

    let sel = select_traced(
        &projects,
        &uni,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::with_env(root, &snap2),
        &[],
        &[],
    )
    .unwrap();
    assert!(sel.selected.is_empty(), "{:?}", sel.selected);
    assert_eq!(sel.skipped_ids(), vec!["python:tests/test_a.py"]);
}

#[test]
fn traced_path_and_uppercase_path_are_the_same_on_windows() {
    let (repo_dir, _outside_dir, outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let unit = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let projects = vec![py_project("", vec![unit.clone()], &[])];

    let snap1 = env_snapshot_for([("Path", r"C:\Windows;C:\bin"), ("Mode", "test")], true);
    let snap2 = env_snapshot_for([("PATH", r"C:\Windows;C:\bin"), ("MODE", "test")], true);

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    store.record_env(&snap1);
    let (uni, _) = record_traced_py_pass(
        root,
        &outside_file,
        &projects[0],
        &unit,
        &snap1.digest,
        &mut store,
    );

    let sel = select_traced(
        &projects,
        &uni,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::with_env(root, &snap2),
        &[],
        &[],
    )
    .unwrap();
    assert!(sel.selected.is_empty(), "{:?}", sel.selected);
    assert_eq!(sel.skipped_ids(), vec!["python:tests/test_a.py"]);
}

#[test]
fn traced_changed_env_names_changed_vars_up_to_five_and_counts_others() {
    let (repo_dir, _outside_dir, outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let unit = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let projects = vec![py_project("", vec![unit.clone()], &[])];

    let snap1 = env_snapshot([
        ("PATH", "/bin"),
        ("JAVA_HOME", "/jdk-17"),
        ("VAR_A", "1"),
        ("VAR_B", "1"),
        ("VAR_C", "1"),
        ("VAR_D", "1"),
        ("VAR_E", "1"),
        ("VAR_F", "1"),
        ("VAR_G", "1"),
    ]);
    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    store.record_env(&snap1);
    let (uni, _) = record_traced_py_pass(
        root,
        &outside_file,
        &projects[0],
        &unit,
        &snap1.digest,
        &mut store,
    );

    // Single variable (PATH) changed.
    let snap_path = env_snapshot([
        ("PATH", "/usr/local/bin"),
        ("JAVA_HOME", "/jdk-17"),
        ("VAR_A", "1"),
        ("VAR_B", "1"),
        ("VAR_C", "1"),
        ("VAR_D", "1"),
        ("VAR_E", "1"),
        ("VAR_F", "1"),
        ("VAR_G", "1"),
    ]);
    let sel = select_traced(
        &projects,
        &uni,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::with_env(root, &snap_path),
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(
        sel.selected[0].reason,
        Reason::EnvChanged {
            vars: vec!["PATH".to_string()],
            more: 0,
        }
    );
    assert_eq!(
        sel.selected[0].reason.to_string(),
        "environment changed: PATH"
    );

    // Two variables changed.
    let snap_two = env_snapshot([
        ("PATH", "/usr/local/bin"),
        ("JAVA_HOME", "/jdk-21"),
        ("VAR_A", "1"),
        ("VAR_B", "1"),
        ("VAR_C", "1"),
        ("VAR_D", "1"),
        ("VAR_E", "1"),
        ("VAR_F", "1"),
        ("VAR_G", "1"),
    ]);
    let sel_two = select_traced(
        &projects,
        &uni,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::with_env(root, &snap_two),
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(
        sel_two.selected[0].reason.to_string(),
        "environment changed: JAVA_HOME, PATH"
    );

    // Seven variables changed (modified, removed, added): first 5 named + "and 2 more".
    let snap_many = env_snapshot([
        ("PATH", "/bin"),
        ("JAVA_HOME", "/jdk-17"),
        ("VAR_A", "2"),
        ("VAR_B", "2"),
        ("VAR_C", "2"),
        ("VAR_D", "2"),
        ("VAR_E", "2"),
        ("VAR_F", "2"),
        // VAR_G removed, VAR_H added -> 8? keep VAR_G unchanged so 7 total.
        ("VAR_G", "1"),
        ("VAR_H", "new"),
    ]);
    let sel_many = select_traced(
        &projects,
        &uni,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::with_env(root, &snap_many),
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(
        sel_many.selected[0].reason,
        Reason::EnvChanged {
            vars: vec![
                "VAR_A".to_string(),
                "VAR_B".to_string(),
                "VAR_C".to_string(),
                "VAR_D".to_string(),
                "VAR_E".to_string(),
            ],
            more: 2,
        }
    );
    assert_eq!(
        sel_many.selected[0].reason.to_string(),
        "environment changed: VAR_A, VAR_B, VAR_C, VAR_D, VAR_E, and 2 more"
    );
}

#[test]
fn pass_store_keeps_env_hashes_once_per_digest_drops_unused_and_never_stores_values() {
    let (repo_dir, _outside_dir, outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let unit_a = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let unit_b = py_unit(
        "python:tests/test_b.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let project = py_project("", vec![unit_a.clone(), unit_b.clone()], &[]);

    let secret_val = "top-secret-api-token-never-save-me";
    let snap1 = env_snapshot([("PATH", "/custom/bin"), ("SECRET_KEY", secret_val)]);
    let snap2 = env_snapshot([("PATH", "/other/bin"), ("SECRET_KEY", secret_val)]);

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = PassStore::load(store_dir.path()).unwrap();
    store.record_env(&snap1);
    record_traced_py_pass(
        root,
        &outside_file,
        &project,
        &unit_a,
        &snap1.digest,
        &mut store,
    );
    record_traced_py_pass(
        root,
        &outside_file,
        &project,
        &unit_b,
        &snap1.digest,
        &mut store,
    );
    store.save().unwrap();

    // Stored once for the shared digest, and raw values never appear on disk.
    let raw = fs::read_to_string(store.path()).unwrap();
    assert!(raw.contains("SECRET_KEY"), "{raw}");
    assert!(
        !raw.contains(secret_val),
        "raw env value leaked into store: {raw}"
    );
    assert!(
        !raw.contains("/custom/bin"),
        "raw PATH leaked into store: {raw}"
    );

    let loaded = PassStore::load(store_dir.path()).unwrap();
    assert_eq!(loaded.envs().len(), 1);
    assert_eq!(loaded.env(&snap1.digest), Some(&snap1.vars));

    // One unit moves to snap2: both digests stay because unit_a still uses snap1.
    let mut store = loaded;
    store.record_env(&snap2);
    record_traced_py_pass(
        root,
        &outside_file,
        &project,
        &unit_b,
        &snap2.digest,
        &mut store,
    );
    store.save().unwrap();
    let loaded = PassStore::load(store_dir.path()).unwrap();
    assert_eq!(loaded.envs().len(), 2);

    // unit_a fails: snap1 is no longer used by any record and is dropped.
    let mut store = loaded;
    store.record_fail(&unit_a.id);
    store.save().unwrap();
    let loaded = PassStore::load(store_dir.path()).unwrap();
    assert_eq!(loaded.envs().len(), 1);
    assert!(loaded.env(&snap1.digest).is_none());
    assert_eq!(loaded.env(&snap2.digest), Some(&snap2.vars));
}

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
  "version": {STORE_VERSION},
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

fn bump_mtime(path: &Path, secs: u64) {
    let mtime = fs::metadata(path).unwrap().modified().unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(mtime + Duration::from_secs(secs))
        .unwrap();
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
