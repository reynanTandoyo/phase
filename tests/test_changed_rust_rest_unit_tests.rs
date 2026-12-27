//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use serde_json::json;
use support1::*;
use support3::*;

// ------------------------------------------- the Rust rest unit (T-352)

/// Adds a module `report` that a macro declares, with `count` tests, and a
/// module that is never compiled.
fn add_hidden_module(project: &Project, count: usize) {
    let root = project.root();
    write(
        root,
        "src/lib.rs",
        "pub mod a;\npub mod b;\n\nmacro_rules! declare {\n    ($name:ident) => {\n        pub mod $name;\n    };\n}\ndeclare!(report);\n\n#[cfg(any())]\nmod gone {\n    #[cfg(test)]\n    mod tests {\n        #[test]\n        fn never() {}\n    }\n}\n",
    );
    let tests: String = (0..count)
        .map(|i| format!("    #[test]\n    fn t{i:02}() {{}}\n"))
        .collect();
    write(
        root,
        "src/report.rs",
        &format!("#[cfg(test)]\nmod tests {{\n{tests}}}\n"),
    );
}

#[test]
fn a_run_names_the_tests_of_the_rest_unit_that_lie_in_a_module() {
    let project = Project::new();
    let first = project.run(&args()).expect("first run");
    assert_eq!(first.data["rest_tests"], json!([]));
    assert!(!first.human.contains("also runs"), "{}", first.human);

    add_hidden_module(&project, 1);
    let report = project.run(&args()).expect("run");
    assert!(report.failed.is_none(), "{}", report.human);
    let line = "rust:demo:lib also runs 1 test in modules that phase does not see in the source: report::tests::t00";
    assert!(report.human.lines().any(|l| l == line), "{}", report.human);
    assert_eq!(
        report.data["rest_tests"],
        json!([{ "unit": LIB_REST, "tests": ["report::tests::t00"] }])
    );
    // Only a run of every unit names the units without tests.
    assert!(report.data["units_without_tests"].is_null());
    assert!(
        !report.human.contains("matched no test"),
        "{}",
        report.human
    );
}

#[test]
fn all_and_audit_name_the_units_without_tests_and_a_long_list_is_cut() {
    const GONE: &str = "rust:demo:lib:gone::tests";
    let project = Project::new();
    add_hidden_module(&project, 12);
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        ..FakeState::default()
    });
    for args in [all_args(), audit()] {
        let report = project.run_traced(&args, &tracer).expect("run");
        assert!(report.failed.is_none(), "{}", report.human);
        assert!(
            report.human.contains(
                "rust:demo:lib also runs 12 tests in modules that phase does not see in the source: report::tests::t00, "
            ),
            "{}",
            report.human
        );
        assert!(
            report.human.contains("report::tests::t09 and 2 more"),
            "{}",
            report.human
        );
        assert!(!report.human.contains("t10"), "{}", report.human);
        let tests = report.data["rest_tests"][0]["tests"].as_array();
        assert_eq!(tests.map(Vec::len), Some(12), "{}", report.data);

        let line = format!("1 module unit matched no test: {GONE}");
        assert!(report.human.lines().any(|l| l == line), "{}", report.human);
        assert_eq!(report.data["units_without_tests"], json!([GONE]));
    }
}
