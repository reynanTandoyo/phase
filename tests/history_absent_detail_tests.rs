//! Tests for the record of each cycle built from the journal (T-289; DEC-072).

#[path = "support/history.rs"]
mod support;

use phase::cli::HistoryArgs;
use phase::cmd::history::{Titles, report as history_report};
use phase::history::history;
use phase::select::mark::StackCounts;
use phase::state::{PhaseKind, ProbeOutcome};
use serde_json::json;
use support::*;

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
