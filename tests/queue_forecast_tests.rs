//! Tests for queue forecast, priority/time formatting, hanging warnings, slow
//! tests, JSON fields and `WaitStatus::starts_in_ms` (T-510, DEC-103, DEC-104).

#[path = "support/queue_cmd.rs"]
mod support;

use chrono::{DateTime, TimeDelta, Utc};
use phase::cmd::queue as queue_cmd;
use phase::cmd::status::{self as status_cmd, StatusData};
use phase::gates::TodoInspector;
use phase::queue::{
    Entry, LaneSnapshot, Progress, Queue, QueueEvent, Request, SlowTest, Snapshot, Target,
    WaitReason, forecast,
};
use phase::state::{JournalEntry, PhaseKind, StateStore};
use phase::todo_cli::TaskInfo;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use support::*;
use tempfile::TempDir;

struct EmptyTodo;

impl TodoInspector for EmptyTodo {
    fn open_tasks(&self) -> Result<Vec<TaskInfo>, phase::error::PhaseError> {
        Ok(Vec::new())
    }

    fn task(&self, id: &str) -> Result<TaskInfo, phase::error::PhaseError> {
        Err(phase::error::PhaseError::gate_refused(format!(
            "no task {id}"
        )))
    }

    fn max_task_id(&self) -> Result<u32, phase::error::PhaseError> {
        Ok(0)
    }
}

fn entry_with_priority(
    project: &str,
    target: Target,
    since: DateTime<Utc>,
    expected_ms: Option<u64>,
    priority: Option<u8>,
) -> Entry {
    Entry {
        priority,
        ..entry(
            project,
            &format!("C:/repos/{project}"),
            target,
            since,
            expected_ms,
        )
    }
}

#[test]
fn forecast_computes_start_and_end_from_progress_and_non_test_targets() {
    let now = Utc::now();

    // Test holder with progress.expected_end = now + 4 min, two waiters.
    let holder = entry_with_priority(
        "Zephium",
        Target::Test,
        now - TimeDelta::minutes(6),
        Some(12 * 60_000),
        Some(5),
    );
    let progress = Progress {
        expected_end: Some((now + TimeDelta::minutes(4)).to_rfc3339()),
        slow: Vec::new(),
    };
    let lane = LaneSnapshot {
        busy: true,
        holder: Some(holder.clone()),
        holders: vec![holder],
        progress: vec![Some(progress)],
        claim: None,
        waiting: vec![
            entry_with_priority(
                "phase",
                Target::Test,
                now - TimeDelta::minutes(3),
                Some(10 * 60_000),
                Some(0),
            ),
            entry_with_priority(
                "todo",
                Target::Build,
                now - TimeDelta::minutes(1),
                Some(2 * 60_000),
                Some(5),
            ),
        ],
        reason: None,
    };
    assert_eq!(
        forecast(&lane, now),
        vec![
            (Some(4 * 60_000), Some(14 * 60_000)),
            (Some(14 * 60_000), Some(16 * 60_000)),
        ]
    );

    // Build, baseline and live-check without progress use start + expected_ms.
    for target in [Target::Build, Target::Baseline, Target::LiveCheck] {
        let holder = entry_with_priority(
            "App",
            target,
            now - TimeDelta::minutes(2),
            Some(5 * 60_000),
            Some(5),
        );
        let lane = LaneSnapshot {
            busy: true,
            holder: Some(holder.clone()),
            holders: vec![holder],
            progress: vec![None],
            claim: None,
            waiting: vec![entry_with_priority(
                "phase",
                Target::Build,
                now - TimeDelta::seconds(30),
                Some(60_000),
                Some(5),
            )],
            reason: None,
        };
        assert_eq!(
            forecast(&lane, now),
            vec![(Some(3 * 60_000), Some(4 * 60_000))],
            "{target:?}"
        );
    }

    // Test and test-changed without progress are unknown.
    for target in [Target::Test, Target::TestChanged] {
        let holder = entry_with_priority(
            "App",
            target,
            now - TimeDelta::minutes(2),
            Some(5 * 60_000),
            Some(5),
        );
        let lane = LaneSnapshot {
            busy: true,
            holder: Some(holder.clone()),
            holders: vec![holder],
            progress: vec![None],
            claim: None,
            waiting: vec![entry_with_priority(
                "phase",
                Target::Build,
                now - TimeDelta::seconds(30),
                Some(60_000),
                Some(5),
            )],
            reason: None,
        };
        assert_eq!(forecast(&lane, now), vec![(None, None)], "{target:?}");
    }
}

#[test]
fn forecast_uses_latest_holder_and_stops_after_first_unknown_or_claim() {
    let now = Utc::now();

    // Two holders: one ends in 2 min, one in 7 min -> first waiter starts in 7 min.
    let h1 = entry_with_priority(
        "A",
        Target::Build,
        now - TimeDelta::minutes(1),
        Some(3 * 60_000),
        Some(5),
    );
    let h2 = entry_with_priority(
        "B",
        Target::Baseline,
        now - TimeDelta::minutes(3),
        Some(10 * 60_000),
        Some(5),
    );
    let lane = LaneSnapshot {
        busy: true,
        holder: Some(h1.clone()),
        holders: vec![h1.clone(), h2],
        progress: vec![None, None],
        claim: None,
        waiting: vec![
            // First waiter has no expected_ms -> starts in 7 min, ends unknown.
            entry_with_priority("W1", Target::Test, now, None, Some(1)),
            // Everything behind W1 is unknown even if it has expected_ms.
            entry_with_priority("W2", Target::Build, now, Some(60_000), Some(5)),
        ],
        reason: None,
    };
    assert_eq!(
        forecast(&lane, now),
        vec![(Some(7 * 60_000), None), (None, None)]
    );

    // A command past its expected end, or none while the first one still waits.
    let late = now + TimeDelta::minutes(3);
    assert_eq!(forecast(&lane, late), vec![(None, None), (None, None)]);
    let idle = LaneSnapshot {
        waiting: lane.waiting.clone(),
        reason: Some(WaitReason::BusyCpu),
        ..LaneSnapshot::default()
    };
    assert_eq!(forecast(&idle, now), vec![(None, None), (None, None)]);

    // Screen claim is always unknown.
    let claimed = LaneSnapshot {
        claim: Some(entry_with_priority(
            "Owner",
            Target::LiveTest,
            now - TimeDelta::minutes(5),
            None,
            Some(5),
        )),
        ..lane
    };
    assert_eq!(forecast(&claimed, now), vec![(None, None), (None, None)]);

    // One holder without known end makes all waiters unknown.
    let unknown_holder = entry_with_priority("C", Target::Test, now, Some(60_000), Some(5));
    let mixed = LaneSnapshot {
        busy: true,
        holder: Some(h1.clone()),
        holders: vec![h1, unknown_holder],
        progress: vec![None, None],
        claim: None,
        waiting: vec![entry_with_priority(
            "W1",
            Target::Build,
            now,
            Some(60_000),
            Some(5),
        )],
        reason: None,
    };
    assert_eq!(forecast(&mixed, now), vec![(None, None)]);
}

#[test]
fn queue_human_and_json_show_estimates_priority_slow_tests_and_hang_warning() -> TestResult {
    let now = Utc::now();
    let test_holder = entry_with_priority(
        "Zephium",
        Target::Test,
        now - TimeDelta::minutes(6),
        Some(12 * 60_000),
        Some(5),
    );
    let test_progress = Progress {
        expected_end: Some((now + TimeDelta::minutes(4)).to_rfc3339()),
        slow: vec![SlowTest {
            name: "slow_case".to_owned(),
            since: (now - TimeDelta::minutes(4)).to_rfc3339(),
            usual_seconds: Some(3.0),
        }],
    };
    let hanging_build = entry_with_priority(
        "HangApp",
        Target::Build,
        now - TimeDelta::minutes(10),
        Some(2 * 60_000),
        Some(5),
    );
    let snapshot = Snapshot {
        compute: LaneSnapshot {
            busy: true,
            holder: Some(test_holder.clone()),
            holders: vec![test_holder, hanging_build],
            progress: vec![Some(test_progress), None],
            claim: None,
            waiting: vec![
                entry_with_priority(
                    "phase",
                    Target::Test,
                    now - TimeDelta::minutes(3),
                    Some(10 * 60_000),
                    Some(0),
                ),
                entry_with_priority(
                    "todo",
                    Target::Build,
                    now - TimeDelta::minutes(1),
                    None,
                    Some(5),
                ),
            ],
            reason: Some(WaitReason::BusyCpu),
        },
        live: LaneSnapshot::default(),
    };

    let report = queue_cmd::run_with_snapshot(&snapshot, now)?;
    let expected_human = [
        "Compute: Zephium (test, running 6 min, about 4 min left)",
        "  slow: slow_case, running 4 min, usually 3 s; it may hang",
        "Compute: HangApp (build, running 10 min, longer than expected; far longer than usual, it may hang)",
        "  1. phase (test, waiting 3 min, priority 0; waits because the CPU is busy)",
        "  2. todo (build, waiting 1 min)",
        "Live: free",
    ]
    .join("\n");
    assert_eq!(report.human, expected_human);

    // JSON fields on running and waiting entries.
    let compute = &report.data["compute"];
    assert_eq!(compute["holders"][0]["ends_in_seconds"], json!(240));
    assert_eq!(compute["holders"][0]["slow"][0]["name"], json!("slow_case"));
    assert_eq!(
        compute["holders"][0]["slow"][0]["usual_seconds"],
        json!(3.0)
    );
    assert_eq!(compute["holders"][1]["ends_in_seconds"], json!(0));
    assert_eq!(compute["holders"][1]["slow"], json!([]));
    assert_eq!(compute["waiting"][0]["priority"], json!(0));
    assert_eq!(compute["waiting"][0]["starts_in_seconds"], Value::Null);
    assert_eq!(compute["waiting"][0]["ends_in_seconds"], Value::Null);
    assert_eq!(compute["waiting"][1]["priority"], json!(5));
    assert_eq!(compute["waiting"][1]["starts_in_seconds"], Value::Null);
    assert_eq!(compute["waiting"][1]["ends_in_seconds"], Value::Null);
    Ok(())
}

#[test]
fn hang_warning_requires_more_than_three_times_usual_and_at_least_two_minutes() -> TestResult {
    let now = Utc::now();
    // 30 s usual, running 119 s (< 2 min): overdue, not hanging yet.
    let short = entry_with_priority(
        "Short",
        Target::Build,
        now - TimeDelta::seconds(119),
        Some(30_000),
        Some(5),
    );
    // 60 s usual, running 180 s (exactly 3x): overdue, not hanging yet.
    let exact = entry_with_priority(
        "Exact",
        Target::Baseline,
        now - TimeDelta::seconds(180),
        Some(60_000),
        Some(5),
    );
    let snapshot = Snapshot {
        compute: LaneSnapshot {
            busy: true,
            holder: Some(short.clone()),
            holders: vec![short, exact],
            progress: vec![None, None],
            claim: None,
            waiting: Vec::new(),
            reason: None,
        },
        live: LaneSnapshot::default(),
    };
    let report = queue_cmd::run_with_snapshot(&snapshot, now)?;
    assert!(!report.human.contains("it may hang"), "{}", report.human);
    assert!(
        report.human.contains("longer than expected"),
        "{}",
        report.human
    );
    Ok(())
}

#[test]
fn status_queue_line_and_slow_tests_use_same_formatting() -> TestResult {
    let (_dir, repo) = temp_repo()?;
    let store = StateStore::from_repo(&repo);
    let journal = JournalEntry::new("test", "setup", json!({ "phase": PhaseKind::Test }));
    store.mutate_locked_with_journal(journal, |state| {
        state.phase = PhaseKind::Test;
        Ok(())
    })?;

    let now = Utc::now();
    let holder = entry_with_priority(
        "Zephium",
        Target::Test,
        now - TimeDelta::minutes(6),
        Some(12 * 60_000),
        Some(5),
    );
    let progress = Progress {
        expected_end: Some((now + TimeDelta::minutes(4)).to_rfc3339()),
        slow: vec![SlowTest {
            name: "stuck_test".to_owned(),
            since: (now - TimeDelta::minutes(4)).to_rfc3339(),
            usual_seconds: Some(3.0),
        }],
    };
    let snap = Snapshot {
        compute: LaneSnapshot {
            busy: true,
            holder: Some(holder.clone()),
            holders: vec![holder],
            progress: vec![Some(progress)],
            claim: None,
            waiting: vec![Entry {
                repo_root: repo.root().to_path_buf(),
                project: "my-app".to_owned(),
                ..entry_with_priority(
                    "my-app",
                    Target::Test,
                    now - TimeDelta::minutes(3),
                    Some(10 * 60_000),
                    Some(0),
                )
            }],
            reason: None,
        },
        live: LaneSnapshot::default(),
    };

    let mut data: StatusData = status_cmd::collect(&repo, &EmptyTodo)?;
    data.queue =
        status_cmd::queue_status_from_snapshot(&snap, repo.root(), PhaseKind::Test, false, now);
    assert_eq!(
        data.queue.summary.as_deref(),
        Some(
            "waiting for test on compute lane (3 min, priority 0, starts in about 4 min, ends in about 14 min; 1 ahead, held by Zephium (test, running 6 min, about 4 min left))"
        )
    );
    let human = status_cmd::render_human(&data);
    assert!(
        human
            .lines()
            .any(|line| { line == "  slow: stuck_test, running 4 min, usually 3 s; it may hang" }),
        "{human}"
    );
    Ok(())
}

#[test]
fn queue_acquire_populates_starts_in_ms_from_holder_estimate() -> TestResult {
    let dir = TempDir::new()?;
    let queue = Queue::at(dir.path());
    let holder = queue.acquire(
        &Request {
            target: Target::Build,
            repo_root: PathBuf::from("C:/repos/Alpha"),
            expected_ms: Some(5 * 60_000),
            alone: true,
            expected_peak_bytes: None,
        },
        false,
        |_| {},
    )?;

    let (tx, rx) = mpsc::channel();
    let q = queue.clone();
    let handle = thread::spawn(move || {
        let guard = q
            .acquire(
                &Request {
                    target: Target::Build,
                    repo_root: PathBuf::from("C:/repos/Beta"),
                    expected_ms: Some(60_000),
                    alone: false,
                    expected_peak_bytes: None,
                },
                true,
                |event| {
                    if let QueueEvent::Started(status) = event {
                        let _ = tx.send(status);
                    }
                },
            )
            .unwrap();
        drop(guard);
    });

    let status = rx.recv_timeout(Duration::from_secs(10))?;
    let starts = status
        .starts_in_ms
        .ok_or("expected starts_in_ms to be populated for build holder")?;
    assert!(starts > 4 * 60_000 && starts <= 5 * 60_000, "{starts}");
    let line = status.line(Utc::now());
    assert!(line.contains("; you start in about "), "{line}");

    drop(holder);
    handle.join().unwrap();

    let _unused = Path::new(".");
    Ok(())
}
