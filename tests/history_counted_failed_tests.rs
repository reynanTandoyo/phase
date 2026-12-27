//! Tests for the record of each cycle built from the journal (T-289; DEC-072).

#[path = "support/history.rs"]
mod support;

use phase::history::{Outcome, ReturnCause, RunTarget, parse_journal, totals};
use phase::state::{PhaseKind, StampOutcome};
use serde_json::{Value, json};
use std::fs;
use support::*;

#[test]
fn full_cycle_is_recorded() {
    let result = build(&full_cycle(), "12:00:00");
    assert_eq!(result.skipped_entries, 0);
    let cycle = &result.cycles[0];
    assert_eq!(cycle.outcome, Some(Outcome::Clean));
    assert_eq!(cycle.scope.only, Some(vec!["T-1".to_owned()]));
    assert_eq!(cycle.scope.exclude, Some(Vec::new()));
    assert_eq!(cycle.scope.open_at_start.as_ref().unwrap().len(), 2);
    assert_eq!(cycle.waited.compute, Some(30.0));
    assert_eq!(cycle.waited.live, Some(50.0));
    assert_eq!(cycle.adopted[0].id, "T-4");
    assert_eq!(cycle.deferred[0].reason.as_deref(), Some("waits"));

    let task = &cycle.tasks[0];
    assert_eq!((task.id.as_str(), task.level), ("T-2", Some(2)));
    assert_eq!(task.model.as_deref(), Some("opus"));
    assert_eq!(task.dispatches, 1);
    assert_eq!(task.seconds, Some(600.0));
    assert_eq!(task.commit.as_deref(), Some("abc"));
    let check = task.land_check.as_ref().unwrap();
    assert_eq!(check.status.as_deref(), Some("repeated"));
    assert_eq!(check.runs, Some(2));

    let test = &cycle.runs[0];
    // 120 s command + 60 s checks + 10 s stage before the end; not the waiting.
    assert_eq!(test.started_at, Some(at("10:16:50").to_rfc3339()));
    assert_eq!(test.checks_seconds, Some(60.0));
    assert_eq!(test.waited_seconds, Some(30.0));
    assert_eq!(test.checks_given_back, Some(Vec::new()));
    assert_eq!(test.failed_steps, Some(Vec::new()));
    assert_eq!(test.warnings, Some(vec!["slow".to_owned()]));
    assert_eq!(test.output_tail, None);
}

#[test]
fn failed_runs_and_returns_to_code_are_recorded() {
    let entries = vec![
        start("10:00:00", "c1"),
        advance("10:10:00", "CODE", "TEST"),
        entry(
            "10:20:00",
            "run_test",
            json!({
                "outcome": "fail", "exit_code": 101, "duration_ms": 1000,
                "deferred_checks": {
                    "checked": 1, "given_back": ["T-2"],
                    "failed": [{"task": "T-2", "exit_code": 1, "last_line": "boom"}],
                },
                "steps": [
                    {"name": "unit", "status": "ok", "seconds": 1.0},
                    {"name": "api", "status": "failed", "seconds": 1.0},
                ],
                "output_tail": "error: test failed",
            }),
        ),
        entry(
            "10:21:00",
            "back",
            json!({"from": "TEST", "to": "CODE", "reason": "fix api"}),
        ),
        advance("10:30:00", "CODE", "TEST"),
        entry("10:35:00", "run_test", json!({"outcome": "pass"})),
        advance("10:36:00", "TEST", "BUILD"),
        entry(
            "10:40:00",
            "build_bounce",
            json!({"from": "BUILD", "to": "CODE", "exit_code": 1, "duration_ms": 2000}),
        ),
        entry(
            "10:50:00",
            "set",
            json!({"from": "CODE", "to": "LIVE_TEST", "reason": "hurry"}),
        ),
        entry(
            "10:51:00",
            "set",
            json!({"from": "LIVE_TEST", "to": "CODE", "reason": "oops"}),
        ),
        entry(
            "10:52:00",
            "set",
            json!({"from": "CODE", "to": "DONE", "reason": "enough"}),
        ),
    ];
    let result = build(&entries, "12:00:00");
    let cycle = &result.cycles[0];
    // A forced DONE without a live check has no known outcome.
    assert_eq!(cycle.outcome, None);

    let failed = &cycle.runs[0];
    assert_eq!(failed.result, Some(StampOutcome::Fail));
    assert_eq!(failed.failed_steps, Some(vec!["api".to_owned()]));
    assert_eq!(failed.checks_given_back, Some(vec!["T-2".to_owned()]));
    let check = &failed.failed_checks.as_ref().unwrap()[0];
    assert_eq!(check.last_line.as_deref(), Some("boom"));
    assert_eq!(failed.output_tail.as_deref(), Some("error: test failed"));
    // A check ran for an unknown time, so the start is unknown.
    assert_eq!(failed.started_at, None);

    let bounce = &cycle.runs[2];
    assert!(bounce.returned_to_code);
    assert_eq!(bounce.target, RunTarget::Build);
    assert_eq!(bounce.result, Some(StampOutcome::Fail));

    let causes: Vec<_> = cycle.returns_to_code.iter().map(|r| r.cause).collect();
    assert_eq!(
        causes,
        [
            ReturnCause::Back,
            ReturnCause::BuildFailed,
            ReturnCause::Forced
        ]
    );
    assert_eq!(cycle.returns_to_code[0].from, Some(PhaseKind::Test));
    assert_eq!(cycle.returns_to_code[0].reason.as_deref(), Some("fix api"));
    assert_eq!(cycle.forced_changes.len(), 3);
    assert_eq!(cycle.forced_changes[0].to, PhaseKind::LiveTest);

    let totals = &result.totals;
    assert_eq!((totals.tested_cycles, totals.first_try_test_passes), (1, 0));
    assert_eq!(totals.failed_runs.test, 1);
    assert_eq!(totals.failed_runs.build, 1);
    assert_eq!(totals.outcomes.unknown, 1);
}

#[test]
fn a_failed_stage_stops_the_run() {
    let entries = vec![
        start("10:00:00", "c1"),
        entry(
            "10:10:00",
            "run_test",
            json!({
                "outcome": "fail", "duration_ms": 60_000, "checks_ms": 0,
                "stages": [{"name": "quick", "passed": false, "seconds": 60.0}],
                "failed_stage": "quick", "deferred_checks": "not run", "steps": [],
            }),
        ),
    ];
    let result = build(&entries, "10:11:00");
    let run = &result.cycles[0].runs[0];
    assert_eq!(run.started_at, Some(at("10:09:00").to_rfc3339()));
    assert_eq!(run.failed_stage.as_deref(), Some("quick"));
    assert_eq!(run.stages.as_ref().unwrap()[0].passed, Some(false));
    assert_eq!(run.checks_given_back, Some(Vec::new()));
    // The command reported no steps, so the failed ones are unknown.
    assert_eq!(run.failed_steps, None);
}

#[test]
fn a_task_dispatched_and_landed_twice_is_one_task() {
    let entries = vec![
        start("10:00:00", "c1"),
        dispatch("10:00:00", "T-2", "sonnet"),
        dispatch("10:10:00", "T-2", "opus"),
        land("10:15:00", "T-2", "one"),
        land("10:20:00", "T-2", "two"),
        dispatch("10:20:00", "T-3", "opus"),
        land("10:50:00", "T-3", "three"),
        land("10:55:00", "T-9", "four"),
    ];
    let result = build(&entries, "11:00:00");
    let tasks = &result.cycles[0].tasks;
    assert_eq!(tasks.len(), 3);
    let task = &tasks[0];
    assert_eq!(task.dispatches, 2);
    assert_eq!(task.model.as_deref(), Some("opus"));
    assert_eq!(task.seconds, Some(1200.0));
    assert_eq!(task.commit.as_deref(), Some("two"));
    assert_eq!(task.attempts.len(), 2);
    assert!(task.attempts[0].lands.is_empty());
    assert_eq!(task.attempts[0].seconds, None);
    assert_eq!(task.attempts[1].lands.len(), 2);
    assert_eq!(task.attempts[1].seconds, Some(600.0));

    // A land without a dispatch in this cycle.
    assert_eq!(tasks[2].dispatches, 0);
    assert_eq!(tasks[2].model, None);
    assert_eq!(tasks[2].seconds, None);
    assert_eq!(tasks[2].commit.as_deref(), Some("four"));

    let models = &result.totals.models;
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].model.as_deref(), Some("sonnet"));
    assert_eq!((models[0].tasks, models[0].repeated_dispatches), (1, 0));
    assert_eq!(models[0].median_seconds, None);
    assert_eq!((models[1].tasks, models[1].repeated_dispatches), (2, 1));
    assert_eq!(models[1].median_seconds, Some(1200.0));
}

#[test]
fn off_replaced_and_running_cycles() {
    let entries = vec![
        start("10:00:00", "c1"),
        entry("10:10:00", "off", json!({"from": "CODE", "to": "OFF"})),
        // Outside any cycle.
        dispatch("10:15:00", "T-8", "opus"),
        start("10:20:00", "c2"),
        advance("10:30:00", "CODE", "TEST"),
        start("10:40:00", "c3"),
        dispatch("10:41:00", "T-2", "opus"),
        advance("10:50:00", "CODE", "TEST"),
    ];
    let result = build(&entries, "11:00:00");
    let outcomes: Vec<_> = result.cycles.iter().map(|c| c.outcome.unwrap()).collect();
    assert_eq!(
        outcomes,
        [Outcome::SwitchedOff, Outcome::Replaced, Outcome::Running]
    );
    let running = &result.cycles[2];
    assert_eq!(running.ended_at, None);
    assert_eq!(running.current, Some(PhaseKind::Test));
    assert_eq!(running.times.test, 600.0);
    assert_eq!(running.tasks[0].landed_at, None);
    assert_eq!(running.tasks[0].seconds, None);
    assert!(result.cycles[0].tasks.is_empty());

    // The running cycle is counted but gives no time to the statistics.
    let all = &result.totals;
    assert_eq!(all.cycles, 3);
    assert_eq!(all.outcomes.running, 1);
    assert_eq!(all.times.total.count, 2);
    assert_eq!(all.times.total.median_seconds, Some(900.0));
    assert_eq!(all.times.total.longest_seconds, Some(1200.0));
    assert_eq!(all.times.test.count, 1);
    assert_eq!(all.times.build.median_seconds, None);
    assert_eq!(all.waited.total, None);
    // Totals work on any selection.
    assert_eq!(totals(&result.cycles[..1]).outcomes.switched_off, 1);
    assert_eq!(totals(&[]).cycles, 0);
}

#[test]
fn entries_of_phase_0_2_give_null_for_what_they_do_not_say() {
    let entries = vec![
        start("10:00:00", "c1"),
        dispatch("10:01:00", "T-2", "opus"),
        entry("10:09:00", "land", json!({"task": "T-2", "sha": "abc"})),
        advance("10:10:00", "CODE", "TEST"),
        entry(
            "10:20:00",
            "run_test",
            json!({"sha": "abc", "command": "cargo test", "exit_code": 0, "outcome": "pass", "duration_ms": 60_000}),
        ),
        advance("10:21:00", "TEST", "BUILD"),
        entry(
            "10:25:00",
            "build_bounce",
            json!({"from": "BUILD", "to": "CODE", "command": "x", "exit_code": 1, "duration_ms": 1000}),
        ),
    ];
    let result = build(&entries, "11:00:00");
    let value = serde_json::to_value(&result).unwrap();
    let cycle = &value["cycles"][0];
    assert_eq!(cycle["outcome"], json!("running"));
    assert_eq!(
        cycle["waited"],
        json!({"compute": null, "live": null, "total": null})
    );
    assert!(cycle["tasks"][0]["land_check"].is_null());
    let test = cycle["runs"][0].as_object().unwrap();
    for key in [
        "waited_seconds",
        "checks_seconds",
        "checks_given_back",
        "failed_checks",
        "stages",
        "failed_steps",
        "passed_only_alone",
        "retry_alone_seconds",
        "warnings",
        "output_tail",
        "average_cores",
        "peak_memory_bytes",
        "shared_with",
    ] {
        assert_eq!(test.get(key), Some(&Value::Null), "{key}");
    }
    // That version ran no task checks, so the start is known.
    assert_eq!(test["started_at"], json!(at("10:19:00").to_rfc3339()));
    assert!(cycle["runs"][1]["commit"].is_null());
    assert_eq!(cycle["runs"][1]["result"], json!("fail"));
}

#[test]
fn unreadable_entries_are_skipped_and_counted() {
    let mut bad_time = start("10:05:00", "bad");
    bad_time.at = "yesterday".to_owned();
    let entries = vec![
        start("10:00:00", "c1"),
        bad_time,
        entry("10:06:00", "advance", json!({"to": "NOWHERE"})),
        entry("10:06:00", "back", Value::Null),
        entry("10:06:00", "dispatch", json!({"record": 7})),
        entry("10:06:00", "land", json!([])),
        entry("10:06:00", "adopt", json!("x")),
        // Known runs with useless details still count as runs.
        entry("10:07:00", "run_test", Value::Null),
        entry(
            "10:08:00",
            "run_test",
            json!({
                "duration_ms": 1e300, "waited_ms": -5, "steps": "x", "stages": [1],
                "deferred_checks": 3, "exit_code": "?", "warnings": [1],
            }),
        ),
        entry(
            "10:08:00",
            "run_build",
            json!({"duration_ms": 1e300, "waited_ms": "x"}),
        ),
        entry("10:09:00", "something_new", json!({})),
    ];
    let result = build(&entries, "11:00:00");
    assert_eq!(result.skipped_entries, 6);
    assert_eq!(result.cycles.len(), 1);
    let runs = &result.cycles[0].runs;
    assert_eq!(runs.len(), 3);
    assert!(runs.iter().all(|run| run.started_at.is_none()));
    assert!(runs.iter().all(|run| run.result.is_none()));

    let empty = build(&[], "11:00:00");
    assert!(empty.cycles.is_empty());
}

#[test]
fn damaged_journal_lines_are_skipped_and_counted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journal.jsonl");
    let mut text = String::new();
    for entry in full_cycle() {
        text.push_str(&serde_json::to_string(&entry).unwrap());
        text.push_str("\n{broken\n\n");
    }
    fs::write(&path, text).unwrap();
    let (entries, skipped) = parse_journal(&fs::read_to_string(&path).unwrap());
    assert_eq!(entries, full_cycle());
    assert_eq!(skipped, full_cycle().len());
}
