#[path = "support/select_rust_run.rs"]
mod support;

use phase::runner::Echo;
use phase::select::rust_run::{
    LibTests, RustBuild, RustRunner, parse_dep_info, read_artifacts, read_dep_info,
};
use phase::select::{FileUniverse, StackRunner};
use std::path::Path;
use support::*;
use tempfile::TempDir;

/// The tests in `names`, assigned to the units of `modules` and the rest unit.
fn assigned(names: &[&str], modules: &[&str]) -> LibTests {
    LibTests::assign(
        names.iter().map(ToString::to_string).collect(),
        &modules.iter().map(ToString::to_string).collect(),
    )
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
