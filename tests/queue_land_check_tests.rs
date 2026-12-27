//! Tests of the machine-wide queue (DEC-083). Tests that need another process

#[path = "support/queue.rs"]
mod support;

use phase::queue::{LandCheckLine, LandLine, LandSnapshot};
use serde_json::Value;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use support::*;
use tempfile::TempDir;

// ------------------------------------------------------ the land-check line

fn wait_for_land_check(line: &LandCheckLine, what: &str, done: impl Fn(&LandSnapshot) -> bool) {
    let start = Instant::now();
    while !done(&line.snapshot()) {
        assert!(start.elapsed() < DEADLINE, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn land_checks_run_in_order_of_arrival() {
    let dir = TempDir::new().unwrap();
    let line = LandCheckLine::at(dir.path());
    let first = line.acquire("T-001", no_wait).unwrap();
    assert!(dir.path().join("land-check.lock").is_file());
    assert!(dir.path().join("land-check.json").is_file());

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
        wait_for_land_check(&line, "the next waiter", |s| s.waiting.len() == index + 1);
        let wait = waiting.recv_timeout(DEADLINE).unwrap();
        assert_eq!(wait.ahead, index + 1);
        assert!(
            wait.line()
                .contains("waiting for the land check, held by T-001 (pid "),
            "{wait:?}"
        );
        assert!(wait.line().contains("checking for "), "{wait:?}");
        assert!(
            wait.line()
                .ends_with(&format!("; {} ahead of you", index + 1)),
            "{wait:?}"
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
fn a_killed_land_check_gives_up_its_lock_or_its_place() {
    let dir = TempDir::new().unwrap();
    let line = LandCheckLine::at(dir.path());
    let holder = Killed(helper("land-check", dir.path()).spawn().unwrap());
    wait_for_land_check(&line, "the holder", |s| s.holder.is_some());
    drop(holder);
    let first = line.acquire("T-001", |_| {}).unwrap();
    assert_eq!(line.snapshot().holder.unwrap().task, "T-001");

    let waiter = Killed(helper("land-check", dir.path()).spawn().unwrap());
    wait_for_land_check(&line, "the waiter", |s| s.waiting.len() == 1);
    drop(waiter);
    wait_for_land_check(&line, "the waiter's end", |s| s.waiting.is_empty());
    let tickets = || {
        std::fs::read_dir(dir.path().join("land-check"))
            .unwrap()
            .count()
    };
    assert!(tickets() > 0, "the dead process leaves its ticket behind");
    drop(first);
    let _next = line.acquire("T-002", |_| {}).unwrap();
    assert_eq!(tickets(), 0);
}

#[test]
fn land_line_and_land_check_line_do_not_block_each_other() {
    let dir = TempDir::new().unwrap();
    let land = LandLine::at(dir.path());
    let check = LandCheckLine::at(dir.path());

    let land_guard = land.acquire("T-001", no_wait).unwrap();
    let check_guard = check.acquire("T-002", no_wait).unwrap();
    drop(land_guard);
    drop(check_guard);

    let check_guard = check.acquire("T-002", no_wait).unwrap();
    let land_guard = land.acquire("T-001", no_wait).unwrap();
    drop(land_guard);
    drop(check_guard);
}

#[test]
fn land_guard_reason_is_visible_in_snapshot_and_wait_line_and_can_be_cleared() {
    let dir = TempDir::new().unwrap();
    let line = LandLine::at(dir.path());
    let mut guard = line.acquire("T-012", no_wait).unwrap();

    let initial = line.snapshot().holder.unwrap();
    assert_eq!(initial.task, "T-012");
    assert_eq!(initial.reason, None);
    let raw: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("land.json")).unwrap()).unwrap();
    assert!(raw.get("reason").is_none(), "{raw}");

    let reason = "waits for a clean main checkout (TODO.md, src/a.rs)";
    guard.set_reason(Some(reason.to_owned()));
    let updated = line.snapshot().holder.unwrap();
    assert_eq!(updated.since, initial.since);
    assert_eq!(updated.reason.as_deref(), Some(reason));

    let (waits, waiting) = mpsc::channel();
    let waiter_line = line.clone();
    let waiter = thread::spawn(move || {
        let mut sent = false;
        let _next = waiter_line
            .acquire("T-013", |wait| {
                if !sent {
                    waits.send(wait.clone()).unwrap();
                    sent = true;
                }
            })
            .unwrap();
    });
    let wait = waiting.recv_timeout(DEADLINE).unwrap();
    assert!(wait.line().contains(reason), "{}", wait.line());

    guard.set_reason(None);
    assert_eq!(line.snapshot().holder.unwrap().reason, None);
    drop(guard);
    waiter.join().unwrap();
}
