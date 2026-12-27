//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::cli::{RunArgs, RunTarget, RunTestArgs};
use phase::cmd::run::{run as run_cmd, run_with_verifier};
use phase::error::{EXIT_REFUSED, PhaseError};
use phase::integrity;
use phase::state::{PhaseKind, StampOutcome};
use phase::todo_cli::VerifyWaveOutcome;
use serde_json::json;
use std::fs;
use support1::*;

#[test]
fn run_refuses_without_accepted_config() {
    let env = TestRepo::new();
    env.enter_test_with_cycle_task();

    let err = run_cmd(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.fixes().iter().any(|f| f.contains("phase start")));
}

#[test]
fn run_test_stamps_head_on_success() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let head = env.repo.head_sha().unwrap();
    let wave = FakeWave::new(|agent| {
        assert_eq!(agent, "phase");
        Ok(VerifyWaveOutcome::Ran {
            checked: 2,
            passed: vec!["T-001".to_owned(), "T-002".to_owned()],
            failed: Vec::new(),
            given_back: Vec::new(),
        })
    });

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    assert_eq!(wave.call_count(), 1);
    assert!(
        env.repo.root().join("marker.txt").is_file(),
        "a passing wave must let test_cmd run"
    );
    assert_eq!(report.command, "run test");
    assert!(report.next.iter().any(|n| n == "phase advance"));
    assert_eq!(
        report.data["deferred_checks"],
        json!({
            "checked": 2,
            "passed": ["T-001", "T-002"],
            "retried": [],
            "given_back": [],
            "without_check": 0,
            "covered": [],
        })
    );
    assert!(
        report
            .human
            .contains("given-back retry: none\ndeferred checks: 2 run, 2 passed, 0 given back (0 scope tasks with no pending check)"),
        "{}",
        report.human
    );
    let checks_line = report
        .human
        .find("deferred checks: 2 run, 2 passed, 0 given back");
    let tests_line = report.human.find("Tests passed (exit 0)");
    assert!(
        matches!((checks_line, tests_line), (Some(c), Some(t)) if c < t),
        "the deferred-check line comes before the test line: {}",
        report.human
    );

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.test_stamp.expect("test_stamp should be recorded");
    assert_eq!(stamp.sha, head);
    assert_eq!(stamp.outcome, StampOutcome::Pass);
    assert_eq!(stamp.exit_code, 0);
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_test_uses_singular_noun_for_one_deferred_check() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(1, &["T-001"]);

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    assert_eq!(wave.call_count(), 1);
    assert!(
        report.human.contains(
            "deferred checks: 1 run, 1 passed, 0 given back (0 scope tasks with no pending check)"
        ),
        "{}",
        report.human
    );
}

#[test]
fn run_test_leaves_test_open_on_failure() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 1", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    let err = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(!err.fixes().is_empty());
    assert_eq!(
        wave.call_count(),
        1,
        "the deferred wave runs even when test_cmd fails"
    );

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Test);
    assert!(state.test_stamp.is_none());
}

#[test]
fn run_test_runs_test_cmd_and_fails_without_stamp_when_deferred_checks_fail() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = two_failing_checks_wave();

    let err = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();
    assert_eq!(wave.call_count(), 1);
    assert!(
        env.repo.root().join("marker.txt").is_file(),
        "failed task checks must not stop test_cmd from running (GitHub #19)"
    );
    assert_eq!(err.code(), "command_failed");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    let message = err.to_string();
    assert!(
        message.starts_with(
            "deferred task checks failed: T-002 (exit 1, test foo failed, log: .todo/logs/T-002.log), T-003 (exit 2, assertion failed); test command passed (exit 0)"
        ),
        "{message}"
    );
    assert!(message.ends_with("TEST remains open"), "{message}");
    assert_eq!(
        err.hint(),
        Some(
            "fix each failed check or its code (a wrong verify line: todo set <id> --verify \"<command>\"), then run `phase run test` again; it retries the tasks a failed check gave back"
        )
    );
    assert_eq!(
        err.fixes(),
        &[
            "todo show T-002 T-003".to_owned(),
            "phase run test".to_owned(),
        ]
    );

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Test);
    assert!(state.test_stamp.is_none(), "a failed check stamps nothing");
    let record = state.runs.test.expect("the failed run is recorded");
    assert_eq!(record.outcome, StampOutcome::Fail);
    assert_eq!(record.exit_code, 0, "test_cmd itself exited 0");
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_test_reports_failed_task_checks_and_failed_test_cmd_in_one_run() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 1", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = two_failing_checks_wave();

    let err = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();
    assert_eq!(wave.call_count(), 1);
    assert_eq!(err.code(), "command_failed");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    let message = err.to_string();
    assert!(
        message.starts_with(
            "deferred task checks failed for T-002, T-003 and test command failed with exit code 1"
        ),
        "{message}"
    );
    assert!(message.ends_with("TEST remains open"), "{message}");
    let hint = err.hint().expect("a hint names each failed check");
    assert!(
        hint.contains("T-002 (exit 1, test foo failed, log: .todo/logs/T-002.log)")
            && hint.contains("T-003 (exit 2, assertion failed)"),
        "{hint}"
    );
    assert_eq!(
        err.fixes(),
        &[
            "todo show T-002 T-003".to_owned(),
            "phase run test".to_owned(),
        ]
    );

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Test);
    assert!(state.test_stamp.is_none());
    let record = state.runs.test.expect("the failed run is recorded");
    assert_eq!(record.outcome, StampOutcome::Fail);
    assert_eq!(record.exit_code, 1);
}

#[test]
fn run_test_journals_the_failed_task_checks_next_to_the_test_result() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 1", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = two_failing_checks_wave();

    run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();

    let journal = fs::read_to_string(env.store.journal_path()).unwrap();
    let entry = journal
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .rfind(|entry| entry["action"] == "run_test")
        .expect("the run is journaled");
    let details = &entry["details"];
    assert_eq!(details["exit_code"], json!(1));
    assert_eq!(details["outcome"], json!("fail"));
    let failed = details["deferred_checks"]["failed"]
        .as_array()
        .expect("the journal keeps the failed task checks");
    let tasks: Vec<&str> = failed
        .iter()
        .filter_map(|item| item["task"].as_str())
        .collect();
    assert_eq!(tasks, ["T-002", "T-003"]);
}

#[test]
fn run_test_refuses_without_stamp_when_tasks_are_already_claimed() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::new(|_| {
        Err(PhaseError::gate_refused("tasks still claimed: T-012")
            .with_hint("finish or release the claimed tasks, then run `phase run test` again")
            .with_fix("todo list"))
    });

    let err = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();
    assert_eq!(wave.call_count(), 1);
    assert_eq!(err.code(), "gate_refused");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.to_string().contains("T-012"), "{err}");
    assert_eq!(err.fixes(), &["todo list".to_owned()]);
    assert!(
        env.repo.root().join("marker.txt").is_file(),
        "test_cmd runs before the wave"
    );

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Test);
    assert!(state.test_stamp.is_none());
    let record = state.runs.test.expect("the finished test run is recorded");
    assert_eq!(record.outcome, StampOutcome::Fail);
    assert_eq!(record.exit_code, 0);
}

#[test]
fn run_test_stamps_when_deferred_checks_are_off() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let head = env.repo.head_sha().unwrap();
    let wave = FakeWave::new(|_| Ok(VerifyWaveOutcome::Off));

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    assert_eq!(wave.call_count(), 1);
    assert!(
        env.repo.root().join("marker.txt").is_file(),
        "with checks off, test_cmd still runs"
    );
    assert_eq!(report.data["deferred_checks"], json!("off"));
    assert!(
        report
            .human
            .contains("deferred task checks are off in todo.toml"),
        "{}",
        report.human
    );

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.test_stamp.expect("test_stamp should be recorded");
    assert_eq!(stamp.sha, head);
    assert_eq!(stamp.outcome, StampOutcome::Pass);
    assert!(integrity::verify(&env.store).is_ok());
}
