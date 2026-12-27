//! Integration tests for the Rust import graph (`src/select/rust.rs`, T-180).

#[path = "support/select_rust.rs"]
mod support;

use phase::select::rust::{RustGraph, metadata_args};
use phase::select::{Deps, Project, StackGraph};
use support::*;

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
