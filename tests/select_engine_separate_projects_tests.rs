//! Tests for the selection engine of `phase test-changed` (T-178): unit

#[path = "support/select_engine.rs"]
mod support;

use phase::select::engine::changed_paths;
use phase::select::store::{PassStore, STORE_VERSION};
use phase::select::{Deps, FileUniverse, Project, Stack, TestUnit, digest, select, unit_inputs};
use std::collections::BTreeMap;
use std::fs;
use support::*;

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
        workspace_features: Default::default(),
        workspace_features_unknown: None,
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
