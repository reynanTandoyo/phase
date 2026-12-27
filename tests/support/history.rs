//! Shared helpers of the `history_*` tests.

#![allow(dead_code)]

use chrono::{DateTime, Utc};
use phase::history::{History, RunTarget, history};
use phase::state::JournalEntry;
use phase::timing::cycle_times;
use serde_json::{Value, json};

/// An entry on 2026-01-01 at `time` (`HH:MM:SS`).
pub fn entry(time: &str, action: &str, details: Value) -> JournalEntry {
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

pub fn at(time: &str) -> DateTime<Utc> {
    format!("2026-01-01T{time}Z").parse().unwrap()
}

pub fn start(time: &str, id: &str) -> JournalEntry {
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

pub fn advance(time: &str, from: &str, to: &str) -> JournalEntry {
    entry(time, "advance", json!({"from": from, "to": to}))
}

pub fn dispatch(time: &str, task: &str, model: &str) -> JournalEntry {
    entry(
        time,
        "dispatch",
        json!({"record": {
            "task_id": task, "level": 2, "runner": "claude", "model": model, "effort": "low",
        }}),
    )
}

pub fn land(time: &str, task: &str, sha: &str) -> JournalEntry {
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
pub fn build(entries: &[JournalEntry], now: &str) -> History {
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

pub fn full_cycle() -> Vec<JournalEntry> {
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
