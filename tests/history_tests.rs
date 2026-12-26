//! Tests for the record of each cycle built from the journal (T-289; DEC-072).

use std::fs;

use chrono::{DateTime, Utc};
use phase::cli::HistoryArgs;
use phase::cmd::history::{Titles, report as history_report};
use phase::history::{
    History, Outcome, ReturnCause, RunTarget, SharedRuns, SharedWith, StepCount, history,
    parse_journal, totals,
};
use phase::select::mark::StackCounts;
use phase::state::{JournalEntry, PhaseKind, ProbeOutcome, StampOutcome};
use phase::timing::cycle_times;
use serde_json::{Value, json};

/// An entry on 2026-01-01 at `time` (`HH:MM:SS`).
fn entry(time: &str, action: &str, details: Value) -> JournalEntry {
    JournalEntry {
        at: format!("2026-01-01T{time}Z"),
        agent: "orchestrator".to_owned(),
        action: action.to_owned(),
        details,
        prev_hash: None,
        state_hash: None,
        hash: None,
    }
}

fn at(time: &str) -> DateTime<Utc> {
    format!("2026-01-01T{time}Z").parse().unwrap()
}

fn start(time: &str, id: &str) -> JournalEntry {
    entry(
        time,
        "start",
        json!({
            "phase": "CODE",
            "cycle_id": id,
            "scope": {"only": ["T-1"], "exclude": []},
            "open_at_start": ["T-2", "T-3"],
        }),
    )
}

fn advance(time: &str, from: &str, to: &str) -> JournalEntry {
    entry(time, "advance", json!({"from": from, "to": to}))
}

fn dispatch(time: &str, task: &str, model: &str) -> JournalEntry {
    entry(
        time,
        "dispatch",
        json!({"record": {
            "task_id": task, "level": 2, "runner": "claude", "model": model, "effort": "low",
        }}),
    )
}

fn land(time: &str, task: &str, sha: &str) -> JournalEntry {
    entry(
        time,
        "land",
        json!({
            "task": task,
            "sha": sha,
            "land_check": {"status": "repeated", "runs": 2, "reason": "main moved"},
        }),
    )
}

/// Builds the history and checks that its times are those of `phase log --cycles`.
fn build(entries: &[JournalEntry], now: &str) -> History {
    let result = history(entries, at(now));
    let times = cycle_times(entries, at(now));
    assert_eq!(result.cycles.len(), times.len());
    for (cycle, times) in result.cycles.iter().zip(&times) {
        assert_eq!(cycle.id, times.cycle_id);
        assert_eq!(cycle.started_at, times.started_at);
        assert_eq!(cycle.ended_at, times.ended_at);
        assert_eq!(cycle.current, times.current);
        assert_eq!(cycle.times.code, times.code_seconds);
        assert_eq!(cycle.times.test, times.test_seconds);
        assert_eq!(cycle.times.build, times.build_seconds);
        assert_eq!(cycle.times.live_test, times.live_test_seconds);
        assert_eq!(cycle.times.total, times.total_seconds);
        assert_eq!(cycle.waited.total.unwrap_or(0.0), times.waited_seconds);
        let count = |target| cycle.runs.iter().filter(|r| r.target == target).count();
        assert_eq!(count(RunTarget::Test), times.test_runs as usize);
        assert_eq!(count(RunTarget::Build), times.build_runs as usize);
        assert_eq!(count(RunTarget::LiveCheck), times.live_check_runs as usize);
    }
    result
}

fn full_cycle() -> Vec<JournalEntry> {
    vec![
        start("10:00:00", "c1"),
        dispatch("10:01:00", "T-2", "opus"),
        entry(
            "10:02:00",
            "adopt",
            json!({"task_id": "T-4", "title": "Probe", "phase": "CODE", "reason": "small"}),
        ),
        entry(
            "10:03:00",
            "defer",
            json!({"task_id": "T-3", "title": "Later", "phase": "CODE", "reason": "waits"}),
        ),
        land("10:11:00", "T-2", "abc"),
        advance("10:12:00", "CODE", "TEST"),
        entry(
            "10:20:00",
            "run_test",
            json!({
                "sha": "abc", "command": "cargo test", "exit_code": 0, "outcome": "pass",
                "duration_ms": 120_000, "checks_ms": 60_000, "waited_ms": 30_000,
                "stages": [{"name": "quick", "passed": true, "seconds": 10.0}],
                "deferred_checks": {"checked": 1, "given_back": [], "retried": []},
                "steps": [{"name": "unit", "status": "ok", "seconds": 1.0}],
                "warnings": ["slow"],
            }),
        ),
        advance("10:21:00", "TEST", "BUILD"),
        entry(
            "10:25:00",
            "run_build",
            json!({"sha": "abc", "outcome": "pass", "exit_code": 0, "duration_ms": 60_000, "waited_ms": 0}),
        ),
        entry(
            "10:27:00",
            "advance",
            json!({"from": "BUILD", "to": "LIVE_TEST", "waited_ms": 45_000}),
        ),
        entry(
            "10:28:00",
            "run_live_check",
            json!({"sha": "abc", "outcome": "pass", "exit_code": 0, "duration_ms": 1_500, "waited_ms": 5_000}),
        ),
        entry(
            "10:29:00",
            "advance",
            json!({"from": "LIVE_TEST", "to": "DONE", "outcome": "clean", "waited_ms": 0}),
        ),
        entry("10:30:00", "finish", json!({"dry_run": false})),
    ]
}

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

#[test]
fn cores_memory_and_shared_runs_for_new_old_and_mixed_entries() {
    let entries = vec![
        // Old cycle: no cpu_ms, peak_memory_bytes or shared_with.
        start("10:00:00", "old"),
        advance("10:01:00", "CODE", "TEST"),
        entry(
            "10:05:00",
            "run_test",
            json!({
                "sha": "aaa", "outcome": "fail", "exit_code": 1, "duration_ms": 60_000
            }),
        ),
        entry("10:06:00", "off", json!({"from": "TEST", "to": "OFF"})),
        // New cycle: shared build, shared failing test, unshared passing test,
        // unshared failing test, and a shared passing test with stages + checks.
        start("11:00:00", "new"),
        advance("11:01:00", "CODE", "TEST"),
        // Unshared passing test: 60s cmd + 10s stage + 30s checks = 100s total;
        // cpu_ms = 250_000 -> 2.5 cores.
        entry(
            "11:05:00",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "pass", "exit_code": 0,
                "duration_ms": 60_000, "checks_ms": 30_000, "waited_ms": 0,
                "stages": [{"name": "quick", "passed": true, "seconds": 10.0}],
                "deferred_checks": {"checked": 1, "given_back": [], "retried": []},
                "cpu_ms": 250_000, "peak_memory_bytes": 536_870_912_u64,
                "shared_with": [],
            }),
        ),
        // Shared failing test: duration 100s, cpu 180s -> 1.8 cores.
        entry(
            "11:10:00",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "fail", "exit_code": 101,
                "duration_ms": 100_000, "waited_ms": 5_000,
                "cpu_ms": 180_000, "peak_memory_bytes": 2_147_483_648_u64,
                "shared_with": [{"project": "MusicDownloader", "target": "build"}],
            }),
        ),
        // Unshared failing test: duration 0 -> average_cores None; peak 0 -> None.
        entry(
            "11:12:00",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "fail", "exit_code": 1,
                "duration_ms": 0, "cpu_ms": 100, "peak_memory_bytes": 0,
                "shared_with": [],
            }),
        ),
        // Shared passing test.
        entry(
            "11:15:00",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "pass", "exit_code": 0,
                "duration_ms": 50_000, "cpu_ms": 50_000,
                "peak_memory_bytes": 1_073_741_824_u64,
                "shared_with": [{"project": "Alpha", "target": "test"}],
            }),
        ),
        advance("11:16:00", "TEST", "BUILD"),
        // Shared passing build: 15m 10s = 910_000 ms, 1.4 cores = 1_274_000 ms.
        entry(
            "11:32:00",
            "run_build",
            json!({
                "sha": "bbb", "outcome": "pass", "exit_code": 0,
                "duration_ms": 910_000, "waited_ms": 0,
                "cpu_ms": 1_274_000, "peak_memory_bytes": 3_650_722_202_u64,
                "shared_with": [{"project": "MusicDownloader", "target": "test"}],
            }),
        ),
        // Malformed shared_with and negative cpu_ms are treated as unknown.
        entry(
            "11:33:00",
            "build_bounce",
            json!({
                "from": "BUILD", "to": "CODE", "exit_code": 1, "duration_ms": 10_000,
                "cpu_ms": -5, "peak_memory_bytes": "bad", "shared_with": [1],
            }),
        ),
        entry("11:35:00", "off", json!({"from": "CODE", "to": "OFF"})),
    ];

    let result = build(&entries, "12:00:00");
    // Old cycle: all three are unknown (None), never 0 or empty.
    let old_run = &result.cycles[0].runs[0];
    assert_eq!(old_run.average_cores, None);
    assert_eq!(old_run.peak_memory_bytes, None);
    assert_eq!(old_run.shared_with, None);

    // New cycle runs.
    let new_runs = &result.cycles[1].runs;
    assert_eq!(new_runs[0].average_cores, Some(2.5));
    assert_eq!(new_runs[0].peak_memory_bytes, Some(536_870_912));
    assert_eq!(new_runs[0].shared_with, Some(Vec::new()));

    assert_eq!(new_runs[1].average_cores, Some(1.8));
    assert_eq!(new_runs[1].peak_memory_bytes, Some(2_147_483_648));
    assert_eq!(
        new_runs[1].shared_with,
        Some(vec![SharedWith {
            project: Some("MusicDownloader".to_owned()),
            target: Some("build".to_owned()),
        }])
    );

    // Zero duration and zero peak memory stay unknown (None).
    assert_eq!(new_runs[2].average_cores, None);
    assert_eq!(new_runs[2].peak_memory_bytes, None);
    assert_eq!(new_runs[2].shared_with, Some(Vec::new()));

    assert_eq!(new_runs[3].average_cores, Some(1.0));
    assert_eq!(new_runs[4].average_cores, Some(1.4));
    assert_eq!(new_runs[4].peak_memory_bytes, Some(3_650_722_202));
    assert_eq!(
        new_runs[4].shared_with,
        Some(vec![SharedWith {
            project: Some("MusicDownloader".to_owned()),
            target: Some("test".to_owned()),
        }])
    );

    // Malformed fields stay unknown (None).
    assert_eq!(new_runs[5].average_cores, None);
    assert_eq!(new_runs[5].peak_memory_bytes, None);
    assert_eq!(new_runs[5].shared_with, None);

    // Totals: old failed test is NOT counted as shared or unshared.
    assert_eq!(
        result.totals.shared_runs,
        SharedRuns {
            shared: 3,
            shared_tests: 2,
            shared_test_failures: 1,
            unshared_tests: 2,
            unshared_test_failures: 1,
        }
    );
    // Selection of only the old cycle has all zeros in shared_runs.
    assert_eq!(
        totals(&result.cycles[..1]).shared_runs,
        SharedRuns::default()
    );

    // JSON carries the same values (and nulls for the old cycle).
    let value = serde_json::to_value(&result).unwrap();
    assert!(value["cycles"][0]["runs"][0]["average_cores"].is_null());
    assert!(value["cycles"][0]["runs"][0]["peak_memory_bytes"].is_null());
    assert!(value["cycles"][0]["runs"][0]["shared_with"].is_null());
    assert_eq!(value["cycles"][1]["runs"][4]["average_cores"], json!(1.4));
    assert_eq!(
        value["cycles"][1]["runs"][4]["peak_memory_bytes"],
        json!(3_650_722_202_u64)
    );
    assert_eq!(
        value["cycles"][1]["runs"][4]["shared_with"],
        json!([{"project": "MusicDownloader", "target": "test"}])
    );
    assert_eq!(
        value["totals"]["shared_runs"],
        json!({
            "shared": 3,
            "shared_tests": 2,
            "shared_test_failures": 1,
            "unshared_tests": 2,
            "unshared_test_failures": 1,
        })
    );
}

#[test]
fn plain_runs_belong_to_the_cycle_that_closed_last_and_change_no_totals() {
    let plain = |time: &str, target: &str| {
        entry(
            time,
            "plain_run",
            json!({"target": target, "outcome": "pass", "duration_ms": 5000,
                "waited_ms": 1000, "sha": "abc"}),
        )
    };
    let mut entries = vec![plain("08:00:00", "test")];
    entries.extend(full_cycle());
    let without = history(&entries, at("23:00:00"));
    entries.extend([
        plain("22:00:00", "test"),
        plain("22:01:00", "build"),
        plain("22:02:00", "live-check"),
    ]);
    let result = history(&entries, at("23:00:00"));

    assert_eq!(result.skipped_entries, 0);
    let later: Vec<RunTarget> = result
        .cycles
        .last()
        .unwrap()
        .later_runs
        .iter()
        .map(|run| run.target)
        .collect();
    assert_eq!(
        later,
        [RunTarget::Test, RunTarget::Build, RunTarget::LiveCheck]
    );
    assert_eq!(result.totals, without.totals);
}

#[test]
fn passed_only_alone_counts_across_cycles_and_retry_time_in_start_and_cores() {
    let entries = vec![
        // Old cycle: no passed_only_alone or retry_alone.
        start("09:00:00", "old"),
        advance("09:01:00", "CODE", "TEST"),
        entry(
            "09:05:00",
            "run_test",
            json!({"sha": "aaa", "outcome": "pass", "exit_code": 0, "duration_ms": 60_000}),
        ),
        entry("09:06:00", "off", json!({"from": "TEST", "to": "OFF"})),
        // First cycle with retry_alone: 60s first run + 10s stage + 20s checks + 30s retry + 15s retry wait = 135s
        // for started_at; active time for average_cores leaves out retry_alone.waited_ms -> 120s.
        // cpu_ms = 270_000 -> 270 / 120 = 2.25 average cores.
        start("10:00:00", "c1"),
        advance("10:01:00", "CODE", "TEST"),
        entry(
            "10:10:00",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "pass", "exit_code": 0,
                "duration_ms": 60_000, "checks_ms": 20_000, "waited_ms": 25_000,
                "stages": [{"name": "quick", "passed": true, "seconds": 10.0}],
                "deferred_checks": {"checked": 1, "given_back": [], "retried": []},
                "cpu_ms": 270_000,
                "passed_only_alone": ["api", "db"],
                "retry_alone": {
                    "duration_ms": 30_000,
                    "waited_ms": 15_000,
                    "failed_twice": [],
                    "problem": null,
                },
            }),
        ),
        entry("10:11:00", "off", json!({"from": "TEST", "to": "OFF"})),
        // Second cycle: same step "api" passes only alone again, plus a run whose
        // retry waited 10s and did not start (no duration_ms).
        start("11:00:00", "c2"),
        advance("11:01:00", "CODE", "TEST"),
        entry(
            "11:05:00",
            "run_test",
            json!({
                "sha": "ccc", "outcome": "fail", "exit_code": 1,
                "duration_ms": 40_000, "waited_ms": 10_000,
                "cpu_ms": 100_000,
                "passed_only_alone": [],
                "retry_alone": {
                    "waited_ms": 10_000,
                    "failed_twice": [],
                    "problem": "files changed",
                },
            }),
        ),
        entry(
            "11:10:00",
            "run_test",
            json!({
                "sha": "ccc", "outcome": "pass", "exit_code": 0,
                "duration_ms": 50_000, "waited_ms": 0,
                "passed_only_alone": ["api"],
                "retry_alone": {
                    "duration_ms": 5_000,
                    "waited_ms": 0,
                    "failed_twice": [],
                    "problem": null,
                },
            }),
        ),
        entry("11:11:00", "off", json!({"from": "TEST", "to": "OFF"})),
    ];

    let result = build(&entries, "12:00:00");
    assert_eq!(result.skipped_entries, 0);

    // Old entry reads with None (null in JSON).
    let old_run = &result.cycles[0].runs[0];
    assert_eq!(old_run.passed_only_alone, None);
    assert_eq!(old_run.retry_alone_seconds, None);

    // First cycle test run: first-run seconds stays 60s; retry_alone_seconds is 30s;
    // started_at subtracts all 135s (including retry wait); average_cores divides
    // 270s by active 120s (excluding retry wait, keeping retry_alone.duration_ms) = 2.25.
    let c1_run = &result.cycles[1].runs[0];
    assert_eq!(c1_run.seconds, Some(60.0));
    assert_eq!(c1_run.retry_alone_seconds, Some(30.0));
    assert_eq!(c1_run.waited_seconds, Some(25.0));
    assert_eq!(c1_run.started_at, Some(at("10:07:45").to_rfc3339()));
    assert_eq!(c1_run.average_cores, Some(2.25));
    assert_eq!(
        c1_run.passed_only_alone,
        Some(vec!["api".to_owned(), "db".to_owned()])
    );

    // Second cycle first run: retry waited 10s without starting -> started_at subtracts
    // 50s -> 11:04:10; average_cores leaves out retry wait -> 100 / 40 = 2.5.
    let c2_aborted = &result.cycles[2].runs[0];
    assert_eq!(c2_aborted.seconds, Some(40.0));
    assert_eq!(c2_aborted.retry_alone_seconds, None);
    assert_eq!(c2_aborted.started_at, Some(at("11:04:10").to_rfc3339()));
    assert_eq!(c2_aborted.average_cores, Some(2.5));
    assert_eq!(c2_aborted.passed_only_alone, Some(Vec::new()));

    // Totals: "api" appears in two cycles (count 2), "db" in one (count 1), most frequent first.
    assert_eq!(
        result.totals.passed_only_alone,
        vec![
            StepCount {
                step: "api".to_owned(),
                count: 2,
            },
            StepCount {
                step: "db".to_owned(),
                count: 1,
            },
        ]
    );

    let value = serde_json::to_value(&result).unwrap();
    assert!(value["cycles"][0]["runs"][0]["passed_only_alone"].is_null());
    assert!(value["cycles"][0]["runs"][0]["retry_alone_seconds"].is_null());
    assert_eq!(
        value["cycles"][1]["runs"][0]["passed_only_alone"],
        json!(["api", "db"])
    );
    assert_eq!(
        value["cycles"][1]["runs"][0]["retry_alone_seconds"],
        json!(30.0)
    );
    assert_eq!(
        value["totals"]["passed_only_alone"],
        json!([{"step": "api", "count": 2}, {"step": "db", "count": 1}])
    );
}

#[test]
fn probes_are_parsed_kept_out_of_cycle_waited_and_shown_in_list_and_detail() {
    let mut worker_probe = entry(
        "10:03:00",
        "probe",
        json!({
            "command": "cargo build --example bench",
            "reason": "measure parser throughput",
            "task": "T-2",
            "phase": "CODE",
            "outcome": "pass",
            "exit_code": 0,
            "duration_ms": 12_000,
            "waited_ms": 5_000,
            "cpu_ms": 24_000,
            "peak_memory_bytes": 536_870_912_u64,
        }),
    );
    worker_probe.agent = "phase-T-2-antigravity".to_owned();

    let entries = vec![
        start("10:00:00", "c1"),
        entry(
            "10:02:00",
            "probe_start",
            json!({"command": "cargo build --example bench", "reason": "measure parser throughput", "task": "T-2", "phase": "CODE"}),
        ),
        worker_probe,
        entry(
            "10:05:00",
            "probe",
            json!({
                "command": "target/debug/bench --slow",
                "reason": "reproduce timeout",
                "phase": "CODE",
                "outcome": "timed_out",
                "exit_code": 124,
                "timed_out": true,
                "duration_ms": 60_000,
                "waited_ms": 2_000,
                "output_tail": "partial output line",
            }),
        ),
        advance("10:06:00", "CODE", "TEST"),
        entry(
            "10:08:00",
            "probe",
            json!({
                "command": "python bench.py",
                "reason": "check regression",
                "phase": "TEST",
                "outcome": "fail",
                "exit_code": 2,
                "duration_ms": 3_000,
                "waited_ms": 0,
                "output_tail": "bench error",
            }),
        ),
        entry("10:10:00", "off", json!({"from": "TEST", "to": "OFF"})),
    ];

    // `build` verifies cycle.waited.total == timing::cycle_times().waited_seconds,
    // confirming probe wait time stays only on each probe entry.
    let result = build(&entries, "12:00:00");
    assert_eq!(result.skipped_entries, 0);
    let cycle = &result.cycles[0];
    assert!(cycle.runs.is_empty());
    assert_eq!(cycle.waited.total, None);
    assert_eq!(cycle.probes.len(), 3);

    let first = &cycle.probes[0];
    assert_eq!(first.agent, "phase-T-2-antigravity");
    assert_eq!(first.task.as_deref(), Some("T-2"));
    assert_eq!(first.phase, Some(PhaseKind::Code));
    assert_eq!(
        first.command.as_deref(),
        Some("cargo build --example bench")
    );
    assert_eq!(first.reason.as_deref(), Some("measure parser throughput"));
    assert_eq!(first.outcome, Some(ProbeOutcome::Pass));
    assert_eq!(first.exit_code, Some(0));
    assert_eq!(first.seconds, Some(12.0));
    assert_eq!(first.waited_seconds, Some(5.0));
    assert_eq!(first.cpu_seconds, Some(24.0));
    assert_eq!(first.average_cores, Some(2.0));
    assert_eq!(first.peak_memory_bytes, Some(536_870_912));

    let second = &cycle.probes[1];
    assert_eq!(second.outcome, Some(ProbeOutcome::TimedOut));
    assert_eq!(second.exit_code, Some(124));
    assert_eq!(second.task, None);
    assert_eq!(second.output_tail.as_deref(), Some("partial output line"));

    let third = &cycle.probes[2];
    assert_eq!(third.phase, Some(PhaseKind::Test));
    assert_eq!(third.outcome, Some(ProbeOutcome::Fail));
    assert_eq!(third.exit_code, Some(2));

    // List view shows the cycle's probes in one line.
    let list = history_report(&HistoryArgs::default(), &result, &[], &Titles::default()).unwrap();
    let probe_lines: Vec<&str> = list
        .human
        .lines()
        .filter(|line| line.trim_start().starts_with("Probes:"))
        .collect();
    assert_eq!(probe_lines.len(), 1, "{}", list.human);
    assert_eq!(
        probe_lines[0],
        "  Probes: 3 (1 passed, 1 failed, 1 timed out), total 1m 15s"
    );

    // Detail view shows every probe with reason, command, agent/task, cpu/memory and failure output.
    let detail = history_report(
        &HistoryArgs {
            which: Some("c1".to_owned()),
            ..HistoryArgs::default()
        },
        &result,
        &[],
        &Titles::default(),
    )
    .unwrap();
    let text = &detail.human;
    assert!(
        text.contains("Probe in CODE: passed at 2026-01-01 10:03 UTC by phase-T-2-antigravity (T-2), exit 0, time 12s, waited 5s, cpu 24s, 2.0 cores, 512 MB"),
        "{text}"
    );
    assert!(text.contains("Reason: measure parser throughput"), "{text}");
    assert!(
        text.contains("Command: cargo build --example bench"),
        "{text}"
    );
    assert!(text.contains("Probe in CODE: timed out"), "{text}");
    assert!(text.contains("output: partial output line"), "{text}");
    assert!(text.contains("Probe in TEST: failed"), "{text}");
    assert!(text.contains("output: bench error"), "{text}");

    // A cycle with no probes has no Probes line in the list view.
    let no_probe_history = history(&full_cycle(), at("12:00:00"));
    let plain_list = history_report(
        &HistoryArgs::default(),
        &no_probe_history,
        &[],
        &Titles::default(),
    )
    .unwrap();
    assert!(
        !plain_list.human.contains("Probes:"),
        "{}",
        plain_list.human
    );
}

#[test]
fn test_selection_is_recorded_for_runs_and_cycles_and_omitted_when_absent() {
    let entries = vec![
        // Old cycle: no selection field at all.
        start("09:00:00", "old"),
        advance("09:01:00", "CODE", "TEST"),
        entry(
            "09:05:00",
            "run_test",
            json!({"sha": "aaa", "outcome": "pass", "exit_code": 0, "duration_ms": 10_000}),
        ),
        entry("09:06:00", "off", json!({"from": "TEST", "to": "OFF"})),
        // Cycle with a stage-failed run (no selection), a multi-stack selective run,
        // and an --all run, plus a later plain run with selection.
        start("10:00:00", "multi"),
        advance("10:01:00", "CODE", "TEST"),
        entry(
            "10:02:00",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "fail", "exit_code": 1, "duration_ms": 5_000,
                "failed_stage": "lint", "deferred_checks": "not run",
            }),
        ),
        entry(
            "10:05:00",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "fail", "exit_code": 1, "duration_ms": 10_000,
                "selection": {
                    "all": false,
                    "audit": false,
                    "traced": true,
                    "stacks": {
                        "js": {"units": 11, "picked": 1, "skipped": 10},
                        "rust": {"units": 150, "picked": 20, "skipped": 130},
                    },
                },
            }),
        ),
        entry(
            "10:10:00",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "pass", "exit_code": 0, "duration_ms": 60_000,
                "selection": {
                    "all": true,
                    "audit": false,
                    "traced": true,
                    "stacks": {
                        "js": {"units": 11, "picked": 11, "skipped": 0},
                        "rust": {"units": 150, "picked": 150, "skipped": 0},
                    },
                    "whole": ["js", "rust"],
                },
            }),
        ),
        advance("10:11:00", "TEST", "BUILD"),
        entry(
            "10:12:00",
            "run_build",
            json!({"sha": "bbb", "outcome": "pass", "exit_code": 0, "duration_ms": 10_000}),
        ),
        entry(
            "10:13:00",
            "advance",
            json!({"from": "BUILD", "to": "DONE", "outcome": "clean"}),
        ),
        entry(
            "10:15:00",
            "plain_run",
            json!({
                "target": "test", "sha": "bbb", "outcome": "pass", "exit_code": 0,
                "duration_ms": 5_000, "all": true,
                "selection": {
                    "all": false,
                    "audit": false,
                    "traced": true,
                    "stacks": {"rust": {"units": 150, "picked": 150, "skipped": 0}},
                },
            }),
        ),
        // Cycle with 0 units and malformed selection on a second run.
        start("11:00:00", "zero"),
        advance("11:01:00", "CODE", "TEST"),
        entry(
            "11:02:00",
            "run_test",
            json!({
                "sha": "ccc", "outcome": "pass", "exit_code": 0, "duration_ms": 1_000,
                "selection": {
                    "all": false, "audit": false, "traced": true, "stacks": {},
                },
            }),
        ),
        entry(
            "11:03:00",
            "run_test",
            json!({
                "sha": "ccc", "outcome": "pass", "exit_code": 0, "duration_ms": 1_000,
                "selection": "not-an-object",
            }),
        ),
        entry("11:04:00", "off", json!({"from": "TEST", "to": "OFF"})),
    ];

    let result = build(&entries, "12:00:00");
    assert_eq!(result.skipped_entries, 0);

    // Old cycle: None in Rust and keys completely omitted in JSON.
    let old = &result.cycles[0];
    assert_eq!(old.test_selection, None);
    assert_eq!(old.runs[0].selection, None);

    // Multi-stack cycle: stage-failed run skipped in selection aggregate; plain run excluded.
    let multi = &result.cycles[1];
    assert_eq!(multi.runs[0].selection, None);
    let selective = multi.runs[1].selection.as_ref().unwrap();
    assert_eq!(
        (selective.units, selective.picked, selective.skipped),
        (161, 21, 140)
    );
    assert!(!selective.ran_all_tests());
    let whole = multi.runs[2].selection.as_ref().unwrap();
    assert_eq!((whole.units, whole.picked, whole.skipped), (161, 161, 0));
    assert!(whole.ran_all_tests());
    assert_eq!(multi.runs[3].selection, None);

    let cycle_sel = multi.test_selection.as_ref().unwrap();
    assert_eq!((cycle_sel.runs, cycle_sel.all_runs), (2, 1));
    assert_eq!(
        (cycle_sel.units, cycle_sel.picked, cycle_sel.skipped),
        (322, 182, 140)
    );
    assert_eq!(cycle_sel.share, Some(182.0 / 322.0));
    assert_eq!(
        cycle_sel.stacks.get("js"),
        Some(&StackCounts {
            units: 22,
            picked: 12,
            skipped: 10,
        })
    );
    assert_eq!(
        cycle_sel.stacks.get("rust"),
        Some(&StackCounts {
            units: 300,
            picked: 170,
            skipped: 130,
        })
    );

    // Later plain run keeps its own selection and honours top-level `all: true`.
    let later_sel = multi.later_runs[0].selection.as_ref().unwrap();
    assert!(later_sel.all);
    assert!(later_sel.ran_all_tests());

    // Zero-unit selection has share None; malformed selection is ignored.
    let zero = &result.cycles[2];
    let zero_sel = zero.test_selection.as_ref().unwrap();
    assert_eq!((zero_sel.runs, zero_sel.units, zero_sel.picked), (1, 0, 0));
    assert_eq!(zero_sel.share, None);
    assert_eq!(zero.runs[1].selection, None);

    // JSON leaves out empty/absent keys.
    let value = serde_json::to_value(&result).unwrap();
    let old_json = value["cycles"][0].as_object().unwrap();
    assert!(old_json.get("test_selection").is_none(), "{old_json:?}");
    assert!(
        value["cycles"][0]["runs"][0]
            .as_object()
            .unwrap()
            .get("selection")
            .is_none()
    );
    assert!(
        value["cycles"][1]["runs"][0]
            .as_object()
            .unwrap()
            .get("selection")
            .is_none()
    );
    assert_eq!(value["cycles"][1]["test_selection"]["all_runs"], 1);
    assert!(
        value["cycles"][2]["test_selection"]
            .as_object()
            .unwrap()
            .get("share")
            .is_none()
    );
    assert!(
        value["cycles"][2]["test_selection"]
            .as_object()
            .unwrap()
            .get("all_runs")
            .is_none()
    );
}
