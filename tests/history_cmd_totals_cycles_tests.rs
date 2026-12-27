//! Tests for `phase history` (T-291; DEC-072).

#[path = "support/history_cmd.rs"]
mod support;

use phase::cli::HistoryArgs;
use phase::cmd::history::{Titles, report, run_in};
use serde_json::json;
use std::error::Error;
use std::ffi::OsStr;
use std::fs;
use support::*;

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn list_shows_totals_then_newest_cycles() {
    let shown = show(&HistoryArgs::default(), 12);
    let text = &shown.human;
    assert!(text.starts_with("History: 12 cycles\nOutcomes:"), "{text}");
    assert!(text.find("Cycle c11 ").unwrap() < text.find("Cycle c10 ").unwrap());
    assert!(!text.contains("Cycle c1 |"), "{text}");
    assert!(text.contains("Left out: 2 older cycles"), "{text}");
    assert!(text.contains("claude opus low, 12m 30s"), "{text}");
    assert!(text.contains("output: four"), "{text}");
    assert!(!text.contains("output: one"), "{text}");
    assert_eq!(shown.data["cycles"].as_array().unwrap().len(), 10);
}

#[test]
fn limit_and_all_change_the_number_of_cycles() {
    let limited = show(
        &HistoryArgs {
            limit: Some(2),
            ..HistoryArgs::default()
        },
        12,
    );
    assert_eq!(limited.data["cycles"].as_array().unwrap().len(), 2);
    let all = show(
        &HistoryArgs {
            all: true,
            ..HistoryArgs::default()
        },
        12,
    );
    assert_eq!(all.data["cycles"].as_array().unwrap().len(), 12);
    assert!(!all.human.contains("Left out"));
}

#[test]
fn default_output_for_forty_cycles_stays_small() {
    let text = show(&HistoryArgs::default(), 40).human;
    assert!(text.len() < 8000, "{}", text.len());
    assert!(
        text.contains("See more: phase history --limit N, or --all"),
        "{text}"
    );
}

#[test]
fn one_cycle_by_each_kind_of_name() {
    for (name, id) in [("last", "c2"), ("c1", "c1"), ("T-11", "c1"), ("T-1", "c0")] {
        let shown = show(&which(name), 3);
        let list = shown.data["cycles"].as_array().unwrap();
        assert_eq!(list.len(), 1, "{name}");
        assert_eq!(list[0]["id"], id, "{name}");
        assert!(shown.human.contains("output: one"), "{}", shown.human);
    }
}

#[test]
fn unknown_name_lists_the_known_ones() {
    let error = report(&which("T-99"), &record(&cycles(2)), &[], &titles()).unwrap_err();
    assert_eq!(error.exit_code(), 1);
    let message = error.to_string();
    assert!(message.contains("c1, c0"), "{message}");
    assert!(message.contains("T-11"), "{message}");
}

#[test]
fn json_has_numbers_nulls_and_rfc3339_times() {
    let data = show(&which("c0"), 1).data;
    let cycle = &data["cycles"][0];
    assert_eq!(cycle["tasks"][0]["seconds"], 750.0);
    assert!(cycle["waited"]["total"].is_null());
    assert_eq!(cycle["started_at"], "2026-01-01T10:00:00+00:00");
    assert_eq!(data["titles"]["T-10"], "First task");
}

#[test]
fn a_journal_that_does_not_verify_is_shown_with_a_warning_on_top() {
    let shown = report(
        &HistoryArgs::default(),
        &record(&cycles(1)),
        &["broken".to_owned()],
        &Titles::default(),
    )
    .unwrap();
    assert!(shown.human.starts_with("WARNING:"), "{}", shown.human);
    assert!(shown.human.contains("Cycle c0"), "{}", shown.human);
    assert_eq!(
        shown.next,
        vec!["phase repair --reason \"<why>\"".to_owned()]
    );
}

#[test]
fn a_missing_todo_shows_only_the_ids() -> TestResult {
    let (dir, repo) = temp_repo();
    let phase_dir = dir.path().join(".git").join("phase");
    fs::create_dir_all(&phase_dir)?;
    let mut lines = String::new();
    for entry in cycles(1) {
        lines.push_str(&serde_json::to_string(&entry)?);
        lines.push('\n');
    }
    lines.push_str("not json\n");
    fs::write(phase_dir.join("journal.jsonl"), lines)?;

    let shown = run_in(
        &HistoryArgs::default(),
        &repo,
        OsStr::new("no-such-todo-program"),
    )?;
    assert!(shown.human.contains("Task T-10: claude"), "{}", shown.human);
    assert!(shown.human.starts_with("WARNING:"), "{}", shown.human);
    assert_eq!(shown.data["skipped_entries"], 1);
    Ok(())
}

#[test]
fn a_running_cycle_says_that_it_still_runs() {
    let mut entries = cycles(1);
    entries.pop();
    let shown = report(&which("last"), &record(&entries), &[], &titles()).unwrap();
    let text = &shown.human;
    assert!(text.contains("outcome running in CODE"), "{text}");
    assert!(text.contains("ended not yet, still running"), "{text}");
}

#[test]
fn detail_and_totals_show_cores_memory_and_neighbours_for_mixed_entries() {
    let entries = vec![
        // Old cycle: no resource or sharing fields.
        entry(
            "2026-01-01T10:00:00Z",
            "start",
            json!({"cycle_id": "old", "scope": {"only": ["T-10"], "exclude": []}}),
        ),
        entry(
            "2026-01-01T10:10:00Z",
            "run_test",
            json!({"sha": "aaa", "outcome": "fail", "exit_code": 1, "duration_ms": 60_000}),
        ),
        entry(
            "2026-01-01T10:15:00Z",
            "off",
            json!({"from": "TEST", "to": "OFF"}),
        ),
        // New cycle: shared build, shared failing test, unshared passing test.
        entry(
            "2026-01-02T10:00:00Z",
            "start",
            json!({"cycle_id": "new", "scope": {"only": ["T-11"], "exclude": []}}),
        ),
        entry(
            "2026-01-02T10:05:00Z",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "pass", "exit_code": 0,
                "duration_ms": 60_000, "waited_ms": 0,
                "cpu_ms": 120_000, "peak_memory_bytes": 536_870_912_u64,
                "shared_with": [],
            }),
        ),
        entry(
            "2026-01-02T10:10:00Z",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "fail", "exit_code": 101,
                "duration_ms": 120_000, "waited_ms": 5_000,
                "cpu_ms": 216_000, "peak_memory_bytes": 2_147_483_648_u64,
                "shared_with": [
                    {"project": "MusicDownloader", "target": "build"},
                    {"project": "MusicDownloader", "target": "build"},
                ],
            }),
        ),
        entry(
            "2026-01-02T10:30:00Z",
            "run_build",
            json!({
                "sha": "bbb", "outcome": "pass", "exit_code": 0,
                "duration_ms": 910_000, "waited_ms": 0,
                "cpu_ms": 1_274_000, "peak_memory_bytes": 3_650_722_202_u64,
                "shared_with": [{"project": "MusicDownloader", "target": "test"}],
            }),
        ),
        entry(
            "2026-01-02T10:35:00Z",
            "off",
            json!({"from": "BUILD", "to": "OFF"}),
        ),
    ];

    let rec = record(&entries);

    // List view shows the totals line (old failed test is not counted as shared or unshared).
    let list = report(&HistoryArgs::default(), &rec, &[], &titles()).unwrap();
    assert!(
        list.human
            .contains("Shared runs: 2; test failures: 1 of 1 shared, 0 of 1 unshared"),
        "{}",
        list.human
    );
    assert_eq!(
        list.data["totals"]["shared_runs"],
        json!({
            "shared": 2,
            "shared_tests": 1,
            "shared_test_failures": 1,
            "unshared_tests": 1,
            "unshared_test_failures": 0,
        })
    );

    // Detail view of the new cycle shows cores, memory and neighbour (or alone).
    let new_detail = report(&which("new"), &rec, &[], &titles()).unwrap();
    assert!(
        new_detail
            .human
            .contains("time 15m 10s, waited 0s, 1.4 cores, 3.4 GB, beside MusicDownloader (test)"),
        "{}",
        new_detail.human
    );
    assert!(
        new_detail.human.contains("2.0 cores, 512 MB, alone"),
        "{}",
        new_detail.human
    );
    // Repeated neighbours are deduplicated.
    assert!(
        new_detail
            .human
            .contains("1.8 cores, 2.0 GB, beside MusicDownloader (build), commit bbb"),
        "{}",
        new_detail.human
    );
    assert_eq!(
        new_detail.data["cycles"][0]["runs"][2]["average_cores"],
        json!(1.4)
    );
    assert_eq!(
        new_detail.data["cycles"][0]["runs"][2]["peak_memory_bytes"],
        json!(3_650_722_202_u64)
    );
    assert_eq!(
        new_detail.data["cycles"][0]["runs"][2]["shared_with"],
        json!([{"project": "MusicDownloader", "target": "test"}])
    );

    // Detail view of the old cycle shows unknown for all three, and JSON has nulls.
    let old_detail = report(&which("old"), &rec, &[], &titles()).unwrap();
    assert!(
        old_detail
            .human
            .contains("cores unknown, memory unknown, shared unknown"),
        "{}",
        old_detail.human
    );
    let old_run = &old_detail.data["cycles"][0]["runs"][0];
    assert!(old_run["average_cores"].is_null());
    assert!(old_run["peak_memory_bytes"].is_null());
    assert!(old_run["shared_with"].is_null());
}

#[test]
fn later_runs_are_one_line_in_the_list_and_full_in_the_detail() {
    let mut entries = cycles(1);
    for target in ["test", "build"] {
        entries.push(entry(
            "2026-01-01T11:00:00Z",
            "plain_run",
            json!({"target": target, "outcome": "pass", "duration_ms": 1000,
                "sha": "3a8ad50ffff"}),
        ));
    }
    let shown = |args: &HistoryArgs| {
        report(args, &record(&entries), &[], &titles())
            .unwrap()
            .human
    };
    let list = shown(&HistoryArgs::default());
    assert!(
        list.contains("Later runs (2): test passed at 3a8ad50, build passed at 3a8ad50"),
        "{list}"
    );
    let detail = shown(&which("last"));
    assert!(detail.contains("Later run build: passed"), "{detail}");
}

#[test]
fn passed_only_alone_is_shown_in_detail_and_totals_stops_at_ten() {
    let entries = vec![
        // Old cycle: no passed_only_alone field.
        entry(
            "2026-01-01T10:00:00Z",
            "start",
            json!({"cycle_id": "old", "scope": {"only": ["T-10"], "exclude": []}}),
        ),
        entry(
            "2026-01-01T10:10:00Z",
            "run_test",
            json!({"sha": "aaa", "outcome": "pass", "exit_code": 0, "duration_ms": 60_000}),
        ),
        entry(
            "2026-01-01T10:15:00Z",
            "off",
            json!({"from": "TEST", "to": "OFF"}),
        ),
        // Cycle 1: 11 steps passed only alone, including "api".
        entry(
            "2026-01-02T10:00:00Z",
            "start",
            json!({"cycle_id": "c1", "scope": {"only": ["T-10"], "exclude": []}}),
        ),
        entry(
            "2026-01-02T10:10:00Z",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "pass", "exit_code": 0,
                "duration_ms": 60_000, "waited_ms": 5_000,
                "passed_only_alone": [
                    "api", "s01", "s02", "s03", "s04", "s05",
                    "s06", "s07", "s08", "s09", "s10",
                ],
                "retry_alone": {"duration_ms": 30_000, "waited_ms": 2_000},
            }),
        ),
        entry(
            "2026-01-02T10:15:00Z",
            "off",
            json!({"from": "TEST", "to": "OFF"}),
        ),
        // Cycle 2: "api" passes only alone again (count 2) and "s11" makes 12 distinct steps.
        entry(
            "2026-01-03T10:00:00Z",
            "start",
            json!({"cycle_id": "c2", "scope": {"only": ["T-11"], "exclude": []}}),
        ),
        entry(
            "2026-01-03T10:10:00Z",
            "run_test",
            json!({
                "sha": "ccc", "outcome": "pass", "exit_code": 0,
                "duration_ms": 45_000, "waited_ms": 0,
                "passed_only_alone": ["api", "s11"],
                "retry_alone": {"duration_ms": 12_000, "waited_ms": 0},
            }),
        ),
        entry(
            "2026-01-03T10:15:00Z",
            "off",
            json!({"from": "TEST", "to": "OFF"}),
        ),
    ];

    let rec = record(&entries);

    // Totals in text stop at ten, most frequent first, and point to --json for the rest.
    let list = report(&HistoryArgs::default(), &rec, &[], &titles()).unwrap();
    assert!(
        list.human.contains(
            "Passed only alone: api (2), s01 (1), s02 (1), s03 (1), s04 (1), s05 (1), s06 (1), s07 (1), s08 (1), s09 (1); 2 more: phase history --json"
        ),
        "{}",
        list.human
    );
    assert!(!list.human.contains("s10 (1)"), "{}", list.human);
    assert!(!list.human.contains("s11 (1)"), "{}", list.human);

    // Totals in JSON contain all 12 steps, most frequent first.
    let totals_alone = list.data["totals"]["passed_only_alone"].as_array().unwrap();
    assert_eq!(totals_alone.len(), 12);
    assert_eq!(totals_alone[0], json!({"step": "api", "count": 2}));
    assert_eq!(totals_alone[11], json!({"step": "s11", "count": 1}));

    // Detail view shows retry time next to first-run time and lists passed_only_alone.
    let detail = report(&which("c2"), &rec, &[], &titles()).unwrap();
    assert!(
        detail
            .human
            .contains("time 45s, retry alone 12s, waited 0s"),
        "{}",
        detail.human
    );
    assert!(
        detail.human.contains("    Passed only alone: api, s11"),
        "{}",
        detail.human
    );
    assert_eq!(
        detail.data["cycles"][0]["runs"][0]["passed_only_alone"],
        json!(["api", "s11"])
    );
    assert_eq!(
        detail.data["cycles"][0]["runs"][0]["retry_alone_seconds"],
        json!(12.0)
    );

    // Old cycle has null in JSON and no Passed only alone line in text.
    let old_detail = report(&which("old"), &rec, &[], &titles()).unwrap();
    assert!(
        !old_detail.human.contains("Passed only alone"),
        "{}",
        old_detail.human
    );
    assert!(old_detail.data["cycles"][0]["runs"][0]["passed_only_alone"].is_null());
}
