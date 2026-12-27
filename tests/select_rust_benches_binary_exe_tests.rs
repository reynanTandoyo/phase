//! Integration tests for the Rust import graph (`src/select/rust.rs`, T-180).

#[path = "support/select_rust.rs"]
mod support;

use phase::select::rust::RustGraph;
use phase::select::{Deps, StackGraph};
use support::*;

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
