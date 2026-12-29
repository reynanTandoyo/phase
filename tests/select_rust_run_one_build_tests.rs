//! The selected test programs of a workspace are built in one cargo call
//! (`src/select/rust_run.rs`, T-457, GitHub #74).

#[path = "support/select_rust_run.rs"]
mod support;

use phase::runner::Echo;
use phase::select::rust_run::{MAX_BUILD_COMMAND_LEN, RustBuild, workspace_build_args};
use phase::select::{FileUniverse, Project, TestUnit};
use serde_json::Value;
use std::path::Path;
use std::process::Command;
use support::*;
use tempfile::TempDir;

fn write_package(root: &Path, name: &str, rest: &str, lib: &str) {
    let manifest = format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\nbuild = false\n{rest}"
    );
    write_file(root, &format!("{name}/Cargo.toml"), &manifest);
    write_file(root, &format!("{name}/src/lib.rs"), lib);
}

const ONE_TEST: &str = "#[test]\nfn works() {}\n";

/// `left` and `right` use `shared`, each with another feature, and have a test
/// program of the same name. `apart` uses nothing.
fn write_workspace(root: &Path) {
    write_file(
        root,
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"apart\", \"left\", \"right\", \"shared\"]\n",
    );
    write_package(
        root,
        "shared",
        "\n[features]\nl = []\nr = []\n",
        "pub fn two() -> i32 { 2 }\n",
    );
    for (name, feature) in [("left", "l"), ("right", "r")] {
        let uses = format!(
            "\n[dependencies]\nshared = {{ path = \"../shared\", features = [\"{feature}\"] }}\n"
        );
        let lib = format!("pub fn two() -> i32 {{ shared::two() }}\n{ONE_TEST}");
        write_package(root, name, &uses, &lib);
        let test = format!("#[test]\nfn same() {{ assert_eq!({name}::two(), 2); }}\n");
        write_file(root, &format!("{name}/tests/same.rs"), &test);
    }
    write_package(root, "apart", "", ONE_TEST);
}

fn test_of(package: &str) -> TestUnit {
    make_unit(
        &format!("rust:{package}:test:same"),
        "test",
        package,
        "same",
    )
}

fn lib_of(package: &str) -> TestUnit {
    make_unit(&format!("rust:{package}:lib"), "lib", package, "")
}

fn project_of(units: &[TestUnit]) -> Project {
    demo_project(units.to_vec())
}

fn build(root: &Path, units: &[TestUnit]) -> RustBuild {
    let selected: Vec<&TestUnit> = units.iter().collect();
    RustBuild::build(
        root,
        &project_of(units),
        &selected,
        &FileUniverse::default(),
        &[],
        Echo::Silent,
    )
    .unwrap()
}

/// Starts the one call for `units`; returns the names of the targets that cargo
/// compiled in it.
fn compiled(root: &Path, units: &[TestUnit]) -> Vec<String> {
    let selected: Vec<&TestUnit> = units.iter().collect();
    let output = Command::new("cargo")
        .args(workspace_build_args(&selected, &[]))
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|message| message["reason"] == "compiler-artifact" && message["fresh"] == false)
        .map(|message| message["target"]["name"].as_str().unwrap().to_string())
        .collect()
}

/// Runs the program of `unit` directly.
fn passes(build: &RustBuild, unit: &TestUnit) {
    assert_eq!(build.failed(unit), None, "{}", unit.id);
    let binary = build.binary(unit).expect("test program");
    let output = Command::new(&binary.executable).output().unwrap();
    assert!(output.status.success(), "{}: {output:?}", unit.id);
}

#[test]
fn a_shared_crate_is_compiled_once() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_workspace(root);
    let units = [test_of("left"), test_of("right")];
    let names = compiled(root, &units);
    let count = |name: &str| names.iter().filter(|found| *found == name).count();
    assert_eq!(count("shared"), 1, "{names:?}");
    assert_eq!(count("same"), 2, "{names:?}");
}

#[test]
fn a_smaller_selection_compiles_nothing_after_the_build() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_workspace(root);
    let units = [test_of("left"), test_of("right"), lib_of("left")];
    let first = build(root, &units);
    for unit in &units {
        passes(&first, unit);
    }
    // Also shows that the build was the one call: another would have chosen other
    // features for `shared`.
    assert_eq!(compiled(root, &units[..1]), Vec::<String>::new());
    let second = build(root, &units[..1]);
    assert_eq!(second.binary(&units[0]), first.binary(&units[0]));
}

#[test]
fn each_unit_has_its_own_program_and_inputs() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_workspace(root);
    let units = [
        test_of("left"),
        test_of("right"),
        lib_of("left"),
        lib_of("right"),
        lib_of("apart"),
    ];
    let build = build(root, &units);

    let mut programs = Vec::new();
    for unit in &units {
        passes(&build, unit);
        let binary = build.binary(unit).unwrap();
        assert!(same_path(
            &binary.package_dir,
            &root.join(&unit.run.package)
        ));
        programs.push(binary.executable.clone());

        let inputs = build.unit_inputs(unit);
        assert_eq!(inputs.untraceable, None, "{}", unit.id);
        let own = &unit.run.package;
        for package in ["left", "right", "shared", "apart"] {
            let is_used = package == own || (package == "shared" && own != "apart");
            for file in ["Cargo.toml", "src/lib.rs"] {
                let file = format!("{package}/{file}");
                assert_eq!(
                    has_file(&inputs.files, &file),
                    is_used,
                    "{}: {file}",
                    unit.id
                );
            }
        }
    }
    programs.sort();
    programs.dedup();
    assert_eq!(programs.len(), units.len());
}

#[test]
fn a_broken_package_fails_only_itself_and_those_above_it() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_workspace(root);
    // `right` no longer uses `shared`.
    write_package(root, "right", "", "pub fn two() -> i32 { 2 }\n");
    write_file(
        root,
        "shared/src/lib.rs",
        "pub fn two() -> i32 { \"no number\" }\n",
    );
    let units = [
        lib_of("shared"),
        test_of("left"),
        test_of("right"),
        lib_of("apart"),
    ];
    let build = build(root, &units);
    for unit in &units[..2] {
        assert!(build.failed(unit).is_some(), "{}", unit.id);
        assert!(build.unit_command(unit).is_none(), "{}", unit.id);
    }
    for unit in &units[2..] {
        passes(&build, unit);
    }
}

#[test]
fn a_package_without_a_compiler_error_is_built_alone() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_workspace(root);
    // Cargo stops before it compiles anything, because no package has this test.
    let gone = make_unit("rust:apart:test:gone", "test", "apart", "gone");
    let units = [test_of("left"), test_of("right"), gone];
    let build = build(root, &units);
    passes(&build, &units[0]);
    passes(&build, &units[1]);
    assert!(build.failed(&units[2]).is_some());
}

#[test]
fn packages_that_cargo_metadata_does_not_describe_are_built_alone() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_workspace(root);
    let unknown = make_unit("rust:unknown:test:same", "test", "unknown", "same");
    let units = [test_of("left"), test_of("right"), unknown];
    let build = build(root, &units);
    assert!(build.failed(&units[2]).is_some());
    for unit in &units[..2] {
        passes(&build, unit);
        let binary = build.binary(unit).unwrap();
        assert!(same_path(
            &binary.package_dir,
            &root.join(&unit.run.package)
        ));
    }
    // The packages were not built together: the one call still has to compile.
    assert!(!compiled(root, &units[..2]).is_empty());
}

#[test]
fn the_call_names_each_target_once() {
    let units = [
        test_of("left"),
        test_of("right"),
        lib_of("left"),
        lib_of("right"),
        make_unit("rust:left:bin:tool", "bin", "left", "tool"),
        make_unit("rust:left:example:show", "example", "left", "show"),
        make_unit("rust:left:bench:fast", "bench", "left", "fast"),
        make_unit("rust:left:doc", "doc", "left", ""),
    ];
    let selected: Vec<&TestUnit> = units.iter().collect();
    let args = workspace_build_args(&selected, &["--no-fail-fast".to_string()]);
    assert_eq!(
        args.join(" "),
        "test --no-fail-fast --workspace --no-run --message-format=json --lib \
         --test same --bin tool --example show --bench fast"
    );
}

#[test]
fn a_command_too_long_for_windows_builds_all_targets_of_a_kind() {
    let mut units: Vec<TestUnit> = (0..1000)
        .map(|index| {
            let name = format!("a_test_program_with_a_long_name_{index}");
            make_unit(&format!("rust:left:test:{name}"), "test", "left", &name)
        })
        .collect();
    units.push(make_unit("rust:left:bin:tool", "bin", "left", "tool"));
    let selected: Vec<&TestUnit> = units.iter().collect();
    let args = workspace_build_args(&selected, &[]);
    assert!(args.join(" ").len() < MAX_BUILD_COMMAND_LEN);
    assert_eq!(
        args.join(" "),
        "test --workspace --no-run --no-fail-fast --message-format=json --tests --bin tool"
    );
}
