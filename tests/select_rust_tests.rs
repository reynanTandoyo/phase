//! Integration tests for the Rust import graph (`src/select/rust.rs`, T-180).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use phase::select::rust::{RustGraph, metadata_args};
use phase::select::{Deps, FileUniverse, Project, Stack, StackGraph, TestUnit};

/// Writes `(rel_path, content)` files under `root` and returns a `FileUniverse`
/// containing every written file.
fn write_crate(root: &Path, files: &[(&str, &str)]) -> FileUniverse {
    let mut entries = Vec::with_capacity(files.len());
    for (rel, content) in files {
        let full = root.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&full, content).unwrap();
        entries.push(((*rel).to_string(), format!("blob:{rel}")));
    }
    FileUniverse::from_entries(entries)
}

fn discover_one(root: &Path, files: &[(&str, &str)]) -> Project {
    let universe = write_crate(root, files);
    let projects = RustGraph::default().discover(&universe, root).unwrap();
    assert_eq!(projects.len(), 1, "expected 1 project, got {projects:?}");
    projects.into_iter().next().unwrap()
}

fn find_unit<'a>(project: &'a Project, id: &str) -> &'a TestUnit {
    project
        .units
        .iter()
        .find(|u| u.id == id)
        .unwrap_or_else(|| {
            let ids: Vec<&str> = project.units.iter().map(|u| u.id.as_str()).collect();
            panic!("unit {id:?} not found; available: {ids:?}");
        })
}

fn expect_files(unit: &TestUnit) -> &BTreeSet<String> {
    match &unit.deps {
        Deps::Files(files) => files,
        Deps::Global => panic!("expected Deps::Files for {}, got Deps::Global", unit.id),
    }
}

#[test]
fn test_using_module_depends_on_transitive_refs_not_siblings() {
    let tmp = tempfile::tempdir().unwrap();
    let project = discover_one(
        tmp.path(),
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "mycrate"
version = "0.1.0"
edition = "2024"
"#,
            ),
            ("rust-toolchain.toml", "[toolchain]\nchannel = \"stable\"\n"),
            (".cargo/config.toml", "[build]\n"),
            ("build.rs", "fn main() {}\n"),
            ("src/lib.rs", "pub mod a;\npub mod b;\npub mod c;\n"),
            (
                "src/a.rs",
                r#"pub fn run() -> i32 {
    // Comment mentioning crate::b::unused() should be ignored.
    let _s = "string mentioning crate::b::unused() should be ignored";
    crate::c::val()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_unit() {
        assert_eq!(run(), 42);
    }
}
"#,
            ),
            ("src/b.rs", "pub fn unused() -> i32 { 0 }\n"),
            ("src/c.rs", "pub fn val() -> i32 { 42 }\n"),
            (
                "tests/a_test.rs",
                "#[test]\nfn uses_a() { assert_eq!(mycrate::a::run(), 42); }\n",
            ),
            (
                "tests/b_test.rs",
                "use mycrate::b;\n#[test]\nfn uses_b() { assert_eq!(b::unused(), 0); }\n",
            ),
        ],
    );

    assert_eq!(project.stack, Stack::Rust);
    assert_eq!(project.dir, "");
    assert!(
        project.toolchain.starts_with("rustc "),
        "unexpected toolchain: {}",
        project.toolchain
    );
    assert!(project.global_files.contains("Cargo.toml"));
    assert!(project.global_files.contains("rust-toolchain.toml"));
    assert!(project.global_files.contains(".cargo/config.toml"));

    // Integration test using mycrate::a depends on a.rs, c.rs, lib.rs, build.rs, not b.rs.
    let a_test = find_unit(&project, "rust:mycrate:test:a_test");
    assert_eq!(a_test.run.kind, "test");
    assert_eq!(a_test.run.package, "mycrate");
    assert_eq!(a_test.run.target, "a_test");
    let a_deps = expect_files(a_test);
    assert!(a_deps.contains("tests/a_test.rs"));
    assert!(a_deps.contains("src/lib.rs"));
    assert!(a_deps.contains("src/a.rs"));
    assert!(a_deps.contains("src/c.rs"));
    assert!(a_deps.contains("build.rs"));
    assert!(!a_deps.contains("src/b.rs"));

    // Integration test using mycrate::b does not depend on a.rs or c.rs.
    let b_test = find_unit(&project, "rust:mycrate:test:b_test");
    let b_deps = expect_files(b_test);
    assert!(b_deps.contains("tests/b_test.rs"));
    assert!(b_deps.contains("src/lib.rs"));
    assert!(b_deps.contains("src/b.rs"));
    assert!(b_deps.contains("build.rs"));
    assert!(!b_deps.contains("src/a.rs"));
    assert!(!b_deps.contains("src/c.rs"));

    // Lib unit test for a::tests depends on a.rs, c.rs, lib.rs, build.rs, not b.rs.
    let lib_a = find_unit(&project, "rust:mycrate:lib:a::tests");
    assert_eq!(lib_a.run.kind, "lib");
    assert_eq!(lib_a.run.target, "a::tests");
    let lib_a_deps = expect_files(lib_a);
    assert!(lib_a_deps.contains("src/a.rs"));
    assert!(lib_a_deps.contains("src/c.rs"));
    assert!(lib_a_deps.contains("src/lib.rs"));
    assert!(!lib_a_deps.contains("src/b.rs"));

    // Doc test unit exists and covers the lib module files.
    let doc = find_unit(&project, "rust:mycrate:doc");
    assert_eq!(doc.run.kind, "doc");
    let doc_deps = expect_files(doc);
    assert!(doc_deps.contains("src/lib.rs"));
    assert!(doc_deps.contains("src/a.rs"));
    assert!(doc_deps.contains("src/b.rs"));
}

#[test]
fn super_and_self_paths_resolve_to_exact_modules() {
    let tmp = tempfile::tempdir().unwrap();
    let project = discover_one(
        tmp.path(),
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "paths"
version = "0.1.0"
edition = "2024"
"#,
            ),
            (
                "src/lib.rs",
                "pub mod outer;\npub mod sibling;\npub mod unused;\n",
            ),
            (
                "src/outer/mod.rs",
                "pub mod child1;\npub mod child2;\npub fn entry() -> i32 { self::child1::f() }\n",
            ),
            (
                "src/outer/child1.rs",
                "pub fn f() -> i32 { super::child2::g() + super::super::sibling::h() }\n",
            ),
            ("src/outer/child2.rs", "pub fn g() -> i32 { 1 }\n"),
            ("src/sibling.rs", "pub fn h() -> i32 { 2 }\n"),
            ("src/unused.rs", "pub fn nope() -> i32 { 3 }\n"),
            (
                "tests/outer_test.rs",
                "#[test]\nfn t() { assert_eq!(paths::outer::entry(), 3); }\n",
            ),
        ],
    );

    let unit = find_unit(&project, "rust:paths:test:outer_test");
    let deps = expect_files(unit);
    assert!(deps.contains("tests/outer_test.rs"));
    assert!(deps.contains("src/lib.rs"));
    assert!(deps.contains("src/outer/mod.rs"));
    assert!(deps.contains("src/outer/child1.rs"));
    assert!(deps.contains("src/outer/child2.rs"));
    assert!(deps.contains("src/sibling.rs"));
    assert!(!deps.contains("src/unused.rs"));
}

#[test]
fn path_attribute_resolves_custom_module_file() {
    let tmp = tempfile::tempdir().unwrap();
    let project = discover_one(
        tmp.path(),
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "pathattr"
version = "0.1.0"
edition = "2024"
"#,
            ),
            (
                "src/lib.rs",
                "#[path = \"custom/special.rs\"]\npub mod a;\npub mod b;\n",
            ),
            ("src/custom/special.rs", "pub fn answer() -> i32 { 7 }\n"),
            ("src/b.rs", "pub fn other() -> i32 { 8 }\n"),
            (
                "tests/a_test.rs",
                "#[test]\nfn t() { assert_eq!(pathattr::a::answer(), 7); }\n",
            ),
        ],
    );

    let unit = find_unit(&project, "rust:pathattr:test:a_test");
    let deps = expect_files(unit);
    assert!(deps.contains("src/custom/special.rs"));
    assert!(deps.contains("src/lib.rs"));
    assert!(!deps.contains("src/b.rs"));
}

#[test]
fn include_str_and_include_bytes_add_literal_files() {
    let tmp = tempfile::tempdir().unwrap();
    let project = discover_one(
        tmp.path(),
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "inc"
version = "0.1.0"
edition = "2024"
"#,
            ),
            ("src/lib.rs", "pub mod a;\npub mod b;\n"),
            (
                "src/a.rs",
                r#"pub const TEXT: &str = include_str!("../fixtures/hello.txt");
pub const RAW: &[u8] = include_bytes!("../fixtures/raw.bin");
"#,
            ),
            ("src/b.rs", "pub fn plain() -> i32 { 1 }\n"),
            ("fixtures/hello.txt", "hello\n"),
            ("fixtures/raw.bin", "0102"),
            (
                "tests/a_test.rs",
                "#[test]\nfn t() { assert!(!inc::a::TEXT.is_empty()); }\n",
            ),
            (
                "tests/b_test.rs",
                "#[test]\nfn t() { assert_eq!(inc::b::plain(), 1); }\n",
            ),
        ],
    );

    let a_deps = expect_files(find_unit(&project, "rust:inc:test:a_test"));
    assert!(a_deps.contains("fixtures/hello.txt"));
    assert!(a_deps.contains("fixtures/raw.bin"));
    assert!(!a_deps.contains("src/b.rs"));

    let b_deps = expect_files(find_unit(&project, "rust:inc:test:b_test"));
    assert!(!b_deps.contains("fixtures/hello.txt"));
    assert!(!b_deps.contains("fixtures/raw.bin"));
}

#[test]
fn conservative_inherent_impl_of_foreign_type_is_crate_wide() {
    let tmp = tempfile::tempdir().unwrap();
    let project = discover_one(
        tmp.path(),
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "impls"
version = "0.1.0"
edition = "2024"
"#,
            ),
            (
                "src/lib.rs",
                "pub mod types;\npub mod extra;\npub mod local;\n",
            ),
            ("src/types.rs", "pub struct Thing;\n"),
            (
                "src/extra.rs",
                "use crate::types::Thing;\nimpl Thing { pub fn hi(&self) {} }\n",
            ),
            (
                "src/local.rs",
                "pub struct Local;\nimpl Local { pub fn ok(&self) {} }\n",
            ),
            (
                "tests/types_test.rs",
                "#[test]\nfn t() { let t = impls::types::Thing; t.hi(); }\n",
            ),
        ],
    );

    let deps = expect_files(find_unit(&project, "rust:impls:test:types_test"));
    assert!(deps.contains("src/types.rs"));
    assert!(deps.contains("src/extra.rs"));
    assert!(!deps.contains("src/local.rs"));
}

#[test]
fn conservative_foreign_trait_impl_is_crate_wide() {
    let tmp = tempfile::tempdir().unwrap();
    let project = discover_one(
        tmp.path(),
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "traitimpl"
version = "0.1.0"
edition = "2024"
"#,
            ),
            (
                "src/lib.rs",
                "pub mod traits;\npub mod types;\npub mod bridge;\npub mod unused;\n",
            ),
            ("src/traits.rs", "pub trait Greet { fn greet(&self); }\n"),
            ("src/types.rs", "pub struct Person;\n"),
            (
                "src/bridge.rs",
                "use crate::traits::Greet;\nuse crate::types::Person;\nimpl Greet for Person { fn greet(&self) {} }\n",
            ),
            ("src/unused.rs", "pub fn noop() {}\n"),
            (
                "tests/t.rs",
                "use traitimpl::traits::Greet;\n#[test]\nfn t() { traitimpl::types::Person.greet(); }\n",
            ),
        ],
    );

    let deps = expect_files(find_unit(&project, "rust:traitimpl:test:t"));
    assert!(deps.contains("src/bridge.rs"));
    assert!(!deps.contains("src/unused.rs"));
}

#[test]
fn conservative_macro_export_and_macro_rules_are_crate_wide() {
    let tmp = tempfile::tempdir().unwrap();
    let project = discover_one(
        tmp.path(),
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "macs"
version = "0.1.0"
edition = "2024"
"#,
            ),
            (
                "src/lib.rs",
                "pub mod a;\npub mod macros;\npub mod unused;\n",
            ),
            ("src/a.rs", "pub fn one() -> i32 { 1 }\n"),
            (
                "src/macros.rs",
                "#[macro_export]\nmacro_rules! ping { () => { 1 }; }\n",
            ),
            ("src/unused.rs", "pub fn two() -> i32 { 2 }\n"),
            (
                "tests/a_test.rs",
                "#[test]\nfn t() { assert_eq!(macs::a::one(), 1); }\n",
            ),
        ],
    );

    let deps = expect_files(find_unit(&project, "rust:macs:test:a_test"));
    assert!(deps.contains("src/macros.rs"));
    assert!(deps.contains("src/a.rs"));
    assert!(!deps.contains("src/unused.rs"));
}

#[test]
fn conservative_non_literal_include_is_global() {
    let tmp = tempfile::tempdir().unwrap();
    let project = discover_one(
        tmp.path(),
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "dyninc"
version = "0.1.0"
edition = "2024"
"#,
            ),
            ("src/lib.rs", "pub mod a;\n"),
            ("src/a.rs", "pub fn ok() -> i32 { 1 }\n"),
            (
                "tests/dyn_test.rs",
                "include!(concat!(env!(\"OUT_DIR\"), \"/gen.rs\"));\n#[test]\nfn t() {}\n",
            ),
            (
                "tests/clean_test.rs",
                "#[test]\nfn t() { assert_eq!(dyninc::a::ok(), 1); }\n",
            ),
        ],
    );

    assert_eq!(
        find_unit(&project, "rust:dyninc:test:dyn_test").deps,
        Deps::Global
    );
    let clean_deps = expect_files(find_unit(&project, "rust:dyninc:test:clean_test"));
    assert!(clean_deps.contains("src/a.rs"));
}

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
fn binary_running_tests_depend_on_bin_closure() {
    let tmp = tempfile::tempdir().unwrap();
    let project = discover_one(
        tmp.path(),
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "mycli"
version = "0.1.0"
edition = "2024"
"#,
            ),
            ("src/lib.rs", "pub mod a;\npub mod b;\n"),
            ("src/a.rs", "pub fn greet() -> &'static str { \"hi\" }\n"),
            ("src/b.rs", "pub fn unused() {}\n"),
            (
                "src/cli.rs",
                "pub fn run() { let _ = mycli::a::greet(); }\n",
            ),
            (
                "src/main.rs",
                r#"mod cli;
fn main() { cli::run(); }
#[cfg(test)]
mod tests {
    #[test]
    fn bin_unit() { crate::cli::run(); }
}
"#,
            ),
            (
                "tests/exe_env_test.rs",
                "#[test]\nfn runs_exe() { let _ = env!(\"CARGO_BIN_EXE_mycli\"); }\n",
            ),
            (
                "tests/cargo_bin_test.rs",
                "#[test]\nfn runs_cmd() { let _ = assert_cmd::Command::cargo_bin(\"mycli\"); }\n",
            ),
        ],
    );

    // Bin target with tests is emitted as `rust:mycli:bin:mycli`.
    let bin_unit = find_unit(&project, "rust:mycli:bin:mycli");
    assert_eq!(bin_unit.run.kind, "bin");
    let bin_deps = expect_files(bin_unit);
    assert!(bin_deps.contains("src/main.rs"));
    assert!(bin_deps.contains("src/cli.rs"));
    assert!(bin_deps.contains("src/a.rs"));
    assert!(bin_deps.contains("src/lib.rs"));
    assert!(!bin_deps.contains("src/b.rs"));

    for id in [
        "rust:mycli:test:exe_env_test",
        "rust:mycli:test:cargo_bin_test",
    ] {
        let deps = expect_files(find_unit(&project, id));
        assert!(deps.contains("src/main.rs"), "{id} missing src/main.rs");
        assert!(deps.contains("src/cli.rs"), "{id} missing src/cli.rs");
        assert!(deps.contains("src/a.rs"), "{id} missing src/a.rs");
        assert!(deps.contains("src/lib.rs"), "{id} missing src/lib.rs");
        assert!(!deps.contains("src/b.rs"), "{id} unexpectedly has src/b.rs");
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

fn package_manifest(name: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n")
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

// ------------------------------------- [test_select] rust_args (T-327)

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(ToString::to_string).collect()
}

#[test]
fn metadata_gets_only_the_options_it_accepts() {
    assert_eq!(
        metadata_args(&strings(&[
            "--release",
            "--features",
            "a,b",
            "-j",
            "2",
            "-F",
            "c",
            "-Fd",
            "--features=e",
            "--all-features",
            "--profile=ci",
            "--no-default-features",
            "--locked",
            "--offline",
            "--frozen",
        ])),
        strings(&[
            "--features",
            "a,b",
            "-F",
            "c",
            "-Fd",
            "--features=e",
            "--all-features",
            "--no-default-features",
            "--locked",
            "--offline",
            "--frozen",
        ])
    );
    assert!(metadata_args(&[]).is_empty());
}

#[test]
fn rust_args_are_part_of_the_toolchain_line_only_when_set() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let universe = write_crate(
        root,
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\nx = []\n",
            ),
            (
                "src/lib.rs",
                "#[cfg(feature = \"x\")]\npub mod extra;\n\n#[cfg(all(test, feature = \"x\"))]\nmod tests {\n    #[test]\n    fn t() { assert_eq!(crate::extra::two(), 2); }\n}\n",
            ),
            ("src/extra.rs", "pub fn two() -> i32 { 2 }\n"),
        ],
    );
    let toolchain = |args: &[&str]| {
        let projects = RustGraph::new(strings(args))
            .discover(&universe, root)
            .unwrap();
        let unit = find_unit(&projects[0], "rust:demo:lib:tests");
        assert!(expect_files(unit).contains("src/extra.rs"));
        projects[0].toolchain.clone()
    };

    let output = std::process::Command::new("rustc")
        .arg("-V")
        .output()
        .unwrap();
    let rustc = String::from_utf8(output.stdout).unwrap().trim().to_string();
    assert_eq!(toolchain(&[]), rustc);
    assert_eq!(
        toolchain(&["--all-features"]),
        format!("{rustc} rust_args [\"--all-features\"]")
    );
    // `--offline` is also phase's own first try; cargo refuses it twice.
    let offline = toolchain(&["--features", "x", "--offline"]);
    assert!(offline.contains("--features"), "{offline}");
}

// ------------------------------------------------- the rest unit (T-352)

fn lib_ids(project: &Project) -> Vec<&str> {
    project
        .units
        .iter()
        .filter(|unit| unit.run.kind == "lib")
        .map(|unit| unit.id.as_str())
        .collect()
}

#[test]
fn every_library_has_a_rest_unit_that_depends_on_the_whole_project() {
    let tmp = tempfile::tempdir().unwrap();
    let project = discover_one(
        tmp.path(),
        &[
            ("Cargo.toml", &package_manifest("demo")),
            (
                "src/lib.rs",
                "macro_rules! declare {\n    ($name:ident) => {\n        mod $name;\n    };\n}\ndeclare!(report);\n",
            ),
            (
                "src/report.rs",
                "#[cfg(test)]\nmod tests {\n    #[test]\n    fn it_works() {}\n}\n",
            ),
        ],
    );
    assert_eq!(lib_ids(&project), ["rust:demo:lib"]);
    let rest = find_unit(&project, "rust:demo:lib");
    assert_eq!(rest.run.target, "");
    assert_eq!(rest.deps, Deps::Global);
}

#[test]
fn top_level_tests_of_the_crate_root_give_no_second_rest_unit() {
    let tmp = tempfile::tempdir().unwrap();
    let project = discover_one(
        tmp.path(),
        &[
            ("Cargo.toml", &package_manifest("demo")),
            ("src/lib.rs", "mod a;\n\n#[test]\nfn top() {}\n"),
            (
                "src/a.rs",
                "#[test]\nfn plain() {}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n",
            ),
        ],
    );
    assert_eq!(
        lib_ids(&project),
        ["rust:demo:lib", "rust:demo:lib:a::tests"]
    );
}

#[test]
fn a_library_with_test_false_has_no_lib_unit() {
    let tmp = tempfile::tempdir().unwrap();
    let manifest = format!("{}\n[lib]\ntest = false\n", package_manifest("demo"));
    let project = discover_one(
        tmp.path(),
        &[
            ("Cargo.toml", &manifest),
            (
                "src/lib.rs",
                "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n",
            ),
            ("tests/it.rs", "#[test]\nfn it() {}\n"),
        ],
    );
    assert!(lib_ids(&project).is_empty(), "{:?}", project.units);
    find_unit(&project, "rust:demo:test:it");
}

// ----------------- bins, examples, benches and required-features (T-353)

fn unit_ids(project: &Project) -> Vec<&str> {
    project.units.iter().map(|unit| unit.id.as_str()).collect()
}

#[test]
fn bins_with_macro_hidden_or_no_tests_get_units_unless_test_is_false() {
    let tmp = tempfile::tempdir().unwrap();
    let project = discover_one(
        tmp.path(),
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "demo"
version = "0.1.0"
edition = "2024"
autobins = false

[[bin]]
name = "hidden"
path = "src/bin/hidden.rs"

[[bin]]
name = "plain"
path = "src/bin/plain.rs"

[[bin]]
name = "notest"
path = "src/bin/notest.rs"
test = false
"#,
            ),
            ("src/lib.rs", "pub mod used;\npub mod unused;\n"),
            ("src/used.rs", "pub fn val() -> i32 { 1 }\n"),
            ("src/unused.rs", "pub fn other() -> i32 { 2 }\n"),
            (
                "src/bin/hidden.rs",
                "macro_rules! declare {\n    ($name:ident) => {\n        mod $name;\n    };\n}\ndeclare!(checks);\nfn main() { let _ = demo::used::val(); }\n",
            ),
            (
                "src/bin/checks.rs",
                "#[cfg(test)]\nmod tests {\n    #[test]\n    fn hidden_test() {}\n}\n",
            ),
            ("src/bin/plain.rs", "fn main() {}\n"),
            (
                "src/bin/notest.rs",
                "fn main() {}\n#[test]\nfn skipped() {}\n",
            ),
        ],
    );

    let hidden = find_unit(&project, "rust:demo:bin:hidden");
    assert_eq!(hidden.run.kind, "bin");
    assert_eq!(hidden.run.target, "hidden");
    let hidden_deps = expect_files(hidden);
    assert!(hidden_deps.contains("src/bin/hidden.rs"));
    assert!(hidden_deps.contains("src/lib.rs"));
    assert!(hidden_deps.contains("src/used.rs"));
    assert!(!hidden_deps.contains("src/unused.rs"));

    let plain = find_unit(&project, "rust:demo:bin:plain");
    assert_eq!(plain.run.kind, "bin");
    assert_eq!(plain.run.target, "plain");
    let plain_deps = expect_files(plain);
    assert!(plain_deps.contains("src/bin/plain.rs"));
    assert!(!plain_deps.contains("src/unused.rs"));

    assert!(
        !unit_ids(&project).contains(&"rust:demo:bin:notest"),
        "bin with test = false must get no unit: {:?}",
        unit_ids(&project)
    );
    assert!(
        !unit_ids(&project).contains(&"rust:demo:bin:checks"),
        "helper module must not be a bin: {:?}",
        unit_ids(&project)
    );
}

#[test]
fn examples_and_benches_get_units_only_when_test_is_true() {
    let tmp = tempfile::tempdir().unwrap();
    let project = discover_one(
        tmp.path(),
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "demo"
version = "0.1.0"
edition = "2024"

[[bin]]
name = "tool"
path = "src/bin/tool.rs"
test = false

[[example]]
name = "checked"
test = true

[[bench]]
name = "perf"
test = true
"#,
            ),
            ("src/lib.rs", "pub mod used;\npub mod unused;\n"),
            ("src/used.rs", "pub fn val() -> i32 { 1 }\n"),
            ("src/unused.rs", "pub fn other() -> i32 { 2 }\n"),
            (
                "src/bin/tool.rs",
                "fn main() { let _ = demo::used::val(); }\n",
            ),
            (
                "examples/checked.rs",
                "fn main() { let _ = demo::used::val(); }\n#[test]\nfn ex_ok() {}\n",
            ),
            ("examples/plain.rs", "fn main() {}\n"),
            (
                "benches/perf.rs",
                "#[test]\nfn bench_ok() {\n    let _ = env!(\"CARGO_BIN_EXE_tool\");\n    assert_eq!(demo::used::val(), 1);\n}\n",
            ),
            ("benches/plain.rs", "#[test]\nfn never() {}\n"),
        ],
    );

    let ids = unit_ids(&project);
    assert!(ids.contains(&"rust:demo:example:checked"), "{ids:?}");
    assert!(!ids.contains(&"rust:demo:example:plain"), "{ids:?}");
    assert!(ids.contains(&"rust:demo:bench:perf"), "{ids:?}");
    assert!(!ids.contains(&"rust:demo:bench:plain"), "{ids:?}");

    let ex = find_unit(&project, "rust:demo:example:checked");
    assert_eq!(ex.run.kind, "example");
    assert_eq!(ex.run.target, "checked");
    let ex_deps = expect_files(ex);
    assert!(ex_deps.contains("examples/checked.rs"));
    assert!(ex_deps.contains("src/lib.rs"));
    assert!(ex_deps.contains("src/used.rs"));
    assert!(!ex_deps.contains("src/unused.rs"));

    let bench = find_unit(&project, "rust:demo:bench:perf");
    assert_eq!(bench.run.kind, "bench");
    assert_eq!(bench.run.target, "perf");
    let bench_deps = expect_files(bench);
    assert!(bench_deps.contains("benches/perf.rs"));
    assert!(bench_deps.contains("src/lib.rs"));
    assert!(bench_deps.contains("src/used.rs"));
    assert!(bench_deps.contains("src/bin/tool.rs"));
    assert!(!bench_deps.contains("src/unused.rs"));
}

#[test]
fn targets_whose_required_features_are_not_enabled_get_no_unit() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let universe = write_crate(
        root,
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "gated"
version = "0.1.0"
edition = "2024"

[features]
default = ["base"]
base = ["inner"]
inner = []
extra = []

[[bin]]
name = "needs_inner"
path = "src/bin/needs_inner.rs"
required-features = ["inner"]

[[bin]]
name = "needs_extra"
path = "src/bin/needs_extra.rs"
required-features = ["extra"]

[[bin]]
name = "needs_both"
path = "src/bin/needs_both.rs"
required-features = ["inner", "extra"]

[[test]]
name = "it_extra"
required-features = ["extra"]

[[example]]
name = "ex_extra"
test = true
required-features = ["extra"]

[[bench]]
name = "bench_extra"
test = true
required-features = ["extra"]
"#,
            ),
            ("src/bin/needs_inner.rs", "fn main() {}\n"),
            ("src/bin/needs_extra.rs", "fn main() {}\n"),
            ("src/bin/needs_both.rs", "fn main() {}\n"),
            ("tests/it_extra.rs", "#[test]\nfn t() {}\n"),
            ("examples/ex_extra.rs", "fn main() {}\n"),
            ("benches/bench_extra.rs", "#[test]\nfn b() {}\n"),
        ],
    );

    let discover_ids = |args: &[&str]| -> Vec<String> {
        let projects = RustGraph::new(strings(args))
            .discover(&universe, root)
            .unwrap();
        assert_eq!(projects.len(), 1);
        projects[0].units.iter().map(|u| u.id.clone()).collect()
    };

    // Default features turn on `base` -> `inner` only.
    assert_eq!(discover_ids(&[]), strings(&["rust:gated:bin:needs_inner"]));

    // Without default features no target has all required features.
    assert!(discover_ids(&["--no-default-features"]).is_empty());

    // Turning on `extra` on top of default features enables all six targets.
    assert_eq!(
        discover_ids(&["--features", "extra"]),
        strings(&[
            "rust:gated:bench:bench_extra",
            "rust:gated:bin:needs_both",
            "rust:gated:bin:needs_extra",
            "rust:gated:bin:needs_inner",
            "rust:gated:example:ex_extra",
            "rust:gated:test:it_extra",
        ])
    );

    // Without default features, `--features extra` enables only the `extra`-only targets.
    assert_eq!(
        discover_ids(&["--no-default-features", "-Fextra"]),
        strings(&[
            "rust:gated:bench:bench_extra",
            "rust:gated:bin:needs_extra",
            "rust:gated:example:ex_extra",
            "rust:gated:test:it_extra",
        ])
    );

    // `--all-features` enables every target even alongside `--no-default-features`.
    assert_eq!(
        discover_ids(&["--no-default-features", "--all-features"]),
        strings(&[
            "rust:gated:bench:bench_extra",
            "rust:gated:bin:needs_both",
            "rust:gated:bin:needs_extra",
            "rust:gated:bin:needs_inner",
            "rust:gated:example:ex_extra",
            "rust:gated:test:it_extra",
        ])
    );
}

#[test]
fn package_qualified_feature_enables_only_its_workspace_member() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let universe = write_crate(
        root,
        &[
            (
                "Cargo.toml",
                "[workspace]\nmembers = [\"crates/one\", \"crates/two\"]\nresolver = \"2\"\n",
            ),
            (
                "crates/one/Cargo.toml",
                "[package]\nname = \"one\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[features]\nx = []\n\n[[bin]]\nname = \"one_bin\"\npath = \"src/main.rs\"\nrequired-features = [\"x\"]\n",
            ),
            ("crates/one/src/main.rs", "fn main() {}\n"),
            (
                "crates/two/Cargo.toml",
                "[package]\nname = \"two\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[features]\nx = []\n\n[[bin]]\nname = \"two_bin\"\npath = \"src/main.rs\"\nrequired-features = [\"x\"]\n",
            ),
            ("crates/two/src/main.rs", "fn main() {}\n"),
        ],
    );

    let projects = RustGraph::new(strings(&["--features", "one/x"]))
        .discover(&universe, root)
        .unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(unit_ids(&projects[0]), ["rust:one:bin:one_bin"]);
}

#[test]
fn optional_dependency_feature_follows_weak_and_strong_dep_syntax() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let universe = write_crate(
        root,
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "app"
version = "0.1.0"
edition = "2024"

[workspace]
exclude = ["opt"]

[dependencies]
opt = { path = "opt", optional = true }

[features]
strong = ["opt/sub"]
weak = ["opt?/sub"]

[[bin]]
name = "needs_opt"
path = "src/main.rs"
required-features = ["opt"]
"#,
            ),
            ("src/main.rs", "fn main() {}\n"),
            (
                "opt/Cargo.toml",
                "[package]\nname = \"opt\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[features]\nsub = []\n",
            ),
            ("opt/src/lib.rs", "pub fn ok() {}\n"),
        ],
    );

    let discover_ids = |args: &[&str]| -> Vec<String> {
        let projects = RustGraph::new(strings(args))
            .discover(&universe, root)
            .unwrap();
        assert_eq!(projects.len(), 1);
        projects[0].units.iter().map(|u| u.id.clone()).collect()
    };

    assert!(discover_ids(&[]).is_empty());
    assert!(discover_ids(&["--features", "weak"]).is_empty());
    assert_eq!(
        discover_ids(&["--features", "strong"]),
        strings(&["rust:app:bin:needs_opt"])
    );
    assert_eq!(
        discover_ids(&["--features", "opt"]),
        strings(&["rust:app:bin:needs_opt"])
    );
    assert_eq!(
        discover_ids(&["--features", "opt/sub"]),
        strings(&["rust:app:bin:needs_opt"])
    );
}

#[test]
fn discover_for_rule_omits_libraries_and_bins_without_visible_tests() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let universe = write_crate(
        root,
        &[
            (
                "Cargo.toml",
                &format!("{}\n[lib]\ndoctest = false\n", package_manifest("plain")),
            ),
            ("src/lib.rs", "pub fn ok() {}\n"),
            ("src/main.rs", "fn main() {}\n"),
        ],
    );

    let graph = RustGraph::default();
    let all = graph.discover(&universe, root).unwrap();
    assert_eq!(
        unit_ids(&all[0]),
        ["rust:plain:bin:plain", "rust:plain:lib"]
    );

    let for_rule = graph.discover_for_rule(&universe, root).unwrap();
    assert!(for_rule[0].units.is_empty(), "{:?}", for_rule[0].units);
}

// ----------------- files that no target reaches (T-367)

#[test]
fn files_no_target_reaches_are_global_files() {
    let tmp = tempfile::tempdir().unwrap();
    let project = discover_one(
        tmp.path(),
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "app"
version = "0.1.0"
edition = "2024"

[workspace]
exclude = ["nested"]

[features]
extra = []

[[bin]]
name = "off"
path = "src/bin/off.rs"
required-features = ["extra"]
"#,
            ),
            (
                "src/lib.rs",
                "pub mod normal;\nmacro_rules! declare { ($n:ident) => { mod $n; } }\ndeclare!(hidden);\n",
            ),
            ("src/normal.rs", "pub fn ok() {}\n"),
            ("src/hidden.rs", "pub fn ok() {}\n"),
            (
                "src/bin/tool/main.rs",
                "macro_rules! declare { ($n:ident) => { mod $n; } }\ndeclare!(secret);\nfn main() {}\n",
            ),
            ("src/bin/tool/secret.rs", "pub fn ok() {}\n"),
            ("src/bin/off.rs", "fn main() {}\n"),
            ("examples/plain.rs", "fn main() {}\n"),
            (
                "nested/Cargo.toml",
                "[package]\nname = \"nested\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            ),
            ("nested/src/stray.rs", "pub fn ok() {}\n"),
            ("nested/src/lib.rs", "pub fn ok() {}\n"),
        ],
    );

    let global = &project.global_files;
    assert!(global.contains("src/hidden.rs"), "{global:?}");
    assert!(global.contains("src/bin/tool/secret.rs"), "{global:?}");
    for reached in [
        "src/lib.rs",
        "src/normal.rs",
        "src/bin/off.rs",
        "examples/plain.rs",
        "nested/src/stray.rs",
        "nested/src/lib.rs",
    ] {
        assert!(!global.contains(reached), "{reached}: {global:?}");
    }
}

#[test]
fn a_dependency_feature_required_by_a_bin_counts_as_on() {
    let tmp = tempfile::tempdir().unwrap();
    let manifest = format!(
        "{}\n[dependencies]\ndep = {{ path = \"dep\" }}\n\n[workspace]\nexclude = [\"dep\"]\n\n[[bin]]\nname = \"needs\"\npath = \"src/main.rs\"\nrequired-features = [\"dep/feat\"]\n",
        package_manifest("app")
    );
    let universe = write_crate(
        tmp.path(),
        &[
            ("Cargo.toml", &manifest),
            ("src/main.rs", "fn main() {}\n"),
            (
                "dep/Cargo.toml",
                "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[features]\nfeat = []\n",
            ),
            ("dep/src/lib.rs", "pub fn ok() {}\n"),
        ],
    );
    let projects = RustGraph::default()
        .discover(&universe, tmp.path())
        .unwrap();
    assert_eq!(unit_ids(&projects[0]), ["rust:app:bin:needs"]);
}

// ----------------- features that other packages turn on (T-393)

/// The package `app` with the feature `outer` that turns on `inner`, a test
/// that needs `inner` and one that needs `unused`, then `rest`.
fn gated_app(resolver: &str, rest: &str) -> String {
    format!(
        r#"[package]
name = "app"
version = "0.1.0"
edition = "2021"

[workspace]
resolver = "{resolver}"
exclude = ["helper", "deep"]

[features]
outer = ["inner"]
inner = []
unused = []

[[test]]
name = "gated"
required-features = ["inner"]

[[test]]
name = "never"
required-features = ["unused"]

{rest}"#
    )
}

/// The ids of the test targets of [`gated_app`] with `extra` files, as both
/// discoveries give them.
fn gated_ids(manifest: &str, extra: &[(&str, &str)], lock: bool, args: &[&str]) -> Vec<String> {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut files = vec![
        ("Cargo.toml", manifest),
        ("src/lib.rs", "pub fn ok() {}\n"),
        ("tests/gated.rs", "#[test]\nfn t() {}\n"),
        ("tests/never.rs", "#[test]\nfn t() {}\n"),
    ];
    files.extend_from_slice(extra);
    let universe = write_crate(root, &files);
    if lock {
        let output = std::process::Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(root)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    let graph = RustGraph::new(strings(args));
    let test_ids = |projects: Vec<Project>| -> Vec<String> {
        let app = projects.into_iter().find(|p| p.dir.is_empty()).unwrap();
        app.units
            .into_iter()
            .map(|unit| unit.id)
            .filter(|id| id.contains(":test:"))
            .collect()
    };
    let ids = test_ids(graph.discover(&universe, root).unwrap());
    let for_rule = test_ids(graph.discover_for_rule(&universe, root).unwrap());
    assert_eq!(ids, for_rule);
    assert_eq!(root.join("Cargo.lock").exists(), lock);
    ids
}

const SELF_DEPENDENCY: &str =
    "[dev-dependencies]\napp = { path = \".\", features = [\"outer\"] }\n";

#[test]
fn a_dev_dependency_on_itself_turns_on_required_features() {
    for resolver in ["1", "2"] {
        let manifest = gated_app(resolver, SELF_DEPENDENCY);
        assert_eq!(
            gated_ids(&manifest, &[], true, &[]),
            ["rust:app:test:gated"],
            "resolver {resolver}"
        );
    }
    // Options that `cargo tree` gets from phase already, or does not know.
    let manifest = gated_app("2", SELF_DEPENDENCY);
    assert_eq!(
        gated_ids(
            &manifest,
            &[],
            true,
            &["--locked", "--offline", "--jobs", "1", "-Funused"]
        ),
        ["rust:app:test:gated", "rust:app:test:never"]
    );
}

#[test]
fn a_program_without_tests_whose_feature_a_dependency_turns_on_counts_for_its_tests() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let manifest = format!(
        r#"[package]
name = "app"
version = "0.1.0"
edition = "2021"

[features]
outer = []

[[bin]]
name = "tool"
test = false
required-features = ["outer"]

{SELF_DEPENDENCY}"#
    );
    let universe = write_crate(
        root,
        &[
            ("Cargo.toml", &manifest),
            ("src/lib.rs", "pub fn ok() {}\n"),
            ("src/bin/tool.rs", "fn main() {}\n"),
            (
                "tests/start.rs",
                "#[test]\nfn t() { let _ = env!(\"CARGO_BIN_EXE_tool\"); }\n",
            ),
        ],
    );
    let output = std::process::Command::new("cargo")
        .args(["generate-lockfile", "--offline"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");

    let projects = RustGraph::new(Vec::new())
        .discover(&universe, root)
        .unwrap();
    let unit = projects
        .iter()
        .flat_map(|project| &project.units)
        .find(|unit| unit.id == "rust:app:test:start")
        .unwrap();
    match &unit.deps {
        Deps::Files(files) => assert!(files.contains("src/bin/tool.rs"), "{files:?}"),
        Deps::Global => panic!("the program is not known"),
    }
}

#[test]
fn a_helper_crate_turns_on_required_features() {
    let manifest = gated_app("2", "[dev-dependencies]\nhelper = { path = \"helper\" }\n");
    let direct = format!(
        "{}\n[dependencies]\napp = {{ path = \"..\", features = [\"outer\"] }}\n",
        package_manifest("helper")
    );
    let direct = [
        ("helper/Cargo.toml", direct.as_str()),
        ("helper/src/lib.rs", ""),
    ];
    assert_eq!(
        gated_ids(&manifest, &direct, true, &[]),
        ["rust:app:test:gated"]
    );

    // The helper of the helper depends on `app`.
    let helper = format!(
        "{}\n[dependencies]\ndeep = {{ path = \"../deep\" }}\n",
        package_manifest("helper")
    );
    let deep = format!(
        "{}\n[dependencies]\napp = {{ path = \"..\", features = [\"outer\"] }}\n",
        package_manifest("deep")
    );
    let indirect = [
        ("helper/Cargo.toml", helper.as_str()),
        ("helper/src/lib.rs", ""),
        ("deep/Cargo.toml", deep.as_str()),
        ("deep/src/lib.rs", ""),
    ];
    assert_eq!(
        gated_ids(&manifest, &indirect, true, &[]),
        ["rust:app:test:gated"]
    );
}

#[test]
fn a_feature_only_for_a_build_script_or_proc_macro_gives_no_unit() {
    let manifest = gated_app("2", "[dev-dependencies]\nhelper = { path = \"helper\" }\n");
    let app = "app = { path = \"..\", features = [\"outer\"] }\n";
    let build = format!(
        "{}\n[build-dependencies]\n{app}",
        package_manifest("helper")
    );
    let proc_macro = format!(
        "{}\n[lib]\nproc-macro = true\n\n[dependencies]\n{app}",
        package_manifest("helper")
    );
    for helper in [&build, &proc_macro] {
        let files = [
            ("helper/Cargo.toml", helper.as_str()),
            ("helper/src/lib.rs", ""),
            ("helper/build.rs", "fn main() {}\n"),
        ];
        assert!(gated_ids(&manifest, &files, true, &[]).is_empty());
    }
}

#[test]
fn a_dependency_of_another_platform_counts_only_with_resolver_1() {
    let other = if cfg!(windows) { "unix" } else { "windows" };
    let rest = format!(
        "[target.'cfg({other})'.dev-dependencies]\napp = {{ path = \".\", features = [\"outer\"] }}\n"
    );
    assert!(gated_ids(&gated_app("2", &rest), &[], true, &[]).is_empty());
    assert_eq!(
        gated_ids(&gated_app("1", &rest), &[], true, &[]),
        ["rust:app:test:gated"]
    );
}

#[test]
fn without_a_lock_file_the_features_of_the_package_itself_decide() {
    let manifest = gated_app("2", SELF_DEPENDENCY);
    assert!(gated_ids(&manifest, &[], false, &[]).is_empty());
    assert_eq!(
        gated_ids(&manifest, &[], false, &["--features", "outer"]),
        ["rust:app:test:gated"]
    );
}

#[test]
fn left_out_targets_are_named_with_their_missing_features() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let universe = write_crate(
        root,
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"gated\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[features]\nx = []\n\n[[bin]]\nname = \"gated_bin\"\npath = \"src/bin/gated_bin.rs\"\nrequired-features = [\"x\"]\n\n[[bin]]\nname = \"untested_bin\"\npath = \"src/bin/untested_bin.rs\"\ntest = false\nrequired-features = [\"x\"]\n\n[[test]]\nname = \"gated_it\"\nrequired-features = [\"x\"]\n",
            ),
            ("src/lib.rs", "#[test]\nfn t() {}\n"),
            ("src/bin/gated_bin.rs", "fn main() {}\n"),
            ("src/bin/untested_bin.rs", "fn main() {}\n"),
            ("tests/gated_it.rs", "#[test]\nfn t() {}\n"),
            ("tests/plain.rs", "#[test]\nfn t() {}\n"),
        ],
    );
    let left_out = |args: &[&str]| -> Vec<(String, Vec<String>)> {
        let projects = RustGraph::new(strings(args))
            .discover(&universe, root)
            .unwrap();
        projects[0]
            .left_out_targets
            .iter()
            .map(|left| (left.target.clone(), left.features.clone()))
            .collect()
    };

    assert_eq!(
        left_out(&[]),
        vec![
            ("gated_bin".to_string(), strings(&["x"])),
            ("gated_it".to_string(), strings(&["x"])),
        ]
    );
    assert!(left_out(&["--features", "x"]).is_empty());
}
