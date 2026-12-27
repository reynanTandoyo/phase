//! Integration tests for the Rust import graph (`src/select/rust.rs`, T-180).

#[path = "support/select_rust.rs"]
mod support;

use phase::select::{Deps, Stack};
use support::*;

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
