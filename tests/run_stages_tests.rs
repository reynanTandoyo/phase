//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::cmd::run::run_with_verifier;
use phase::error::EXIT_REFUSED;
use phase::integrity;
use phase::state::{PhaseKind, StampOutcome};
use phase::steps::{StepResult, StepStatus};
use phase::todo_cli::VerifyWaveOutcome;
use serde_json::json;
use std::path::Path;
use support1::*;
use support2::*;

/// A stage command that appends its `PHASE_STAGE` to `order.txt`.
fn append_stage_name_cmd() -> &'static str {
    if cfg!(windows) {
        "echo %PHASE_STAGE%>> order.txt"
    } else {
        "echo \"$PHASE_STAGE\" >> order.txt"
    }
}

/// A `test_cmd` that appends `test` to `order.txt`, or `test-with-stage` when
/// it wrongly sees a `PHASE_STAGE`.
fn append_test_cmd() -> &'static str {
    if cfg!(windows) {
        "(if defined PHASE_STAGE (echo test-with-stage) else (echo test))>> order.txt"
    } else {
        "echo \"test${PHASE_STAGE:+-with-stage}\" >> order.txt"
    }
}

/// A stage command that prints one failed PHASE-STEP line and exits 3.
fn failing_stage_cmd() -> &'static str {
    if cfg!(windows) {
        "echo PHASE-STEP fmt failed 0.5& exit 3"
    } else {
        "echo PHASE-STEP fmt failed 0.5; exit 3"
    }
}

/// A stage command that prints one passing PHASE-STEP line.
fn passing_stage_step_cmd() -> &'static str {
    "echo PHASE-STEP fmt ok 0.5"
}

/// A stage command that creates `<file>`.
fn touch_cmd(file: &str) -> String {
    if cfg!(windows) {
        format!("type nul > {file}")
    } else {
        format!("touch {file}")
    }
}

/// A passing wave that appends `retry` and `deferred` to `order.txt` in `root`
/// when its steps run.
fn ordering_wave(root: &Path) -> FakeWave {
    let order = root.join("order.txt");
    let retry_log = Some(order.clone());
    let wave = FakeWave::new(move |_| {
        append_line(&order, "deferred");
        Ok(VerifyWaveOutcome::Ran {
            checked: 1,
            passed: vec!["T-001".to_owned()],
            failed: Vec::new(),
            given_back: Vec::new(),
        })
    });
    FakeWave { retry_log, ..wave }
}

#[test]
fn run_test_runs_the_stages_in_order_then_test_cmd_then_the_deferred_checks() {
    let env = TestRepo::new();
    env.write_accepted_config_with_stages(
        append_test_cmd(),
        &[
            ("quick", append_stage_name_cmd()),
            ("full", append_stage_name_cmd()),
        ],
    );
    env.enter_test_with_cycle_task();
    let wave = ordering_wave(env.repo.root());

    let report = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap();

    // Each stage sees its own PHASE_STAGE; test_cmd sees none.
    assert_eq!(
        env.file_lines("order.txt"),
        ["quick", "full", "test", "retry", "deferred"]
    );
    assert_eq!(wave.call_count(), 1);
    assert_eq!(wave.retry_only_args().len(), 1, "the retry still runs");

    let stages = report.data["stages"].as_array().expect("stages array");
    assert_eq!(stages.len(), 2);
    for (stage, name) in stages.iter().zip(["quick", "full"]) {
        assert_eq!(stage["name"], json!(name));
        assert_eq!(stage["cmd"], json!(append_stage_name_cmd()));
        assert_eq!(stage["passed"], json!(true));
        assert_eq!(stage["exit_code"], json!(0));
        assert!(
            stage["seconds"].as_f64().is_some_and(|s| s >= 0.0),
            "{stage}"
        );
    }

    let quick = report.human.find("stage quick: passed in ");
    let full = report.human.find("stage full: passed in ");
    let checks = report.human.find("deferred checks: 1 run");
    let tests = report.human.find("Tests passed (exit 0)");
    assert!(
        matches!((quick, full, checks, tests), (Some(q), Some(f), Some(c), Some(t)) if q < f && f < c && c < t),
        "{}",
        report.human
    );

    let state = env.store.read_unlocked().unwrap();
    assert!(
        state.test_stamp.is_some(),
        "passing stages and tests stamp HEAD"
    );
    let journal = env.store.read_journal().unwrap();
    let last = journal.last().unwrap();
    assert_eq!(last.action, "run_test");
    assert_eq!(last.details["stages"].as_array().map(Vec::len), Some(2));
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn a_failing_first_stage_skips_the_next_stage_the_task_checks_and_test_cmd() {
    let env = TestRepo::new();
    let full_cmd = touch_cmd("full-ran.txt");
    env.write_accepted_config_with_stages(
        marker_cmd(),
        &[("quick", failing_stage_cmd()), ("full", &full_cmd)],
    );
    env.enter_test_with_cycle_task();
    let head = env.repo.head_sha().unwrap();
    let wave = FakeWave::passing(1, &["T-001"]);

    let err = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    assert_eq!(err.code(), "command_failed");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    let message = err.to_string();
    assert!(
        message.contains("test stage `quick` failed with exit code 3"),
        "{message}"
    );
    assert!(
        message.contains("the deferred checks and test_cmd did not run"),
        "{message}"
    );
    assert!(err.fixes().iter().any(|fix| fix == "phase run test"));

    assert!(
        !env.repo.root().join("full-ran.txt").exists(),
        "the second stage must not run"
    );
    assert!(
        !env.repo.root().join("marker.txt").exists(),
        "test_cmd must not run"
    );
    assert_eq!(wave.call_count(), 0, "the deferred wave must not run");
    assert!(
        wave.retry_only_args().is_empty(),
        "the given-back retry must not run"
    );

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Test);
    assert!(state.test_stamp.is_none(), "a failed stage stamps nothing");
    let record = state.runs.test.expect("the failed run is recorded");
    assert_eq!(record.sha, head);
    assert_eq!(record.outcome, StampOutcome::Fail);
    assert_eq!(record.exit_code, 3);
    assert_eq!(
        record.steps,
        vec![StepResult {
            name: "fmt".to_owned(),
            status: StepStatus::Failed,
            seconds: 0.5,
        }],
        "PHASE-STEP lines of a stage are steps of the run"
    );

    let journal = env.store.read_journal().unwrap();
    let last = journal.last().unwrap();
    assert_eq!(last.action, "run_test");
    assert_eq!(last.details["outcome"], json!("fail"));
    assert_eq!(last.details["failed_stage"], json!("quick"));
    assert_eq!(last.details["exit_code"], json!(3));
    let stages = last.details["stages"].as_array().expect("stages array");
    assert_eq!(stages.len(), 1, "only the stage that ran is listed");
    assert_eq!(stages[0]["passed"], json!(false));
    assert_eq!(stages[0]["exit_code"], json!(3));
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn a_rerun_after_a_failed_stage_gets_its_failed_steps() {
    let env = TestRepo::new();
    env.write_accepted_config_with_stages(marker_cmd(), &[("quick", failing_stage_cmd())]);
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);
    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    env.write_accepted_config(dump_env_cmd(), "exit 0", "exit 0");
    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap();
    let lines = env.file_lines("env.txt");
    assert!(lines.iter().any(|line| line == "rerun=[fmt]"), "{lines:?}");
}

#[test]
fn stage_and_test_cmd_steps_are_the_steps_of_one_run() {
    let env = TestRepo::new();
    env.write_accepted_config_with_stages(
        passing_steps_cmd(),
        &[("quick", passing_stage_step_cmd())],
    );
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    let report = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap();

    let expected = vec![
        StepResult {
            name: "fmt".to_owned(),
            status: StepStatus::Ok,
            seconds: 0.5,
        },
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
    assert_eq!(report.data["steps"], json!(expected));
    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.runs.test.unwrap().steps, expected);
}

#[test]
fn a_failing_test_cmd_after_passing_stages_fails_as_before() {
    let env = TestRepo::new();
    env.write_accepted_config_with_stages("exit 1", &[("quick", "exit 0")]);
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    let err = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();
    assert!(
        err.to_string()
            .starts_with("test command failed with exit code 1"),
        "{err}"
    );
    assert_eq!(wave.call_count(), 0, "no task check while test_cmd is red");
    let state = env.store.read_unlocked().unwrap();
    assert!(state.test_stamp.is_none());
    assert_eq!(state.runs.test.unwrap().exit_code, 1);
}

#[test]
fn without_stages_the_report_has_an_empty_stages_list_and_no_stage_lines() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(1, &["T-001"]);

    let report = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap();
    assert_eq!(report.data["stages"], json!([]));
    assert!(
        report.human.starts_with("given-back retry: none\n"),
        "{}",
        report.human
    );
    assert!(!report.human.contains("stage "), "{}", report.human);
}
