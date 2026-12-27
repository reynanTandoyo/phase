#[path = "support/select_rust_run.rs"]
mod support;

use phase::runner::Echo;
use phase::select::rust_run::{LibTests, RustRunner, format_step_line, parse_test_list};
use phase::select::{StackRunner, UnitResult};
use phase::steps::{StepStatus, parse_steps};
use support::*;
use tempfile::TempDir;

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
