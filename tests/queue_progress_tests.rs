//! Tests of queue progress reporting (`<seat>.progress.json`) and
//! [`LaneSnapshot::progress`].

#[path = "support/queue.rs"]
mod support;

use phase::atomic::write_atomic;
use phase::queue::{Progress, Queue, SlowTest, Target};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use support::*;
use tempfile::TempDir;

fn sample_progress(end: &str, slow_name: &str) -> Progress {
    Progress {
        expected_end: Some(end.to_owned()),
        slow: vec![SlowTest {
            name: slow_name.to_owned(),
            since: "2027-01-02T18:00:00Z".to_owned(),
            usual_seconds: Some(12.5),
        }],
    }
}

#[test]
fn progress_and_slow_test_have_serde_defaults() {
    let empty: Progress = serde_json::from_str("{}").unwrap();
    assert_eq!(empty, Progress::default());
    assert_eq!(empty.expected_end, None);
    assert!(empty.slow.is_empty());

    let slow: SlowTest = serde_json::from_value(json!({
        "name": "slow_unit",
        "since": "2027-01-02T18:00:00Z",
    }))
    .unwrap();
    assert_eq!(slow.name, "slow_unit");
    assert_eq!(slow.since, "2027-01-02T18:00:00Z");
    assert_eq!(slow.usual_seconds, None);
}

#[test]
fn child_with_token_reports_progress_and_token_stays_out_of_snapshot() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let guard = take(&queue, "app", Target::Test);
    assert_eq!(queue.snapshot().compute.progress, vec![None]);

    let token = guard.child_token().unwrap();
    let child = Queue::at(dir.path()).with_token(&format!("other-token,{token}"));
    let progress = sample_progress("2027-01-02T18:10:00Z", "integration::slow");
    child.report_progress(&progress);

    let snapshot = queue.snapshot();
    assert_eq!(snapshot.compute.holders.len(), 1);
    assert_eq!(snapshot.compute.progress, vec![Some(progress.clone())]);
    assert!(dir.path().join("compute.progress.json").exists());

    // Updating replaces the previous report.
    let updated = Progress {
        expected_end: Some("2027-01-02T18:12:00Z".to_owned()),
        slow: Vec::new(),
    };
    child.report_progress(&updated);
    let snapshot = queue.snapshot();
    assert_eq!(snapshot.compute.progress, vec![Some(updated)]);

    // The token is never part of Snapshot.
    let rendered = serde_json::to_string(&snapshot).unwrap();
    assert!(
        !rendered.contains(&token),
        "snapshot JSON leaked the queue token: {rendered}"
    );
}

#[test]
fn guard_reports_progress_and_removes_file_on_drop() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let guard = take(&queue, "app", Target::Test);
    let progress = sample_progress("2027-01-02T18:05:00Z", "unit::hang");
    guard.report_progress(&progress);

    let progress_file = dir.path().join("compute.progress.json");
    assert!(progress_file.exists());
    assert_eq!(queue.snapshot().compute.progress, vec![Some(progress)]);

    drop(guard);
    assert!(!progress_file.exists());
    assert!(queue.snapshot().compute.progress.is_empty());
}

#[test]
fn guard_without_lane_and_queue_without_matching_seat_return_quietly() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let progress = sample_progress("2027-01-02T18:05:00Z", "unit::hang");

    // No seat taken at all.
    queue.report_progress(&progress);
    queue
        .clone()
        .with_token("no-such-token")
        .report_progress(&progress);
    assert!(!dir.path().join("compute.progress.json").exists());

    // Nested guard holds no lane.
    let outer = take(&queue, "app", Target::Test);
    let nested = take(
        &queue.clone().with_token(&outer.child_token().unwrap()),
        "inner",
        Target::TestChanged,
    );
    assert!(!nested.holds_lane());
    nested.report_progress(&progress);
    assert!(!dir.path().join("compute.progress.json").exists());
    assert_eq!(queue.snapshot().compute.progress, vec![None]);
}

#[test]
fn wrong_token_is_ignored_when_writing_and_when_reading() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let _guard = take(&queue, "app", Target::Test);
    let progress = sample_progress("2027-01-02T18:05:00Z", "unit::hang");

    // Writing with a wrong token does nothing.
    Queue::at(dir.path())
        .with_token("wrong-token")
        .report_progress(&progress);
    assert!(!dir.path().join("compute.progress.json").exists());
    assert_eq!(queue.snapshot().compute.progress, vec![None]);

    // A progress file on disk with a wrong token counts as missing.
    let foreign = json!({
        "expected_end": "2027-01-02T18:05:00Z",
        "slow": [],
        "token": "wrong-token",
    });
    write_atomic(
        dir.path().join("compute.progress.json"),
        foreign.to_string().as_bytes(),
    )
    .unwrap();
    assert_eq!(queue.snapshot().compute.progress, vec![None]);
}

#[test]
fn left_over_progress_file_of_an_earlier_run_is_ignored() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());

    // Simulate an earlier run whose progress file survived a crash.
    let first = take(&queue, "earlier", Target::Test);
    first.report_progress(&sample_progress("2027-01-02T18:05:00Z", "old::test"));
    let progress_file = dir.path().join("compute.progress.json");
    let left_over = std::fs::read(&progress_file).unwrap();
    drop(first);
    assert!(!progress_file.exists());
    write_atomic(&progress_file, &left_over).unwrap();

    // The next run takes the same seat; the left-over file has the old token.
    let second = take(&queue, "current", Target::Test);
    assert_eq!(queue.snapshot().compute.progress, vec![None]);

    // Once the new run reports its own progress, it shows up normally.
    let current = sample_progress("2027-01-02T18:20:00Z", "new::test");
    second.report_progress(&current);
    assert_eq!(queue.snapshot().compute.progress, vec![Some(current)]);
}

#[test]
fn progress_aligns_with_multiple_compute_holders() {
    let pc = FakePc::with_room();
    let [one, two] = pc.running_all(["one", "two"]);
    let two_progress = sample_progress("2027-01-02T18:15:00Z", "two::slow");
    let child_two = pc.queue.clone().with_token(&two.child_token().unwrap());
    child_two.report_progress(&two_progress);

    let compute = pc.queue.snapshot().compute;
    assert_eq!(names(&compute.holders), ["one", "two"]);
    assert_eq!(compute.progress, vec![None, Some(two_progress)]);
    assert!(pc.file("compute.2.progress.json").exists());
    assert!(!pc.file("compute.progress.json").exists());

    drop(two);
    assert!(!pc.file("compute.2.progress.json").exists());
    let compute = pc.queue.snapshot().compute;
    assert_eq!(names(&compute.holders), ["one"]);
    assert_eq!(compute.progress, vec![None]);
    drop(one);
}

#[test]
fn reporting_progress_while_a_neighbour_starts_loses_nothing_in_shared_with() {
    let pc = FakePc::with_room();
    let one = pc.running("one");
    let stop = Arc::new(AtomicBool::new(false));
    let done = Arc::clone(&stop);
    let child = pc.queue.clone().with_token(&one.child_token().unwrap());
    let latest = sample_progress("2027-01-02T18:30:00Z", "one::slow");
    let reported = latest.clone();

    let writer = thread::spawn(move || {
        while !done.load(Ordering::Relaxed) {
            child.report_progress(&reported);
        }
    });

    let two = pc.start(&pc.request("two"));
    stop.store(true, Ordering::Relaxed);
    writer.join().unwrap();

    // Ensure at least one write landed even if the start was faster than spawn.
    one.report_progress(&latest);

    assert_eq!(names(&one.shared_with()), ["two"]);
    assert_eq!(names(&two.shared_with()), ["one"]);
    let compute = pc.queue.snapshot().compute;
    assert_eq!(names(&compute.holders), ["one", "two"]);
    assert_eq!(compute.progress, vec![Some(latest), None]);
    drop(two);
    drop(one);
}
