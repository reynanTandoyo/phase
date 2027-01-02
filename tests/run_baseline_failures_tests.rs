//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::cli::{RunArgs, RunTarget, RunTestArgs};
use phase::cmd::run::run_with_verifier;
use phase::error::EXIT_REFUSED;
use phase::integrity;
use phase::state::{PhaseKind, StampOutcome};
use serde_json::json;
use support1::*;
use support2::*;

#[test]
fn run_test_passes_when_only_accepted_baseline_steps_fail() {
    let env = TestRepo::new();
    env.write_accepted_config(failing_steps_cmd(), "exit 0", "exit 0");
    let sha = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.open_at_start = vec!["T-001".to_owned()];
        s.baseline = Some(make_baseline(
            &sha,
            &["lint", "e2e"],
            Some("2026-01-01T00:05:00Z"),
        ));
    });
    let wave = FakeWave::passing(0, &[]);

    let report = run_test_report(&env, &wave);

    assert_eq!(report.data["outcome"], json!("pass"));
    assert_eq!(report.data["exit_code"], json!(1));
    assert_eq!(report.data["baseline_failures"], json!(["lint", "e2e"]));
    assert!(
        report.human.lines().any(|line| {
            line == "Tests passed except 2 steps already failing before this cycle: lint, e2e"
        }),
        "{}",
        report.human
    );

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.test_stamp.expect("test stamp should be recorded");
    assert_eq!(stamp.outcome, StampOutcome::Pass);
    assert_eq!(stamp.exit_code, 1);
    let record = state.runs.test.expect("test run should be recorded");
    assert_eq!(record.outcome, StampOutcome::Pass);
    assert_eq!(record.exit_code, 1);

    let journal = env.store.read_journal().unwrap();
    let entry = journal.last().expect("journal entry");
    assert_eq!(entry.action, "run_test");
    assert_eq!(entry.details["outcome"], json!("pass"));
    assert_eq!(entry.details["exit_code"], json!(1));
    assert_eq!(entry.details["baseline_failures"], json!(["lint", "e2e"]));
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_test_fails_and_names_new_failure_outside_accepted_baseline() {
    let env = TestRepo::new();
    env.write_accepted_config(failing_steps_cmd(), "exit 0", "exit 0");
    let sha = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.open_at_start = vec!["T-001".to_owned()];
        // Only lint is in the accepted baseline; e2e is a new failure.
        s.baseline = Some(make_baseline(&sha, &["lint"], Some("2026-01-01T00:05:00Z")));
    });
    let wave = FakeWave::passing(0, &[]);

    let err = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    let msg = err.to_string();
    assert!(
        msg.contains("new failures: e2e"),
        "expected new failure name in: {msg}"
    );
    assert!(
        !msg.contains("lint"),
        "baseline failure should not be listed as new: {msg}"
    );
    let state = env.store.read_unlocked().unwrap();
    assert!(state.test_stamp.is_none());
    assert_eq!(state.runs.test.unwrap().outcome, StampOutcome::Fail);
}

#[test]
fn run_test_fails_when_baseline_is_proposed_but_not_accepted() {
    let env = TestRepo::new();
    env.write_accepted_config(failing_steps_cmd(), "exit 0", "exit 0");
    let sha = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.open_at_start = vec!["T-001".to_owned()];
        s.baseline = Some(make_baseline(&sha, &["lint", "e2e"], None));
    });
    let wave = FakeWave::passing(0, &[]);

    let err = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    let msg = err.to_string();
    assert!(
        msg.contains("phase baseline accept"),
        "expected owner accept instruction in: {msg}"
    );
    let state = env.store.read_unlocked().unwrap();
    assert!(state.test_stamp.is_none());
    assert_eq!(state.runs.test.unwrap().outcome, StampOutcome::Fail);
}

#[test]
fn run_test_fails_on_nonzero_exit_without_step_lines_even_with_accepted_baseline() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 1", "exit 0", "exit 0");
    let sha = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.open_at_start = vec!["T-001".to_owned()];
        s.baseline = Some(make_baseline(
            &sha,
            &["lint", "e2e"],
            Some("2026-01-01T00:05:00Z"),
        ));
    });
    let wave = FakeWave::passing(0, &[]);

    let err = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    let state = env.store.read_unlocked().unwrap();
    assert!(state.test_stamp.is_none());
    assert_eq!(state.runs.test.unwrap().outcome, StampOutcome::Fail);
}
