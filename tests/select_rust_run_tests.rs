use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use phase::runner::Echo;
use phase::select::rust_run::{
    Artifact, MAX_EXACT_FILTER_LEN, RustBuild, RustRunner, filter_lib_tests, find_dep_info,
    format_step_line, lib_filter_args, parse_dep_info, read_artifacts, read_dep_info,
};
use phase::select::{Deps, Project, RunSpec, Stack, StackRunner, TestUnit, UnitResult};
use phase::steps::{StepStatus, parse_steps};
use tempfile::TempDir;

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn demo_project(units: Vec<TestUnit>) -> Project {
    Project {
        dir: String::new(),
        stack: Stack::Rust,
        units,
        global_files: BTreeSet::new(),
        toolchain: String::new(),
    }
}

fn make_unit(id: &str, kind: &str, package: &str, target: &str) -> TestUnit {
    TestUnit {
        id: id.to_string(),
        stack: Stack::Rust,
        project_dir: String::new(),
        run: RunSpec {
            kind: kind.to_string(),
            package: package.to_string(),
            target: target.to_string(),
            args: Vec::new(),
        },
        deps: Deps::Files(BTreeSet::new()),
    }
}

#[test]
fn passing_and_failing_integration_tests() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    write_file(
        root,
        "Cargo.toml",
        r#"[package]
name = "demo"
version = "0.1.0"
edition = "2021"
"#,
    );
    write_file(
        root,
        "src/lib.rs",
        "pub fn add(a: i32, b: i32) -> i32 { a + b }\n",
    );
    write_file(
        root,
        "tests/pass_test.rs",
        "#[test]\nfn it_passes() {\n    assert_eq!(demo::add(2, 3), 5);\n}\n",
    );
    write_file(
        root,
        "tests/fail_test.rs",
        "#[test]\nfn it_fails() {\n    assert_eq!(demo::add(2, 3), 999);\n}\n",
    );

    let pass_unit = make_unit("rust:demo:test:pass_test", "test", "demo", "pass_test");
    let fail_unit = make_unit("rust:demo:test:fail_test", "test", "demo", "fail_test");
    let project = demo_project(vec![pass_unit.clone(), fail_unit.clone()]);

    let results = RustRunner::default()
        .run(root, &project, &[&pass_unit, &fail_unit], Echo::Silent)
        .unwrap();

    assert_eq!(results.len(), 2);
    assert_eq!(results[0].id, "rust:demo:test:pass_test");
    assert!(results[0].passed);
    assert!(results[0].seconds >= 0.0);

    assert_eq!(results[1].id, "rust:demo:test:fail_test");
    assert!(!results[1].passed);
    assert!(results[1].seconds >= 0.0);
}

#[test]
fn lib_module_filter_runs_only_selected_module() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    write_file(
        root,
        "Cargo.toml",
        r#"[package]
name = "demo"
version = "0.1.0"
edition = "2021"
"#,
    );
    write_file(
        root,
        "src/lib.rs",
        r#"
pub mod alpha {
    #[cfg(test)]
    mod tests {
        #[test]
        fn alpha_ok() {
            assert_eq!(1 + 1, 2);
        }
    }
}

pub mod beta {
    #[cfg(test)]
    mod tests {
        #[test]
        fn beta_fails() {
            panic!("beta should not run when only alpha::tests is selected");
        }
    }
}
"#,
    );

    let alpha_unit = make_unit("rust:demo:lib:alpha::tests", "lib", "demo", "alpha::tests");
    let beta_unit = make_unit("rust:demo:lib:beta::tests", "lib", "demo", "beta::tests");
    let project = demo_project(vec![alpha_unit.clone(), beta_unit.clone()]);

    // Running only alpha::tests must pass even though beta::tests panics.
    let alpha_results = RustRunner::default()
        .run(root, &project, &[&alpha_unit], Echo::Silent)
        .unwrap();
    assert_eq!(alpha_results.len(), 1);
    assert_eq!(alpha_results[0].id, "rust:demo:lib:alpha::tests");
    assert!(alpha_results[0].passed);

    // Running beta::tests must fail.
    let beta_results = RustRunner::default()
        .run(root, &project, &[&beta_unit], Echo::Silent)
        .unwrap();
    assert_eq!(beta_results.len(), 1);
    assert_eq!(beta_results[0].id, "rust:demo:lib:beta::tests");
    assert!(!beta_results[0].passed);
}

#[test]
fn build_failure_fails_every_selected_unit() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    write_file(
        root,
        "Cargo.toml",
        r#"[package]
name = "broken"
version = "0.1.0"
edition = "2021"
"#,
    );
    write_file(
        root,
        "src/lib.rs",
        "pub fn broken() -> i32 { \"not an int\" }\n",
    );
    write_file(root, "tests/one.rs", "#[test]\nfn one() {}\n");
    write_file(root, "tests/two.rs", "#[test]\nfn two() {}\n");

    let one = make_unit("rust:broken:test:one", "test", "broken", "one");
    let two = make_unit("rust:broken:test:two", "test", "broken", "two");
    let project = demo_project(vec![one.clone(), two.clone()]);

    let results = RustRunner::default()
        .run(root, &project, &[&one, &two], Echo::Silent)
        .unwrap();

    assert_eq!(results.len(), 2);
    assert!(!results[0].passed);
    assert!(!results[1].passed);
}

#[test]
fn format_step_line_roundtrips_with_steps_parser() {
    let ok = UnitResult {
        id: "rust:demo:test:pass_test".to_string(),
        passed: true,
        seconds: 0.425,
    };
    let failed = UnitResult {
        id: "rust:demo:lib:alpha::tests".to_string(),
        passed: false,
        seconds: 1.5,
    };

    let stdout = format!("{}\n{}\n", format_step_line(&ok), format_step_line(&failed));
    let steps = parse_steps(&stdout, "");

    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0].name, "rust:demo:test:pass_test");
    assert_eq!(steps[0].status, StepStatus::Ok);
    assert!((steps[0].seconds - 0.425).abs() < 1e-6);

    assert_eq!(steps[1].name, "rust:demo:lib:alpha::tests");
    assert_eq!(steps[1].status, StepStatus::Failed);
    assert!((steps[1].seconds - 1.5).abs() < 1e-6);
}

#[test]
fn filter_lib_tests_matches_exact_module_and_root() {
    let listing = "\
top_level: test
alpha::tests::one: test
alpha::tests::sub::two: test
alpha::tests_extra::other: test
beta::tests::three: test
alpha::tests::bench_one: benchmark
";

    assert_eq!(
        filter_lib_tests(listing, "alpha::tests"),
        vec!["alpha::tests::one", "alpha::tests::sub::two"]
    );
    assert_eq!(filter_lib_tests(listing, ""), vec!["top_level"]);
    assert!(filter_lib_tests(listing, "gamma::tests").is_empty());
}

// ------------------------------------------------- traced runs (T-205)

fn has_file(files: &BTreeSet<std::path::PathBuf>, rel: &str) -> bool {
    files
        .iter()
        .any(|path| path.is_absolute() && path.ends_with(rel))
}

fn same_path(a: &Path, b: &Path) -> bool {
    fs::canonicalize(a).unwrap() == fs::canonicalize(b).unwrap()
}

/// A package with two lib test modules and an integration test that reads a
/// fixture with `include_str!`.
fn write_traced_demo(root: &Path) {
    write_file(
        root,
        "Cargo.toml",
        r#"[package]
name = "demo"
version = "0.1.0"
edition = "2021"
"#,
    );
    write_file(
        root,
        "src/lib.rs",
        r#"pub mod helper;

pub mod alpha {
    #[cfg(test)]
    mod tests {
        #[test]
        fn alpha_ok() {
            assert_eq!(crate::helper::two(), 2);
        }
    }
}

pub mod beta {
    #[cfg(test)]
    mod tests {
        #[test]
        fn beta_ok() {}
    }
}
"#,
    );
    write_file(root, "src/helper.rs", "pub fn two() -> i32 { 2 }\n");
    write_file(root, "tests/fixtures/data.txt", "fixture text\n");
    write_file(
        root,
        "tests/reads_fixture.rs",
        r#"const DATA: &str = include_str!("fixtures/data.txt");

#[test]
fn reads_fixture() {
    assert_eq!(DATA.trim(), "fixture text");
    assert_eq!(demo::helper::two(), 2);
}
"#,
    );
}

#[test]
fn traced_build_finds_executables_and_dep_info() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_traced_demo(root);

    let test_unit = make_unit(
        "rust:demo:test:reads_fixture",
        "test",
        "demo",
        "reads_fixture",
    );
    let alpha = make_unit("rust:demo:lib:alpha::tests", "lib", "demo", "alpha::tests");
    let doc = make_unit("rust:demo:doc", "doc", "demo", "");
    let project = demo_project(vec![test_unit.clone(), alpha.clone(), doc.clone()]);

    let build = RustBuild::build(
        root,
        &project,
        &[&test_unit, &alpha, &doc],
        &[],
        Echo::Silent,
    )
    .unwrap();
    assert_eq!(build.failed(&test_unit), None);

    for unit in [&test_unit, &alpha] {
        let binary = build.binary(unit).expect("test executable");
        assert!(binary.executable.is_file(), "{:?}", binary.executable);
        // `target/debug/deps/` in the classic layout, the unit's `out/`
        // folder under the build dir in the newer one: the dep-info sits
        // next to the executable in both.
        let dep_info = binary.dep_info.as_ref().expect("dep-info file");
        assert!(dep_info.is_file(), "{dep_info:?}");
        assert_eq!(dep_info, &binary.executable.with_extension("d"));
        assert!(same_path(&binary.package_dir, root));
        assert!(binary.untraceable.is_none(), "{:?}", binary.untraceable);
    }
    // Doc tests have no executable and are not run directly.
    assert!(build.binary(&doc).is_none());
    assert!(build.unit_command(&doc).is_none());
}

#[test]
fn traced_unit_inputs_hold_its_sources_and_include_str_files() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_traced_demo(root);

    let test_unit = make_unit(
        "rust:demo:test:reads_fixture",
        "test",
        "demo",
        "reads_fixture",
    );
    let alpha = make_unit("rust:demo:lib:alpha::tests", "lib", "demo", "alpha::tests");
    let project = demo_project(vec![test_unit.clone(), alpha.clone()]);
    let build = RustBuild::build(root, &project, &[&test_unit, &alpha], &[], Echo::Silent).unwrap();

    let inputs = build.unit_inputs(&test_unit);
    assert!(inputs.untraceable.is_none(), "{:?}", inputs.untraceable);
    assert_eq!(
        inputs.executable.as_ref(),
        Some(&build.binary(&test_unit).unwrap().executable)
    );
    // The test's own source and the file it includes with `include_str!`.
    assert!(
        has_file(&inputs.files, "tests/reads_fixture.rs"),
        "{:?}",
        inputs.files
    );
    assert!(
        has_file(&inputs.files, "tests/fixtures/data.txt"),
        "{:?}",
        inputs.files
    );
    // The library it links, from the library's own dep-info.
    assert!(has_file(&inputs.files, "src/lib.rs"), "{:?}", inputs.files);
    assert!(
        has_file(&inputs.files, "src/helper.rs"),
        "{:?}",
        inputs.files
    );
    // The manifests.
    assert!(has_file(&inputs.files, "Cargo.toml"), "{:?}", inputs.files);
    assert!(has_file(&inputs.files, "Cargo.lock"), "{:?}", inputs.files);

    let lib_inputs = build.unit_inputs(&alpha);
    assert!(
        lib_inputs.untraceable.is_none(),
        "{:?}",
        lib_inputs.untraceable
    );
    assert!(
        has_file(&lib_inputs.files, "src/lib.rs"),
        "{:?}",
        lib_inputs.files
    );
    assert!(
        has_file(&lib_inputs.files, "src/helper.rs"),
        "{:?}",
        lib_inputs.files
    );

    let missing = make_unit("rust:other:test:x", "test", "other", "x");
    assert!(build.unit_inputs(&missing).untraceable.is_some());
}

#[test]
fn traced_unit_command_runs_the_executable_directly() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_traced_demo(root);

    let test_unit = make_unit(
        "rust:demo:test:reads_fixture",
        "test",
        "demo",
        "reads_fixture",
    );
    let alpha = make_unit("rust:demo:lib:alpha::tests", "lib", "demo", "alpha::tests");
    let project = demo_project(vec![test_unit.clone(), alpha.clone()]);
    let build = RustBuild::build(root, &project, &[&test_unit, &alpha], &[], Echo::Silent).unwrap();

    let exe = build
        .binary(&test_unit)
        .unwrap()
        .executable
        .to_string_lossy()
        .into_owned();
    let command = build.unit_command(&test_unit).expect("command");
    assert!(command.command.contains(&exe), "{}", command.command);
    assert!(
        !command.command.contains("cargo test"),
        "{}",
        command.command
    );
    assert!(
        !command.command.contains("CARGO_MANIFEST_DIR"),
        "{}",
        command.command
    );
    assert!(
        command
            .env
            .iter()
            .any(|(name, _)| name == "CARGO_MANIFEST_DIR")
    );
    assert!(same_path(&command.cwd, root));
    assert_eq!(command.report, None);

    // A lib unit runs only the tests of its module.
    let lib = build.unit_command(&alpha).expect("lib command");
    let lib_exe = build
        .binary(&alpha)
        .unwrap()
        .executable
        .to_string_lossy()
        .into_owned();
    assert!(lib.command.contains(&lib_exe), "{}", lib.command);
    assert!(lib.command.contains("--exact"), "{}", lib.command);
    assert!(
        lib.command.contains("alpha::tests::alpha_ok"),
        "{}",
        lib.command
    );
    assert!(!lib.command.contains("beta"), "{}", lib.command);

    // The trait method builds the one unit and gives the same command.
    let alone = RustRunner::default()
        .unit_command(root, &project, &test_unit, &root.join("report"))
        .unwrap()
        .expect("command from the trait");
    assert!(alone.command.contains(&exe), "{}", alone.command);
}

#[test]
fn traced_build_failure_fails_the_package_units() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(
        root,
        "Cargo.toml",
        "[package]\nname = \"broken\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write_file(
        root,
        "src/lib.rs",
        "pub fn broken() -> i32 { \"not an int\" }\n",
    );
    write_file(root, "tests/one.rs", "#[test]\nfn one() {}\n");

    let one = make_unit("rust:broken:test:one", "test", "broken", "one");
    let project = demo_project(vec![one.clone()]);
    let build = RustBuild::build(root, &project, &[&one], &[], Echo::Silent).unwrap();
    assert!(build.failed(&one).is_some());
    assert!(build.unit_command(&one).is_none());
}

#[test]
fn parse_dep_info_lists_every_prerequisite_once() {
    let text = r"C:\w\target\debug\deps\demo-0a1b.d: tests\a.rs tests\fixtures\data\ file.txt C:\w\src\lib.rs

C:\w\target\debug\deps\demo-0a1b.exe: tests\a.rs tests\fixtures\data\ file.txt C:\w\src\lib.rs

tests\a.rs:
tests\fixtures\data\ file.txt:
C:\w\src\lib.rs:

# env-dep:CARGO_PKG_NAME=demo
";
    assert_eq!(
        parse_dep_info(text),
        vec![
            r"tests\a.rs".to_string(),
            r"tests\fixtures\data file.txt".to_string(),
            r"C:\w\src\lib.rs".to_string(),
        ]
    );
    let unix =
        "/w/target/debug/deps/demo-0a1b: /w/src/lib.rs src/a.rs\n\n/w/src/lib.rs:\nsrc/a.rs:\n";
    assert_eq!(parse_dep_info(unix), vec!["/w/src/lib.rs", "src/a.rs"]);
    assert!(parse_dep_info("").is_empty());
}

#[test]
fn read_dep_info_makes_relative_paths_absolute() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(root, "src/lib.rs", "");
    write_file(
        root,
        "deps/demo-1.d",
        "out/demo-1.d: src/lib.rs src/gone.rs\n",
    );
    let files = read_dep_info(&root.join("deps/demo-1.d"), &[root]).unwrap();
    assert!(files.contains(&root.join("src/lib.rs")));
    assert!(files.contains(&root.join("src/gone.rs")));
    assert!(read_dep_info(&root.join("deps/missing.d"), &[root]).is_err());
}

#[test]
fn read_artifacts_reads_compiler_artifacts_only() {
    let stdout = r#"{"reason":"compiler-artifact","package_id":"path+file:///C:/w#demo@0.1.0","manifest_path":"C:\\w\\Cargo.toml","target":{"kind":["test"],"crate_types":["bin"],"name":"a","src_path":"C:\\w\\tests\\a.rs","test":true},"profile":{"test":true},"features":[],"filenames":["C:\\w\\target\\debug\\deps\\a-0a1b.exe"],"executable":"C:\\w\\target\\debug\\deps\\a-0a1b.exe","fresh":true}
{"reason":"compiler-artifact","package_id":"registry+https://github.com/rust-lang/crates.io-index#serde@1.0.0","manifest_path":"C:\\r\\serde\\Cargo.toml","target":{"kind":["lib"],"name":"serde"},"profile":{"test":false},"filenames":["C:\\w\\target\\debug\\deps\\libserde-1.rlib"],"executable":null,"fresh":true}
{"reason":"build-finished","success":true}
not json
"#;
    let artifacts = read_artifacts(stdout);
    assert_eq!(artifacts.len(), 2);
    assert_eq!(artifacts[0].name, "a");
    assert_eq!(artifacts[0].kinds, vec!["test"]);
    assert!(artifacts[0].test);
    assert!(artifacts[0].is_local());
    assert_eq!(
        artifacts[0].executable.as_deref(),
        Some(Path::new(r"C:\w\target\debug\deps\a-0a1b.exe"))
    );
    assert!(!artifacts[1].test);
    assert!(!artifacts[1].is_local());
    assert_eq!(artifacts[1].executable, None);
}

#[test]
fn lib_filter_args_pick_exact_names_or_a_prefix() {
    let all: Vec<String> = [
        "top",
        "alpha::tests::one",
        "alpha::tests::sub::two",
        "outer::alpha::tests::three",
        "beta::tests::four",
    ]
    .map(str::to_string)
    .to_vec();

    assert_eq!(
        lib_filter_args(&all, "alpha::tests"),
        vec!["--exact", "alpha::tests::one", "alpha::tests::sub::two"]
    );
    assert_eq!(lib_filter_args(&all, ""), vec!["--exact", "top"]);
    // No test of the module: a filter that matches no test name.
    assert_eq!(
        lib_filter_args(&all, "gamma::tests"),
        vec!["--exact", "gamma::tests::"]
    );

    // Too many names for one command line: a prefix filter that skips the
    // tests which only contain it.
    let mut many = all.clone();
    let long = "x".repeat(200);
    for i in 0..(MAX_EXACT_FILTER_LEN / 200 + 1) {
        many.push(format!("alpha::tests::{long}{i}"));
    }
    assert_eq!(
        lib_filter_args(&many, "alpha::tests"),
        vec!["alpha::tests::", "--skip", "outer::alpha::tests::three"]
    );
}

// ------------------------------------- the dep-info of a program (T-284)

/// The artifact of the program `demo-app`, with the mixed `/` and `\` cargo
/// reports on Windows.
fn program_artifact(root: &Path) -> Artifact {
    let reported = if cfg!(windows) {
        format!("{}/target\\debug/demo-app.exe", root.display())
    } else {
        format!("{}/target/debug/demo-app", root.display())
    };
    Artifact {
        package_id: "path+file:///C:/w#demo-app@0.1.0".to_string(),
        manifest_path: root.join("Cargo.toml"),
        kinds: vec!["bin".to_string()],
        name: "demo-app".to_string(),
        test: false,
        filenames: vec![reported.clone().into()],
        executable: Some(reported.into()),
    }
}

/// Writes one hash folder of the cargo 1.100 layout; returns its program and
/// its dep-info file.
fn write_hash_folder(
    root: &Path,
    hash: &str,
    program: &str,
    source: &str,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let out = format!("target/debug/build/demo-app/{hash}/out");
    let exe = format!("{out}/demo_app{}", std::env::consts::EXE_SUFFIX);
    let dep_info = format!("{out}/demo_app.d");
    write_file(root, &exe, program);
    write_file(root, &dep_info, &format!("{exe}: {source}\n\n{source}:\n"));
    (root.join(exe), root.join(dep_info))
}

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
    let build = RustBuild::build(root, &project, &[&unit], &[], Echo::Silent).unwrap();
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

/// Every `VAR|name=value` line of `output` whose variable cargo sets for a
/// test program.
fn cargo_vars(output: &str) -> BTreeSet<String> {
    output
        .lines()
        .filter_map(|line| line.split_once("VAR|").map(|(_, var)| var.to_string()))
        .collect()
}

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
    let build = RustBuild::build(root, &project, &[&unit], &[], Echo::Silent).unwrap();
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

// ------------------------------------- [test_select] rust_args (T-327)

/// A crate whose tests in the lib, in `tests/` and in the docs exist only
/// with the feature `x`; they and the program use `src/extra.rs`.
fn write_feature_demo(root: &Path) {
    write_file(
        root,
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\nx = []\n\n[[test]]\nname = \"needs_x\"\nrequired-features = [\"x\"]\n",
    );
    write_file(
        root,
        "src/lib.rs",
        "#[cfg(feature = \"x\")]\npub mod extra;\n\n#[cfg(all(test, feature = \"x\"))]\nmod tests {\n    #[test]\n    fn uses_extra() { assert_eq!(crate::extra::two(), 2); }\n}\n",
    );
    write_file(
        root,
        "src/extra.rs",
        "/// ```\n/// assert_eq!(demo::extra::two(), 2);\n/// ```\npub fn two() -> i32 { 2 }\n",
    );
    write_file(
        root,
        "src/main.rs",
        "#[cfg(feature = \"x\")]\nmod tool;\n\nfn main() {\n    #[cfg(feature = \"x\")]\n    tool::go();\n}\n",
    );
    write_file(root, "src/tool.rs", "pub fn go() { println!(\"x\"); }\n");
    write_file(
        root,
        "tests/needs_x.rs",
        "#[test]\nfn uses_extra() { assert_eq!(demo::extra::two(), 2); }\n",
    );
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
    let without = RustBuild::build(root, &project, &[&lib], &[], Echo::Silent).unwrap();
    assert!(!has_file(&without.unit_inputs(&lib).files, "src/extra.rs"));
    let command = without.unit_command(&lib).expect("command");
    assert!(!command.command.contains("uses_extra"));

    let args = ["--features".to_string(), "x".to_string()];
    let build = RustBuild::build(root, &project, &[&test_unit, &lib], &args, Echo::Silent).unwrap();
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
