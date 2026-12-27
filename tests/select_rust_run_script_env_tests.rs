//! The variables that the build script of a package sets, which `cargo test`
//! gives its test programs (T-407): `read_script_runs` reads them, and a test
//! program that phase starts gets those of its own package only.

#[path = "support/select_rust_run.rs"]
mod support;

use phase::runner::Echo;
use phase::select::rust_run::{RustBuild, ScriptRun, gives_out_dir, read_script_runs};
use phase::select::{FileUniverse, TestUnit};
use std::path::{Path, PathBuf};
use support::*;
use tempfile::TempDir;

fn build(root: &Path, units: &[&TestUnit]) -> RustBuild {
    let project = demo_project(units.iter().map(|unit| (*unit).clone()).collect());
    RustBuild::build(
        root,
        &project,
        units,
        &FileUniverse::default(),
        &[],
        Echo::Silent,
    )
    .unwrap()
}

/// Runs the traced command of `unit` without a tracer.
fn passes(build: &RustBuild, unit: &TestUnit) {
    let command = build.unit_command(unit).expect("command");
    let options = command.env.iter().fold(
        phase::runner::RunOptions::new()
            .cwd(&command.cwd)
            .echo(Echo::Silent),
        |options, (name, value)| options.env(name, value),
    );
    let outcome = phase::runner::run_shell(&command.command, &options).unwrap();
    assert!(outcome.success(), "{}: {outcome:?}", command.command);
}

#[test]
fn read_script_runs_reads_the_env_pairs() {
    let stdout = concat!(
        r#"{"reason":"build-script-executed","package_id":"path+file:///d#demo@0.1.0","linked_libs":[],"env":[["DEMO_A","a b"],["DEMO_B","c=d"]],"out_dir":"C:\\d\\out"}"#,
        "\n",
    );
    let run = ScriptRun {
        package_id: "path+file:///d#demo@0.1.0".to_string(),
        out_dir: PathBuf::from("C:\\d\\out"),
        env: vec![
            ("DEMO_A".to_string(), "a b".to_string()),
            ("DEMO_B".to_string(), "c=d".to_string()),
        ],
    };
    assert_eq!(read_script_runs(stdout), [run]);
}

#[test]
fn read_script_runs_without_env_has_no_variables() {
    let stdout = concat!(
        r#"{"reason":"build-script-executed","package_id":"path+file:///d#demo@0.1.0","env":[],"out_dir":"C:\\d\\out"}"#,
        "\n",
        r#"{"reason":"build-script-executed","package_id":"path+file:///e#demo@0.1.0","out_dir":"C:\\e\\out"}"#,
        "\n",
    );
    let runs = read_script_runs(stdout);
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert!(runs.iter().all(|run| run.env.is_empty()), "{runs:?}");
}

#[test]
fn read_script_runs_skips_a_pair_that_is_not_two_strings() {
    let stdout = concat!(
        r#"{"reason":"build-script-executed","package_id":"path+file:///d#demo@0.1.0","env":[["OK","1"],["ONLY"],["NUM",2],["A","b","c"],"text",[3,"x"],["DEMO_LAST","x"]],"out_dir":"C:\\d\\out"}"#,
        "\n",
    );
    let runs = read_script_runs(stdout);
    assert_eq!(runs.len(), 1, "{runs:?}");
    let env: Vec<(&str, &str)> = runs[0]
        .env
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    assert_eq!(env, [("OK", "1"), ("DEMO_LAST", "x")]);
}

#[test]
fn cargo_gives_out_dir_up_to_1_100() {
    for release in ["1.89.0", "1.100.0"] {
        assert!(gives_out_dir(release), "{release}");
    }
    for release in ["1.101.0", "1.102.0-nightly", "2.0.0", ""] {
        assert!(!gives_out_dir(release), "{release}");
    }
}

/// Sets `DEMO_SCRIPT` twice: cargo gives the last value.
const SCRIPT: &str = "fn main() {\n    println!(\"cargo::rustc-env=DEMO_SCRIPT=first\");\n    println!(\"cargo::rustc-env=DEMO_SCRIPT=a b\");\n}\n";

/// A package `demo` whose build script sets `DEMO_SCRIPT`, with a lib test and
/// an integration test that both run `body`; `extra` follows its `[package]`
/// table.
fn write_demo(root: &Path, extra: &str, body: &str) -> [TestUnit; 2] {
    let manifest = format!(
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\nbuild = \"build.rs\"\n{extra}"
    );
    write_file(root, "Cargo.toml", &manifest);
    write_file(root, "build.rs", SCRIPT);
    let test = format!("#[test]\nfn started_as_by_cargo() {{\n{body}\n}}\n");
    write_file(
        root,
        "src/lib.rs",
        &format!("#[cfg(test)]\nmod tests {{\n{test}}}\n"),
    );
    write_file(root, "tests/uses.rs", &test);
    [
        make_unit("rust:demo:lib:tests", "lib", "demo", "tests"),
        make_unit("rust:demo:test:uses", "test", "demo", "uses"),
    ]
}

/// Checks that `units` pass under cargo and as phase starts them.
fn pass_both_ways(root: &Path, units: &[TestUnit; 2]) {
    let cargo = std::process::Command::new("cargo")
        .args(["test", "--lib", "--tests"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(cargo.status.success(), "{cargo:?}");
    let build = build(root, &[&units[0], &units[1]]);
    assert_eq!(build.unknown_runner(), None);
    for unit in units {
        passes(&build, unit);
    }
}

#[test]
fn a_test_program_gets_the_variables_of_its_build_script() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let units = write_demo(
        root,
        "",
        r#"    assert_eq!(std::env::var("DEMO_SCRIPT").unwrap(), "a b");
    // The first run is under cargo; phase gives the same OUT_DIR or none.
    let seen = format!("{:?}", std::env::var_os("OUT_DIR"));
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/", env!("CARGO_CRATE_NAME"), ".txt");
    match std::fs::read_to_string(file) {
        Ok(under_cargo) => assert_eq!(seen, under_cargo),
        Err(_) => std::fs::write(file, seen).unwrap(),
    }"#,
    );
    pass_both_ways(root, &units);
    for name in ["demo.txt", "uses.txt"] {
        assert!(root.join(name).is_file(), "{name}");
    }
}

#[test]
fn a_test_program_does_not_get_the_variables_of_a_dependency() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let units = write_demo(
        root,
        "\n[dependencies]\ndep = { path = \"dep\" }\n",
        r#"    assert_eq!(std::env::var("DEMO_SCRIPT").unwrap(), "a b");
    assert!(std::env::var("DEMO_DEP").is_err());"#,
    );
    write_file(
        root,
        "dep/Cargo.toml",
        "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2021\"\nbuild = \"build.rs\"\n",
    );
    write_file(
        root,
        "dep/build.rs",
        "fn main() {\n    println!(\"cargo::rustc-env=DEMO_DEP=dep\");\n}\n",
    );
    write_file(root, "dep/src/lib.rs", "");
    pass_both_ways(root, &units);
}
