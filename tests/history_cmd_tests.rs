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
