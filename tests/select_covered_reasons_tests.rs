//! Why a task check is not covered (`src/select/covered.rs`, T-463).

#[path = "support/select_rust.rs"]
mod support;

#[path = "support/covered.rs"]
mod covered;

use covered::*;
use phase::select::Stack;
use std::collections::BTreeMap;
use support::*;
use tempfile::TempDir;

const A: &str = "dart:app/test/a_test.dart";
const B: &str = "dart:app/test/b_test.dart";
const FLUTTER: &str = "name: app\ndependencies:\n  flutter:\n    sdk: flutter\n";
const DART: &str = "void main() {\n  test('a', () {});\n}\n";
const BOTH: &str = "cd app; flutter test test/a_test.dart test/b_test.dart";

/// A Flutter package with two test files and one without a `test(` call.
fn flutter() -> Run {
    Run::new(TempDir::new().unwrap(), Vec::new()).add(
        Stack::Dart,
        "app",
        ("pubspec.yaml", FLUTTER),
        &[
            ("test/a_test.dart", DART),
            ("test/b_test.dart", DART),
            ("test/none_test.dart", "void main() {}\n"),
        ],
    )
}

#[track_caller]
fn assert_reason(run: &Run, command: &str, reason: &str) {
    assert_eq!(
        run.proof().check(command),
        Err(reason.to_string()),
        "{command}"
    );
}

#[test]
fn a_call_that_is_not_understood_is_named_as_written() {
    let run = flutter();
    assert_reason(
        &run,
        "cd app; flutter test test/a_test.dart && flutter  analyze",
        "'flutter  analyze' is not understood",
    );
    assert_reason(&run, "cd .. && flutter test", "'cd ..' is not understood");
    assert_reason(
        &run,
        "flutter test | tail -5",
        "'flutter test | tail -5' is not understood",
    );
}

#[test]
fn a_file_without_a_unit_is_named() {
    assert_reason(
        &flutter(),
        "cd app; flutter test test/c_test.dart",
        "test/c_test.dart has no test unit",
    );
}

#[test]
fn a_unit_that_failed_and_one_that_never_passed_are_named() {
    let mut run = flutter();
    run.failed = Some(B);
    assert_reason(&run, BOTH, &format!("{B} did not pass in this run"));

    let run = flutter();
    let mut proof = run.proof();
    proof.passed.remove(A);
    assert_eq!(proof.check(BOTH), Err(format!("{A} never passed")));
}

#[test]
fn a_dart_file_without_a_test_call_is_named() {
    assert_reason(
        &flutter(),
        "cd app; flutter test test/a_test.dart test/none_test.dart",
        "test/none_test.dart has no test( call that phase finds",
    );
}

#[test]
fn a_package_built_without_the_features_of_the_workspace_is_named() {
    let mut run = workspace();
    run.projects[0].workspace_features =
        BTreeMap::from([("core-lib".to_string(), strings(&["parallel"]))]);
    assert_reason(
        &run,
        "cargo test -p core-lib",
        "the check builds core-lib without the features of the workspace",
    );
}

#[test]
fn a_reason_is_one_line_of_at_most_160_characters() {
    let run = flutter();
    let long = "x".repeat(300);
    for command in [
        format!("flutter analyze {long}"),
        format!("cd app; flutter test test/{long}_test.dart"),
        "cargo test\ncargo test".to_string(),
    ] {
        let reason = run.proof().check(&command).unwrap_err();
        assert!(reason.chars().count() <= 160, "{reason}");
        assert!(!reason.contains('\n'), "{reason}");
    }
}

#[test]
fn the_report_form_is_covered_when_both_files_passed() {
    assert_eq!(flutter().proof().check(BOTH), Ok(()));
}
