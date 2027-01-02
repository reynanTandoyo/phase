//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::cli::{BaselineArgs, RunArgs, RunTarget};
use phase::cmd::run::{RunUsage, run as run_cmd, run_with_verifier};
use phase::error::PhaseError;
use phase::integrity;
use phase::state::{JournalEntry, PhaseKind};
use phase::todo_cli::VerifyWaveOutcome;
use serde_json::json;
use support1::*;
use support2::*;

// ------------------------------------------------------------ CPU time and peak memory (T-294)

/// Asserts that `value` has both usage values on Windows, where a Job Object
/// measures the run, and neither of them elsewhere.
fn assert_usage(value: &serde_json::Value) {
    if cfg!(windows) {
        assert!(value["cpu_ms"].is_u64(), "{value}");
        assert!(
            value["peak_memory_bytes"].as_u64().is_some_and(|b| b > 0),
            "{value}"
        );
    } else {
        assert_no_usage(value);
    }
}

/// Asserts that `value` leaves both usage values out, not even as null.
fn assert_no_usage(value: &serde_json::Value) {
    assert!(value.get("cpu_ms").is_none(), "{value}");
    assert!(value.get("peak_memory_bytes").is_none(), "{value}");
}

#[test]
fn usage_adds_cpu_times_and_keeps_the_largest_peak() {
    let total = usage(Some(100), Some(7)).and(usage(Some(20), Some(9)));
    assert_eq!(total, usage(Some(120), Some(9)));
    assert_eq!(total.and(usage(Some(1), None)), usage(Some(121), None));
    assert_eq!(total.and(RunUsage::UNKNOWN), RunUsage::UNKNOWN);
}

#[test]
fn run_test_records_its_usage_when_no_task_check_ran() {
    let env = TestRepo::new();
    env.write_accepted_config_with_stages("echo test", &[("quick", "echo stage")]);
    env.enter_test_with_cycle_task();

    let report =
        run_with_verifier(&run_test_args(), &env.ctx(), &FakeWave::passing(0, &[])).unwrap();

    assert_usage(&report.data);
    let details = last_run_details(&env);
    assert_usage(&details);
    assert_eq!(details.get("cpu_ms"), report.data.get("cpu_ms"));
    assert_eq!(
        details.get("peak_memory_bytes"),
        report.data.get("peak_memory_bytes")
    );
}

#[test]
fn run_test_leaves_the_usage_out_when_todo_ran_a_check() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(1, &["T-001"]);
    let report = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap();
    assert_no_usage(&report.data);
    assert_no_usage(&last_run_details(&env));

    // A retried check counts too, even when the wave itself ran none.
    let wave = FakeWave::passing(0, &[]).with_retry(VerifyWaveOutcome::Ran {
        checked: 1,
        passed: vec!["T-001".to_owned()],
        failed: Vec::new(),
        given_back: Vec::new(),
    });
    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap();
    assert_no_usage(&last_run_details(&env));

    // When todo fails, nobody knows which checks ran.
    let wave = FakeWave::new(|_| Err(PhaseError::command_failed("todo broke")));
    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();
    assert_no_usage(&last_run_details(&env));
}

#[test]
fn a_failed_run_test_and_a_failed_stage_record_their_usage() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 1", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);
    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();
    assert_usage(&last_run_details(&env));

    env.write_accepted_config_with_stages("exit 0", &[("quick", "exit 3")]);
    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();
    let details = last_run_details(&env);
    assert_eq!(details["failed_stage"], json!("quick"));
    assert_usage(&details);
}

#[test]
fn run_build_records_its_usage_when_it_passes_and_when_it_fails() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, "exit 0"));
    });
    let args = RunArgs {
        target: RunTarget::Build,
        no_wait: false,
        priority: None,
    };
    let report = run_cmd(&args, &env.ctx()).unwrap();
    assert_usage(&report.data);
    assert_usage(&last_journal_entry(&env, "run_build")["details"]);

    env.write_accepted_config("exit 0", "exit 1", "exit 0");
    run_cmd(&args, &env.ctx()).unwrap_err();
    assert_usage(&last_journal_entry(&env, "build_bounce")["details"]);
}

#[test]
fn baseline_records_its_usage() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config(passing_steps_cmd(), "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::Code;
        s.start_sha = Some(head);
    });
    let args = BaselineArgs {
        action: None,
        no_wait: false,
        priority: None,
    };
    let report = phase::cmd::baseline::run(&args, &env.ctx()).unwrap();
    assert_usage(&report.data);
    assert_usage(&last_journal_entry(&env, "baseline_record")["details"]);
}

#[test]
fn a_journal_without_usage_values_still_reads() {
    let env = TestRepo::new();
    let old = json!({ "sha": "abc", "exit_code": 0, "outcome": "pass", "duration_ms": 5 });
    let entry = JournalEntry::new("orchestrator", "run_test", old.clone());
    env.store
        .mutate_locked_with_journal(entry, |_| Ok(()))
        .unwrap();

    let journal = env.store.read_journal().unwrap();
    assert_eq!(journal.last().unwrap().details, old);
    phase::history::history(&journal, chrono::Utc::now());
    assert!(integrity::verify(&env.store).is_ok());
}
