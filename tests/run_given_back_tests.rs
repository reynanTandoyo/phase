//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::accepted;
use phase::cli::{RunArgs, RunTarget, RunTestArgs};
use phase::cmd::run::run_with_verifier;
use phase::error::EXIT_REFUSED;
use phase::state::{DispatchRecord, PhaseKind};
use phase::todo_cli::{VerifyFailure, VerifyWaveOutcome};
use serde_json::json;
use support1::*;

/// A dispatch record for `task_id`; only the task ID matters to these tests.
fn dispatch(task_id: &str) -> DispatchRecord {
    DispatchRecord {
        task_id: task_id.to_owned(),
        level: 1,
        runner: "claude".to_owned(),
        model: "claude-haiku-5-5".to_owned(),
        effort: "xhigh".to_owned(),
        agent_name: format!("phase-{task_id}-claude"),
        at: "2026-01-01T00:00:00Z".to_owned(),
        fallback_reason: None,
        worktree_path: None,
        branch: None,
        unconfirmed: false,
    }
}

/// Puts the cycle in TEST with `--only M1`, T-001 open at start and the highest
/// task ID at start `start_max`.
fn enter_test_scoped_to_m1(env: &TestRepo, start_max: Option<u32>) {
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.scope_only = vec!["M1".to_owned()];
        s.open_at_start = vec!["T-001".to_owned()];
        s.start_max_task_id = start_max;
    });
}

fn run_test_with(env: &TestRepo, wave: &FakeWave) {
    run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
        wave,
    )
    .unwrap();
}

#[test]
fn run_test_retries_given_back_tasks_before_the_deferred_checks() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(1, &["T-001"]).with_retry(VerifyWaveOutcome::Ran {
        checked: 1,
        passed: vec!["T-004".to_owned()],
        failed: Vec::new(),
        given_back: Vec::new(),
    });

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
    assert_eq!(wave.call_count(), 1);
    assert!(
        env.repo.root().join("marker.txt").is_file(),
        "a passing retry and wave must let test_cmd run"
    );
    assert_eq!(
        report.data["deferred_checks"],
        json!({
            "checked": 1,
            "passed": ["T-001"],
            "retried": ["T-004"],
            "given_back": [],
            "without_check": 0,
            "covered": [],
        })
    );
    assert!(
        report
            .human
            .contains("given-back retry: 1 retried, 1 passed"),
        "{}",
        report.human
    );
    let retried_at = report.human.find("given-back retry: 1 retried, 1 passed");
    let checks_at = report
        .human
        .find("deferred checks: 1 run, 1 passed, 0 given back");
    assert!(
        matches!((retried_at, checks_at), (Some(r), Some(c)) if r < c),
        "the retry line comes before the deferred-check line: {}",
        report.human
    );

    let state = env.store.read_unlocked().unwrap();
    assert!(state.test_stamp.is_some(), "test_stamp should be recorded");
}

#[test]
fn run_test_fails_after_test_cmd_when_a_given_back_task_still_fails() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]).with_retry(VerifyWaveOutcome::Ran {
        checked: 1,
        passed: Vec::new(),
        failed: vec![VerifyFailure {
            task: "T-004".to_owned(),
            exit_code: Some(1),
            last_line: "still broken".to_owned(),
            timed_out: false,
            log: None,
        }],
        given_back: vec!["T-004".to_owned()],
    });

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
    assert_eq!(
        wave.call_count(),
        1,
        "a failed retry no longer stops the deferred wave (GitHub #19)"
    );
    assert!(
        env.repo.root().join("marker.txt").is_file(),
        "a failed retry must not stop test_cmd from running"
    );
    assert_eq!(err.code(), "command_failed");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(
        err.to_string().starts_with(
            "deferred task checks failed: T-004 (exit 1, still broken); test command passed (exit 0)"
        ),
        "{err}"
    );
    assert_eq!(
        err.fixes(),
        &["todo show T-004".to_owned(), "phase run test".to_owned()]
    );

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Test);
    assert!(state.test_stamp.is_none());
}

#[test]
fn run_test_retries_nothing_when_no_task_was_given_back_or_checks_are_off() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();

    // The default retry outcome is Off: nothing was given back.
    let wave = FakeWave::passing(1, &["T-001"]);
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
    assert_eq!(wave.call_count(), 1);
    assert_eq!(
        report.data["deferred_checks"],
        json!({
            "checked": 1,
            "passed": ["T-001"],
            "retried": [],
            "given_back": [],
            "without_check": 0,
            "covered": [],
        })
    );
    assert!(
        report.human.contains("given-back retry: none"),
        "{}",
        report.human
    );

    // Retry outcome Off: verification is disabled, so nothing is retried.
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::new(|_| Ok(VerifyWaveOutcome::Off)).with_retry(VerifyWaveOutcome::Off);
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
    assert_eq!(report.data["deferred_checks"], json!("off"));
    assert!(!report.human.contains("Retried"), "{}", report.human);
}

#[test]
fn run_test_reports_scope_tasks_without_a_check_and_given_back() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.open_at_start = vec!["T-001".to_owned(), "T-002".to_owned(), "T-003".to_owned()];
    });
    let wave = FakeWave::new(|_| {
        Ok(VerifyWaveOutcome::Ran {
            checked: 2,
            passed: vec!["T-001".to_owned()],
            failed: Vec::new(),
            given_back: vec!["T-002".to_owned()],
        })
    })
    .with_pending_tasks(vec![done_in("T-001", "M1"), done_in("T-002", "M1")]);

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
    assert_eq!(
        report.data["deferred_checks"],
        json!({
            "checked": 2,
            "passed": ["T-001"],
            "retried": [],
            "given_back": ["T-002"],
            "without_check": 1,
            "covered": [],
        })
    );
    assert!(
        report.human.contains(
            "given-back retry: none\ndeferred checks: 2 run, 1 passed, 1 given back (1 scope task with no pending check)"
        ),
        "{}",
        report.human
    );
}

#[test]
fn run_test_omits_without_check_parenthesis_when_scope_is_all() {
    let env = TestRepo::new();
    let toml = format!(
        "test_cmd = \"{}\"\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\ndeferred_checks = \"all\"\n",
        marker_cmd()
    );
    accepted::write_accepted_bytes(&env.repo, toml.as_bytes()).unwrap();
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(2, &["T-001", "T-002"]);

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
    assert_eq!(
        report.data["deferred_checks"],
        json!({
            "checked": 2,
            "passed": ["T-001", "T-002"],
            "retried": [],
            "given_back": [],
            "without_check": null,
            "covered": [],
        })
    );
    assert!(
        report
            .human
            .contains("deferred checks: 2 run, 2 passed, 0 given back\n"),
        "{}",
        report.human
    );
    assert!(
        !report.human.contains("with no pending check"),
        "{}",
        report.human
    );
}

#[test]
fn run_test_checks_only_the_cycle_tasks_by_default() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.open_at_start = vec!["T-001".to_owned(), "t-002".to_owned()];
        s.dispatches = vec![dispatch("T-002"), dispatch("T-003")];
    });
    let wave = FakeWave::passing(0, &[]);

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

    // The open tasks, then the dispatched ones, de-duplicated ignoring case.
    let cycle = Some(vec![
        "T-001".to_owned(),
        "t-002".to_owned(),
        "T-003".to_owned(),
    ]);
    assert_eq!(wave.retry_only_args(), vec![cycle.clone()]);
    assert_eq!(wave.wave_only_args(), vec![cycle]);
    assert!(
        env.repo.root().join("marker.txt").is_file(),
        "test_cmd still runs after the cycle's checks"
    );
}

#[test]
fn run_test_checks_a_task_created_in_scope_during_the_cycle() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    enter_test_scoped_to_m1(&env, Some(1));
    // T-002 was created after `phase start` and finished without a dispatch.
    let wave = FakeWave::passing(0, &[]).with_pending_tasks(vec![done_in("T-002", "M1")]);

    run_test_with(&env, &wave);

    let cycle = Some(vec!["T-001".to_owned(), "T-002".to_owned()]);
    assert_eq!(wave.retry_only_args(), vec![cycle.clone()]);
    assert_eq!(wave.wave_only_args(), vec![cycle]);
}

#[test]
fn run_test_skips_a_task_created_outside_the_scope() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    enter_test_scoped_to_m1(&env, Some(1));
    let wave = FakeWave::passing(0, &[]).with_pending_tasks(vec![done_in("T-002", "M2")]);

    run_test_with(&env, &wave);

    let cycle = Some(vec!["T-001".to_owned()]);
    assert_eq!(wave.retry_only_args(), vec![cycle.clone()]);
    assert_eq!(wave.wave_only_args(), vec![cycle]);
}

#[test]
fn run_test_skips_a_task_that_existed_before_the_cycle() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    enter_test_scoped_to_m1(&env, Some(5));
    // T-002 is numbered below the start maximum: finished before the cycle.
    let wave = FakeWave::passing(0, &[]).with_pending_tasks(vec![done_in("T-002", "M1")]);

    run_test_with(&env, &wave);

    assert_eq!(wave.wave_only_args(), vec![Some(vec!["T-001".to_owned()])]);
}

#[test]
fn run_test_without_start_max_task_id_checks_the_tasks_of_the_cycle_as_before() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    enter_test_scoped_to_m1(&env, None);
    let wave = FakeWave::passing(0, &[]).with_pending_tasks(vec![done_in("T-002", "M1")]);

    run_test_with(&env, &wave);

    let cycle = Some(vec!["T-001".to_owned()]);
    assert_eq!(wave.retry_only_args(), vec![cycle.clone()]);
    assert_eq!(wave.wave_only_args(), vec![cycle]);
}
