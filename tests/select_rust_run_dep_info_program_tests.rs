#[path = "support/select_rust_run.rs"]
mod support;

use phase::runner::Echo;
use phase::select::rust_run::{RustBuild, RustRunner, find_dep_info};
use phase::select::{FileUniverse, StackRunner};
use std::fs;
use support::*;
use tempfile::TempDir;

#[test]
fn package_with_a_program_has_known_inputs() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(
        root,
        "Cargo.toml",
        "[package]\nname = \"demo-app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write_file(root, "src/lib.rs", "pub fn two() -> i32 { 2 }\n");
    write_file(
        root,
        "src/main.rs",
        "fn main() { println!(\"{}\", demo_app::two()); }\n",
    );
    write_file(
        root,
        "tests/it.rs",
        "#[test]\nfn it() { assert_eq!(demo_app::two(), 2); }\n",
    );

    let unit = make_unit("rust:demo-app:test:it", "test", "demo-app", "it");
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
    assert_eq!(build.failed(&unit), None);

    let inputs = build.unit_inputs(&unit);
    assert_eq!(inputs.untraceable, None);
    for file in ["src/main.rs", "src/lib.rs", "tests/it.rs"] {
        assert!(has_file(&inputs.files, file), "{file}: {:?}", inputs.files);
    }
}

#[test]
fn program_dep_info_comes_from_the_folder_with_the_same_program() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let artifact = program_artifact(root);
    let reported = artifact.executable.clone().unwrap();
    // The programs have one size, so only their content tells them apart.
    let (first, first_d) = write_hash_folder(root, "aaaa", "program 1", "src/one.rs");
    let (second, second_d) = write_hash_folder(root, "bbbb", "program 2", "src/two.rs");

    for (program, dep_info) in [(&first, &first_d), (&second, &second_d)] {
        fs::hard_link(program, &reported).unwrap();
        let found = find_dep_info(&artifact).expect("dep-info of the linked program");
        assert!(same_path(&found, dep_info), "{found:?}");
        fs::remove_file(&reported).unwrap();

        // A copy, as cargo makes where it cannot link.
        fs::copy(program, &reported).unwrap();
        let found = find_dep_info(&artifact).expect("dep-info of the copied program");
        assert!(same_path(&found, dep_info), "{found:?}");
        fs::remove_file(&reported).unwrap();
    }
}

#[test]
fn program_dep_info_prefers_the_same_file_to_equal_content() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let artifact = program_artifact(root);
    let reported = artifact.executable.clone().unwrap();
    write_hash_folder(root, "aaaa", "program", "src/one.rs");
    let (second, second_d) = write_hash_folder(root, "bbbb", "program", "src/two.rs");
    write_hash_folder(root, "cccc", "program", "src/three.rs");

    fs::hard_link(&second, &reported).unwrap();
    let found = find_dep_info(&artifact).expect("dep-info of the linked program");
    assert!(same_path(&found, &second_d), "{found:?}");

    // A copy matches all three folders, and they list different inputs.
    fs::remove_file(&reported).unwrap();
    fs::copy(&second, &reported).unwrap();
    assert_eq!(find_dep_info(&artifact), None);
}

#[test]
fn program_without_a_matching_folder_has_no_dep_info() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let artifact = program_artifact(root);
    write_hash_folder(root, "aaaa", "program 1", "src/one.rs");
    // The reported program does not exist.
    assert_eq!(find_dep_info(&artifact), None);
    // It is another program than the only one in the build folder.
    fs::write(artifact.executable.as_ref().unwrap(), "program 2").unwrap();
    assert_eq!(find_dep_info(&artifact), None);
}

#[test]
fn program_dep_info_beside_the_program_still_works() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let artifact = program_artifact(root);
    // A hash folder with the same program must not win over the old layout.
    write_hash_folder(root, "aaaa", "program", "src/one.rs");
    fs::write(artifact.executable.as_ref().unwrap(), "program").unwrap();
    write_file(root, "target/debug/demo-app.d", "demo-app: src/main.rs\n");

    let found = find_dep_info(&artifact).expect("dep-info beside the program");
    assert!(same_path(&found, &root.join("target/debug/demo-app.d")));
}

#[test]
fn rust_args_reach_the_untraced_calls() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_feature_demo(root);
    let test_unit = make_unit("rust:demo:test:needs_x", "test", "demo", "needs_x");
    let lib = make_unit("rust:demo:lib:tests", "lib", "demo", "tests");
    let doc = make_unit("rust:demo:doc", "doc", "demo", "");
    let project = demo_project(vec![test_unit.clone(), lib.clone(), doc.clone()]);
    let run = |args: &[String]| -> Vec<bool> {
        RustRunner::new(args.to_vec())
            .run(root, &project, &[&test_unit, &lib, &doc], Echo::Silent)
            .unwrap()
            .iter()
            .map(|result| result.passed)
            .collect()
    };

    let args = ["--all-features".to_string()];
    assert_eq!(run(&args), [true, true, true]);
    // Each kind really runs the feature's code: with a wrong result all fail.
    write_file(
        root,
        "src/extra.rs",
        "/// ```\n/// assert_eq!(demo::extra::two(), 2);\n/// ```\npub fn two() -> i32 { 3 }\n",
    );
    assert_eq!(run(&args), [false, false, false]);
}

#[test]
fn rust_args_reach_the_traced_build_and_its_inputs() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_feature_demo(root);
    let test_unit = make_unit("rust:demo:test:needs_x", "test", "demo", "needs_x");
    let lib = make_unit("rust:demo:lib:tests", "lib", "demo", "tests");
    let project = demo_project(vec![test_unit.clone(), lib.clone()]);

    // Builds without the feature leave their files in target/, among them
    // target/debug/demo.d, which does not list the feature's sources.
    let plain = std::process::Command::new("cargo")
        .args(["build", "--offline"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(plain.status.success());
    let without = RustBuild::build(
        root,
        &project,
        &[&lib],
        &FileUniverse::default(),
        &[],
        Echo::Silent,
    )
    .unwrap();
    assert!(!has_file(&without.unit_inputs(&lib).files, "src/extra.rs"));
    let command = without.unit_command(&lib).expect("command");
    assert!(!command.command.contains("uses_extra"));

    let args = ["--features".to_string(), "x".to_string()];
    let build = RustBuild::build(
        root,
        &project,
        &[&test_unit, &lib],
        &FileUniverse::default(),
        &args,
        Echo::Silent,
    )
    .unwrap();
    for unit in [&test_unit, &lib] {
        assert_eq!(build.failed(unit), None);
        let inputs = build.unit_inputs(unit);
        assert_eq!(inputs.untraceable, None);
        for file in ["src/extra.rs", "src/tool.rs"] {
            assert!(has_file(&inputs.files, file), "{file}: {:?}", inputs.files);
        }
    }
    let command = build.unit_command(&lib).expect("lib command");
    assert!(
        command.command.contains("tests::uses_extra"),
        "{}",
        command.command
    );
}

#[test]
fn a_stale_dep_info_beside_the_program_loses_to_the_linked_program() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let artifact = program_artifact(root);
    let reported = artifact.executable.clone().unwrap();
    let (program, dep_info) = write_hash_folder(root, "aaaa", "program 1", "src/one.rs");
    write_file(root, "target/debug/demo-app.d", "demo-app: src/old.rs\n");
    fs::hard_link(&program, &reported).unwrap();
    let found = find_dep_info(&artifact).expect("dep-info of the linked program");
    assert!(same_path(&found, &dep_info), "{found:?}");

    // The older layout: target/debug/deps/<crate>-<hash>.
    fs::remove_file(&reported).unwrap();
    let exe = format!(
        "target/debug/deps/demo_app-1f{}",
        std::env::consts::EXE_SUFFIX
    );
    write_file(root, &exe, "program 2");
    write_file(root, "target/debug/deps/demo_app-1f.d", "x: src/two.rs\n");
    fs::hard_link(root.join(&exe), &reported).unwrap();
    let found = find_dep_info(&artifact).expect("dep-info in deps");
    assert!(
        same_path(&found, &root.join("target/debug/deps/demo_app-1f.d")),
        "{found:?}"
    );
}

#[test]
fn a_library_uses_the_dep_info_of_the_reported_hash() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(root, "target/debug/demo.d", "x: src/old.rs\n");
    write_file(root, "target/debug/deps/demo-aa.d", "x: src/one.rs\n");
    let mut artifact = program_artifact(root);
    artifact.kinds = vec!["lib".to_string()];
    artifact.name = "demo".to_string();
    artifact.executable = None;
    // Only another build's dep-info is there: it does not count.
    artifact.filenames = vec![root.join("target/debug/deps/libdemo-bb.rlib")];
    assert_eq!(find_dep_info(&artifact), None);

    // The compiler's own file wins over the one beside the uplifted library.
    write_file(root, "target/debug/deps/demo-bb.d", "x: src/two.rs\n");
    artifact.filenames = vec![
        root.join("target/debug/libdemo.rlib"),
        root.join("target/debug/deps/libdemo-bb.rmeta"),
    ];
    let found = find_dep_info(&artifact).expect("dep-info of the reported build");
    assert!(same_path(&found, &root.join("target/debug/deps/demo-bb.d")));
}
