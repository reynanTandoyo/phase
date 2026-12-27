//! Integration tests for the Rust import graph (`src/select/rust.rs`, T-180).

#[path = "support/select_rust.rs"]
mod support;

use phase::select::rust::RustGraph;
use phase::select::{Deps, StackGraph};
use support::*;

#[test]
fn conservative_ctor_inventory_linkme_and_unparseable_are_global() {
    let cases = [
        ("ctor", "#[ctor]\nfn init() {}\n"),
        ("inventory", "inventory::submit! { 1 }\n"),
        (
            "linkme",
            "#[linkme::distributed_slice]\nstatic S: [u8] = [..];\n",
        ),
        ("unparseable", "pub fn broken( {\n"),
    ];

    for (label, bad_code) in cases {
        let tmp = tempfile::tempdir().unwrap();
        let project = discover_one(
            tmp.path(),
            &[
                (
                    "Cargo.toml",
                    r#"[package]
name = "cons"
version = "0.1.0"
edition = "2024"
"#,
                ),
                ("src/lib.rs", "pub mod a;\npub mod bad;\n"),
                ("src/a.rs", "pub fn ok() -> i32 { 1 }\n"),
                ("src/bad.rs", bad_code),
                (
                    "tests/a_test.rs",
                    "#[test]\nfn t() { assert_eq!(cons::a::ok(), 1); }\n",
                ),
            ],
        );

        assert_eq!(
            find_unit(&project, "rust:cons:test:a_test").deps,
            Deps::Global,
            "expected Deps::Global for conservative rule `{label}`"
        );
    }
}

#[test]
fn two_member_workspace_resolves_cross_crate_deps() {
    let tmp = tempfile::tempdir().unwrap();
    let project = discover_one(
        tmp.path(),
        &[
            (
                "Cargo.toml",
                r#"[workspace]
members = ["crates/core_lib", "crates/app"]
resolver = "2"
"#,
            ),
            (
                "crates/core_lib/Cargo.toml",
                r#"[package]
name = "core_lib"
version = "0.1.0"
edition = "2024"
"#,
            ),
            ("crates/core_lib/build.rs", "fn main() {}\n"),
            (
                "crates/core_lib/src/lib.rs",
                "pub mod used;\npub mod unused;\n",
            ),
            ("crates/core_lib/src/used.rs", "pub fn val() -> i32 { 9 }\n"),
            (
                "crates/core_lib/src/unused.rs",
                "pub fn other() -> i32 { 0 }\n",
            ),
            (
                "crates/app/Cargo.toml",
                r#"[package]
name = "app"
version = "0.1.0"
edition = "2024"

[dependencies]
core_lib = { path = "../core_lib" }
"#,
            ),
            (
                "crates/app/src/lib.rs",
                "pub fn call() -> i32 { core_lib::used::val() }\n",
            ),
            (
                "crates/app/tests/app_test.rs",
                "#[test]\nfn t() { assert_eq!(app::call(), 9); }\n",
            ),
        ],
    );

    assert_eq!(project.dir, "");
    assert!(project.global_files.contains("Cargo.toml"));
    assert!(project.global_files.contains("crates/core_lib/Cargo.toml"));
    assert!(project.global_files.contains("crates/app/Cargo.toml"));

    let app_test = find_unit(&project, "rust:app:test:app_test");
    let deps = expect_files(app_test);
    assert!(deps.contains("crates/app/tests/app_test.rs"));
    assert!(deps.contains("crates/app/src/lib.rs"));
    assert!(deps.contains("crates/core_lib/src/lib.rs"));
    assert!(deps.contains("crates/core_lib/src/used.rs"));
    assert!(deps.contains("crates/core_lib/build.rs"));
    assert!(!deps.contains("crates/core_lib/src/unused.rs"));
}

#[test]
fn crate_in_workspace_that_is_not_a_member_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let universe = write_crate(
        root,
        &[
            (
                "Cargo.toml",
                "[workspace]\nmembers = [\"crates/*\"]\nresolver = \"2\"\n\n\
                 [patch.crates-io]\nv = { path = \"vendor/v\" }\n",
            ),
            ("crates/a/Cargo.toml", &package_manifest("a")),
            (
                "crates/a/src/lib.rs",
                "pub fn f() -> i32 { 1 }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n",
            ),
            ("vendor/v/Cargo.toml", &package_manifest("v")),
            ("vendor/v/src/lib.rs", "#[test]\nfn vendored() {}\n"),
        ],
    );

    // The fixture is real: cargo refuses the vendored manifest on its own.
    let output = std::process::Command::new("cargo")
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .arg("--manifest-path")
        .arg(root.join("vendor/v/Cargo.toml"))
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "cargo metadata should fail for vendor/v"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("believes it's in a workspace when it's not"),
        "unexpected cargo error: {stderr}"
    );

    let projects = RustGraph::default().discover(&universe, root).unwrap();
    assert_eq!(projects.len(), 1, "expected 1 project, got {projects:?}");
    let project = &projects[0];
    assert_eq!(project.dir, "");
    assert!(
        project.units.iter().any(|u| u.id == "rust:a:lib:tests"),
        "units: {:?}",
        project.units.iter().map(|u| &u.id).collect::<Vec<_>>()
    );
    assert!(
        project.units.iter().all(|u| u.run.package != "v"),
        "vendor/v must have no unit: {:?}",
        project.units.iter().map(|u| &u.id).collect::<Vec<_>>()
    );
}

#[test]
fn broken_standalone_manifest_is_still_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    let universe = write_crate(
        tmp.path(),
        &[
            ("Cargo.toml", "[package\nname = \"broken\"\n"),
            ("src/lib.rs", "pub fn f() {}\n"),
        ],
    );
    let err = RustGraph::default()
        .discover(&universe, tmp.path())
        .unwrap_err();
    assert!(
        err.to_string().contains("cargo metadata"),
        "unexpected error: {err}"
    );
    assert_eq!(
        err.hint(),
        Some("add the crate to the workspace's members or exclude, or fix its Cargo.toml")
    );
}

#[test]
fn excluded_crate_without_workspace_is_skipped_while_excluded_workspace_stays() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let universe = write_crate(
        root,
        &[
            (
                "Cargo.toml",
                "[workspace]\nmembers = [\"crates/*\"]\nexclude = [\"vendor/v\", \"tools\"]\nresolver = \"2\"\n",
            ),
            ("crates/a/Cargo.toml", &package_manifest("a")),
            (
                "crates/a/src/lib.rs",
                "pub fn f() -> i32 { 1 }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n",
            ),
            ("vendor/v/Cargo.toml", &package_manifest("v")),
            ("vendor/v/src/lib.rs", "#[test]\nfn vendored() {}\n"),
            (
                "tools/Cargo.toml",
                "[workspace]\nmembers = [\"helper\"]\nresolver = \"2\"\n",
            ),
            ("tools/helper/Cargo.toml", &package_manifest("helper")),
            (
                "tools/helper/src/lib.rs",
                "pub fn help() -> i32 { 2 }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn h() {}\n}\n",
            ),
        ],
    );

    let projects = RustGraph::default().discover(&universe, root).unwrap();
    let dirs: Vec<&str> = projects.iter().map(|p| p.dir.as_str()).collect();
    assert_eq!(dirs, vec!["", "tools"], "unexpected projects: {projects:?}");

    let root_project = &projects[0];
    assert!(
        root_project
            .units
            .iter()
            .any(|u| u.id == "rust:a:lib:tests"),
        "root units: {:?}",
        root_project.units.iter().map(|u| &u.id).collect::<Vec<_>>()
    );

    let tools_project = &projects[1];
    assert!(
        tools_project
            .units
            .iter()
            .any(|u| u.id == "rust:helper:lib:tests"),
        "tools units: {:?}",
        tools_project
            .units
            .iter()
            .map(|u| &u.id)
            .collect::<Vec<_>>()
    );

    assert!(
        projects
            .iter()
            .flat_map(|p| &p.units)
            .all(|u| u.run.package != "v"),
        "excluded vendor/v must have no unit: {projects:?}"
    );
}

#[test]
fn crate_below_excluded_dir_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let universe = write_crate(
        root,
        &[
            (
                "Cargo.toml",
                "[workspace]\nmembers = [\"crates/*\"]\nexclude = [\"vendor\"]\nresolver = \"2\"\n",
            ),
            ("crates/a/Cargo.toml", &package_manifest("a")),
            (
                "crates/a/src/lib.rs",
                "pub fn f() -> i32 { 1 }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n",
            ),
            ("vendor/v/Cargo.toml", &package_manifest("v")),
            ("vendor/v/src/lib.rs", "#[test]\nfn vendored() {}\n"),
        ],
    );

    let projects = RustGraph::default().discover(&universe, root).unwrap();
    assert_eq!(projects.len(), 1, "expected 1 project, got {projects:?}");
    assert_eq!(projects[0].dir, "");
    assert!(
        projects[0].units.iter().all(|u| u.run.package != "v"),
        "crate below excluded dir must have no unit: {:?}",
        projects[0].units.iter().map(|u| &u.id).collect::<Vec<_>>()
    );
}
