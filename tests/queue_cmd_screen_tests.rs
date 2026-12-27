//! Tests for `phase queue` and the `Queue:` section of `phase status` (DEC-074).

#[path = "support/queue_cmd.rs"]
mod support;

use chrono::{DateTime, TimeDelta, Utc};
use phase::cmd::queue::{self as queue_cmd};
use phase::cmd::status::{self as status_cmd};
use phase::queue::{LaneSnapshot, Queue, Request, Snapshot, Target};
use phase::state::{JournalEntry, PhaseKind, StateStore};
use serde_json::{Value, json};
use std::path::Path;
use support::*;
use tempfile::TempDir;

// ----------------------------------------------------------------- the screen

fn claimed_snapshot(now: DateTime<Utc>, check: bool, waiters: bool) -> Snapshot {
    let claim = entry(
        "Zephium",
        "C:/repos/Zephium",
        Target::LiveTest,
        now - TimeDelta::seconds(12 * 60),
        None,
    );
    let holder = check.then(|| {
        entry(
            "Zephium",
            "C:/repos/Zephium",
            Target::LiveCheck,
            now - TimeDelta::seconds(40),
            None,
        )
    });
    let waiting = if waiters {
        vec![entry(
            "phase",
            "C:/repos/phase",
            Target::LiveTest,
            now - TimeDelta::seconds(15),
            None,
        )]
    } else {
        Vec::new()
    };
    Snapshot {
        compute: LaneSnapshot::default(),
        live: LaneSnapshot {
            claim: Some(claim),
            ..busy_lane(holder, waiting)
        },
    }
}

#[test]
fn queue_names_the_project_that_has_the_screen() -> TestResult {
    let now = Utc::now();
    let cases = [
        (false, false, "Live: Zephium (live-test, running 12 min)"),
        (
            true,
            false,
            "Live: Zephium (live-test, running 12 min; live-check running 40 s)",
        ),
        (
            true,
            true,
            "Live: Zephium (live-test, running 12 min; live-check running 40 s)\n  1. phase (live-test, waiting 15 s)\n  Free the screen with: phase queue free-screen --reason \"<why>\"",
        ),
    ];
    for (check, waiters, live) in cases {
        let report = queue_cmd::run_with_snapshot(&claimed_snapshot(now, check, waiters), now)?;
        assert_eq!(report.human, format!("Compute: free\n{live}"));
        assert_eq!(report.data["live"]["claim"]["project"], "Zephium");
        assert_eq!(report.data["live"]["claim"]["target"], "live-test");
    }
    Ok(())
}

#[test]
fn status_says_who_has_the_screen() {
    let now = Utc::now();
    let other = Path::new("C:/repos/phase");
    let owner = Path::new("C:/repos/Zephium");
    let summary = |snapshot: &Snapshot, root: &Path, phase, build_passed| {
        status_cmd::queue_status_from_snapshot(snapshot, root, phase, build_passed, now).summary
    };

    let claim = claimed_snapshot(now, false, false);
    assert_eq!(
        summary(&claim, owner, PhaseKind::LiveTest, false).as_deref(),
        Some("this repository has the screen for 12 min")
    );
    assert_eq!(
        summary(
            &claimed_snapshot(now, true, false),
            owner,
            PhaseKind::LiveTest,
            false
        )
        .as_deref(),
        Some("this repository has the screen for 12 min, running live-check (40 s)")
    );
    assert_eq!(
        summary(&claim, other, PhaseKind::Build, true).as_deref(),
        Some("screen held by Zephium (for 12 min); the next phase advance would wait")
    );
    assert_eq!(summary(&claim, other, PhaseKind::Build, false), None);
    assert_eq!(summary(&claim, other, PhaseKind::Code, true), None);
    assert_eq!(
        summary(
            &claimed_snapshot(now, false, true),
            other,
            PhaseKind::Build,
            true
        )
        .as_deref(),
        Some(
            "waiting for live-test on live lane (15 s; 1 ahead, screen held by Zephium (for 12 min))"
        )
    );
}

#[test]
fn status_says_when_live_test_has_no_screen() {
    let now = Utc::now();
    let this_repo = Path::new("C:/repos/phase");
    let status = |snapshot: &Snapshot, root: &Path| {
        status_cmd::queue_status_from_snapshot(snapshot, root, PhaseKind::LiveTest, false, now)
    };

    // The claim is gone and nobody else has the screen.
    let q = status(&Snapshot::default(), this_repo);
    assert!(!q.has_screen);
    assert_eq!(q.summary, Some(format!("{NO_SCREEN}{NO_SCREEN_ADVICE}")));

    // Another project has it, as after `phase set live-test --force`.
    let claim = claimed_snapshot(now, false, false);
    let q = status(&claim, this_repo);
    assert!(!q.has_screen);
    assert_eq!(
        q.summary,
        Some(format!(
            "{NO_SCREEN}, Zephium (for 12 min) has it{NO_SCREEN_ADVICE}"
        ))
    );

    let q = status(&claim, Path::new("C:/repos/Zephium"));
    assert!(q.has_screen);
    assert_eq!(
        q.summary.as_deref(),
        Some("this repository has the screen for 12 min")
    );

    // Waiting in the Live lane has its own text.
    let q = status(&claimed_snapshot(now, false, true), this_repo);
    assert!(!q.has_screen);
    let text = q.summary.unwrap();
    assert!(text.starts_with("waiting for live-test"), "{text}");
    assert!(!text.contains(NO_SCREEN), "{text}");
}

#[test]
fn free_screen_without_a_claim_changes_nothing() -> TestResult {
    let queue_dir = TempDir::new()?;
    let report = queue_cmd::free_screen(&Queue::at(queue_dir.path()))?;
    assert_eq!(report.human, "The screen is free; nothing changed.");
    assert_eq!(report.data["freed"], Value::Null);
    Ok(())
}

#[test]
fn free_screen_removes_the_claim_and_says_whose_it_was() -> TestResult {
    let (_dir, repo) = temp_repo()?;
    let store = StateStore::from_repo(&repo);
    let journal = JournalEntry::new("test", "setup", json!({ "phase": PhaseKind::LiveTest }));
    store.mutate_locked_with_journal(journal, |state| {
        state.phase = PhaseKind::LiveTest;
        state.cycle_id = Some("cycle-1".to_owned());
        Ok(())
    })?;
    let queue_dir = TempDir::new()?;
    let queue = Queue::at(queue_dir.path());
    let guard = queue.acquire(
        &Request {
            target: Target::LiveTest,
            repo_root: repo.root().to_path_buf(),
            expected_ms: None,
            alone: false,
            expected_peak_bytes: None,
        },
        false,
        |_| {},
    )?;
    assert!(guard.claim_screen(repo.common_dir(), "cycle-1")?);
    drop(guard);

    let report = queue_cmd::free_screen(&queue)?;
    assert!(
        report
            .human
            .starts_with("Freed the screen that my-app had for "),
        "{}",
        report.human
    );
    assert!(report.human.contains("my-app stays in LIVE_TEST"));
    assert_eq!(report.data["freed"]["project"], "my-app");
    assert!(queue.snapshot().live.claim.is_none());
    Ok(())
}
