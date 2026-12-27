//! Tests of the machine-wide queue (DEC-083). Tests that need another process

#[path = "support/queue.rs"]
mod support;

use phase::lock::FileLock;
use phase::queue::{LandLine, LandSnapshot, Load};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use support::*;
use tempfile::TempDir;

// ------------------------------------------------------------ the land line

fn wait_for_land(line: &LandLine, what: &str, done: impl Fn(&LandSnapshot) -> bool) {
    let start = Instant::now();
    while !done(&line.snapshot()) {
        assert!(start.elapsed() < DEADLINE, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn data_of_an_older_phase_still_reads() {
    let pc = FakePc::with_room();
    let one = pc.running("one");
    pc.edit_record("compute", |record| {
        let fields = record.as_object_mut().unwrap();
        for new in [
            "alone",
            "expected_peak_bytes",
            "shared_with",
            "free_memory_at_start",
        ] {
            assert!(fields.remove(new).is_some(), "{new}");
        }
    });
    let holder = pc.queue.snapshot().compute.holder.unwrap();
    assert_eq!(holder.project, "one");
    assert!(!holder.alone);
    assert_eq!(holder.expected_peak_bytes, None);
    assert!(one.shared_with().is_empty());

    // Its peak is not known, so it counts as 4 GiB.
    pc.set_load(Load {
        free_memory: Some(7 * GIB),
        ..ROOM
    });
    let two = pc.start(&pc.request("two"));
    assert_eq!(names(&one.shared_with()), ["two"]);
    assert_eq!(names(&two.shared_with()), ["one"]);
}

#[test]
fn lands_run_in_order_of_arrival() {
    let dir = TempDir::new().unwrap();
    let line = LandLine::at(dir.path());
    let first = line.acquire("T-001", no_wait).unwrap();

    let (sender, receiver) = mpsc::channel();
    let (waits, waiting) = mpsc::channel();
    let mut threads = Vec::new();
    for (index, task) in ["T-004", "T-003", "T-002"].into_iter().enumerate() {
        let (own_line, sender, waits) = (line.clone(), sender.clone(), waits.clone());
        threads.push(thread::spawn(move || {
            let mut places = Vec::new();
            let guard = own_line
                .acquire(task, |wait| {
                    if places.is_empty() {
                        waits.send(wait.clone()).unwrap();
                    }
                    places.push(wait.ahead);
                })
                .unwrap();
            sender.send(task).unwrap();
            assert!(!places.is_empty());
            drop(guard);
            places
        }));
        wait_for_land(&line, "the next waiter", |s| s.waiting.len() == index + 1);
        let wait = waiting.recv_timeout(DEADLINE).unwrap();
        assert_eq!(wait.ahead, index + 1);
        assert!(wait.line().contains("held by T-001 (pid "), "{wait:?}");
        assert!(
            wait.line()
                .ends_with(&format!("; {} ahead of you", index + 1))
        );
    }

    let snapshot = line.snapshot();
    assert!(snapshot.busy);
    assert_eq!(snapshot.holder.unwrap().task, "T-001");
    let tasks: Vec<_> = snapshot.waiting.iter().map(|w| w.task.as_str()).collect();
    assert_eq!(tasks, ["T-004", "T-003", "T-002"]);

    drop(first);
    for places in threads.into_iter().map(|t| t.join().unwrap()) {
        assert!(
            places.windows(2).all(|pair| pair[1] < pair[0]),
            "{places:?}"
        );
    }
    assert_eq!(
        receiver.try_iter().collect::<Vec<_>>(),
        ["T-004", "T-003", "T-002"]
    );
    assert_eq!(line.snapshot(), LandSnapshot::default());
}

#[test]
fn a_killed_land_gives_up_its_lock_or_its_place() {
    let dir = TempDir::new().unwrap();
    let line = LandLine::at(dir.path());
    let holder = Killed(helper("land", dir.path()).spawn().unwrap());
    wait_for_land(&line, "the holder", |s| s.holder.is_some());
    drop(holder);
    let first = line.acquire("T-001", |_| {}).unwrap();
    assert_eq!(line.snapshot().holder.unwrap().task, "T-001");

    let waiter = Killed(helper("land", dir.path()).spawn().unwrap());
    wait_for_land(&line, "the waiter", |s| s.waiting.len() == 1);
    drop(waiter);
    wait_for_land(&line, "the waiter's end", |s| s.waiting.is_empty());
    let tickets = || std::fs::read_dir(dir.path().join("land")).unwrap().count();
    assert!(tickets() > 0, "the dead process leaves its ticket behind");
    drop(first);
    let _next = line.acquire("T-002", |_| {}).unwrap();
    assert_eq!(tickets(), 0);
}

#[test]
fn a_land_waits_as_long_as_the_holder_is_alive() {
    let dir = TempDir::new().unwrap();
    let line = LandLine::at(dir.path()).with_reminder(Duration::from_millis(1));
    let mut first = Some(line.acquire("T-001", no_wait).unwrap());
    let mut reports = 0;
    let _second = line
        .acquire("T-002", |wait| {
            assert_eq!(wait.ahead, 1);
            reports += 1;
            // Many reports after the short limit the wait still goes on.
            if reports == 10 {
                first = None;
            }
        })
        .unwrap();
    assert_eq!(reports, 10);
}

#[test]
fn a_land_of_an_older_phase_is_waited_for() {
    let dir = TempDir::new().unwrap();
    let line = LandLine::at(dir.path()).with_reminder(Duration::from_millis(1));
    // An older phase locks the empty file and leaves no record.
    let mut old = Some(FileLock::try_acquire(dir.path().join("land.lock")).unwrap());
    let mut reports = 0;
    let _guard = line
        .acquire("T-002", |wait| {
            assert_eq!(wait.ahead, 1);
            reports += 1;
            if reports == 3 {
                old = None;
            }
        })
        .unwrap();
    assert_eq!(reports, 3);
    assert_eq!(line.snapshot().holder.unwrap().task, "T-002");
}

#[test]
fn lands_of_two_repositories_do_not_wait_for_each_other() {
    let (one, two) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let _first = LandLine::at(one.path()).acquire("T-001", no_wait).unwrap();
    let _second = LandLine::at(two.path()).acquire("T-001", no_wait).unwrap();
}
