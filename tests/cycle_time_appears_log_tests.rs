//! Integration tests for cycle time per phase in `phase status`, `phase advance`

#[path = "support/cycle_time.rs"]
mod support;

use phase::cli::{AdvanceArgs, FinishArgs, LogArgs, StartArgs};
use phase::cmd::lifecycle::{Lifecycle, format_cycle_times, run_in_with_dossier};
use phase::cmd::{Ctx, finish, status};
use phase::state::{JournalEntry, PhaseKind};
use phase::timing::CycleTimes;
use serde_json::json;
use support::*;

#[test]
fn cycle_time_appears_in_status_done_log_cycles_and_finish() {
    let fx = Fixture::new();
    let todo = EmptyTodo;
    let dossier = EmptyDossier;

    // Start a cycle in CODE.
    run_in_with_dossier(
        &Lifecycle::Start(&StartArgs {
            only: Vec::new(),
            exclude: Vec::new(),
        }),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();

    // `phase status` in CODE shows `Time:` with `(now)` on CODE and `data.time` in JSON.
    let status_code = status::run_in_with_dossier(&fx.repo(), &todo, &dossier, false).unwrap();
    assert!(
        status_code.human.contains("Time: CODE ")
            && status_code.human.contains("(now)")
            && status_code.human.contains(" · TEST ")
            && status_code.human.contains(" · BUILD ")
            && status_code.human.contains(" · LIVE_TEST ")
            && status_code.human.contains(" · total "),
        "unexpected status output in CODE:\n{}",
        status_code.human
    );
    let status_code_json = json_envelope(&status_code);
    assert_eq!(status_code_json["data"]["time"]["current"], json!("CODE"));

    // CODE -> TEST
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();

    // Record a passing test run and stamp.
    let head = fx.head();
    fx.store()
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "run_test", json!({"outcome": "pass"})),
            |state| {
                state.test_stamp = Some(stamp(&head, "echo test"));
                Ok(())
            },
        )
        .unwrap();

    // TEST -> BUILD
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();

    // Record a passing build run and stamp.
    fx.store()
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "run_build", json!({"outcome": "pass"})),
            |state| {
                state.build_stamp = Some(stamp(&head, "echo build"));
                Ok(())
            },
        )
        .unwrap();

    // BUILD -> LIVE_TEST
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();

    // Record a passing live-check run and stamp.
    fx.store()
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "run_live_check", json!({"outcome": "pass"})),
            |state| {
                state.live_stamp = Some(stamp(&head, "echo ok"));
                Ok(())
            },
        )
        .unwrap();

    // LIVE_TEST -> DONE prints `Cycle time:` and puts `data.cycle_time` in JSON.
    let done_report = run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();
    assert!(
        done_report.human.contains("Cycle time: CODE ")
            && !done_report.human.contains("(now)")
            && done_report.human.contains(" · total ")
            && !done_report.human.contains("waited "),
        "unexpected DONE report:\n{}",
        done_report.human
    );
    let done_json = json_envelope(&done_report);
    assert!(done_json["data"]["cycle_time"].is_object());
    assert_eq!(done_json["data"]["cycle_time"]["test_runs"], json!(1));
    assert_eq!(done_json["data"]["cycle_time"]["build_runs"], json!(1));
    assert_eq!(done_json["data"]["cycle_time"]["live_check_runs"], json!(1));
    assert_eq!(
        done_json["data"]["cycle_time"]["waited_seconds"],
        json!(0.0)
    );

    // `phase status` in DONE shows `Time:` without `(now)`.
    let status_done = status::run_in_with_dossier(&fx.repo(), &todo, &dossier, false).unwrap();
    assert!(
        status_done.human.contains("Time: CODE ") && !status_done.human.contains("(now)"),
        "unexpected status output in DONE:\n{}",
        status_done.human
    );
    let status_done_json = json_envelope(&status_done);
    assert!(status_done_json["data"]["time"]["current"].is_null());
    assert_eq!(status_done_json["data"]["phase"], json!(PhaseKind::Done));

    // `phase log --cycles` lists the cycle with run counts and `data.cycles` in JSON.
    let log_report = run_in_with_dossier(
        &Lifecycle::Log(&LogArgs {
            limit: 20,
            cycles: true,
        }),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();
    assert!(
        log_report.human.contains("Cycles: newest 1 of 1 cycles")
            && log_report.human.contains("UTC")
            && log_report.human.contains("tests 1, builds 1, live 1")
            && !log_report.human.contains("waited "),
        "unexpected log --cycles output:\n{}",
        log_report.human
    );
    let log_json = json_envelope(&log_report);
    let cycles = log_json["data"]["cycles"].as_array().unwrap();
    assert_eq!(cycles.len(), 1);
    assert_eq!(cycles[0]["test_runs"], json!(1));
    assert_eq!(cycles[0]["build_runs"], json!(1));
    assert_eq!(cycles[0]["live_check_runs"], json!(1));

    // `phase finish --dry-run` prints `Cycle time:` and puts `data.cycle_time` in JSON.
    let ctx = Ctx {
        dir: fx.root.clone(),
        json: false,
        quiet: false,
    };
    let finish_report = finish::run_in(&FinishArgs { dry_run: true }, &ctx, None).unwrap();
    assert!(
        finish_report.human.contains("Cycle time: CODE ")
            && !finish_report.human.contains("(now)")
            && finish_report.human.contains(" · total "),
        "unexpected finish output:\n{}",
        finish_report.human
    );
    let finish_json = json_envelope(&finish_report);
    assert!(finish_json["data"]["cycle_time"].is_object());
}

#[test]
fn waited_time_appears_in_format_and_log_cycles_only_when_above_zero() {
    let base = CycleTimes {
        cycle_id: Some("c1".to_owned()),
        started_at: "2026-01-01T10:00:00Z".to_owned(),
        ended_at: Some("2026-01-01T10:10:00Z".to_owned()),
        current: None,
        code_seconds: 300.0,
        test_seconds: 120.0,
        build_seconds: 60.0,
        live_test_seconds: 30.0,
        total_seconds: 510.0,
        waited_seconds: 0.0,
        test_runs: 1,
        build_runs: 1,
        live_check_runs: 1,
    };
    assert_eq!(
        format_cycle_times(&base),
        "CODE 5m00s · TEST 2m00s · BUILD 1m00s · LIVE_TEST 30s · total 8m30s"
    );

    let with_wait = CycleTimes {
        waited_seconds: 90.0,
        ..base
    };
    assert_eq!(
        format_cycle_times(&with_wait),
        "CODE 5m00s · TEST 2m00s · BUILD 1m00s · LIVE_TEST 30s · total 8m30s · waited 1m30s"
    );

    let fx = Fixture::new();
    let todo = EmptyTodo;
    let dossier = EmptyDossier;

    run_in_with_dossier(
        &Lifecycle::Start(&StartArgs {
            only: Vec::new(),
            exclude: Vec::new(),
        }),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();

    let head = fx.head();
    fx.store()
        .mutate_locked_with_journal(
            JournalEntry::new(
                "orchestrator",
                "run_test",
                json!({"outcome": "pass", "waited_ms": 90_000}),
            ),
            |state| {
                state.test_stamp = Some(stamp(&head, "echo test"));
                Ok(())
            },
        )
        .unwrap();
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();

    // A failed build bounces to CODE and counts as a build run with its wait.
    fx.store()
        .mutate_locked_with_journal(
            JournalEntry::new(
                "orchestrator",
                "build_bounce",
                json!({"from": "BUILD", "to": "CODE", "waited_ms": 30_000}),
            ),
            |state| {
                state.phase = PhaseKind::Code;
                state.test_stamp = None;
                state.build_stamp = None;
                state.live_stamp = None;
                Ok(())
            },
        )
        .unwrap();

    // Advance back through TEST, BUILD, LIVE_TEST and DONE.
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();
    fx.store()
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "run_test", json!({"outcome": "pass"})),
            |state| {
                state.test_stamp = Some(stamp(&head, "echo test"));
                Ok(())
            },
        )
        .unwrap();
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();
    fx.store()
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "run_build", json!({"outcome": "pass"})),
            |state| {
                state.build_stamp = Some(stamp(&head, "echo build"));
                Ok(())
            },
        )
        .unwrap();
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();
    fx.store()
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "run_live_check", json!({"outcome": "pass"})),
            |state| {
                state.live_stamp = Some(stamp(&head, "echo ok"));
                Ok(())
            },
        )
        .unwrap();

    let done_report = run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();
    assert!(
        done_report.human.contains(" · waited 2m00s"),
        "expected waited time in DONE report:\n{}",
        done_report.human
    );
    let done_json = json_envelope(&done_report);
    assert_eq!(
        done_json["data"]["cycle_time"]["waited_seconds"],
        json!(120.0)
    );
    assert_eq!(done_json["data"]["cycle_time"]["build_runs"], json!(2));

    let log_report = run_in_with_dossier(
        &Lifecycle::Log(&LogArgs {
            limit: 20,
            cycles: true,
        }),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();
    assert!(
        log_report.human.contains(" · waited 2m00s")
            && log_report.human.contains("tests 2, builds 2, live 1"),
        "expected waited time and build count in log --cycles:\n{}",
        log_report.human
    );
}
