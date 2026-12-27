//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::cmd::run::run_with_verifier;
use phase::todo_cli::{VerifyFailure, VerifyWaveOutcome};
use serde_json::json;
use std::time::Duration;
use support1::*;
use support2::*;

// ------------------------------------ task-check timing & timeout retry (T-281)

#[test]
fn task_checks_time_is_printed_and_recorded_apart_from_test_cmd() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(2, &["T-001", "T-002"])
        .with_retry(VerifyWaveOutcome::Ran {
            checked: 1,
            passed: vec!["T-003".to_owned()],
            failed: Vec::new(),
            given_back: Vec::new(),
        })
        .with_retry_delay(Duration::from_millis(25))
        .with_wave_delay(Duration::from_millis(25));

    let report = run_test_report(&env, &wave);

    assert!(
        report
            .human
            .lines()
            .any(|line| line.starts_with("task checks: 3 run in ") && line.ends_with(" s")),
        "{}",
        report.human
    );
    let checks_ms = report.data["checks_ms"]
        .as_u64()
        .expect("checks_ms in JSON report");
    assert!(
        checks_ms >= 40,
        "checks_ms should cover both retry and wave: {checks_ms}"
    );
    let details = last_run_details(&env);
    assert_eq!(details["checks_ms"], json!(checks_ms));
    assert_eq!(details["duration_ms"], report.data["duration_ms"]);
}

#[test]
fn timed_out_wave_check_is_retried_once_and_passes() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::new(|_| {
        Ok(VerifyWaveOutcome::Ran {
            checked: 2,
            passed: vec!["T-001".to_owned()],
            failed: vec![VerifyFailure {
                task: "T-002".to_owned(),
                exit_code: None,
                last_line: "timed out after 60s".to_owned(),
                timed_out: true,
                log: Some(".todo/logs/T-002.log".to_owned()),
            }],
            given_back: vec!["T-002".to_owned()],
        })
    })
    .with_retry_outcomes(vec![
        VerifyWaveOutcome::Off,
        VerifyWaveOutcome::Ran {
            checked: 1,
            passed: vec!["T-002".to_owned()],
            failed: Vec::new(),
            given_back: Vec::new(),
        },
    ]);

    let report = run_test_report(&env, &wave);

    assert_eq!(
        wave.retry_only_args(),
        vec![Some(ids(&["T-001"])), Some(ids(&["T-002"]))],
        "the timed-out task gets one second try right after the wave"
    );
    assert_eq!(
        report.data["deferred_checks"]["passed"],
        json!(["T-001", "T-002"])
    );
    assert_eq!(report.data["deferred_checks"]["given_back"], json!([]));
    assert!(report.data["deferred_checks"].get("failed").is_none());
    assert!(
        report
            .human
            .contains("deferred checks: 2 run, 2 passed, 0 given back"),
        "{}",
        report.human
    );
    assert!(env.store.read_unlocked().unwrap().test_stamp.is_some());
}

#[test]
fn timed_out_wave_check_that_times_out_again_reports_timed_out_twice_and_setting() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let timeout_failure = VerifyFailure {
        task: "T-002".to_owned(),
        exit_code: None,
        last_line: "timed out after 60s".to_owned(),
        timed_out: true,
        log: Some(".todo/logs/T-002.log".to_owned()),
    };
    let wave_failure = timeout_failure.clone();
    let wave = FakeWave::new(move |_| {
        Ok(VerifyWaveOutcome::Ran {
            checked: 1,
            passed: Vec::new(),
            failed: vec![wave_failure.clone()],
            given_back: vec!["T-002".to_owned()],
        })
    })
    .with_retry_outcomes(vec![
        VerifyWaveOutcome::Off,
        VerifyWaveOutcome::Ran {
            checked: 1,
            passed: Vec::new(),
            failed: vec![timeout_failure],
            given_back: vec!["T-002".to_owned()],
        },
    ]);

    let err = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    assert_eq!(
        wave.retry_only_args(),
        vec![Some(ids(&["T-001"])), Some(ids(&["T-002"]))]
    );
    let message = err.to_string();
    assert!(
        message.contains("T-002 (timed out twice, timed out after 60s, log: .todo/logs/T-002.log)"),
        "{message}"
    );
    let hint = err.hint().expect("timeout failure must carry a hint");
    assert!(hint.contains("verify_timeout_seconds"), "{hint}");
    assert!(env.store.read_unlocked().unwrap().test_stamp.is_none());
    assert!(last_run_details(&env)["checks_ms"].as_u64().is_some());
}

#[test]
fn timed_out_wave_check_that_fails_on_second_try_reports_timed_out_and_then_failed() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::new(|_| {
        Ok(VerifyWaveOutcome::Ran {
            checked: 1,
            passed: Vec::new(),
            failed: vec![VerifyFailure {
                task: "T-002".to_owned(),
                exit_code: None,
                last_line: "timed out after 60s".to_owned(),
                timed_out: true,
                log: None,
            }],
            given_back: vec!["T-002".to_owned()],
        })
    })
    .with_retry_outcomes(vec![
        VerifyWaveOutcome::Off,
        VerifyWaveOutcome::Ran {
            checked: 1,
            passed: Vec::new(),
            failed: vec![VerifyFailure {
                task: "T-002".to_owned(),
                exit_code: Some(1),
                last_line: "assertion failed".to_owned(),
                timed_out: false,
                log: None,
            }],
            given_back: vec!["T-002".to_owned()],
        },
    ]);

    let err = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    let message = err.to_string();
    assert!(
        message.contains("T-002 (timed out and then failed, exit 1, assertion failed)"),
        "{message}"
    );
    let hint = err.hint().expect("timeout failure must carry a hint");
    assert!(hint.contains("verify_timeout_seconds"), "{hint}");
}

#[test]
fn plain_wave_failure_is_not_retried_and_mixed_wave_retries_only_timed_out() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();

    // Plain failure only: no second retry_given_back call after the wave.
    let plain_wave = two_failing_checks_wave();
    let err = run_with_verifier(&run_test_args(), &env.ctx(), &plain_wave).unwrap_err();
    assert_eq!(
        plain_wave.retry_only_args().len(),
        1,
        "a plain failure must not be retried after the wave"
    );
    assert!(
        !err.hint().unwrap_or("").contains("verify_timeout_seconds"),
        "{:?}",
        err.hint()
    );

    // Mixed wave: only T-002 timed out, so only T-002 is retried; T-003 stays failed.
    let mixed_wave = FakeWave::new(|_| {
        Ok(VerifyWaveOutcome::Ran {
            checked: 2,
            passed: Vec::new(),
            failed: vec![
                VerifyFailure {
                    task: "T-002".to_owned(),
                    exit_code: None,
                    last_line: "timed out".to_owned(),
                    timed_out: true,
                    log: None,
                },
                VerifyFailure {
                    task: "T-003".to_owned(),
                    exit_code: Some(1),
                    last_line: "plain failure".to_owned(),
                    timed_out: false,
                    log: None,
                },
            ],
            given_back: vec!["T-002".to_owned(), "T-003".to_owned()],
        })
    })
    .with_retry_outcomes(vec![
        VerifyWaveOutcome::Off,
        VerifyWaveOutcome::Ran {
            checked: 1,
            passed: vec!["T-002".to_owned()],
            failed: Vec::new(),
            given_back: Vec::new(),
        },
    ]);

    let err = run_with_verifier(&run_test_args(), &env.ctx(), &mixed_wave).unwrap_err();
    assert_eq!(
        mixed_wave.retry_only_args(),
        vec![Some(ids(&["T-001"])), Some(ids(&["T-002"]))],
        "only the timed-out task is retried, not the plain failure"
    );
    let message = err.to_string();
    assert!(
        message.contains("T-003 (exit 1, plain failure)"),
        "{message}"
    );
    assert!(!message.contains("T-002"), "{message}");
}
