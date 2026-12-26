//! Tests for `phase history` (T-291; DEC-072).

use std::error::Error;
use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::process::{Command as Process, Output};

use chrono::{DateTime, Utc};
use phase::cli::HistoryArgs;
use phase::cmd::Report;
use phase::cmd::history::{Titles, report, run_in};
use phase::git::Repo;
use phase::history::{History, history};
use phase::state::JournalEntry;
use serde_json::{Value, json};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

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

/// `count` ended cycles `c0..`, each with one task `T-<n + 10>` and a failed run.
fn cycles(count: usize) -> Vec<JournalEntry> {
    let mut entries = Vec::new();
    for n in 0..count {
        let at = |time: &str| format!("2026-01-{:02}T{time}Z", n % 28 + 1);
        let task = format!("T-{}", n + 10);
        entries.push(entry(
            &at("10:00:00"),
            "start",
            json!({"cycle_id": format!("c{n}"), "scope": {"only": [task], "exclude": []}}),
        ));
        entries.push(entry(
            &at("10:01:00"),
            "dispatch",
            json!({"record": {"task_id": task, "level": 2, "runner": "claude",
                "model": "opus", "effort": "low"}}),
        ));
        entries.push(entry(
            &at("10:13:30"),
            "land",
            json!({"task": task, "sha": "abc"}),
        ));
        entries.push(entry(
            &at("10:20:00"),
            "run_test",
            json!({"outcome": "fail", "exit_code": 101, "duration_ms": 1000,
                "output_tail": "one\ntwo\nthree\nfour"}),
        ));
        entries.push(entry(
            &at("10:30:00"),
            "off",
            json!({"from": "CODE", "to": "OFF"}),
        ));
    }
    entries
}

fn record(entries: &[JournalEntry]) -> History {
    let now: DateTime<Utc> = "2026-02-01T00:00:00Z".parse().unwrap();
    history(entries, now)
}

fn titles() -> Titles {
    let mut titles = Titles::default();
    titles.insert("T-1", "Milestone one", None);
    titles.insert("T-10", "First task", Some("T-1"));
    titles.insert("T-11", "Second task", None);
    titles
}

fn which(name: &str) -> HistoryArgs {
    HistoryArgs {
        which: Some(name.to_owned()),
        ..HistoryArgs::default()
    }
}

fn show(args: &HistoryArgs, count: usize) -> Report {
    report(args, &record(&cycles(count)), &[], &titles()).unwrap()
}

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
    assert_eq!(shown.next, vec!["phase repair".to_owned()]);
}

fn git(dir: &Path, args: &[&str]) {
    let output: Output = Process::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

fn temp_repo() -> (TempDir, Repo) {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-b", "main"]);
    let repo = Repo::discover(dir.path()).unwrap();
    (dir, repo)
}

#[test]
fn empty_journal_works_without_todo_and_creates_nothing() {
    let (dir, _repo) = temp_repo();
    let output = Process::new(env!("CARGO_BIN_EXE_phase"))
        .args(["history", "--dir"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("No cycles in the journal."), "{text}");
    assert!(!dir.path().join(".git").join("phase").exists());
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

#[test]
fn selection_share_is_shown_in_list_and_detail_with_all_tests_marked_and_old_cycles_empty() {
    let entries = vec![
        // Old cycle: before test selection existed -> shows nothing, not zero.
        entry(
            "2026-01-01T10:00:00Z",
            "start",
            json!({"cycle_id": "old", "scope": {"only": ["T-10"], "exclude": []}}),
        ),
        entry(
            "2026-01-01T10:05:00Z",
            "run_test",
            json!({"sha": "aaa", "outcome": "pass", "exit_code": 0, "duration_ms": 10_000}),
        ),
        entry(
            "2026-01-01T10:10:00Z",
            "off",
            json!({"from": "TEST", "to": "OFF"}),
        ),
        // Single-stack selective cycle.
        entry(
            "2026-01-02T10:00:00Z",
            "start",
            json!({"cycle_id": "single", "scope": {"only": ["T-10"], "exclude": []}}),
        ),
        entry(
            "2026-01-02T10:05:00Z",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "pass", "exit_code": 0, "duration_ms": 10_000,
                "selection": {
                    "all": false, "audit": false, "traced": true,
                    "stacks": {"rust": {"units": 161, "picked": 21, "skipped": 140}},
                },
            }),
        ),
        entry(
            "2026-01-02T10:10:00Z",
            "off",
            json!({"from": "TEST", "to": "OFF"}),
        ),
        // Single-run all-tests cycle.
        entry(
            "2026-01-03T10:00:00Z",
            "start",
            json!({"cycle_id": "whole", "scope": {"only": ["T-10"], "exclude": []}}),
        ),
        entry(
            "2026-01-03T10:05:00Z",
            "run_test",
            json!({
                "sha": "ccc", "outcome": "pass", "exit_code": 0, "duration_ms": 30_000,
                "selection": {
                    "all": true, "audit": false, "traced": true,
                    "stacks": {"rust": {"units": 50, "picked": 50, "skipped": 0}},
                    "whole": ["rust"],
                },
            }),
        ),
        entry(
            "2026-01-03T10:10:00Z",
            "off",
            json!({"from": "TEST", "to": "OFF"}),
        ),
        // Multi-stack cycle: one selective run, one --all run, and a later --audit plain run.
        entry(
            "2026-01-04T10:00:00Z",
            "start",
            json!({"cycle_id": "multi", "scope": {"only": ["T-11"], "exclude": []}}),
        ),
        entry(
            "2026-01-04T10:05:00Z",
            "run_test",
            json!({
                "sha": "ddd", "outcome": "fail", "exit_code": 1, "duration_ms": 10_000,
                "selection": {
                    "all": false, "audit": false, "traced": true,
                    "stacks": {
                        "js": {"units": 11, "picked": 1, "skipped": 10},
                        "rust": {"units": 150, "picked": 20, "skipped": 130},
                    },
                },
            }),
        ),
        entry(
            "2026-01-04T10:10:00Z",
            "run_test",
            json!({
                "sha": "ddd", "outcome": "pass", "exit_code": 0, "duration_ms": 40_000,
                "selection": {
                    "all": true, "audit": false, "traced": true,
                    "stacks": {
                        "js": {"units": 11, "picked": 11, "skipped": 0},
                        "rust": {"units": 150, "picked": 150, "skipped": 0},
                    },
                    "whole": ["js", "rust"],
                },
            }),
        ),
        entry(
            "2026-01-04T10:15:00Z",
            "off",
            json!({"from": "TEST", "to": "OFF"}),
        ),
        entry(
            "2026-01-04T10:20:00Z",
            "plain_run",
            json!({
                "target": "test", "sha": "ddd", "outcome": "pass", "exit_code": 0,
                "duration_ms": 50_000,
                "selection": {
                    "all": false, "audit": true, "traced": true,
                    "stacks": {
                        "js": {"units": 11, "picked": 11, "skipped": 0},
                        "rust": {"units": 150, "picked": 150, "skipped": 0},
                    },
                    "whole": ["js", "rust"],
                },
            }),
        ),
        // Mixed-stack run where only one stack ran with --all.
        entry(
            "2026-01-05T10:00:00Z",
            "start",
            json!({"cycle_id": "mixed", "scope": {"only": ["T-11"], "exclude": []}}),
        ),
        entry(
            "2026-01-05T10:05:00Z",
            "run_test",
            json!({
                "sha": "eee", "outcome": "fail", "exit_code": 0, "duration_ms": 15_000,
                "selection": {
                    "all": true, "audit": false, "traced": true,
                    "stacks": {
                        "js": {"units": 10, "picked": 1, "skipped": 9},
                        "python": {"units": 5, "picked": 5, "skipped": 0},
                    },
                    "whole": ["python"],
                },
            }),
        ),
        entry(
            "2026-01-05T10:10:00Z",
            "off",
            json!({"from": "TEST", "to": "OFF"}),
        ),
    ];

    let rec = record(&entries);

    // List view: old cycle shows no Tests: line; newer cycles show their share and all-tests markers.
    let list = report(&HistoryArgs::default(), &rec, &[], &titles()).unwrap();
    let old_block = list.human.split("Cycle old ").nth(1).unwrap();
    assert!(!old_block.contains("Tests:"), "{old_block}");
    assert!(
        list.human
            .contains("  Tests: 21 of 161 picked, 140 skipped (13%)"),
        "{}",
        list.human
    );
    assert!(
        list.human
            .contains("  Tests: 50 of 50 picked, 0 skipped (100%, all tests)"),
        "{}",
        list.human
    );
    assert!(
        list.human.contains(
            "  Tests: 182 of 322 picked, 140 skipped (57%, 1 of 2 runs with all tests; js 12/22, rust 170/300)"
        ),
        "{}",
        list.human
    );

    // Detail view for old cycle: no Tests: line, JSON omits selection keys.
    let old_detail = report(&which("old"), &rec, &[], &titles()).unwrap();
    assert!(!old_detail.human.contains("Tests:"), "{}", old_detail.human);
    let old_cycle_json = old_detail.data["cycles"][0].as_object().unwrap();
    assert!(old_cycle_json.get("test_selection").is_none());
    assert!(
        old_detail.data["cycles"][0]["runs"][0]
            .as_object()
            .unwrap()
            .get("selection")
            .is_none()
    );

    // Detail view for single-stack cycle: no redundant per-stack lines.
    let single_detail = report(&which("single"), &rec, &[], &titles()).unwrap();
    assert!(
        single_detail
            .human
            .contains("    Tests: 21 of 161 picked, 140 skipped (13%)"),
        "{}",
        single_detail.human
    );
    assert!(
        !single_detail.human.contains("      rust:"),
        "{}",
        single_detail.human
    );

    // Detail view for multi-stack cycle: each run + later run has per-stack shares and markers.
    let multi_detail = report(&which("multi"), &rec, &[], &titles()).unwrap();
    for expected in [
        "    Tests: 21 of 161 picked, 140 skipped (13%)",
        "      js: 1 of 11 picked, 10 skipped (9%)",
        "      rust: 20 of 150 picked, 130 skipped (13%)",
        "    Tests: 161 of 161 picked, 0 skipped (100%, all tests)",
        "      js: 11 of 11 picked, 0 skipped (100%)",
        "      rust: 150 of 150 picked, 0 skipped (100%)",
        "    Tests: 161 of 161 picked, 0 skipped (100%, all tests, audit)",
    ] {
        assert!(
            multi_detail.human.contains(expected),
            "`{expected}` missing in:\n{}",
            multi_detail.human
        );
    }
    assert_eq!(
        multi_detail.data["cycles"][0]["runs"][0]["selection"]["picked"],
        21
    );
    assert_eq!(
        multi_detail.data["cycles"][0]["runs"][1]["selection"]["all"],
        true
    );
    assert_eq!(
        multi_detail.data["cycles"][0]["later_runs"][0]["selection"]["audit"],
        true
    );

    // Detail view for mixed-stack run: marks only the stack that ran whole.
    let mixed_detail = report(&which("mixed"), &rec, &[], &titles()).unwrap();
    assert!(
        mixed_detail
            .human
            .contains("    Tests: 6 of 15 picked, 9 skipped (40%)\n"),
        "{}",
        mixed_detail.human
    );
    assert!(
        mixed_detail
            .human
            .contains("      js: 1 of 10 picked, 9 skipped (10%)\n"),
        "{}",
        mixed_detail.human
    );
    assert!(
        mixed_detail
            .human
            .contains("      python: 5 of 5 picked, 0 skipped (100%, all tests)"),
        "{}",
        mixed_detail.human
    );
}
