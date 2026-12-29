//! Tests of the second run of failed test steps, alone (DEC-075). `test_cmd`

#[path = "support/retry_alone.rs"]
mod support;

use phase::state::StampOutcome;
use serde_json::json;
use support::*;

#[test]
fn covered_task_checks_count_after_a_second_run() {
    let first = format!("cover T-001\n{TWO_FAIL}");
    let second = format!("cover T-001\n{BOTH_PASS}");
    let env = Env::new(RETRY_ON, &[&first, &second]);
    env.set_state(|state| state.open_at_start = vec!["T-001".to_owned(), "T-002".to_owned()]);
    let checks = Checks {
        tasks: vec!["T-001", "T-002"],
        ..Checks::default()
    };

    let report = env.run_with(&checks).unwrap();

    assert_eq!(*checks.marked.borrow(), ["T-001"]);
    assert_eq!(*checks.ran.borrow(), ["T-002"]);
    assert_eq!(report.data["deferred_checks"]["covered"], json!(["T-001"]));
    assert!(
        report
            .human
            .contains("task checks: 1 covered by this run, 1 to run"),
        "{}",
        report.human
    );
}

#[test]
fn a_failed_task_check_still_fails_a_run_whose_steps_passed_alone() {
    let env = Env::new(RETRY_ON, &[TWO_FAIL, BOTH_PASS]);
    env.set_state(|state| state.open_at_start = vec!["T-001".to_owned()]);
    let checks = Checks {
        tasks: vec!["T-001"],
        fail: true,
        ..Checks::default()
    };

    let message = env.run_with(&checks).unwrap_err().to_string();

    assert_eq!(env.calls(), 2);
    assert_eq!(*checks.ran.borrow(), ["T-001"], "the check runs once");
    assert!(message.contains("T-001"), "{message}");
    assert!(
        message.contains("passed only after a second run, alone, of unit, e2e"),
        "{message}"
    );
    let state = env.state();
    assert!(state.test_stamp.is_none());
    assert_eq!(state.runs.test.unwrap().outcome, StampOutcome::Fail);
    assert_eq!(env.details()["passed_only_alone"], json!(["unit", "e2e"]));
}
