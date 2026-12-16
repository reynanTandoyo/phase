//! Tests for the selection engine of `phase test-changed` (T-178): unit
//! inputs, digests, the pass store and the fixed selection rules, with
//! hand-built projects and a fake file universe, plus the universe built
//! from a real git checkout.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;

use phase::select::engine::{Reason, changed_paths};
use phase::select::store::{PassRecord, PassStore, STORE_VERSION};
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
        assert_eq!(choice.reason, Reason::New);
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
