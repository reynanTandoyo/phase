#[path = "support/select_rust_run.rs"]
mod support;

use phase::runner::Echo;
use phase::select::rust::RustGraph;
use phase::select::rust_run::{RustBuild, RustRunner};
use phase::select::{FileUniverse, StackGraph, StackRunner};
use std::fs;
use support::*;
use tempfile::TempDir;

#[test]
fn integration_tests_see_the_variables_cargo_gives_them() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(
        root,
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"1.2.3-rc.1\"\nedition = \"2021\"\nauthors = [\"A\", \"B\"]\ndescription = \"d\"\nlicense = \"MIT\"\n",
    );
    write_file(
        root,
        "src/bin/my-tool.rs",
        "fn main() { println!(\"tool ran\"); }\n",
    );
    write_file(
        root,
        "tests/uses_tool.rs",
        r#"#[test]
fn starts_the_program() {
    let exe = std::env::var("CARGO_BIN_EXE_my-tool").unwrap();
    let output = std::process::Command::new(exe).output().unwrap();
    assert!(String::from_utf8_lossy(&output.stdout).contains("tool ran"));
    for (name, value) in std::env::vars() {
        if name == "CARGO"
            || name.starts_with("CARGO_PKG_")
            || name.starts_with("CARGO_MANIFEST_")
        {
            println!("VAR|{name}={value}");
        }
    }
}
"#,
    );

    let unit = make_unit("rust:demo:test:uses_tool", "test", "demo", "uses_tool");
    let project = demo_project(vec![unit.clone()]);
    let build = RustBuild::build(
        root,
        &project,
        &[&unit],
        &FileUniverse::default(),
        &[],
        Echo::Silent,
    )
    .unwrap();
    let mut command = build.unit_command(&unit).expect("command");
    command.command.push_str(" --nocapture");

    let options = command.env.iter().fold(
        phase::runner::RunOptions::new().cwd(&command.cwd),
        |options, (name, value)| options.env(name, value),
    );
    let ours = phase::runner::run_shell(&command.command, &options).unwrap();
    assert!(ours.success(), "{}{}", ours.stdout, ours.stderr);

    let cargo = std::process::Command::new("cargo")
        .args(["test", "--test", "uses_tool", "--", "--nocapture"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(cargo.status.success());
    let theirs = cargo_vars(&String::from_utf8_lossy(&cargo.stdout));
    assert!(!theirs.is_empty());
    assert_eq!(cargo_vars(&ours.stdout), theirs);
}

#[test]
fn example_and_bench_units_run_and_bench_gets_cargo_bin_exe() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let files = [
        (
            "Cargo.toml",
            r#"[package]
name = "demo"
version = "1.2.3-rc.1"
edition = "2021"
authors = ["A", "B"]
description = "d"
license = "MIT"

[[example]]
name = "checked"
test = true

[[bench]]
name = "perf"
test = true
"#,
        ),
        ("src/lib.rs", "pub fn two() -> i32 { 2 }\n"),
        (
            "src/bin/my-tool.rs",
            "fn main() { println!(\"tool ran\"); }\n",
        ),
        (
            "examples/checked.rs",
            r#"fn main() {}

#[test]
fn example_runs() {
    assert_eq!(demo::two(), 2);
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/example_ran.txt");
    std::fs::write(path, "yes\n").unwrap();
}
"#,
        ),
        ("examples/plain.rs", "fn main() {}\n"),
        (
            "benches/perf.rs",
            r#"#[test]
fn bench_runs_tool() {
    let exe = std::env::var("CARGO_BIN_EXE_my-tool").unwrap();
    let output = std::process::Command::new(exe).output().unwrap();
    assert!(String::from_utf8_lossy(&output.stdout).contains("tool ran"));
    for (name, value) in std::env::vars() {
        if name == "CARGO"
            || name.starts_with("CARGO_PKG_")
            || name.starts_with("CARGO_MANIFEST_")
        {
            println!("VAR|{name}={value}");
        }
    }
}
"#,
        ),
        (
            "benches/plain.rs",
            "#[test]\nfn never() { panic!(\"must not run\"); }\n",
        ),
    ];
    for (rel, content) in files {
        write_file(root, rel, content);
    }
    let universe = FileUniverse::from_entries(files.map(|(rel, _)| (rel, "blob")));
    let mut projects = RustGraph::default().discover(&universe, root).unwrap();
    assert_eq!(projects.len(), 1);
    let project = projects.remove(0);

    let example = project
        .units
        .iter()
        .find(|u| u.id == "rust:demo:example:checked")
        .expect("example unit");
    let bench = project
        .units
        .iter()
        .find(|u| u.id == "rust:demo:bench:perf")
        .expect("bench unit");
    assert!(
        project
            .units
            .iter()
            .all(|u| u.id != "rust:demo:example:plain" && u.id != "rust:demo:bench:plain")
    );

    // Untraced run executes both the example and the bench.
    let results = RustRunner::default()
        .run(root, &project, &[example, bench], Echo::Silent)
        .unwrap();
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|r| r.passed), "{results:?}");
    assert_eq!(
        fs::read_to_string(root.join("example_ran.txt")).unwrap(),
        "yes\n"
    );

    // Traced build provides executables, dep-info inputs, and CARGO_BIN_EXE for benches.
    fs::remove_file(root.join("example_ran.txt")).unwrap();
    let build = RustBuild::build(
        root,
        &project,
        &[example, bench],
        &FileUniverse::default(),
        &[],
        Echo::Silent,
    )
    .unwrap();
    for unit in [example, bench] {
        assert_eq!(build.failed(unit), None);
        let binary = build.binary(unit).expect("test binary");
        assert!(binary.executable.is_file(), "{:?}", binary.executable);
        assert!(
            binary.dep_info.as_ref().is_some_and(|path| path.is_file()),
            "{:?}",
            binary.dep_info
        );
        let inputs = build.unit_inputs(unit);
        assert_eq!(inputs.untraceable, None);
        assert!(has_file(&inputs.files, "src/lib.rs"), "{:?}", inputs.files);
    }
    assert!(has_file(
        &build.unit_inputs(example).files,
        "examples/checked.rs"
    ));
    assert!(has_file(&build.unit_inputs(bench).files, "benches/perf.rs"));

    let ex_cmd = build.unit_command(example).expect("example command");
    assert!(
        !ex_cmd
            .env
            .iter()
            .any(|(name, _)| name == "CARGO_BIN_EXE_my-tool"),
        "examples do not receive CARGO_BIN_EXE"
    );
    let ex_opts = ex_cmd.env.iter().fold(
        phase::runner::RunOptions::new().cwd(&ex_cmd.cwd),
        |options, (name, value)| options.env(name, value),
    );
    let ex_out = phase::runner::run_shell(&ex_cmd.command, &ex_opts).unwrap();
    assert!(ex_out.success(), "{}{}", ex_out.stdout, ex_out.stderr);
    assert_eq!(
        fs::read_to_string(root.join("example_ran.txt")).unwrap(),
        "yes\n"
    );

    let mut bench_cmd = build.unit_command(bench).expect("bench command");
    bench_cmd.command.push_str(" --nocapture");
    let bench_opts = bench_cmd.env.iter().fold(
        phase::runner::RunOptions::new().cwd(&bench_cmd.cwd),
        |options, (name, value)| options.env(name, value),
    );
    let ours = phase::runner::run_shell(&bench_cmd.command, &bench_opts).unwrap();
    assert!(ours.success(), "{}{}", ours.stdout, ours.stderr);

    let cargo = std::process::Command::new("cargo")
        .args(["test", "--bench", "perf", "--", "--nocapture"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(cargo.status.success());
    let theirs = cargo_vars(&String::from_utf8_lossy(&cargo.stdout));
    assert!(!theirs.is_empty());
    assert_eq!(cargo_vars(&ours.stdout), theirs);
}
