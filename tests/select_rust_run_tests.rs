use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use phase::runner::Echo;
use phase::select::rust::RustGraph;
use phase::select::rust_run::{
    Artifact, LibTests, MAX_EXACT_FILTER_LEN, RunFindings, RustBuild, RustRunner, ScriptRun,
    cargo_config, count_tests_run, doc_inputs, find_dep_info, format_step_line, parse_dep_info,
    parse_test_list, read_artifacts, read_dep_info, read_script_runs, rerun_paths, script_inputs,
};
use phase::select::{
    Deps, FileUniverse, Project, RunSpec, Stack, StackGraph, StackRunner, TestUnit, UnitResult,
};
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
        left_out_targets: Vec::new(),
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

/// The tests in `names`, assigned to the units of `modules` and the rest unit.
fn assigned(names: &[&str], modules: &[&str]) -> LibTests {
    LibTests::assign(
        names.iter().map(ToString::to_string).collect(),
        &modules.iter().map(ToString::to_string).collect(),
    )
}

#[test]
fn every_listed_test_belongs_to_the_longest_matching_module_or_the_rest() {
    let listing = "\
top_level: test
alpha::tests::one: test
alpha::tests::sub::two: test
alpha::tests::sub::deep::three: test
alpha::tests_extra::other: test
report::tests::it_works: test
alpha::tests::bench_one: benchmark
";
    let names = parse_test_list(listing);
    assert_eq!(names.len(), 7, "{names:?}");
    let modules = ["alpha::tests", "alpha::tests::sub", "gamma::tests"];
    let tests = LibTests::assign(names, &modules.map(str::to_string).into());

    assert_eq!(
        tests.of("alpha::tests"),
        ["alpha::tests::one", "alpha::tests::bench_one"]
    );
    assert_eq!(
        tests.of("alpha::tests::sub"),
        ["alpha::tests::sub::two", "alpha::tests::sub::deep::three"]
    );
    assert!(tests.of("gamma::tests").is_empty());
    assert_eq!(
        tests.of(""),
        [
            "top_level",
            "alpha::tests_extra::other",
            "report::tests::it_works"
        ]
    );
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
        &FileUniverse::default(),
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
    let build = RustBuild::build(
        root,
        &project,
        &[&test_unit, &alpha],
        &FileUniverse::default(),
        &[],
        Echo::Silent,
    )
    .unwrap();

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
    let build = RustBuild::build(
        root,
        &project,
        &[&test_unit, &alpha],
        &FileUniverse::default(),
        &[],
        Echo::Silent,
    )
    .unwrap();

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
    let build = RustBuild::build(
        root,
        &project,
        &[&one],
        &FileUniverse::default(),
        &[],
        Echo::Silent,
    )
    .unwrap();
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
fn filter_args_pick_exact_names_or_a_prefix() {
    let all = [
        "top",
        "alpha::tests::one",
        "alpha::tests::sub::two",
        "outer::alpha::tests::three",
        "beta::tests::four",
    ];
    let modules = ["alpha::tests", "beta::tests", "gamma::tests"];
    let tests = assigned(&all, &modules);
    assert_eq!(
        tests.filter_args("alpha::tests"),
        ["--exact", "alpha::tests::one", "alpha::tests::sub::two"]
    );
    assert_eq!(
        tests.filter_args(""),
        ["--exact", "top", "outer::alpha::tests::three"]
    );
    // No test of the module: a filter that matches no test name.
    assert_eq!(
        tests.filter_args("gamma::tests"),
        ["--exact", "gamma::tests::"]
    );
    assert_eq!(assigned(&[], &[]).filter_args(""), ["--exact", "::"]);
}

#[test]
fn a_list_that_is_too_long_leaves_no_test_out() {
    let long = "x".repeat(200);
    let count = MAX_EXACT_FILTER_LEN / 200 + 1;
    let many = |module: &str| -> Vec<String> {
        (0..count).map(|i| format!("{module}::{long}{i}")).collect()
    };

    // A module unit: a prefix filter that skips the tests of other units.
    let mut names = many("alpha::tests");
    names.push("outer::alpha::tests::three".to_string());
    names.push("alpha::tests::nested::four".to_string());
    // `--skip` matches a part of a name: this one would leave out a test of
    // the unit itself, so it runs twice instead.
    names.push("alpha::tests::nested::a".to_string());
    names.push("alpha::tests::x::alpha::tests::nested::ab".to_string());
    let modules = ["alpha::tests", "alpha::tests::nested"].map(str::to_string);
    let tests = LibTests::assign(names, &modules.into());
    assert_eq!(
        tests.filter_args("alpha::tests"),
        [
            "alpha::tests::",
            "--skip",
            "outer::alpha::tests::three",
            "--skip",
            "alpha::tests::nested::four"
        ]
    );

    // The skipped names are limited too.
    let mut names = many("alpha::tests");
    names.extend(many("outer::alpha::tests"));
    let tests = LibTests::assign(names, &["alpha::tests".to_string()].into());
    let args = tests.filter_args("alpha::tests");
    let len: usize = args.iter().map(|arg| arg.len() + 1).sum();
    assert!(args.len() > 1 && len <= MAX_EXACT_FILTER_LEN, "{len}");

    // The rest unit runs the whole test program.
    let tests = LibTests::assign(many("report::tests"), &BTreeSet::new());
    assert!(tests.filter_args("").is_empty());
}

// ------------------------------------- each lib test runs once (T-352)

/// A library with tests that no module unit has: in a module that a macro
/// declares (GitHub #49) and its child, at the top level next to a test
/// module, and in an inline module without `cfg(test)`. Every test writes its
/// name to `ran.txt`.
fn write_hidden_tests_demo(root: &Path) -> Project {
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            r#"macro_rules! declare {
    ($name:ident) => {
        pub mod $name;
    };
}
declare!(report);

#[cfg(test)]
fn ran(name: &str) {
    use std::io::Write;
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/ran.txt");
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    file.write_all(format!("{name}\n").as_bytes()).unwrap();
}

#[cfg(test)]
mod tests {
    #[test]
    fn outer() {
        crate::ran("tests::outer");
    }

    #[cfg(test)]
    mod nested {
        #[test]
        fn inner() {
            crate::ran("tests::nested::inner");
        }
    }
}

pub mod inline {
    #[test]
    fn without_cfg() {
        crate::ran("inline::without_cfg");
    }
}

#[test]
fn top_level() {
    ran("top_level");
}
"#,
        ),
        (
            "src/report.rs",
            "pub mod child;\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn it_works() {\n        crate::ran(\"report::tests::it_works\");\n    }\n}\n",
        ),
        (
            "src/report/child.rs",
            "#[cfg(test)]\nmod tests {\n    #[test]\n    fn deep() {\n        crate::ran(\"report::child::tests::deep\");\n    }\n}\n",
        ),
    ];
    for (rel, content) in files {
        write_file(root, rel, content);
    }
    let universe = FileUniverse::from_entries(files.map(|(rel, _)| (rel, "blob")));
    let mut projects = RustGraph::default().discover(&universe, root).unwrap();
    assert_eq!(projects.len(), 1, "{projects:?}");
    projects.remove(0)
}

fn lib_units(project: &Project) -> Vec<&TestUnit> {
    let units: Vec<&TestUnit> = project
        .units
        .iter()
        .filter(|unit| unit.run.kind == "lib")
        .collect();
    let ids: Vec<&str> = units.iter().map(|unit| unit.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "rust:demo:lib",
            "rust:demo:lib:tests",
            "rust:demo:lib:tests::nested"
        ]
    );
    units
}

fn hidden_tests() -> RunFindings {
    RunFindings {
        rest: vec![(
            "rust:demo:lib".to_string(),
            [
                "inline::without_cfg",
                "report::child::tests::deep",
                "report::tests::it_works",
            ]
            .map(str::to_string)
            .to_vec(),
        )],
        ..RunFindings::default()
    }
}

#[test]
fn untraced_lib_units_run_every_test_of_the_library_once() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let project = write_hidden_tests_demo(root);
    let units = lib_units(&project);

    let (results, findings) = RustRunner::default()
        .run_with_findings(root, &project, &units, Echo::Silent)
        .unwrap();
    assert!(results.iter().all(|result| result.passed), "{results:?}");
    let ran = fs::read_to_string(root.join("ran.txt")).unwrap();
    let mut ran: Vec<&str> = ran.lines().collect();
    ran.sort_unstable();
    assert_eq!(
        ran,
        [
            "inline::without_cfg",
            "report::child::tests::deep",
            "report::tests::it_works",
            "tests::nested::inner",
            "tests::outer",
            "top_level",
        ]
    );
    assert_eq!(findings, hidden_tests());
}

#[test]
fn the_traced_rest_unit_leaves_out_the_tests_of_units_that_are_not_selected() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let project = write_hidden_tests_demo(root);
    let rest = lib_units(&project)[0];

    let build = RustBuild::build(
        root,
        &project,
        &[rest],
        &FileUniverse::default(),
        &[],
        Echo::Silent,
    )
    .unwrap();
    let command = build.unit_command(rest).expect("command").command;
    for name in [
        "--exact",
        "top_level",
        "inline::without_cfg",
        "report::tests::it_works",
        "report::child::tests::deep",
    ] {
        assert!(command.contains(name), "{name}: {command}");
    }
    for name in ["tests::outer", "tests::nested"] {
        assert!(!command.contains(name), "{name}: {command}");
    }
    assert_eq!(build.lib_findings(&[rest]), hidden_tests());
}

#[test]
fn a_test_program_that_cannot_list_its_tests_fails_the_lib_units() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(
        root,
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\nharness = false\n",
    );
    write_file(
        root,
        "src/lib.rs",
        "#[cfg(test)]\nfn main() {\n    std::process::exit(1);\n}\n",
    );
    let rest = make_unit("rust:demo:lib", "lib", "demo", "");
    let project = demo_project(vec![rest.clone()]);

    let build = RustBuild::build(
        root,
        &project,
        &[&rest],
        &FileUniverse::default(),
        &[],
        Echo::Silent,
    )
    .unwrap();
    assert_eq!(build.failed(&rest), None);
    assert_eq!(build.unit_command(&rest), None);
    assert_eq!(build.lib_findings(&[&rest]), RunFindings::default());

    let (results, findings) = RustRunner::default()
        .run_with_findings(root, &project, &[&rest], Echo::Silent)
        .unwrap();
    assert_eq!(results.len(), 1);
    assert!(!results[0].passed);
    assert_eq!(findings, RunFindings::default());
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

// ----------------- bins, examples, benches and skip-on-rerun (T-353)

#[test]
fn bin_with_tests_behind_a_macro_runs_untraced_and_traced() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/main.rs",
            "macro_rules! declare {\n    ($name:ident) => {\n        mod $name;\n    };\n}\ndeclare!(checks);\nfn main() {}\n",
        ),
        (
            "src/checks.rs",
            r#"#[cfg(test)]
mod tests {
    #[test]
    fn hidden_in_bin() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/ran.txt");
        std::fs::write(path, "ok\n").unwrap();
    }
}
"#,
        ),
    ];
    for (rel, content) in files {
        write_file(root, rel, content);
    }
    let universe = FileUniverse::from_entries(files.map(|(rel, _)| (rel, "blob")));
    let mut projects = RustGraph::default().discover(&universe, root).unwrap();
    assert_eq!(projects.len(), 1);
    let project = projects.remove(0);
    let unit = project
        .units
        .iter()
        .find(|u| u.id == "rust:demo:bin:demo")
        .expect("bin unit");

    let results = RustRunner::default()
        .run(root, &project, &[unit], Echo::Silent)
        .unwrap();
    assert_eq!(results.len(), 1);
    assert!(results[0].passed);
    assert_eq!(fs::read_to_string(root.join("ran.txt")).unwrap(), "ok\n");

    fs::remove_file(root.join("ran.txt")).unwrap();
    let build = RustBuild::build(
        root,
        &project,
        &[unit],
        &FileUniverse::default(),
        &[],
        Echo::Silent,
    )
    .unwrap();
    assert_eq!(build.failed(unit), None);
    let inputs = build.unit_inputs(unit);
    assert_eq!(inputs.untraceable, None);
    assert!(has_file(&inputs.files, "src/main.rs"), "{:?}", inputs.files);
    assert!(
        has_file(&inputs.files, "src/checks.rs"),
        "{:?}",
        inputs.files
    );
    let command = build.unit_command(unit).expect("bin command");
    let options = command.env.iter().fold(
        phase::runner::RunOptions::new().cwd(&command.cwd),
        |options, (name, value)| options.env(name, value),
    );
    let outcome = phase::runner::run_shell(&command.command, &options).unwrap();
    assert!(outcome.success(), "{}{}", outcome.stdout, outcome.stderr);
    assert_eq!(fs::read_to_string(root.join("ran.txt")).unwrap(), "ok\n");

    // Failing hidden test fails the bin unit.
    write_file(
        root,
        "src/checks.rs",
        "#[cfg(test)]\nmod tests {\n    #[test]\n    fn hidden_in_bin() {\n        panic!(\"boom\");\n    }\n}\n",
    );
    let results = RustRunner::default()
        .run(root, &project, &[unit], Echo::Silent)
        .unwrap();
    assert!(!results[0].passed);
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

struct DirectTracer;

impl phase::select::trace::Tracer for DirectTracer {
    fn check(&self) -> Result<(), String> {
        Ok(())
    }

    fn run(
        &self,
        command: &str,
        options: &phase::runner::RunOptions,
        _log_dir: &Path,
    ) -> Result<(phase::runner::RunOutcome, phase::select::trace::TraceLog), phase::error::PhaseError>
    {
        let outcome = phase::runner::run_shell(command, options)?;
        Ok((outcome, phase::select::trace::TraceLog::default()))
    }
}

#[test]
fn bin_without_tests_runs_once_then_is_skipped() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test User"]);
    write_file(root, ".gitignore", "target/\n");
    write_file(
        root,
        "Cargo.toml",
        "[package]\nname = \"plain\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write_file(root, "src/main.rs", "fn main() {}\n");
    write_file(root, "phase.toml", "live_check_cmd = \"true\"\n");
    let lock = std::process::Command::new("cargo")
        .arg("generate-lockfile")
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        lock.status.success(),
        "cargo generate-lockfile failed: {}",
        String::from_utf8_lossy(&lock.stderr)
    );
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "initial commit"]);

    let ctx = phase::cmd::Ctx {
        json: true,
        dir: root.to_path_buf(),
        quiet: true,
    };
    let tracers = || Box::new(DirectTracer) as Box<dyn phase::select::trace::Tracer>;
    let ids = |report: &phase::cmd::Report, key: &str| -> Vec<String> {
        report.data[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_string())
            .collect()
    };

    // First run builds and runs the empty bin test binary and records its pass.
    let first = phase::cmd::test_changed::run_with_tracer(
        &phase::cli::TestChangedArgs::default(),
        &ctx,
        &tracers,
    )
    .unwrap();
    assert!(first.failed.is_none(), "{}", first.human);
    assert_eq!(ids(&first, "selected"), ["rust:plain:bin:plain"]);
    assert!(ids(&first, "skipped").is_empty());

    // Second run with nothing changed skips it.
    let second = phase::cmd::test_changed::run_with_tracer(
        &phase::cli::TestChangedArgs::default(),
        &ctx,
        &tracers,
    )
    .unwrap();
    assert!(second.failed.is_none(), "{}", second.human);
    assert!(ids(&second, "selected").is_empty(), "{}", second.data);
    assert_eq!(ids(&second, "skipped"), ["rust:plain:bin:plain"]);

    // Changing src/main.rs selects it again.
    write_file(root, "src/main.rs", "fn main() { let _ = 1; }\n");
    let after_edit = phase::cmd::test_changed::run_with_tracer(
        &phase::cli::TestChangedArgs {
            dry_run: true,
            ..phase::cli::TestChangedArgs::default()
        },
        &ctx,
        &tracers,
    )
    .unwrap();
    assert_eq!(ids(&after_edit, "selected"), ["rust:plain:bin:plain"]);
}

// ------------------------------------- doc units (T-357)

#[test]
fn the_number_of_doc_tests_is_added_up() {
    assert_eq!(
        count_tests_run("\nrunning 0 tests\n\ntest result: ok.\n"),
        Some(0)
    );
    assert_eq!(
        count_tests_run("running 2 tests\r\ntest a ... ok\r\n\r\nrunning 1 test\r\n"),
        Some(3)
    );
    assert_eq!(count_tests_run(""), None);
    assert_eq!(
        count_tests_run("running many tests\nrunning 3 testers\n"),
        None
    );
}

#[test]
fn a_run_says_how_many_doc_tests_ran() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_feature_demo(root);
    let doc = make_unit("rust:demo:doc", "doc", "demo", "");
    let project = demo_project(vec![doc.clone()]);
    let count = |args: &[String]| {
        let (results, findings) = RustRunner::new(args.to_vec())
            .run_with_findings(root, &project, &[&doc], Echo::Silent)
            .unwrap();
        assert!(results[0].passed);
        findings.doc_tests.get(&doc.id).copied()
    };
    assert_eq!(count(&[]), Some(0));
    assert_eq!(count(&["--all-features".to_string()]), Some(1));
}

/// A workspace in `ws/` whose member `app` uses the package `shared/` beside
/// it. The member `other` has a build script and nothing uses it.
fn write_doc_workspace(root: &Path) -> FileUniverse {
    let manifest = |name: &str, rest: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{rest}")
    };
    let files = [
        (
            "ws/Cargo.toml",
            "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"other\"]\n".to_string(),
        ),
        ("ws/docs/deep/guide.md", "text\n".to_string()),
        (
            "ws/app/Cargo.toml",
            manifest(
                "app",
                "\n[dependencies]\nshared = { path = \"../../shared\" }\n",
            ),
        ),
        ("ws/app/src/lib.rs", String::new()),
        ("ws/other/Cargo.toml", manifest("other", "")),
        ("ws/other/build.rs", "fn main() {}\n".to_string()),
        ("ws/other/src/lib.rs", String::new()),
        ("shared/Cargo.toml", manifest("shared", "")),
        ("shared/src/lib.rs", String::new()),
        ("README.md", "text\n".to_string()),
    ];
    for (path, content) in &files {
        write_file(root, path, content);
    }
    FileUniverse::from_entries(files.iter().map(|(path, _)| (*path, "blob")))
}

#[test]
fn doc_inputs_hold_the_workspace_and_the_packages_beside_it() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let universe = write_doc_workspace(root);
    let mut app = make_unit("rust:app:doc", "doc", "app", "");
    app.deps = Deps::Files(BTreeSet::from(["ignored/notes.md".to_string()]));
    let other = make_unit("rust:other:doc", "doc", "other", "");
    let mut project = demo_project(vec![app.clone(), other.clone()]);
    project.dir = "ws".to_string();
    let inputs = |unit: &TestUnit, universe: &FileUniverse, count| {
        doc_inputs(root, &project, unit, universe, &[], count)
    };

    let found = inputs(&app, &universe, Some(0)).unwrap();
    assert_eq!(found.manifest, "ws/app/Cargo.toml");
    let mut files: BTreeSet<String> = universe
        .iter()
        .map(|(path, _)| path.to_string())
        .filter(|path| path != "README.md")
        .collect();
    files.insert("ignored/notes.md".to_string());
    files.insert("ws/Cargo.lock".to_string());
    assert_eq!(found.files, files);
    let folders = [
        "shared",
        "shared/src",
        "ws",
        "ws/app",
        "ws/app/src",
        "ws/docs",
        "ws/docs/deep",
        "ws/other",
        "ws/other/src",
    ];
    assert_eq!(found.folders, folders.map(str::to_string).into());
    assert!(has_file(&found.config.absent, "ws/.cargo/config.toml"));

    // Everything phase cannot be sure of.
    let why = |unit: &TestUnit, universe: &FileUniverse, count| {
        inputs(unit, universe, count).expect_err("the unit always runs")
    };
    assert!(why(&app, &universe, Some(1)).contains("ran 1 doc test,"));
    assert!(why(&app, &universe, None).contains("did not say"));
    assert!(why(&other, &universe, Some(0)).contains("build script of `other`"));
    let mut global = app.clone();
    global.deps = Deps::Global;
    assert!(why(&global, &universe, Some(0)).contains("not all known"));
    let unlisted = FileUniverse::from_entries(
        universe
            .iter()
            .filter(|(path, _)| !path.starts_with("shared/")),
    );
    assert!(why(&app, &unlisted, Some(0)).contains("shared/Cargo.toml"));

    // The build script of a package it uses counts too.
    write_file(root, "shared/build.rs", "fn main() {}\n");
    assert!(why(&app, &universe, Some(0)).contains("build script of `shared`"));
}

// ------------------------------ what a build depends on (T-399)

/// Those of `paths` that lie below `root`, relative to it with `/`.
fn below(root: &Path, paths: &BTreeSet<PathBuf>) -> BTreeSet<String> {
    paths
        .iter()
        .filter_map(|path| path.strip_prefix(root).ok())
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect()
}

fn names(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(ToString::to_string).collect()
}

/// Writes the package `name` with an empty library and `rest` in its manifest.
fn write_package(root: &Path, name: &str, rest: &str) {
    write_file(
        root,
        &format!("{name}/Cargo.toml"),
        &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{rest}"),
    );
    write_file(root, &format!("{name}/src/lib.rs"), "");
}

#[test]
fn units_depend_on_what_the_build_script_of_a_local_dependency_names() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(
        root,
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"dep\", \"other\"]\n",
    );
    write_package(
        root,
        "app",
        "\n[dependencies]\ndep = { path = \"../dep\" }\n",
    );
    write_file(root, "app/tests/uses.rs", "#[test]\nfn uses() {}\n");
    write_package(root, "dep", "");
    write_file(
        root,
        "dep/build.rs",
        r#"fn main() {
    let out = std::env::var("OUT_DIR").unwrap();
    println!("cargo:rerun-if-changed=gen.txt");
    println!("cargo::rerun-if-changed=data");
    println!("cargo::rerun-if-changed=../shared/table.txt");
    println!("cargo::rerun-if-changed=later.txt");
    println!("cargo::rerun-if-changed={out}");
    println!("cargo::rerun-if-changed={out}/missing.txt");
    println!("cargo::rerun-if-changed=../target/debug/missing.txt");
    println!("cargo::rerun-if-changed=../.git/HEAD");
    println!("cargo::rerun-if-env-changed=DEMO");
    std::fs::write(format!("{out}/made.txt"), "").unwrap();
}
"#,
    );
    write_package(root, "other", "");
    write_file(
        root,
        "other/build.rs",
        "fn main() {\n    println!(\"cargo::rerun-if-changed=other.txt\");\n}\n",
    );
    for path in [
        "dep/gen.txt",
        "dep/data/a.txt",
        "dep/data/sub/b.txt",
        "shared/table.txt",
        "other/other.txt",
    ] {
        write_file(root, path, "1\n");
    }
    let lib = make_unit("rust:app:lib", "lib", "app", "");
    let uses = make_unit("rust:app:test:uses", "test", "app", "uses");
    let project = demo_project(vec![lib.clone(), uses.clone()]);
    let inputs = || {
        let universe = FileUniverse::default();
        let build =
            RustBuild::build(root, &project, &[&lib, &uses], &universe, &[], Echo::Silent).unwrap();
        let [first, second] = [&lib, &uses].map(|unit| {
            let inputs = build.unit_inputs(unit);
            assert_eq!(inputs.untraceable, None);
            // Without the sources, which differ.
            let mut files = below(root, &inputs.files);
            files.retain(|path| path.ends_with(".txt"));
            let absent = below(root, &inputs.absent);
            (files, below(root, &inputs.folders), absent)
        });
        assert_eq!(first, second);
        first
    };
    let settings = [".cargo/config", ".cargo/config.toml"];

    let (files, folders, absent) = inputs();
    let expected = [
        "dep/data/a.txt",
        "dep/data/sub/b.txt",
        "dep/gen.txt",
        "shared/table.txt",
    ];
    assert_eq!(files, names(&expected));
    assert_eq!(folders, names(&["dep/data", "dep/data/sub"]));
    assert_eq!(absent, names(&[settings[0], settings[1], "dep/later.txt"]));

    fs::remove_file(root.join("dep/data/a.txt")).unwrap();
    write_file(root, "dep/data/new/c.txt", "1\n");
    write_file(root, "dep/later.txt", "1\n");
    let (files, folders, absent) = inputs();
    let expected = [
        "dep/data/new/c.txt",
        "dep/data/sub/b.txt",
        "dep/gen.txt",
        "dep/later.txt",
        "shared/table.txt",
    ];
    assert_eq!(files, names(&expected));
    let expected = ["dep/data", "dep/data/new", "dep/data/sub"];
    assert_eq!(folders, names(&expected));
    assert_eq!(absent, names(&settings));
}

#[test]
fn a_build_script_without_rerun_lines_depends_on_its_whole_package() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let script = "fn main() {\n    println!(\"cargo::rustc-check-cfg=cfg(demo)\");\n}\n";
    write_package(root, "tool", "");
    write_file(root, "tool/build.rs", script);
    write_file(root, "tool/notes/deep/a.txt", "1\n");
    // The package in the root of the workspace.
    write_package(root, ".", "\n[workspace]\nmembers = [\"tool\"]\n");
    let manifest = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    write_file(root, "Cargo.toml", &manifest.replace("\".\"", "\"demo\""));
    write_file(root, "build.rs", script);
    write_file(root, "docs/a.txt", "1\n");
    write_file(root, "ignored.log", "1\n");
    write_file(root, "fixtures/inner/Cargo.toml", "[package]\n");
    write_file(root, "fixtures/inner/a.txt", "1\n");
    let demo = make_unit("rust:demo:lib", "lib", "demo", "");
    let tool = make_unit("rust:tool:lib", "lib", "tool", "");
    let project = demo_project(vec![demo.clone(), tool.clone()]);
    let inputs = |universe: &FileUniverse| {
        let units = [&demo, &tool];
        let build = RustBuild::build(root, &project, &units, universe, &[], Echo::Silent).unwrap();
        units.map(|unit| {
            let inputs = build.unit_inputs(unit);
            assert_eq!(inputs.untraceable, None);
            (below(root, &inputs.files), below(root, &inputs.folders))
        })
    };

    // Git lists all but the ignored file. The packages below a package do not
    // count, nor does the target folder, even when git does not ignore it.
    let listed = [
        "Cargo.lock",
        "Cargo.toml",
        "build.rs",
        "docs/a.txt",
        "fixtures/inner/Cargo.toml",
        "fixtures/inner/a.txt",
        "src/lib.rs",
        "target/CACHEDIR.TAG",
        "tool/Cargo.toml",
        "tool/build.rs",
        "tool/notes/deep/a.txt",
        "tool/src/lib.rs",
    ];
    let universe = FileUniverse::from_entries(listed.map(|path| (path, "blob")));
    let [in_demo, in_tool] = inputs(&universe);
    let files = [
        "Cargo.lock",
        "Cargo.toml",
        "build.rs",
        "docs/a.txt",
        "src/lib.rs",
    ];
    let folders = ["", "docs", "fixtures", "src"];
    assert_eq!(in_demo, (names(&files), names(&folders)));
    let files = [
        "Cargo.lock",
        "Cargo.toml",
        "tool/Cargo.toml",
        "tool/build.rs",
        "tool/notes/deep/a.txt",
        "tool/src/lib.rs",
    ];
    let folders = ["tool", "tool/notes", "tool/notes/deep", "tool/src"];
    assert_eq!(in_tool, (names(&files), names(&folders)));

    // Git does not list the package: everything in its folder counts.
    let [(files, folders), _] = inputs(&FileUniverse::default());
    assert!(files.contains("ignored.log"), "{files:?}");
    assert!(folders.contains("fixtures/inner"), "{folders:?}");
    let in_target = |paths: &BTreeSet<String>| paths.iter().any(|path| path.starts_with("target"));
    assert!(!in_target(&files) && !in_target(&folders), "{files:?}");
}

/// The messages of cargo about the build script of the package in `dir`, whose
/// output is in `<root>/repo/target/debug/build/demo-1/output`.
fn script_messages(root: &Path, dir: &str, source: &str, output: &str) -> (Artifact, ScriptRun) {
    let build = "repo/target/debug/build/demo-1";
    write_file(root, &format!("{build}/output"), output);
    let artifact = Artifact {
        package_id: format!("{source}#demo@0.1.0"),
        manifest_path: root.join(dir).join("Cargo.toml"),
        kinds: vec!["custom-build".to_string()],
        name: "build-script-build".to_string(),
        test: false,
        filenames: Vec::new(),
        executable: None,
    };
    let run = ScriptRun {
        package_id: artifact.package_id.clone(),
        out_dir: root.join(build).join("out"),
    };
    (artifact, run)
}

const LOCAL: &str = "path+file:///repo";

#[test]
fn the_output_of_a_build_script_is_found_in_both_places() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(root, "repo/old.txt", "1\n");
    write_file(root, "repo/new.txt", "1\n");
    let universe = FileUniverse::default();
    let repo = root.join("repo");
    let (artifact, run) = script_messages(root, "repo", LOCAL, "cargo:rerun-if-changed=old.txt\n");
    let files = || {
        let artifacts = [artifact.clone()];
        let inputs = script_inputs(&repo, &universe, &artifacts, std::slice::from_ref(&run));
        assert_eq!(inputs.untraceable, None);
        assert!(inputs.absent.is_empty(), "{inputs:?}");
        below(&repo, &inputs.files)
    };
    assert_eq!(files(), names(&["old.txt"]));

    // Cargo 1.100. The target folder was moved after the script had run.
    let moved = root.join("before/out");
    let lines = format!(
        "cargo:rerun-if-changed=new.txt\ncargo:rerun-if-changed={}\n",
        moved.join("a.txt").display()
    );
    let folder = "repo/target/debug/build/demo-1/run";
    write_file(root, &format!("{folder}/stdout"), &lines);
    write_file(
        root,
        &format!("{folder}/root-output"),
        &moved.to_string_lossy(),
    );
    assert_eq!(files(), names(&["new.txt"]));
}

#[test]
fn a_script_that_names_its_whole_package_leaves_out_the_target_and_the_git_folder() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(root, "repo/Cargo.toml", "");
    write_file(root, "repo/src/lib.rs", "");
    write_file(root, "repo/.git/HEAD", "ref\n");
    write_file(root, "repo/sub/.git", "gitdir: x\n");
    write_file(root, "repo/target/debug/demo.exe", "1\n");
    let repo = root.join("repo");
    let universe = FileUniverse::default();
    let (artifact, run) = script_messages(root, "repo", LOCAL, "cargo:rerun-if-changed=.\n");
    // Cargo tags its target folder, but not one that was there before. The
    // folder around the repository can be the target folder of another project.
    for tag in [
        "repo/Cargo.toml",
        "CACHEDIR.TAG",
        "repo/target/CACHEDIR.TAG",
    ] {
        write_file(root, tag, "");
        let artifacts = [artifact.clone()];
        let inputs = script_inputs(&repo, &universe, &artifacts, std::slice::from_ref(&run));
        let expected = names(&["Cargo.toml", "src/lib.rs"]);
        assert_eq!(below(&repo, &inputs.files), expected, "{tag}");
        assert_eq!(below(&repo, &inputs.folders), names(&["", "src", "sub"]));
    }
}

#[cfg(windows)]
#[test]
fn a_folder_link_that_leads_back_ends_the_search() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(root, "repo/data/sub/a.txt", "1\n");
    let repo = root.join("repo");
    let link = std::process::Command::new("cmd")
        .args(["/D", "/C", "mklink", "/J", "back", ".."])
        .current_dir(repo.join("data/sub"))
        .output()
        .unwrap();
    assert!(link.status.success(), "{link:?}");
    let (artifact, run) = script_messages(root, "repo", LOCAL, "cargo:rerun-if-changed=data\n");
    let inputs = script_inputs(&repo, &FileUniverse::default(), &[artifact], &[run]);
    assert_eq!(below(&repo, &inputs.files), names(&["data/sub/a.txt"]));
    let expected = ["data", "data/sub", "data/sub/back"];
    assert_eq!(below(&repo, &inputs.folders), names(&expected));
}

#[test]
fn a_build_script_whose_output_is_unknown_makes_its_units_untraceable() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let universe = FileUniverse::default();
    let (artifact, run) = script_messages(root, "repo", LOCAL, "");
    let why = |artifacts: &[Artifact], runs: &[ScriptRun]| {
        let inputs = script_inputs(&root.join("repo"), &universe, artifacts, runs);
        inputs.untraceable.expect("untraceable")
    };
    let artifacts = [artifact];
    fs::remove_file(root.join("repo/target/debug/build/demo-1/output")).unwrap();
    let missing = why(&artifacts, std::slice::from_ref(&run));
    assert!(
        missing.starts_with("what the build script of `demo` reads is unknown: its output"),
        "{missing}"
    );
    assert!(why(&artifacts, &[]).contains("where its output is"));
    assert!(why(&[], &[run]).contains("where the package is"));
}

#[test]
fn of_a_package_from_a_registry_only_named_paths_in_the_repository_count() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let repo = root.join("repo");
    write_file(root, "repo/proto/a.proto", "1\n");
    write_file(root, "registry/demo/Cargo.toml", "");
    write_file(root, "registry/demo/build.rs", "");
    let proto = repo.join("proto");
    let lines = format!(
        "cargo:rerun-if-changed=build.rs\ncargo:rerun-if-changed=gone.txt\ncargo:rerun-if-changed={}\ncargo:rerun-if-changed={}\n",
        proto.display(),
        repo.join("gone.proto").display()
    );
    let source = "registry+https://github.com/rust-lang/crates.io-index";
    for (output, files, absent) in [(lines.as_str(), 1, 1), ("nothing for cargo\n", 0, 0)] {
        let (artifact, run) = script_messages(root, "registry/demo", source, output);
        let inputs = script_inputs(&repo, &FileUniverse::default(), &[artifact], &[run]);
        assert_eq!(inputs.untraceable, None);
        assert_eq!(inputs.files.len(), files, "{inputs:?}");
        assert_eq!(inputs.folders.len(), files, "{inputs:?}");
        assert_eq!(inputs.absent.len(), absent, "{inputs:?}");
        assert_eq!(has_file(&inputs.files, "proto/a.proto"), files == 1);
        assert_eq!(has_file(&inputs.absent, "repo/gone.proto"), absent == 1);
    }
}

#[test]
fn rerun_lines_follow_the_rules_of_cargo() {
    let output = b"cargo:rerun-if-changed=a.txt\r\n  cargo::rerun-if-changed=b c.txt  \nsee cargo:rerun-if-changed=no.txt\ncargo: rerun-if-changed=no.txt\ncargo:rerun-if-changed\ncargo:rerun-if-changed=\xff.txt\ncargo::rerun-if-env-changed=X\ncargo:rerun-if-changed=last";
    assert_eq!(rerun_paths(output).unwrap(), ["a.txt", "b c.txt", "last"]);
    // A script that names only a variable reads no file for cargo.
    assert_eq!(
        rerun_paths(b"cargo:rerun-if-env-changed=X\n"),
        Some(Vec::new())
    );
    assert_eq!(rerun_paths(b"cargo:rustc-cfg=x\nhello\n"), None);
    assert_eq!(rerun_paths(b""), None);
}

#[test]
fn read_script_runs_reads_build_script_messages_only() {
    let stdout = concat!(
        "   Compiling demo v0.1.0\n",
        r#"{"reason":"compiler-artifact","package_id":"path+file:///d#demo@0.1.0"}"#,
        "\n",
        r#"{"reason":"build-script-executed","package_id":"path+file:///d#demo@0.1.0","linked_libs":[],"env":[],"out_dir":"C:\\d\\out"}"#,
        "\n",
    );
    let run = ScriptRun {
        package_id: "path+file:///d#demo@0.1.0".to_string(),
        out_dir: PathBuf::from("C:\\d\\out"),
    };
    assert_eq!(read_script_runs(stdout), [run]);
}

#[test]
fn cargo_settings_come_from_every_folder_above_and_from_the_options() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cwd = root.join("a/b");
    write_file(root, "a/b/.cargo/config", "[env]\nX = \"1\"\n");
    write_file(
        root,
        ".cargo/config.toml",
        "include = [\"more.toml\", { path = \"../maybe.toml\", optional = true }]\n",
    );
    write_file(root, ".cargo/more.toml", "include = [\"config.toml\"]\n");
    write_file(root, "a/b/extra.toml", "[build]\njobs = 2\n");
    let args = ["--config", "extra.toml", "--config=net.offline=false"].map(str::to_string);

    let config = cargo_config(&cwd, &args);
    assert_eq!(config.untraceable, None);
    assert!(config.folders.is_empty());
    let files = [
        ".cargo/config.toml",
        ".cargo/more.toml",
        "a/b/.cargo/config",
        "a/b/extra.toml",
    ];
    assert_eq!(below(root, &config.files), names(&files));
    let absent = [
        ".cargo/../maybe.toml",
        ".cargo/config",
        "a/.cargo/config",
        "a/.cargo/config.toml",
        "a/b/.cargo/config.toml",
    ];
    assert_eq!(below(root, &config.absent), names(&absent));
    // The one in cargo's home folder.
    let home = std::env::var_os("CARGO_HOME").map_or_else(
        || std::env::home_dir().unwrap().join(".cargo"),
        PathBuf::from,
    );
    for name in ["config", "config.toml"] {
        let path = home.join(name);
        assert!(
            config.files.contains(&path) || config.absent.contains(&path),
            "{path:?}"
        );
    }

    write_file(root, "a/.cargo/config.toml", "not TOML");
    let broken = cargo_config(&cwd, &[]);
    assert!(has_file(&broken.files, "a/.cargo/config.toml"));
    let why = broken.untraceable.expect("untraceable");
    assert!(why.starts_with("the cargo settings in "), "{why}");
}
