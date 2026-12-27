//! Shared helpers of the `history_cmd_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use chrono::{DateTime, Utc};
use phase::cli::HistoryArgs;
use phase::cmd::Report;
use phase::cmd::history::{Titles, report};
use phase::git::Repo;
use phase::history::{History, history};
use phase::state::JournalEntry;
use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command as Process, Output};
use tempfile::TempDir;

pub fn entry(at: &str, action: &str, details: Value) -> JournalEntry {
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
pub fn cycles(count: usize) -> Vec<JournalEntry> {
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

pub fn record(entries: &[JournalEntry]) -> History {
    let now: DateTime<Utc> = "2026-02-01T00:00:00Z".parse().unwrap();
    history(entries, now)
}

pub fn titles() -> Titles {
    let mut titles = Titles::default();
    titles.insert("T-1", "Milestone one", None);
    titles.insert("T-10", "First task", Some("T-1"));
    titles.insert("T-11", "Second task", None);
    titles
}

pub fn which(name: &str) -> HistoryArgs {
    HistoryArgs {
        which: Some(name.to_owned()),
        ..HistoryArgs::default()
    }
}

pub fn show(args: &HistoryArgs, count: usize) -> Report {
    report(args, &record(&cycles(count)), &[], &titles()).unwrap()
}

pub fn git(dir: &Path, args: &[&str]) {
    let output: Output = Process::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

pub fn temp_repo() -> (TempDir, Repo) {
    let dir = TempDir::new().unwrap();
    new_repo(dir.path(), &[]);
    let repo = Repo::discover(dir.path()).unwrap();
    (dir, repo)
}
