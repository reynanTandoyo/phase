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
use serde_json::json;
use support1::*;

/// A `test_cmd` that appends a line to `app.txt`, the tracked file the fixture
/// commits, so the command changes a tracked file (DEC-033).
fn append_cmd() -> &'static str {
    if cfg!(windows) {
        "echo x>> app.txt"
    } else {
        "echo x >> app.txt"
    }
}

#[test]
fn run_test_checks_every_task_when_deferred_checks_is_all() {
    let env = TestRepo::new();
    env.write_accepted_toml(&format!(
        "test_cmd = \"{}\"\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\ndeferred_checks = \"all\"\n",
        marker_cmd()
    ));
    // No task of this cycle: with "all" the wave still runs over every task.
    env.set_state(|s| s.phase = PhaseKind::Test);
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

    assert_eq!(wave.retry_only_args(), vec![None]);
    assert_eq!(wave.wave_only_args(), vec![None]);
    assert!(env.repo.root().join("marker.txt").is_file());
}

#[test]
fn run_test_skips_both_todo_steps_without_cycle_tasks() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.set_state(|s| s.phase = PhaseKind::Test);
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

    assert_eq!(wave.call_count(), 0, "no cycle task, no deferred wave");
    assert!(wave.retry_only_args().is_empty(), "no cycle task, no retry");
    assert!(
        env.repo.root().join("marker.txt").is_file(),
        "test_cmd still runs without cycle tasks"
    );
    assert!(
        report.human.contains("No cycle tasks to check."),
        "{}",
        report.human
    );
    assert_eq!(
        report.data["deferred_checks"],
        json!({ "checked": 0, "passed": [], "retried": [], "given_back": [], "without_check": 0, "covered": [] })
    );
    let state = env.store.read_unlocked().unwrap();
    assert!(state.test_stamp.is_some(), "test_stamp should be recorded");
}

#[test]
fn run_test_reports_the_tracked_file_its_command_changed() {
    let env = TestRepo::new();
    env.write_accepted_config(append_cmd(), "exit 0", "exit 0");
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
    assert_eq!(report.data["changed_by_command"], json!(["app.txt"]));
    assert!(
        report.human.contains(
            "The command changed or created files: app.txt. The stamp is stale until they are restored or committed."
        ),
        "{}",
        report.human
    );
    assert_eq!(report.next[0], "git restore app.txt", "{:?}", report.next);
    assert!(report.next.iter().any(|n| n == "phase advance"));

    let state = env.store.read_unlocked().unwrap();
    assert!(
        state.test_stamp.is_some(),
        "the stamp is still recorded when the command changed files"
    );
}

#[test]
fn run_test_reports_no_changed_files_when_its_command_changes_nothing() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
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
    assert!(
        report.data.get("changed_by_command").is_none(),
        "{}",
        report.data
    );
    assert!(
        !report.human.contains("The command changed"),
        "{}",
        report.human
    );
    assert!(report.next.iter().all(|n| !n.starts_with("git restore")));
}

#[test]
fn run_test_does_not_report_a_clean_ignored_file() {
    let env = TestRepo::new();
    env.write_accepted_toml(&format!(
        "test_cmd = \"{}\"\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\nclean_ignore = [\"app.txt\"]\n",
        append_cmd()
    ));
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
    assert!(
        report.data.get("changed_by_command").is_none(),
        "{}",
        report.data
    );
    assert!(
        !report.human.contains("The command changed"),
        "{}",
        report.human
    );
}

#[test]
fn run_test_refuses_in_wrong_phase() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");

    // DONE and OFF make a plain run, see plain_run_tests.
    for phase in [PhaseKind::Code, PhaseKind::Build, PhaseKind::LiveTest] {
        env.set_state(|s| s.phase = phase);
        let err = run_cmd(
            &RunArgs {
                target: RunTarget::Test(RunTestArgs::default()),
                no_wait: false,
                priority: None,
            },
            &env.ctx(),
        )
        .unwrap_err();
        assert_eq!(err.exit_code(), EXIT_REFUSED);
        assert!(
            !err.fixes().is_empty(),
            "wrong phase {phase} should include a fix command"
        );
    }
}

#[test]
fn run_build_stamps_head_when_test_stamp_is_fresh() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    let head = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let report = run_cmd(
        &RunArgs {
            target: RunTarget::Build,
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
    )
    .unwrap();
    assert_eq!(report.command, "run build");

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.build_stamp.expect("build_stamp should be recorded");
    assert_eq!(stamp.sha, head);
    assert_eq!(stamp.outcome, StampOutcome::Pass);
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn todo_commit_does_not_make_test_stamp_stale_for_build() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    let test_head = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&test_head, "exit 0"));
    });

    let todo_head = env.commit_file("TODO.md", "- [x] T-018\n", "update TODO.md");
    assert_ne!(test_head, todo_head);

    let report = run_cmd(
        &RunArgs {
            target: RunTarget::Build,
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
    )
    .unwrap();
    assert_eq!(report.command, "run build");

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.build_stamp.expect("build_stamp should be recorded");
    assert_eq!(stamp.sha, todo_head);
    assert_eq!(stamp.outcome, StampOutcome::Pass);
}

#[test]
fn run_build_refuses_when_test_stamp_is_stale() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    let test_head = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&test_head, "exit 0"));
    });

    env.commit_file("app.txt", "changed\n", "edit code after test");

    let err = run_cmd(
        &RunArgs {
            target: RunTarget::Build,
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
fn run_build_failure_bounces_to_code_and_clears_stamps() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 1", "exit 0");
    let head = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, "exit 0"));
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let err = run_cmd(
        &RunArgs {
            target: RunTarget::Build,
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Code);
    assert!(state.test_stamp.is_none());
    assert!(state.build_stamp.is_none());
    assert!(state.live_stamp.is_none());
    assert!(integrity::verify(&env.store).is_ok());

    let journal = env.store.read_journal().unwrap();
    assert_eq!(journal.last().unwrap().action, "build_bounce");
}

#[test]
fn run_build_refuses_in_wrong_phase() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();

    let err = run_cmd(
        &RunArgs {
            target: RunTarget::Build,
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
fn run_live_check_records_pass_and_fail_outcomes() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();

    // Passing live-check
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let pass_report = run_cmd(
        &RunArgs {
            target: RunTarget::LiveCheck,
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
    )
    .unwrap();
    assert_eq!(pass_report.command, "run live-check");
    assert!(pass_report.next.iter().any(|n| n == "phase advance"));
    let state = env.store.read_unlocked().unwrap();
    let stamp = state.live_stamp.expect("live_stamp should be recorded");
    assert_eq!(stamp.sha, head);
    assert_eq!(stamp.outcome, StampOutcome::Pass);
    assert_eq!(stamp.exit_code, 0);

    // Failing live-check still records Fail stamp and tells agent to file bugs via todo add
    env.write_accepted_config("exit 0", "exit 0", "exit 2");
    let fail_report = run_cmd(
        &RunArgs {
            target: RunTarget::LiveCheck,
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
    )
    .unwrap();
    assert_eq!(fail_report.command, "run live-check");
    assert!(
        fail_report.next.iter().any(|n| n.starts_with("todo add")),
        "failed live-check should guide agent to file failures with todo add"
    );
    let state = env.store.read_unlocked().unwrap();
    let stamp = state.live_stamp.expect("live_stamp should be recorded");
    assert_eq!(stamp.sha, head);
    assert_eq!(stamp.outcome, StampOutcome::Fail);
    assert_eq!(stamp.exit_code, 2);
    assert!(integrity::verify(&env.store).is_ok());
}
