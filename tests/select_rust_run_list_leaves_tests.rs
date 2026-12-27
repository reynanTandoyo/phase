#[path = "support/select_rust_run.rs"]
mod support;

use phase::runner::Echo;
use phase::select::rust::RustGraph;
use phase::select::rust_run::{LibTests, MAX_EXACT_FILTER_LEN, RunFindings, RustBuild, RustRunner};
use phase::select::{FileUniverse, Project, StackGraph, TestUnit};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use support::*;
use tempfile::TempDir;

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
