//! Tests for the per-phase cycle time computed from the journal (DEC-066).

use chrono::{DateTime, Utc};
use phase::state::{JournalEntry, PhaseKind};
use phase::timing::{CycleTimes, cycle_times, format_duration};
use serde_json::{Value, json};

fn t(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .expect("test time parses")
        .with_timezone(&Utc)
}

fn entry(at: &str, action: &str, details: Value) -> JournalEntry {
    JournalEntry {
        at: at.to_owned(),
        agent: "orchestrator".to_owned(),
        action: action.to_owned(),
        details,
        prev_hash: None,
        state_hash: None,
        hash: None,
    }
}

fn start(at: &str, id: &str) -> JournalEntry {
    entry(at, "start", json!({ "phase": "CODE", "cycle_id": id }))
}

fn mv(at: &str, action: &str, from: &str, to: &str) -> JournalEntry {
    entry(at, action, json!({ "from": from, "to": to }))
}

fn run(at: &str, action: &str) -> JournalEntry {
    entry(at, action, json!({}))
}

fn only(cycles: Vec<CycleTimes>) -> CycleTimes {
    assert_eq!(cycles.len(), 1, "expected one cycle: {cycles:?}");
    cycles.into_iter().next().expect("one cycle")
}

#[test]
fn straight_cycle_counts_each_phase() {
    let entries = vec![
        start("2026-01-01T10:00:00Z", "c1"),
        mv("2026-01-01T10:10:00Z", "advance", "CODE", "TEST"),
        mv("2026-01-01T10:15:00Z", "advance", "TEST", "BUILD"),
        mv("2026-01-01T10:16:00Z", "advance", "BUILD", "LIVE_TEST"),
        mv("2026-01-01T10:18:30Z", "advance", "LIVE_TEST", "DONE"),
    ];
    let cycle = only(cycle_times(&entries, t("2026-01-02T00:00:00Z")));
    assert_eq!(cycle.cycle_id.as_deref(), Some("c1"));
    assert_eq!(t(&cycle.started_at), t("2026-01-01T10:00:00Z"));
    assert_eq!(
        cycle.ended_at.as_deref().map(t),
        Some(t("2026-01-01T10:18:30Z"))
    );
    assert_eq!(cycle.current, None);
    assert_eq!(cycle.code_seconds, 600.0);
    assert_eq!(cycle.test_seconds, 300.0);
    assert_eq!(cycle.build_seconds, 60.0);
    assert_eq!(cycle.live_test_seconds, 150.0);
    assert_eq!(cycle.total_seconds, 1110.0);
    assert_eq!(cycle.seconds_in(PhaseKind::Test), 300.0);
    assert_eq!(cycle.seconds_in(PhaseKind::Done), 0.0);
}

#[test]
fn going_back_adds_to_the_phase_total() {
    let entries = vec![
        start("2026-01-01T10:00:00Z", "c1"),
        mv("2026-01-01T10:10:00Z", "advance", "CODE", "TEST"),
        mv("2026-01-01T10:12:00Z", "advance", "TEST", "BUILD"),
        mv("2026-01-01T10:13:00Z", "back", "BUILD", "CODE"),
        mv("2026-01-01T10:18:00Z", "advance", "CODE", "TEST"),
        mv("2026-01-01T10:20:00Z", "advance", "TEST", "BUILD"),
        mv("2026-01-01T10:21:00Z", "advance", "BUILD", "LIVE_TEST"),
        mv("2026-01-01T10:22:00Z", "advance", "LIVE_TEST", "DONE"),
    ];
    let cycle = only(cycle_times(&entries, t("2026-01-02T00:00:00Z")));
    assert_eq!(cycle.code_seconds, 600.0 + 300.0);
    assert_eq!(cycle.test_seconds, 120.0 + 120.0);
    assert_eq!(cycle.build_seconds, 60.0 + 60.0);
    assert_eq!(cycle.live_test_seconds, 60.0);
    assert_eq!(cycle.total_seconds, 1320.0);
}

#[test]
fn set_moves_the_cycle_like_advance() {
    let entries = vec![
        start("2026-01-01T10:00:00Z", "c1"),
        mv("2026-01-01T10:01:00Z", "set", "CODE", "BUILD"),
        mv("2026-01-01T10:03:00Z", "set", "BUILD", "DONE"),
    ];
    let cycle = only(cycle_times(&entries, t("2026-01-02T00:00:00Z")));
    assert_eq!(cycle.code_seconds, 60.0);
    assert_eq!(cycle.build_seconds, 120.0);
    assert_eq!(cycle.total_seconds, 180.0);
    assert!(cycle.ended_at.is_some());
}

#[test]
fn running_cycle_counts_to_now_and_sets_current() {
    let entries = vec![
        start("2026-01-01T10:00:00Z", "c1"),
        mv("2026-01-01T10:10:00Z", "advance", "CODE", "TEST"),
    ];
    let cycle = only(cycle_times(&entries, t("2026-01-01T10:12:30Z")));
    assert_eq!(cycle.current, Some(PhaseKind::Test));
    assert_eq!(cycle.ended_at, None);
    assert_eq!(cycle.code_seconds, 600.0);
    assert_eq!(cycle.test_seconds, 150.0);
    assert_eq!(cycle.build_seconds, 0.0);
    assert_eq!(cycle.live_test_seconds, 0.0);
    assert_eq!(cycle.total_seconds, 750.0);
}

#[test]
fn new_start_ends_an_open_cycle() {
    let entries = vec![
        start("2026-01-01T10:00:00Z", "c1"),
        mv("2026-01-01T10:10:00Z", "advance", "CODE", "TEST"),
        start("2026-01-01T10:15:00Z", "c2"),
        mv("2026-01-01T10:20:00Z", "advance", "CODE", "TEST"),
    ];
    let cycles = cycle_times(&entries, t("2026-01-01T10:21:00Z"));
    assert_eq!(cycles.len(), 2);

    let first = &cycles[0];
    assert_eq!(first.cycle_id.as_deref(), Some("c1"));
    assert_eq!(
        first.ended_at.as_deref().map(t),
        Some(t("2026-01-01T10:15:00Z"))
    );
    assert_eq!(first.current, None);
    assert_eq!(first.code_seconds, 600.0);
    assert_eq!(first.test_seconds, 300.0);

    let second = &cycles[1];
    assert_eq!(second.cycle_id.as_deref(), Some("c2"));
    assert_eq!(second.ended_at, None);
    assert_eq!(second.current, Some(PhaseKind::Test));
    assert_eq!(second.code_seconds, 300.0);
    assert_eq!(second.test_seconds, 60.0);
}

#[test]
fn off_ends_the_cycle_and_later_transitions_are_ignored() {
    let entries = vec![
        start("2026-01-01T10:00:00Z", "c1"),
        mv("2026-01-01T10:05:00Z", "advance", "CODE", "TEST"),
        entry(
            "2026-01-01T10:07:00Z",
            "off",
            json!({ "from": "TEST", "to": "OFF", "changed": true }),
        ),
        // Not part of any cycle: OFF stays out of every total.
        mv("2026-01-01T11:00:00Z", "set", "OFF", "CODE"),
    ];
    let cycle = only(cycle_times(&entries, t("2026-01-02T00:00:00Z")));
    assert_eq!(cycle.code_seconds, 300.0);
    assert_eq!(cycle.test_seconds, 120.0);
    assert_eq!(cycle.total_seconds, 420.0);
    assert_eq!(cycle.current, None);
    assert_eq!(
        cycle.ended_at.as_deref().map(t),
        Some(t("2026-01-01T10:07:00Z"))
    );
}

#[test]
fn time_after_done_is_not_counted() {
    let entries = vec![
        start("2026-01-01T10:00:00Z", "c1"),
        mv("2026-01-01T10:01:00Z", "set", "CODE", "DONE"),
        run("2026-01-01T12:00:00Z", "run_test"),
    ];
    let cycle = only(cycle_times(&entries, t("2026-01-05T00:00:00Z")));
    assert_eq!(cycle.total_seconds, 60.0);
    assert_eq!(cycle.test_runs, 0);
    assert_eq!(cycle.current, None);
}

#[test]
fn counts_runs_inside_the_cycle() {
    let entries = vec![
        run("2026-01-01T09:00:00Z", "run_test"), // before any start: skipped
        start("2026-01-01T10:00:00Z", "c1"),
        mv("2026-01-01T10:01:00Z", "advance", "CODE", "TEST"),
        run("2026-01-01T10:02:00Z", "run_test"),
        run("2026-01-01T10:03:00Z", "run_test"),
        mv("2026-01-01T10:04:00Z", "advance", "TEST", "BUILD"),
        run("2026-01-01T10:05:00Z", "run_build"),
        mv("2026-01-01T10:06:00Z", "advance", "BUILD", "LIVE_TEST"),
        run("2026-01-01T10:07:00Z", "run_live_check"),
        run("2026-01-01T10:08:00Z", "run_live_check"),
        run("2026-01-01T10:09:00Z", "run_live_check"),
        mv("2026-01-01T10:10:00Z", "advance", "LIVE_TEST", "DONE"),
        start("2026-01-01T11:00:00Z", "c2"),
        run("2026-01-01T11:01:00Z", "run_test"),
    ];
    let cycles = cycle_times(&entries, t("2026-01-01T11:02:00Z"));
    assert_eq!(cycles.len(), 2);
    assert_eq!(
        (
            cycles[0].test_runs,
            cycles[0].build_runs,
            cycles[0].live_check_runs
        ),
        (2, 1, 3)
    );
    assert_eq!(
        (
            cycles[1].test_runs,
            cycles[1].build_runs,
            cycles[1].live_check_runs
        ),
        (1, 0, 0)
    );
}

#[test]
fn bad_entries_are_skipped_never_an_error() {
    let entries = vec![
        // Before the first start.
        mv("2026-01-01T09:00:00Z", "advance", "CODE", "TEST"),
        start("2026-01-01T10:00:00Z", "c1"),
        // Unreadable time.
        mv("not a time", "advance", "CODE", "TEST"),
        // Unknown to-phase.
        mv("2026-01-01T10:01:00Z", "advance", "CODE", "SPACE"),
        // Missing or wrongly typed to-phase.
        entry("2026-01-01T10:01:30Z", "advance", json!({})),
        entry("2026-01-01T10:01:40Z", "advance", json!({ "to": 7 })),
        // Unknown action.
        mv("2026-01-01T10:02:00Z", "dispatch", "CODE", "TEST"),
        mv("2026-01-01T10:05:00Z", "advance", "CODE", "TEST"),
        mv("2026-01-01T10:06:00Z", "advance", "TEST", "DONE"),
    ];
    let cycle = only(cycle_times(&entries, t("2026-01-02T00:00:00Z")));
    assert_eq!(cycle.code_seconds, 300.0);
    assert_eq!(cycle.test_seconds, 60.0);
    assert_eq!(cycle.total_seconds, 360.0);
}

#[test]
fn start_without_cycle_id_has_none() {
    let entries = vec![entry("2026-01-01T10:00:00Z", "start", json!({}))];
    let cycle = only(cycle_times(&entries, t("2026-01-01T10:00:05Z")));
    assert_eq!(cycle.cycle_id, None);
    assert_eq!(cycle.current, Some(PhaseKind::Code));
    assert_eq!(cycle.code_seconds, 5.0);
}

#[test]
fn negative_interval_counts_as_zero() {
    let entries = vec![
        start("2026-01-01T10:10:00Z", "c1"),
        // The clock went back.
        mv("2026-01-01T10:00:00Z", "advance", "CODE", "TEST"),
        mv("2026-01-01T10:05:00Z", "advance", "TEST", "DONE"),
    ];
    let cycle = only(cycle_times(&entries, t("2026-01-02T00:00:00Z")));
    assert_eq!(cycle.code_seconds, 0.0);
    assert_eq!(cycle.test_seconds, 300.0);
    assert_eq!(cycle.total_seconds, 300.0);
}

#[test]
fn no_entries_no_cycles() {
    assert!(cycle_times(&[], t("2026-01-01T00:00:00Z")).is_empty());
}

#[test]
fn cycle_times_serialize_for_json() {
    let entries = vec![start("2026-01-01T10:00:00Z", "c1")];
    let cycle = only(cycle_times(&entries, t("2026-01-01T10:01:00Z")));
    let value = serde_json::to_value(&cycle).expect("serializes");
    assert_eq!(value["cycle_id"], json!("c1"));
    assert_eq!(value["current"], json!("CODE"));
    assert_eq!(value["ended_at"], Value::Null);
    assert_eq!(value["code_seconds"], json!(60.0));
    assert_eq!(value["total_seconds"], json!(60.0));
    assert_eq!(value["waited_seconds"], json!(0.0));
    assert_eq!(value["test_runs"], json!(0));
}

#[test]
fn waited_ms_is_subtracted_from_its_phase_and_summed() {
    let entries = vec![
        start("2026-01-01T10:00:00Z", "c1"),
        entry(
            "2026-01-01T10:01:00Z",
            "baseline_record",
            json!({ "waited_ms": 20_000 }),
        ),
        mv("2026-01-01T10:05:00Z", "advance", "CODE", "TEST"),
        entry(
            "2026-01-01T10:07:00Z",
            "run_test",
            json!({ "waited_ms": 45_000 }),
        ),
        mv("2026-01-01T10:08:00Z", "advance", "TEST", "BUILD"),
        entry(
            "2026-01-01T10:09:00Z",
            "run_build",
            json!({ "waited_ms": 15_000 }),
        ),
        mv("2026-01-01T10:10:00Z", "advance", "BUILD", "LIVE_TEST"),
        entry(
            "2026-01-01T10:11:00Z",
            "run_live_check",
            json!({ "waited_ms": 10_000 }),
        ),
        mv("2026-01-01T10:12:00Z", "advance", "LIVE_TEST", "DONE"),
    ];
    let cycle = only(cycle_times(&entries, t("2026-01-02T00:00:00Z")));
    assert_eq!(cycle.code_seconds, 280.0);
    assert_eq!(cycle.test_seconds, 135.0);
    assert_eq!(cycle.build_seconds, 105.0);
    assert_eq!(cycle.live_test_seconds, 110.0);
    assert_eq!(cycle.total_seconds, 630.0);
    assert_eq!(cycle.waited_seconds, 90.0);
    assert_eq!(cycle.test_runs, 1);
    assert_eq!(cycle.build_runs, 1);
    assert_eq!(cycle.live_check_runs, 1);
}

#[test]
fn waited_ms_never_makes_a_phase_negative() {
    let entries = vec![
        start("2026-01-01T10:00:00Z", "c1"),
        mv("2026-01-01T10:02:00Z", "advance", "CODE", "TEST"),
        entry(
            "2026-01-01T10:02:30Z",
            "run_test",
            json!({ "waited_ms": 120_000 }),
        ),
        mv("2026-01-01T10:02:30Z", "advance", "TEST", "DONE"),
    ];
    let cycle = only(cycle_times(&entries, t("2026-01-02T00:00:00Z")));
    assert_eq!(cycle.code_seconds, 120.0);
    assert_eq!(cycle.test_seconds, 0.0);
    assert_eq!(cycle.total_seconds, 120.0);
    assert_eq!(cycle.waited_seconds, 120.0);
}

#[test]
fn missing_or_invalid_waited_ms_counts_as_zero() {
    let entries = vec![
        start("2026-01-01T10:00:00Z", "c1"),
        entry("2026-01-01T10:01:00Z", "baseline_record", json!({})),
        mv("2026-01-01T10:02:00Z", "advance", "CODE", "TEST"),
        entry(
            "2026-01-01T10:03:00Z",
            "run_test",
            json!({ "waited_ms": -5000 }),
        ),
        entry(
            "2026-01-01T10:03:30Z",
            "run_test",
            json!({ "waited_ms": "bad" }),
        ),
        mv("2026-01-01T10:04:00Z", "advance", "TEST", "DONE"),
    ];
    let cycle = only(cycle_times(&entries, t("2026-01-02T00:00:00Z")));
    assert_eq!(cycle.code_seconds, 120.0);
    assert_eq!(cycle.test_seconds, 120.0);
    assert_eq!(cycle.total_seconds, 240.0);
    assert_eq!(cycle.waited_seconds, 0.0);
    assert_eq!(cycle.test_runs, 2);
}

#[test]
fn build_bounce_moves_to_code_counts_build_run_and_subtracts_wait() {
    let entries = vec![
        start("2026-01-01T10:00:00Z", "c1"),
        mv("2026-01-01T10:05:00Z", "advance", "CODE", "TEST"),
        mv("2026-01-01T10:07:00Z", "advance", "TEST", "BUILD"),
        entry(
            "2026-01-01T10:09:00Z",
            "build_bounce",
            json!({ "from": "BUILD", "to": "CODE", "waited_ms": 30_000 }),
        ),
        // Fixing time after build_bounce must count as CODE, not BUILD.
        mv("2026-01-01T10:14:00Z", "advance", "CODE", "TEST"),
        mv("2026-01-01T10:16:00Z", "advance", "TEST", "BUILD"),
        entry(
            "2026-01-01T10:17:00Z",
            "run_build",
            json!({ "waited_ms": 10_000 }),
        ),
        mv("2026-01-01T10:18:00Z", "advance", "BUILD", "LIVE_TEST"),
        mv("2026-01-01T10:19:00Z", "advance", "LIVE_TEST", "DONE"),
    ];
    let cycle = only(cycle_times(&entries, t("2026-01-02T00:00:00Z")));
    assert_eq!(cycle.code_seconds, 600.0);
    assert_eq!(cycle.test_seconds, 240.0);
    assert_eq!(cycle.build_seconds, 200.0);
    assert_eq!(cycle.live_test_seconds, 60.0);
    assert_eq!(cycle.total_seconds, 1100.0);
    assert_eq!(cycle.waited_seconds, 40.0);
    assert_eq!(cycle.build_runs, 2);
}

#[test]
fn format_duration_edges() {
    assert_eq!(format_duration(0.0), "0s");
    assert_eq!(format_duration(45.0), "45s");
    assert_eq!(format_duration(59.9), "59s");
    assert_eq!(format_duration(60.0), "1m00s");
    assert_eq!(format_duration(640.0), "10m40s");
    assert_eq!(format_duration(3599.0), "59m59s");
    assert_eq!(format_duration(3600.0), "1h00m");
    assert_eq!(format_duration(3725.0), "1h02m");
    assert_eq!(format_duration(-5.0), "0s");
    assert_eq!(format_duration(f64::NAN), "0s");
}
