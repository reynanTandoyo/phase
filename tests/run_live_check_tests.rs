//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::cli::{RunArgs, RunTarget};
use phase::cmd::run::run as run_cmd;
use phase::error::{EXIT_REFUSED, EXIT_USAGE};
use phase::integrity;
use phase::state::{PhaseKind, StampOutcome};
use serde_json::json;
use std::fs;
use std::thread;
use std::time::{Duration, Instant};
use support1::*;

#[test]
fn run_live_check_refuses_when_build_stamp_is_stale_or_wrong_phase() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    let build_head = env.repo.head_sha().unwrap();

    // Wrong phase
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.build_stamp = Some(pass_stamp(&build_head, "exit 0"));
    });
    let err = run_cmd(
        &RunArgs {
            target: RunTarget::LiveCheck,
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(!err.fixes().is_empty());

    // Stale build stamp in LIVE_TEST
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&build_head, "exit 0"));
    });
    env.commit_file("app.txt", "dirty after build\n", "edit after build");
    let err = run_cmd(
        &RunArgs {
            target: RunTarget::LiveCheck,
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(!err.fixes().is_empty());
}

#[test]
fn run_live_check_refuses_a_command_that_cannot_be_found_and_records_no_stamp() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config("exit 0", "exit 0", "phase-no-such-program-xyz");
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let err = run_cmd(&live_check_run(), &env.ctx()).unwrap_err();
    assert_eq!(err.code(), "config_error");
    assert_eq!(err.exit_code(), EXIT_USAGE);
    assert!(err.to_string().contains("live_check_cmd"), "{err}");
    assert!(
        err.to_string().contains("phase-no-such-program-xyz"),
        "{err}"
    );
    assert!(err.fixes().iter().any(|f| f == "phase status"));

    let state = env.store.read_unlocked().unwrap();
    assert!(state.live_stamp.is_none(), "no live stamp may be recorded");
    let journal = env.store.read_journal().unwrap();
    assert!(
        journal.iter().all(|entry| entry.action != "run_live_check"),
        "no live-check journal entry may be written"
    );
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_live_check_exit_2_records_fail_and_points_at_the_command_first() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config("exit 0", "exit 0", "exit 2");
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let report = run_cmd(&live_check_run(), &env.ctx()).unwrap();
    assert_eq!(report.next[0], "exit 2");
    assert!(report.next.iter().any(|n| n.starts_with("todo add")));
    assert!(
        report.human.lines().any(|line| line
            == "Exit 2 is usually a usage error, not a failed check: run `exit 2` on its own and check live_check_cmd before filing tasks."),
        "{}",
        report.human
    );

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.live_stamp.expect("live_stamp should be recorded");
    assert_eq!(stamp.outcome, StampOutcome::Fail);
    assert_eq!(stamp.exit_code, 2);
}

#[test]
fn run_live_check_exit_1_has_no_usage_error_line() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config("exit 0", "exit 0", "exit 1");
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let report = run_cmd(&live_check_run(), &env.ctx()).unwrap();
    assert!(!report.human.contains("usage error"), "{}", report.human);
    assert!(
        !report.next.iter().any(|n| n == "exit 1"),
        "{:?}",
        report.next
    );

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.live_stamp.expect("live_stamp should be recorded");
    assert_eq!(stamp.outcome, StampOutcome::Fail);
    assert_eq!(stamp.exit_code, 1);
}

#[test]
fn run_live_check_silent_failure_warns_and_suggests_running_by_hand() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config("exit 0", "exit 0", "exit 1");
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let report = run_cmd(&live_check_run(), &env.ctx()).unwrap();
    let expected_warning = "warning: live_check_cmd failed without printing anything; run `exit 1` by hand in the repository to see why it exited with code 1";
    assert!(
        report.human.lines().any(|line| line == expected_warning),
        "{}",
        report.human
    );
    assert_eq!(report.data["warnings"], json!([expected_warning]));

    // Exit 2 keeps its usage-error line alongside the silent-failure warning.
    env.write_accepted_config("exit 0", "exit 0", "exit 2");
    let exit_2_report = run_cmd(&live_check_run(), &env.ctx()).unwrap();
    let expected_exit_2_warning = "warning: live_check_cmd failed without printing anything; run `exit 2` by hand in the repository to see why it exited with code 2";
    assert!(
        exit_2_report.human.lines().any(|line| line
            == "Exit 2 is usually a usage error, not a failed check: run `exit 2` on its own and check live_check_cmd before filing tasks."),
        "{}",
        exit_2_report.human
    );
    assert!(
        exit_2_report
            .human
            .lines()
            .any(|line| line == expected_exit_2_warning),
        "{}",
        exit_2_report.human
    );
    assert_eq!(
        exit_2_report.data["warnings"],
        json!([expected_exit_2_warning])
    );
}

#[test]
fn run_live_check_failure_with_output_has_no_silent_failure_warning() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config("exit 0", "exit 0", "echo check failed&& exit 1");
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let report = run_cmd(&live_check_run(), &env.ctx()).unwrap();
    assert!(
        !report.human.contains("without printing anything"),
        "{}",
        report.human
    );
    assert_eq!(report.data["warnings"], json!([]));
}

#[test]
fn run_live_check_keeps_background_processes_alive() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    let live_cmd = if cfg!(windows) {
        "start \"\" /b cmd /c \"ping -n 5 127.0.0.1 >nul && echo alive> marker.txt\" && echo started"
    } else {
        "(sleep 4; echo alive > marker.txt) & echo started"
    };
    env.write_accepted_toml(&format!(
        "test_cmd = 'exit 0'\nbuild_cmd = 'exit 0'\nlive_check_cmd = '{live_cmd}'\n"
    ));
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let started = Instant::now();
    let report = run_cmd(&live_check_run(), &env.ctx()).unwrap();
    let elapsed = started.elapsed();
    assert_eq!(report.command, "run live-check");
    assert!(
        elapsed < Duration::from_secs(10),
        "live-check took {elapsed:?}; pipe readers did not time out"
    );

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.live_stamp.expect("live_stamp should be recorded");
    assert_eq!(stamp.outcome, StampOutcome::Pass);

    let marker = env.repo.root().join("marker.txt");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !marker.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(100));
    }
    assert!(
        marker.is_file(),
        "background process started by live_check_cmd did not survive"
    );
    assert_eq!(fs::read_to_string(&marker).unwrap().trim(), "alive");
}
