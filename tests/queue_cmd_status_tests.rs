//! Tests for `phase queue` and the `Queue:` section of `phase status` (DEC-074).

#[path = "support/queue_cmd.rs"]
mod support;

use chrono::{TimeDelta, Utc};
use phase::cmd::queue::QueueData;
use phase::cmd::status::{self as status_cmd, StatusData};
use phase::gates::TodoInspector;
use phase::queue::{Lane, LaneSnapshot, Snapshot, Target};
use phase::state::{JournalEntry, PhaseKind, StateStore};
use phase::todo_cli::TaskInfo;
use serde_json::json;
use std::path::Path;
use support::*;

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

// --------------------------------------------------------------- phase status

#[test]
fn status_queue_visibility_follows_phase_and_repo_rules() {
    let now = Utc::now();
    let this_repo = Path::new("C:/repos/phase");

    let other_compute = Snapshot {
        compute: busy_lane(
            Some(entry(
                "Zephium",
                "C:/repos/Zephium",
                Target::Test,
                now - TimeDelta::seconds(90),
                Some(300_000),
            )),
            Vec::new(),
        ),
        live: LaneSnapshot::default(),
    };

    // LIVE_TEST needs the screen, not Compute, and says that it lacks it.
    let q = status_cmd::queue_status_from_snapshot(
        &other_compute,
        this_repo,
        PhaseKind::LiveTest,
        false,
        now,
    );
    assert_eq!(q.summary, Some(format!("{NO_SCREEN}{NO_SCREEN_ADVICE}")));

    // Another project holds Compute: shown in TEST and BUILD only.
    for (phase, expected_relevant) in [
        (PhaseKind::Off, false),
        (PhaseKind::Code, false),
        (PhaseKind::Test, true),
        (PhaseKind::Build, true),
        (PhaseKind::Done, false),
    ] {
        let q =
            status_cmd::queue_status_from_snapshot(&other_compute, this_repo, phase, false, now);
        assert_eq!(q.relevant, expected_relevant, "compute busy in {phase}");
        assert_eq!(q.summary.is_some(), expected_relevant);
        if expected_relevant {
            assert_eq!(q.needed_lane, Some(Lane::Compute));
            let text = q.summary.unwrap();
            assert!(
                text.contains(
                    "compute lane held by Zephium (test, running 1 min 30 s, usually 5 min)"
                ),
                "{text}"
            );
        }
    }

    let other_live = Snapshot {
        compute: LaneSnapshot::default(),
        live: busy_lane(
            Some(entry(
                "Zephium",
                "C:/repos/Zephium",
                Target::LiveCheck,
                now - TimeDelta::seconds(20),
                None,
            )),
            Vec::new(),
        ),
    };

    // Another project holds Live: shown in LIVE_TEST only.
    for (phase, expected_relevant) in [
        (PhaseKind::Off, false),
        (PhaseKind::Code, false),
        (PhaseKind::Test, false),
        (PhaseKind::Build, false),
        (PhaseKind::LiveTest, true),
        (PhaseKind::Done, false),
    ] {
        let q = status_cmd::queue_status_from_snapshot(&other_live, this_repo, phase, false, now);
        assert_eq!(q.relevant, expected_relevant, "live busy in {phase}");
        assert!(!q.has_screen);
        assert_eq!(q.summary.is_some(), expected_relevant);
        if expected_relevant {
            assert_eq!(q.needed_lane, Some(Lane::Live));
            let text = q.summary.unwrap();
            assert!(
                text.contains(", Zephium (live-check, running 20 s) has it; do not test by hand"),
                "{text}"
            );
        }
    }

    // Both lanes free: never shown in any phase.
    let free = Snapshot::default();
    for phase in [
        PhaseKind::Off,
        PhaseKind::Code,
        PhaseKind::Test,
        PhaseKind::Build,
        PhaseKind::LiveTest,
        PhaseKind::Done,
    ] {
        let q = status_cmd::queue_status_from_snapshot(&free, this_repo, phase, false, now);
        // LIVE_TEST without the screen says so even when nobody has it.
        let expected = phase == PhaseKind::LiveTest;
        assert_eq!(q.relevant, expected, "free queue in {phase}");
        assert_eq!(q.summary.is_some(), expected);
    }
}

#[test]
fn status_queue_shows_when_this_repo_runs_or_waits_in_any_phase() {
    let now = Utc::now();
    let this_repo = Path::new("C:/repos/phase");

    // This repo is running on Compute (even while phase is CODE).
    let running_self = Snapshot {
        compute: busy_lane(
            Some(entry(
                "phase",
                "C:/repos/phase",
                Target::Baseline,
                now - TimeDelta::seconds(40),
                Some(120_000),
            )),
            Vec::new(),
        ),
        live: LaneSnapshot::default(),
    };
    let q = status_cmd::queue_status_from_snapshot(
        &running_self,
        this_repo,
        PhaseKind::Code,
        false,
        now,
    );
    assert!(q.relevant);
    assert_eq!(
        q.summary.as_deref(),
        Some("running baseline on compute lane (40 s, about 1 min left)")
    );

    // This repo is waiting on Compute behind another project and one earlier waiter.
    let waiting_self = Snapshot {
        compute: busy_lane(
            Some(entry(
                "Zephium",
                "C:/repos/Zephium",
                Target::Test,
                now - TimeDelta::seconds(180),
                Some(360_000),
            )),
            vec![
                entry(
                    "todo",
                    "C:/repos/todo",
                    Target::Build,
                    now - TimeDelta::seconds(50),
                    None,
                ),
                entry(
                    "phase",
                    "C:/repos/phase",
                    Target::Test,
                    now - TimeDelta::seconds(12),
                    None,
                ),
            ],
        ),
        live: LaneSnapshot::default(),
    };
    let q = status_cmd::queue_status_from_snapshot(
        &waiting_self,
        this_repo,
        PhaseKind::Code,
        false,
        now,
    );
    assert!(q.relevant);
    assert_eq!(
        q.summary.as_deref(),
        Some(
            "waiting for test on compute lane (12 s; 2 ahead, held by Zephium (test, running 3 min, usually 6 min))"
        )
    );
}

#[test]
fn status_render_human_and_json_include_queue_correctly() -> TestResult {
    let (_dir, repo) = temp_repo()?;
    let store = StateStore::from_repo(&repo);
    let journal = JournalEntry::new("test", "setup", json!({ "phase": PhaseKind::Test }));
    store.mutate_locked_with_journal(journal, |state| {
        state.phase = PhaseKind::Test;
        Ok(())
    })?;

    let report = status_cmd::run_in(&repo, &EmptyTodo)?;
    // JSON always includes data.queue with compute and live lanes.
    assert!(report.data.get("queue").is_some(), "{}", report.data);
    assert!(report.data["queue"]["compute"].is_object());
    assert!(report.data["queue"]["live"].is_object());
    assert_eq!(report.data["queue"]["needed_lane"], "compute");

    // Verify render_human omits Queue: when irrelevant and prints Queue: when relevant.
    let mut data: StatusData = status_cmd::collect(&repo, &EmptyTodo)?;
    let now = Utc::now();
    data.queue = status_cmd::queue_status_from_snapshot(
        &Snapshot::default(),
        repo.root(),
        PhaseKind::Test,
        false,
        now,
    );
    let human_free = status_cmd::render_human(&data);
    assert!(
        !human_free.lines().any(|l| l.starts_with("Queue:")),
        "{human_free}"
    );

    let busy_snap = Snapshot {
        compute: busy_lane(
            Some(entry(
                "Zephium",
                "C:/repos/Zephium",
                Target::Test,
                now - TimeDelta::seconds(30),
                None,
            )),
            Vec::new(),
        ),
        live: LaneSnapshot::default(),
    };
    data.queue = status_cmd::queue_status_from_snapshot(
        &busy_snap,
        repo.root(),
        PhaseKind::Test,
        false,
        now,
    );
    let human_busy = status_cmd::render_human(&data);
    assert!(
        human_busy
            .lines()
            .any(|l| l == "Queue: compute lane held by Zephium (test, running 30 s)"),
        "{human_busy}"
    );

    let _unused: QueueData = data.queue.lanes;
    Ok(())
}
