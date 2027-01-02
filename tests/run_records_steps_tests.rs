//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::cli::{RunArgs, RunTarget, RunTestArgs};
use phase::cmd::run::{run as run_cmd, run_with_verifier};
use phase::error::EXIT_REFUSED;
use phase::integrity;
use phase::state::{PhaseKind, StampOutcome};
use phase::steps::{StepResult, StepStatus};
use serde_json::json;
use std::fs;
use support1::*;

#[test]
fn run_test_records_and_journals_failed_run_with_steps() {
    let env = TestRepo::new();
    env.write_accepted_config(failing_steps_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let head = env.repo.head_sha().unwrap();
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
    assert_eq!(state.phase, PhaseKind::Test);
    assert!(state.test_stamp.is_none());

    let expected_steps = vec![
        StepResult {
            name: "unit".to_owned(),
            status: StepStatus::Ok,
            seconds: 1.5,
        },
        StepResult {
            name: "lint".to_owned(),
            status: StepStatus::Failed,
            seconds: 0.25,
        },
        StepResult {
            name: "e2e".to_owned(),
            status: StepStatus::Failed,
            seconds: 2.0,
        },
    ];
    let record = state
        .runs
        .test
        .expect("failed test run should be recorded in state.runs.test");
    assert_eq!(record.sha, head);
    assert_eq!(record.exit_code, 1);
    assert_eq!(record.outcome, StampOutcome::Fail);
    assert_eq!(record.steps, expected_steps);

    let journal = env.store.read_journal().unwrap();
    let last = journal.last().expect("journal entry should be written");
    assert_eq!(last.action, "run_test");
    assert_eq!(last.details["outcome"], json!("fail"));
    assert_eq!(last.details["exit_code"], json!(1));
    assert!(last.details["duration_ms"].is_u64());
    assert_eq!(last.details["waited_ms"], 0);
    assert_eq!(last.details["steps"], json!(expected_steps));
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_test_reports_steps_in_data_and_human_output() {
    let env = TestRepo::new();
    env.write_accepted_config(passing_steps_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();

    let expected_steps = vec![
        StepResult {
            name: "unit".to_owned(),
            status: StepStatus::Ok,
            seconds: 1.25,
        },
        StepResult {
            name: "e2e".to_owned(),
            status: StepStatus::Skipped,
            seconds: 0.0,
        },
    ];
    assert_eq!(report.data["steps"], json!(expected_steps));
    assert!(
        report
            .human
            .lines()
            .any(|line| line == "Steps: 1 ok, 0 failed, 1 skipped"),
        "{}",
        report.human
    );

    let state = env.store.read_unlocked().unwrap();
    let record = state.runs.test.expect("test run should be recorded");
    assert_eq!(record.outcome, StampOutcome::Pass);
    assert_eq!(record.steps, expected_steps);
}

#[test]
fn run_test_passes_rerun_steps_and_changed_since_to_second_run() {
    let env = TestRepo::new();
    env.enter_test_with_cycle_task();
    let first_sha = env.repo.head_sha().unwrap();
    let wave = FakeWave::passing(0, &[]);

    // First run: no prior test run, so PHASE_CHANGED_SINCE is unset and
    // PHASE_RERUN_STEPS is empty.
    env.write_accepted_config(dump_env_cmd(), "exit 0", "exit 0");
    run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    let first_env: Vec<String> = fs::read_to_string(env.repo.root().join("env.txt"))
        .unwrap()
        .lines()
        .map(|l| l.trim().to_owned())
        .collect();
    assert_eq!(first_env, vec!["since=UNSET", "rerun=[]"]);

    // Run a failing test with failed steps at a new commit.
    let fail_sha = env.commit_file("app.txt", "second\n", "second commit");
    env.write_accepted_config(failing_steps_cmd(), "exit 0", "exit 0");
    let _ = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();

    // Next run sees PHASE_CHANGED_SINCE = fail_sha and PHASE_RERUN_STEPS = lint,e2e.
    env.write_accepted_config(dump_env_cmd(), "exit 0", "exit 0");
    run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    let second_env: Vec<String> = fs::read_to_string(env.repo.root().join("env.txt"))
        .unwrap()
        .lines()
        .map(|l| l.trim().to_owned())
        .collect();
    assert_eq!(
        second_env,
        vec![format!("since={fail_sha}"), "rerun=[lint,e2e]".to_owned()]
    );

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.runs.test.as_ref().unwrap().sha, fail_sha);
    assert_eq!(
        state.runs.previous_test.as_ref().unwrap().outcome,
        StampOutcome::Fail
    );
    assert_ne!(first_sha, fail_sha);
}

#[test]
fn run_build_and_live_check_record_run_records() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();

    // Failed build records RunRecord before bouncing to CODE.
    env.write_accepted_config("exit 0", "exit 1", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, "exit 0"));
    });
    let _ = run_cmd(
        &RunArgs {
            target: RunTarget::Build,
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
    )
    .unwrap_err();
    let state = env.store.read_unlocked().unwrap();
    let build_fail = state
        .runs
        .build
        .expect("failed build should record a RunRecord");
    assert_eq!(build_fail.sha, head);
    assert_eq!(build_fail.outcome, StampOutcome::Fail);
    assert_eq!(build_fail.exit_code, 1);
    assert!(build_fail.steps.is_empty());

    // Passing build records RunRecord.
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, "exit 0"));
    });
    run_cmd(
        &RunArgs {
            target: RunTarget::Build,
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
    )
    .unwrap();
    let state = env.store.read_unlocked().unwrap();
    let build_pass = state
        .runs
        .build
        .expect("passing build should record a RunRecord");
    assert_eq!(build_pass.sha, head);
    assert_eq!(build_pass.outcome, StampOutcome::Pass);
    assert_eq!(build_pass.exit_code, 0);

    // Live-check records RunRecord.
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });
    run_cmd(&live_check_run(), &env.ctx()).unwrap();
    let state = env.store.read_unlocked().unwrap();
    let live_pass = state
        .runs
        .live_check
        .expect("live-check should record a RunRecord");
    assert_eq!(live_pass.sha, head);
    assert_eq!(live_pass.outcome, StampOutcome::Pass);
    assert_eq!(live_pass.exit_code, 0);
    assert!(live_pass.steps.is_empty());
}
