//! Tests for `phase queue` and the `Queue:` section of `phase status` (DEC-074).

#[path = "support/queue_cmd.rs"]
mod support;

use phase::queue::{QUEUE_DIR_ENV, Queue, Request, Snapshot, Target};
use serde_json::Value;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use support::*;
use tempfile::TempDir;

const DEADLINE: Duration = Duration::from_secs(30);

fn phase_bin(args: &[&str], dir: &Path, queue_dir: &Path) -> Result<Output, Box<dyn Error>> {
    Ok(Process::new(env!("CARGO_BIN_EXE_phase"))
        .args(args)
        .current_dir(dir)
        .env(QUEUE_DIR_ENV, queue_dir)
        .stdin(Stdio::null())
        .output()?)
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn wait_until(queue: &Queue, what: &str, done: impl Fn(&Snapshot) -> bool) {
    let start = Instant::now();
    while !done(&queue.snapshot()) {
        assert!(start.elapsed() < DEADLINE, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

// ---------------------------------------------------------------- phase queue

#[test]
fn queue_works_outside_git_without_todo_or_dossier_and_creates_nothing() -> TestResult {
    let plain_dir = TempDir::new()?;
    let queue_parent = TempDir::new()?;
    let missing_queue_dir = queue_parent.path().join("queue-does-not-exist");

    let output = Process::new(env!("CARGO_BIN_EXE_phase"))
        .args(["queue"])
        .current_dir(plain_dir.path())
        .env(QUEUE_DIR_ENV, &missing_queue_dir)
        .env("PATH", "")
        .stdin(Stdio::null())
        .output()?;

    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(stderr(&output).is_empty(), "stderr: {}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("Compute: free"), "{out}");
    assert!(out.contains("Live: free"), "{out}");
    assert!(
        !missing_queue_dir.exists(),
        "phase queue must not create the queue directory"
    );
    Ok(())
}

#[test]
fn queue_json_reports_both_lanes_when_free() -> TestResult {
    let plain_dir = TempDir::new()?;
    let queue_parent = TempDir::new()?;
    let missing_queue_dir = queue_parent.path().join("no-queue");

    let output = phase_bin(&["queue", "--json"], plain_dir.path(), &missing_queue_dir)?;
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(stderr(&output).is_empty());

    let text = stdout(&output);
    assert_eq!(text.lines().count(), 1, "{text}");
    let value: Value = serde_json::from_str(&text)?;
    assert_eq!(value["ok"], true);
    assert_eq!(value["command"], "queue");
    assert_eq!(value["data"]["compute"]["busy"], false);
    assert_eq!(value["data"]["compute"]["holder"], Value::Null);
    assert_eq!(value["data"]["compute"]["waiting"], Value::Array(vec![]));
    assert_eq!(value["data"]["live"]["busy"], false);
    assert_eq!(value["data"]["live"]["holder"], Value::Null);
    assert_eq!(value["data"]["live"]["waiting"], Value::Array(vec![]));
    assert!(!missing_queue_dir.exists());
    Ok(())
}

#[test]
fn queue_shows_running_holders_and_waiters_in_order() -> TestResult {
    let work_dir = TempDir::new()?;
    let queue_dir = TempDir::new()?;
    let queue = Queue::at(queue_dir.path());

    let compute_holder = queue.acquire(
        &Request {
            target: Target::Test,
            repo_root: PathBuf::from("C:/repos/Zephium"),
            expected_ms: Some(12 * 60 * 1000),
            alone: false,
            expected_peak_bytes: None,
        },
        false,
        |_| {},
    )?;
    let live_holder = queue.acquire(
        &Request {
            target: Target::LiveCheck,
            repo_root: PathBuf::from("C:/repos/Dashboard"),
            expected_ms: Some(45 * 1000),
            alone: false,
            expected_peak_bytes: None,
        },
        false,
        |_| {},
    )?;

    let mut threads = Vec::new();
    for (idx, (name, target)) in [("Alpha", Target::Build), ("Beta", Target::Baseline)]
        .into_iter()
        .enumerate()
    {
        let q = queue.clone();
        threads.push(thread::spawn(move || {
            let guard = q
                .acquire(
                    &Request {
                        target,
                        repo_root: PathBuf::from(format!("C:/repos/{name}")),
                        expected_ms: None,
                        alone: false,
                        expected_peak_bytes: None,
                    },
                    true,
                    |_| {},
                )
                .unwrap();
            drop(guard);
        }));
        wait_until(&queue, "waiter to join", |snap| {
            snap.compute.waiting.len() == idx + 1
        });
    }

    // Human output
    let output = phase_bin(&["queue"], work_dir.path(), queue_dir.path())?;
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let out = stdout(&output);
    let lines: Vec<&str> = out.lines().collect();
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("Compute: Zephium (test, running ")
                && l.contains("usually 12 min)")),
        "{out}"
    );
    let alpha_pos = lines
        .iter()
        .position(|l| l.contains("1. Alpha (build, waiting "))
        .ok_or_else(|| format!("missing Alpha waiter in:\n{out}"))?;
    let beta_pos = lines
        .iter()
        .position(|l| l.contains("2. Beta (baseline, waiting "))
        .ok_or_else(|| format!("missing Beta waiter in:\n{out}"))?;
    assert!(alpha_pos < beta_pos, "waiters out of order:\n{out}");
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("Live: Dashboard (live-check, running ")
                && l.contains(", about ")
                && l.ends_with(" left)")),
        "{out}"
    );

    // JSON output
    let json_out = phase_bin(&["queue", "--json"], work_dir.path(), queue_dir.path())?;
    assert_eq!(json_out.status.code(), Some(0));
    let value: Value = serde_json::from_str(&stdout(&json_out))?;
    assert_eq!(value["ok"], true);
    assert_eq!(value["data"]["compute"]["busy"], true);
    assert_eq!(value["data"]["compute"]["holder"]["project"], "Zephium");
    assert_eq!(value["data"]["compute"]["holder"]["target"], "test");
    assert_eq!(
        value["data"]["compute"]["holder"]["expected_ms"],
        12 * 60 * 1000
    );
    assert!(value["data"]["compute"]["holder"]["elapsed_ms"].is_u64());
    let waiting = value["data"]["compute"]["waiting"]
        .as_array()
        .ok_or("waiting is not an array")?;
    assert_eq!(waiting.len(), 2);
    assert_eq!(waiting[0]["project"], "Alpha");
    assert_eq!(waiting[0]["target"], "build");
    assert_eq!(waiting[1]["project"], "Beta");
    assert_eq!(waiting[1]["target"], "baseline");
    assert_eq!(value["data"]["live"]["busy"], true);
    assert_eq!(value["data"]["live"]["holder"]["project"], "Dashboard");
    assert_eq!(value["data"]["live"]["holder"]["target"], "live-check");

    drop(compute_holder);
    drop(live_holder);
    for handle in threads {
        handle.join().unwrap();
    }
    Ok(())
}

#[test]
fn queue_reading_never_removes_stale_files_or_creates_locks() -> TestResult {
    let work_dir = TempDir::new()?;
    let queue_dir = TempDir::new()?;
    let compute_dir = queue_dir.path().join("compute");
    fs::create_dir_all(&compute_dir)?;
    let stale_ticket = compute_dir.join("00000000000000000001-0000000001.ticket");
    let stale_json = compute_dir.join("00000000000000000001-0000000001.ticket.json");
    fs::write(&stale_ticket, b"1")?;
    fs::write(&stale_json, b"{}")?;

    let output = phase_bin(&["queue"], work_dir.path(), queue_dir.path())?;
    assert_eq!(output.status.code(), Some(0));
    let out = stdout(&output);
    assert!(out.contains("Compute: free"), "{out}");
    assert!(out.contains("Live: free"), "{out}");
    // Stale files are untouched and no lock/gate files were created.
    assert!(stale_ticket.exists());
    assert!(stale_json.exists());
    assert!(!queue_dir.path().join("compute.lock").exists());
    assert!(!queue_dir.path().join("compute.2.lock").exists());
    assert!(!queue_dir.path().join("compute.gate").exists());
    assert!(!queue_dir.path().join("live.lock").exists());
    assert!(!queue_dir.path().join("live.gate").exists());
    Ok(())
}
