//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::cli::{RunArgs, RunTarget};
use phase::cmd::run::{
    SharedWith, attach_shared_failure_hint, last_run_needs, run as run_cmd, run_with_verifier,
    running_beside_line, shared_failure_note, wait_line,
};
use phase::error::PhaseError;
use phase::queue::{Entry, Target, WaitReason, WaitStatus};
use phase::state::{JournalEntry, PhaseKind};
use serde_json::json;
use std::path::PathBuf;
use support1::*;
use support2::*;

// ------------------------------------------------------------ shared runs and needs (T-297)

#[test]
fn last_run_needs_reads_duration_and_peak_memory_from_last_passed_run() {
    let env = TestRepo::new();
    assert_eq!(last_run_needs(&env.store, Target::Test), (None, None));
    assert_eq!(last_run_needs(&env.store, Target::Build), (None, None));
    assert_eq!(
        last_run_needs(&env.store, Target::TestChanged),
        (None, None)
    );
    assert_eq!(last_run_needs(&env.store, Target::LiveTest), (None, None));

    // Seed a passed test run with stages, checks and peak memory, followed by a
    // failed test run and a passed build run.
    for (action, details) in [
        (
            "run_test",
            json!({
                "outcome": "pass",
                "duration_ms": 2000,
                "checks_ms": 500,
                "stages": [{ "name": "fmt", "seconds": 1.5 }],
                "peak_memory_bytes": 512_000_000u64,
            }),
        ),
        (
            "run_test",
            json!({
                "outcome": "fail",
                "duration_ms": 100,
                "peak_memory_bytes": 50_000_000u64,
            }),
        ),
        (
            "run_build",
            json!({
                "outcome": "pass",
                "duration_ms": 9000,
                "peak_memory_bytes": 900_000_000u64,
            }),
        ),
        (
            "baseline_record",
            json!({
                "duration_ms": 3000,
                "peak_memory_bytes": 300_000_000u64,
            }),
        ),
    ] {
        let entry = JournalEntry::new("orchestrator", action, details);
        env.store
            .mutate_locked_with_journal(entry, |_| Ok(()))
            .unwrap();
    }

    assert_eq!(
        last_run_needs(&env.store, Target::Test),
        (Some(4000), Some(512_000_000))
    );
    assert_eq!(
        last_run_needs(&env.store, Target::Build),
        (Some(9000), Some(900_000_000))
    );
    assert_eq!(
        last_run_needs(&env.store, Target::Baseline),
        (Some(3000), Some(300_000_000))
    );

    // An older passed entry without peak_memory_bytes leaves expected_peak_bytes None.
    let older = JournalEntry::new(
        "orchestrator",
        "run_test",
        json!({ "outcome": "pass", "duration_ms": 1234 }),
    );
    env.store
        .mutate_locked_with_journal(older, |_| Ok(()))
        .unwrap();
    assert_eq!(last_run_needs(&env.store, Target::Test), (Some(1234), None));

    // A plain run counts for its own target, unless it failed.
    for (outcome, duration_ms) in [("pass", 700), ("fail", 5)] {
        let entry = JournalEntry::new(
            "orchestrator",
            "plain_run",
            json!({ "target": "test", "outcome": outcome, "duration_ms": duration_ms }),
        );
        env.store
            .mutate_locked_with_journal(entry, |_| Ok(()))
            .unwrap();
    }
    assert_eq!(last_run_needs(&env.store, Target::Test), (Some(700), None));
    assert_eq!(
        last_run_needs(&env.store, Target::Build),
        (Some(9000), Some(900_000_000))
    );
}

#[test]
fn wait_line_appends_wait_reason_when_present() {
    let now = chrono::Utc::now();
    let holder = Entry {
        pid: 1,
        repo_root: PathBuf::from("C:/repos/Zephium"),
        project: "Zephium".to_owned(),
        target: Target::Build,
        since: (now - chrono::Duration::seconds(120)).to_rfc3339(),
        expected_ms: None,
        alone: false,
        expected_peak_bytes: None,
        priority: Some(5),
    };
    let mut status = WaitStatus {
        lane: Target::Test.lane(),
        ahead: 1,
        holder: Some(holder),
        reason: None,
        waited_ms: 0,
        starts_in_ms: None,
    };
    assert_eq!(
        wait_line(&status, now),
        "Waiting for Zephium (build, running 2 min); 1 ahead of you."
    );
    for reason in [
        WaitReason::NoFreeSeat,
        WaitReason::Alone,
        WaitReason::SameRepository,
        WaitReason::LowMemory,
        WaitReason::Measuring,
        WaitReason::BusyCpu,
        WaitReason::Unknown,
    ] {
        status.reason = Some(reason);
        assert_eq!(
            wait_line(&status, now),
            format!(
                "Waiting for Zephium (build, running 2 min); 1 ahead of you. Waiting because {}.",
                reason.as_str()
            )
        );
    }
}

#[test]
fn running_beside_line_and_shared_failure_hint_format_neighbours() {
    assert_eq!(running_beside_line(&[]), None);
    assert_eq!(shared_failure_note(&[]), None);

    let one = vec![SharedWith {
        project: "Zephium".to_owned(),
        target: Target::Build,
    }];
    assert_eq!(
        running_beside_line(&one).as_deref(),
        Some("Running beside Zephium (build).")
    );
    assert_eq!(
        shared_failure_note(&one).as_deref(),
        Some(
            "Zephium (build) ran beside this test. If the failure looks like a timeout, repeat it with: phase run test --alone."
        )
    );

    // Duplicates are collapsed while preserving order of first appearance.
    let several = vec![
        SharedWith {
            project: "Zephium".to_owned(),
            target: Target::Build,
        },
        SharedWith {
            project: "MusicDownloader".to_owned(),
            target: Target::Test,
        },
        SharedWith {
            project: "Zephium".to_owned(),
            target: Target::Build,
        },
    ];
    assert_eq!(
        running_beside_line(&several).as_deref(),
        Some("Running beside Zephium (build), MusicDownloader (test).")
    );
    assert_eq!(
        shared_failure_note(&several).as_deref(),
        Some(
            "Zephium (build), MusicDownloader (test) ran beside this test. If the failure looks like a timeout, repeat it with: phase run test --alone."
        )
    );

    // Empty shared_with leaves an error untouched.
    let untouched = attach_shared_failure_hint(
        PhaseError::command_failed("failed")
            .with_hint("fix the tests")
            .with_fix("phase run test"),
        &[],
    );
    assert_eq!(untouched.hint(), Some("fix the tests"));
    assert_eq!(untouched.fixes(), ["phase run test"]);

    // Non-empty shared_with appends the note to hint and adds --alone to fixes.
    let shared = attach_shared_failure_hint(
        PhaseError::command_failed("failed")
            .with_hint("fix the tests")
            .with_fix("phase run test"),
        &one,
    );
    assert_eq!(
        shared.hint(),
        Some(
            "fix the tests. Zephium (build) ran beside this test. If the failure looks like a timeout, repeat it with: phase run test --alone."
        )
    );
    assert_eq!(shared.fixes(), ["phase run test", "phase run test --alone"]);
}

#[test]
fn unshared_run_test_and_run_build_record_empty_shared_with() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();

    let test_report =
        run_with_verifier(&run_test_args(), &env.ctx(), &FakeWave::passing(0, &[])).unwrap();
    assert_eq!(test_report.data["shared_with"], json!([]));
    assert_eq!(last_run_details(&env)["shared_with"], json!([]));

    // Failed test run records empty shared_with and adds no --alone hint.
    env.write_accepted_config("exit 1", "exit 0", "exit 0");
    let test_err =
        run_with_verifier(&run_test_args(), &env.ctx(), &FakeWave::passing(0, &[])).unwrap_err();
    assert_eq!(last_run_details(&env)["shared_with"], json!([]));
    assert!(!test_err.hint().unwrap_or_default().contains("ran beside"));
    assert!(!test_err.fixes().iter().any(|f| f.contains("--alone")));

    // Stage failure records empty shared_with and adds no --alone hint.
    env.write_accepted_config_with_stages("exit 0", &[("lint", "exit 2")]);
    let stage_err =
        run_with_verifier(&run_test_args(), &env.ctx(), &FakeWave::passing(0, &[])).unwrap_err();
    assert_eq!(last_run_details(&env)["shared_with"], json!([]));
    assert!(!stage_err.hint().unwrap_or_default().contains("ran beside"));
    assert!(!stage_err.fixes().iter().any(|f| f.contains("--alone")));

    // Passed and failed builds record empty shared_with.
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, "exit 0"));
    });
    let build_args = RunArgs {
        target: RunTarget::Build,
        no_wait: false,
        priority: None,
    };
    let build_report = run_cmd(&build_args, &env.ctx()).unwrap();
    assert_eq!(build_report.data["shared_with"], json!([]));
    assert_eq!(
        last_journal_entry(&env, "run_build")["details"]["shared_with"],
        json!([])
    );

    env.write_accepted_config("exit 0", "exit 1", "exit 0");
    run_cmd(&build_args, &env.ctx()).unwrap_err();
    assert_eq!(
        last_journal_entry(&env, "build_bounce")["details"]["shared_with"],
        json!([])
    );
}
