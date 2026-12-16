//! Tests for the PHASE-STEP lines a test_cmd prints to report its steps (T-162).

use phase::steps::{StepList, StepResult, StepStatus, parse_steps};

fn step(name: &str, status: StepStatus, seconds: f64) -> StepResult {
    StepResult {
        name: name.to_owned(),
        status,
        seconds,
    }
}

#[test]
fn ok_failed_and_skipped_lines_on_stdout_are_parsed() {
    let stdout = "PHASE-STEP fmt ok 0.5\nPHASE-STEP unit failed 12.25\nPHASE-STEP docs skipped 0\n";

    assert_eq!(
        parse_steps(stdout, ""),
        vec![
            step("fmt", StepStatus::Ok, 0.5),
            step("unit", StepStatus::Failed, 12.25),
            step("docs", StepStatus::Skipped, 0.0),
        ]
    );
}

#[test]
fn ok_failed_and_skipped_lines_on_stderr_are_parsed() {
    let stderr = "PHASE-STEP fmt ok 1\nPHASE-STEP unit failed 2\nPHASE-STEP docs skipped 3\n";

    assert_eq!(
        parse_steps("", stderr),
        vec![
            step("fmt", StepStatus::Ok, 1.0),
            step("unit", StepStatus::Failed, 2.0),
            step("docs", StepStatus::Skipped, 3.0),
        ]
    );
}

#[test]
fn stdout_steps_come_before_stderr_steps() {
    let stdout = "PHASE-STEP unit ok 1\n";
    let stderr = "PHASE-STEP lint failed 2\n";

    assert_eq!(
        parse_steps(stdout, stderr),
        vec![
            step("unit", StepStatus::Ok, 1.0),
            step("lint", StepStatus::Failed, 2.0),
        ]
    );
}

#[test]
fn crlf_line_ends_are_ignored() {
    let stdout = "PHASE-STEP fmt ok 1\r\nPHASE-STEP unit failed 2\r\n";
    let stderr = "PHASE-STEP docs skipped 3\r";

    assert_eq!(
        parse_steps(stdout, stderr),
        vec![
            step("fmt", StepStatus::Ok, 1.0),
            step("unit", StepStatus::Failed, 2.0),
            step("docs", StepStatus::Skipped, 3.0),
        ]
    );
}

#[test]
fn leading_spaces_are_allowed() {
    let stdout = "   PHASE-STEP fmt ok 1\n  \tPHASE-STEP unit failed 2\n";

    assert_eq!(
        parse_steps(stdout, ""),
        vec![
            step("fmt", StepStatus::Ok, 1.0),
            step("unit", StepStatus::Failed, 2.0),
        ]
    );
}

#[test]
fn malformed_and_unrelated_lines_are_ignored() {
    let stdout = [
        "PHASE-STEP",
        "PHASE-STEP fmt",
        "PHASE-STEP fmt ok",
        "PHASE-STEP fmt maybe 1",
        "PHASE-STEP fmt OK 1",
        "PHASE-STEP fmt ok -1",
        "PHASE-STEP fmt ok abc",
        "PHASE-STEP fmt ok 1e3",
        "PHASE-STEP fmt ok inf",
        "PHASE-STEP fmt ok NaN",
        "PHASE-STEP fmt ok 1.2.3",
        "PHASE-STEP fmt ok .",
        "PHASE-STEP fmt ok 1 extra",
        "PHASE-STEPS fmt ok 1",
        "step: PHASE-STEP fmt ok 1",
        "running PHASE-STEP fmt ok 1",
        "test result: ok. 3 passed",
        "",
    ]
    .join("\n");

    assert_eq!(parse_steps(&stdout, ""), Vec::new());
}

#[test]
fn valid_step_is_kept_among_malformed_lines() {
    let stdout = "PHASE-STEP broken ok\nnoise\nPHASE-STEP fmt ok 0.25\nPHASE-STEP broken\n";

    assert_eq!(
        parse_steps(stdout, ""),
        vec![step("fmt", StepStatus::Ok, 0.25)]
    );
}

#[test]
fn decimal_seconds_without_leading_or_trailing_digits_are_accepted() {
    let stdout = "PHASE-STEP a ok 3\nPHASE-STEP b ok .5\nPHASE-STEP c ok 5.\n";

    assert_eq!(
        parse_steps(stdout, ""),
        vec![
            step("a", StepStatus::Ok, 3.0),
            step("b", StepStatus::Ok, 0.5),
            step("c", StepStatus::Ok, 5.0),
        ]
    );
}

#[test]
fn duplicate_name_keeps_its_last_line_at_its_first_position() {
    let stdout = "PHASE-STEP a ok 1\nPHASE-STEP b ok 2\nPHASE-STEP a failed 3\n";

    assert_eq!(
        parse_steps(stdout, ""),
        vec![
            step("a", StepStatus::Failed, 3.0),
            step("b", StepStatus::Ok, 2.0),
        ]
    );
}

#[test]
fn duplicate_across_stdout_and_stderr_keeps_the_stderr_line() {
    let stdout = "PHASE-STEP a failed 1\n";
    let stderr = "PHASE-STEP a ok 2\n";

    assert_eq!(
        parse_steps(stdout, stderr),
        vec![step("a", StepStatus::Ok, 2.0)]
    );
}

#[test]
fn no_step_lines_gives_an_empty_list() {
    assert_eq!(
        parse_steps("running 3 tests\nall good\n", "warning: unused\n"),
        Vec::new()
    );
    assert_eq!(parse_steps("", ""), Vec::new());
}

#[test]
fn failed_names_and_counts_describe_the_list() {
    let steps = parse_steps(
        "PHASE-STEP fmt ok 1\nPHASE-STEP unit failed 2\n",
        "PHASE-STEP docs skipped 0\nPHASE-STEP lint failed 4\nPHASE-STEP audit ok 5\n",
    );

    assert_eq!(steps.failed_names(), vec!["unit", "lint"]);
    assert_eq!(steps.ok_count(), 2);
    assert_eq!(steps.failed_count(), 2);
    assert_eq!(steps.skipped_count(), 1);
}

#[test]
fn helpers_on_an_empty_list_report_nothing() {
    let steps = parse_steps("", "");

    assert!(steps.failed_names().is_empty());
    assert_eq!(steps.ok_count(), 0);
    assert_eq!(steps.failed_count(), 0);
    assert_eq!(steps.skipped_count(), 0);
}

#[test]
fn status_serializes_as_snake_case() {
    assert_eq!(
        serde_json::to_string(&StepStatus::Ok).ok(),
        Some("\"ok\"".to_owned())
    );
    assert_eq!(
        serde_json::to_string(&StepStatus::Failed).ok(),
        Some("\"failed\"".to_owned())
    );
    assert_eq!(
        serde_json::to_string(&StepStatus::Skipped).ok(),
        Some("\"skipped\"".to_owned())
    );

    let parsed: StepStatus = serde_json::from_str("\"skipped\"").unwrap();
    assert_eq!(parsed, StepStatus::Skipped);
}

#[test]
fn step_result_round_trips_through_json() {
    let original = step("unit", StepStatus::Failed, 1.5);

    let json = serde_json::to_string(&original).unwrap();
    let back: StepResult = serde_json::from_str(&json).unwrap();

    assert_eq!(back, original);
    assert!(json.contains("\"status\":\"failed\""));
}
