//! `phase run test` starts no task check while the tests are red (T-462).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::cmd::run::run_with_verifier;
use phase::state::PhaseKind;
use serde_json::json;
use support1::*;
use support2::*;

/// Puts the cycle in TEST with T-001 and T-002 in scope and returns a passing
/// verifier that knows both as pending.
fn enter_test_with_pending_checks(env: &TestRepo) -> FakeWave {
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.open_at_start = vec!["T-001".to_owned(), "T-002".to_owned()];
    });
    FakeWave::passing(2, &["T-001", "T-002"])
        .with_pending_tasks(["T-001", "T-002"].map(|id| done_in(id, "M1")).to_vec())
}

#[test]
fn a_red_test_cmd_starts_no_todo_step_and_names_the_pending_checks() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 1", "exit 0", "exit 0");
    let wave = enter_test_with_pending_checks(&env);

    let err = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    assert!(
        err.to_string()
            .starts_with("test command failed with exit code 1"),
        "{err}"
    );
    assert!(wave.wave_only_args().is_empty());
    assert!(wave.retry_only_args().is_empty());
    assert!(wave.marked.borrow().is_empty());
    let details = last_run_details(&env);
    assert_eq!(details["checks_ms"], json!(0));
    assert_eq!(
        details["deferred_checks"],
        json!({
            "checked": 0,
            "passed": [],
            "retried": [],
            "given_back": [],
            "without_check": null,
            "not_run": ["T-001", "T-002"],
            "covered": [],
        })
    );
}

#[test]
fn the_next_green_run_runs_the_pending_checks() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 1", "exit 0", "exit 0");
    let wave = enter_test_with_pending_checks(&env);
    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    run_test_report(&env, &wave);

    assert_eq!(wave.wave_only_args(), vec![Some(ids(&["T-001", "T-002"]))]);
    assert_eq!(wave.retry_only_args().len(), 1);
}

#[test]
fn a_step_that_passed_only_alone_still_runs_the_checks() {
    let env = TestRepo::new();
    let cmd = if cfg!(windows) {
        "if defined PHASE_RETRY_ALONE (echo PHASE-STEP unit ok 1) else (echo PHASE-STEP unit failed 1& exit 1)"
    } else {
        "if [ -n \"$PHASE_RETRY_ALONE\" ]; then echo PHASE-STEP unit ok 1; else echo PHASE-STEP unit failed 1; exit 1; fi"
    };
    env.write_accepted_toml(&format!(
        "test_cmd = '{cmd}'\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\nretry_failed_alone = true\n"
    ));
    let wave = enter_test_with_pending_checks(&env);

    let report = run_test_report(&env, &wave);

    assert_eq!(report.data["passed_only_alone"], json!(["unit"]));
    assert_eq!(wave.wave_only_args(), vec![Some(ids(&["T-001", "T-002"]))]);
}

#[test]
fn an_accepted_baseline_still_runs_the_checks() {
    let env = TestRepo::new();
    env.write_accepted_config(failing_steps_cmd(), "exit 0", "exit 0");
    let wave = enter_test_with_pending_checks(&env);
    let sha = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.baseline = Some(make_baseline(
            &sha,
            &["lint", "e2e"],
            Some("2026-01-01T00:05:00Z"),
        ));
    });

    run_test_report(&env, &wave);

    assert_eq!(wave.wave_only_args(), vec![Some(ids(&["T-001", "T-002"]))]);
}
