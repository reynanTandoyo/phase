//! Tests for `phase queue` and the `Queue:` section of `phase status` (DEC-074).

#[path = "support/queue_cmd.rs"]
mod support;

use chrono::{DateTime, TimeDelta, Utc};
use phase::cmd::queue::{self as queue_cmd};
use phase::cmd::status::{self as status_cmd};
use phase::queue::{Entry, LaneSnapshot, Snapshot, Target, WaitReason};
use phase::state::PhaseKind;
use serde_json::{Value, json};
use std::path::Path;
use support::*;

// ------------------------------------------------------------- two holders

/// The projects that take the seats of the Compute lane, in seat order.
const SEAT_NAMES: [&str; 4] = ["Zephium", "todo", "Lantern", "Quill"];

/// A Compute lane with `seats` (up to four) running projects, with or without waiters.
fn compute_snapshot(now: DateTime<Utc>, seats: usize, waiting: bool) -> Snapshot {
    let made = |project: &str, target, seconds| {
        entry(
            project,
            &format!("C:/repos/{project}"),
            target,
            now - TimeDelta::seconds(seconds),
            None,
        )
    };
    let holders: Vec<Entry> = SEAT_NAMES
        .into_iter()
        .take(seats)
        .map(|project| made(project, Target::Test, 30))
        .collect();
    let waiters: Vec<Entry> = ["phase", "dossier"]
        .into_iter()
        .filter(|_| waiting)
        .map(|project| made(project, Target::Build, 15))
        .collect();
    Snapshot {
        compute: LaneSnapshot {
            busy: seats > 0,
            holder: holders.first().cloned(),
            holders,
            progress: Vec::new(),
            claim: None,
            waiting: waiters,
            reason: waiting.then_some(WaitReason::BusyCpu),
        },
        live: LaneSnapshot::default(),
    }
}

#[test]
fn render_human_formats_durations_and_unknown_holder() -> TestResult {
    let now = Utc::now();
    let snapshot = Snapshot {
        compute: busy_lane(
            Some(entry(
                "Zephium",
                "C:/repos/Zephium",
                Target::Test,
                now - TimeDelta::seconds(6 * 60 + 10),
                Some(12 * 60 * 1000),
            )),
            vec![
                entry(
                    "phase",
                    "C:/repos/phase",
                    Target::Build,
                    now - TimeDelta::seconds(2 * 60 + 5),
                    None,
                ),
                entry(
                    "todo",
                    "C:/repos/todo",
                    Target::TestChanged,
                    now - TimeDelta::seconds(15),
                    None,
                ),
            ],
        ),
        live: busy_lane(None, Vec::new()),
    };
    let report = queue_cmd::run_with_snapshot(&snapshot, now)?;
    assert_eq!(
        report.human,
        "Compute: Zephium (test, running 6 min 10 s, usually 12 min)\n  1. phase (build, waiting 2 min 5 s)\n  2. todo (test-changed, waiting 15 s)\nLive: busy (another phase run)"
    );
    Ok(())
}

#[test]
fn queue_prints_every_holder_and_why_the_first_waiter_waits() -> TestResult {
    let now = Utc::now();
    let waiters_busy = "\n  1. phase (build, waiting 15 s; waits because the CPU is busy)\n  2. dossier (build, waiting 15 s)";
    let waiters_free = "\n  1. phase (build, waiting 15 s, starts in about 0 s; waits because the CPU is busy)\n  2. dossier (build, waiting 15 s)";
    for seats in 0..=SEAT_NAMES.len() {
        let head = if seats == 0 {
            "Compute: free".to_owned()
        } else {
            SEAT_NAMES[..seats]
                .iter()
                .map(|project| format!("Compute: {project} (test, running 30 s)"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        for waiting in [false, true] {
            let report = queue_cmd::run_with_snapshot(&compute_snapshot(now, seats, waiting), now)?;
            let tail = if waiting {
                if seats == 0 {
                    waiters_free
                } else {
                    waiters_busy
                }
            } else {
                ""
            };
            assert_eq!(report.human, format!("{head}{tail}\nLive: free"));

            let compute = &report.data["compute"];
            assert_eq!(compute["holders"].as_array().map(Vec::len), Some(seats));
            for (seat, project) in SEAT_NAMES[..seats].iter().enumerate() {
                assert_eq!(compute["holders"][seat]["project"], json!(project));
            }
            assert_eq!(compute["holder"], compute["holders"][0]);
            let reason = if waiting {
                json!("busy-cpu")
            } else {
                Value::Null
            };
            assert_eq!(compute["reason"], reason);
        }
    }
    Ok(())
}

#[test]
fn status_finds_this_repo_in_either_seat_and_names_the_neighbour() {
    let now = Utc::now();
    let snapshot = compute_snapshot(now, 2, true);
    let summary = |root: &str, phase| {
        status_cmd::queue_status_from_snapshot(&snapshot, Path::new(root), phase, false, now)
            .summary
    };
    assert_eq!(
        summary("C:/repos/Zephium", PhaseKind::Code).as_deref(),
        Some("running test on compute lane (30 s), beside todo (test, running 30 s)")
    );
    assert_eq!(
        summary("C:/repos/todo", PhaseKind::Code).as_deref(),
        Some("running test on compute lane (30 s), beside Zephium (test, running 30 s)")
    );
    let both = "Zephium (test, running 30 s) and todo (test, running 30 s)";
    assert_eq!(
        summary("C:/repos/phase", PhaseKind::Code),
        Some(format!(
            "waiting for build on compute lane (15 s; 2 ahead, held by {both})"
        ))
    );
    assert_eq!(
        summary("C:/repos/other", PhaseKind::Test),
        Some(format!("compute lane held by {both} (2 waiting)"))
    );
}

#[test]
fn status_names_every_neighbour_with_three_and_four_seats() {
    let now = Utc::now();
    let line = |project: &str| format!("{project} (test, running 30 s)");
    for seats in [3, 4] {
        let snapshot = compute_snapshot(now, seats, true);
        let running = &SEAT_NAMES[..seats];
        for (seat, own) in running.iter().enumerate() {
            let neighbours: Vec<String> = running
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != seat)
                .map(|(_, project)| line(project))
                .collect();
            let root = format!("C:/repos/{own}");
            let status = status_cmd::queue_status_from_snapshot(
                &snapshot,
                Path::new(&root),
                PhaseKind::Code,
                false,
                now,
            );
            assert_eq!(
                status.summary,
                Some(format!(
                    "running test on compute lane (30 s), beside {}",
                    neighbours.join(", ")
                )),
                "{own} in {seats} seats"
            );
        }

        // A project that waits names every holder, not only the first one.
        let status = status_cmd::queue_status_from_snapshot(
            &snapshot,
            Path::new("C:/repos/phase"),
            PhaseKind::Code,
            false,
            now,
        );
        let text = status.summary.unwrap_or_default();
        assert!(text.contains(&format!("{seats} ahead")), "{text}");
        for project in running {
            assert!(text.contains(&line(project)), "{text}");
        }
    }
}
