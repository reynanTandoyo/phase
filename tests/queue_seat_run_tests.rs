//! Tests of the machine-wide queue (DEC-083). Tests that need another process

#[path = "support/queue.rs"]
mod support;

use chrono::{TimeDelta, Utc};
use phase::atomic::write_atomic;
use phase::error::EXIT_LOCK_BUSY;
use phase::lock::{FileLock, is_locked};
use phase::queue::{Load, Request, Target, WaitReason};
use serde_json::json;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use support::*;

/// A waiter of phase 1.11, which knows two seats and no marked tickets.
struct OlderWaiter {
    ticket: PathBuf,
    _lock: FileLock,
}

impl OlderWaiter {
    fn new(pc: &FakePc) -> Self {
        let arrival = Utc::now().timestamp_micros();
        let pid = std::process::id();
        let ticket = pc
            .file("compute")
            .join(format!("{arrival:020}-{pid:010}.ticket"));
        std::fs::write(&ticket, b"1").unwrap();
        let lock = FileLock::try_acquire(&ticket).unwrap();
        let data = json!({
            "pid": pid,
            "repo_root": pc.repo("older"),
            "project": "older",
            "target": "test",
            "since": Utc::now().to_rfc3339(),
            "expected_ms": null,
            "alone": false,
            "expected_peak_bytes": GIB,
            "token": "older",
            "shared_with": [],
            "free_memory_at_start": null,
        });
        write_atomic(ticket_data(&ticket), data.to_string().as_bytes()).unwrap();
        Self {
            ticket,
            _lock: lock,
        }
    }

    /// Only then it looks at the two seats: no earlier ticket is locked.
    fn is_next(&self, pc: &FakePc) -> bool {
        let tickets = pc.tickets();
        let mut earlier = tickets.iter().filter(|ticket| **ticket < self.ticket);
        earlier.all(|ticket| !is_locked(ticket).unwrap())
    }
}

#[test]
fn waiters_that_ask_at_once_start_one_after_the_other() {
    let pc = FakePc::with_room();
    let [one] = pc.running_all(["one"]);
    pc.set_load(Load {
        cpu_use: Some(1.0),
        ..ROOM_FOR_FOUR
    });
    let at_once = Arc::new(Barrier::new(3));
    let threads = ["a", "b", "c"].map(|project| {
        let request = pc.request(project);
        let (queue, at_once) = (pc.queue.clone(), Arc::clone(&at_once));
        thread::spawn(move || {
            at_once.wait();
            queue.acquire(&request, true, |_| {}).unwrap()
        })
    });
    wait_until(&pc.queue, "all waiters", |s| s.compute.waiting.len() == 3);
    let waiting = pc.queue.snapshot().compute.waiting;

    let mut expected = vec!["one"];
    pc.set_load(ROOM_FOR_FOUR);
    for (next, seat) in names(&waiting).into_iter().zip(&SEATS[1..]) {
        expected.push(next);
        wait_until(&pc.queue, next, |s| names(&s.compute.holders) == expected);
        // Its load does not show yet, so the one after it still waits.
        thread::sleep(SEVERAL_ROUNDS);
        assert_eq!(pc.holders(), expected);
        pc.set_age(seat, 60);
    }

    let guards = threads.map(|thread| thread.join().unwrap());
    for guard in guards.iter().chain([&one]) {
        let shared_with = guard.shared_with();
        let mut met = names(&shared_with);
        met.sort_unstable();
        met.dedup();
        assert_eq!(met.len(), 3, "{met:?}");
        assert_eq!(shared_with.len(), 3, "{shared_with:?}");
    }
}

/// While the data of one neighbour cannot be replaced, the start fails after it
/// has told the other one, and is tried again.
#[cfg(windows)]
#[test]
fn a_start_that_is_tried_again_is_recorded_once() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    let pc = FakePc::with_room();
    let [one, two] = pc.running_all(["one", "two"]);
    let only_reads = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(pc.file("compute.2.json"))
        .unwrap();
    let (three, status) = pc.wait_as(pc.request("three"));
    assert_eq!(status.reason, Some(WaitReason::Unknown));
    thread::sleep(SEVERAL_ROUNDS);
    assert!(!three.is_finished());
    assert_eq!(names(&one.shared_with()), ["two", "three"]);
    assert_eq!(names(&two.shared_with()), ["one"]);

    drop(only_reads);
    let three = three.join().unwrap();
    assert_eq!(names(&one.shared_with()), ["two", "three"]);
    assert_eq!(names(&two.shared_with()), ["one", "three"]);
    assert_eq!(names(&three.shared_with()), ["one", "two"]);
    // Both know the start that succeeded.
    let started = &pc.queue.snapshot().compute.holders[2];
    assert_eq!(&one.shared_with()[1], started);
    assert_eq!(&two.shared_with()[1], started);
}

#[test]
fn a_run_in_the_third_seat_keeps_an_older_phase_waiting() {
    let pc = FakePc::with_room();
    let [one, two, three] = pc.running_all(["one", "two", "three"]);
    let older = OlderWaiter::new(&pc);
    assert!(!older.is_next(&pc));
    // Also when both seats that it knows are free.
    drop(one);
    drop(two);
    assert!(!older.is_next(&pc));

    // This version counts `three` once and does not pass the older phase.
    let compute = pc.queue.snapshot().compute;
    assert_eq!(names(&compute.holders), ["three"]);
    assert_eq!(names(&compute.waiting), ["older"]);
    let (next, status) = pc.wait_as(pc.request("next"));
    assert_eq!(status.ahead, 2);
    assert_eq!(status.reason, None);
    thread::sleep(SEVERAL_ROUNDS);
    assert!(!next.is_finished());

    drop(three);
    assert!(older.is_next(&pc));
    drop(older);
    assert!(next.join().unwrap().holds_lane());
}

#[test]
fn a_run_with_a_marked_ticket_is_no_waiter_even_when_its_seat_cannot_be_read() {
    let pc = FakePc::with_room();
    let running = pc.running_all(["one", "two", "three"]);
    std::fs::write(pc.file("compute.3.json"), "{ not json").unwrap();
    let compute = pc.queue.snapshot().compute;
    assert_eq!(names(&compute.holders), ["one", "two"]);
    assert!(compute.waiting.is_empty());

    // It counts once for the runs ahead, as a taken seat.
    pc.assert_waits_for_all(running.into(), &pc.request("next"), WaitReason::Unknown);
}

#[test]
fn an_older_phase_does_not_wait_for_a_run_in_the_first_two_seats() {
    let pc = FakePc::with_room();
    let _running = pc.running_all(["one", "two"]);
    assert!(pc.tickets().is_empty());
    assert!(OlderWaiter::new(&pc).is_next(&pc));
}

#[test]
fn reasons_have_a_text_and_keep_their_json_name() {
    for (reason, text, name) in [
        (
            WaitReason::NoFreeSeat,
            "four runs are already active",
            "no-free-seat",
        ),
        (WaitReason::Alone, "one of the runs must run alone", "alone"),
        (
            WaitReason::SameRepository,
            "an active run is of the same repository",
            "same-repository",
        ),
    ] {
        assert_eq!(reason.as_str(), text);
        assert_eq!(json!(reason), name);
    }
}

#[test]
fn the_first_waiter_writes_its_reason_and_updates_it() {
    let pc = FakePc::with_room();
    let one = pc.running("one");
    pc.set_load(FULL_CPU);
    let (two, _) = pc.wait_as(pc.request("two"));
    wait_until(&pc.queue, "the reason", |s| {
        s.compute.reason == Some(WaitReason::BusyCpu)
    });

    pc.set_load(Load {
        free_memory: Some(0),
        ..ROOM
    });
    wait_until(&pc.queue, "the new reason", |s| {
        s.compute.reason == Some(WaitReason::LowMemory)
    });

    pc.set_load(ROOM);
    let two = two.join().unwrap();
    assert_eq!(pc.queue.snapshot().compute.reason, None);
    drop(one);
    drop(two);
}

#[test]
fn nobody_overtakes_a_run_that_does_not_fit_yet() {
    let pc = FakePc::with_room();
    let one = pc.running("one");
    let large = Request {
        expected_peak_bytes: Some(100 * GIB),
        ..pc.request("large")
    };
    let (large, status) = pc.wait_as(large);
    assert_eq!(status.reason, Some(WaitReason::LowMemory));
    // It would fit beside `one`, but it is not the first in line.
    let (small, status) = pc.wait_as(pc.request("small"));
    assert_eq!(status.reason, None);
    assert_eq!(status.ahead, 2);
    thread::sleep(SEVERAL_ROUNDS);
    assert!(!large.is_finished() && !small.is_finished());

    drop(one);
    let large = large.join().unwrap();
    pc.set_age("compute", 60);
    thread::sleep(SEVERAL_ROUNDS);
    assert!(!small.is_finished());
    assert_eq!(pc.holders(), ["large"]);
    drop(large);
    assert!(small.join().unwrap().holds_lane());
}

#[test]
fn the_cpu_average_must_cover_the_running_neighbour() {
    let pc = FakePc::with_room();
    let alone = |project| Request {
        alone: true,
        ..pc.request(project)
    };
    let ended = pc.start(&alone("ended"));
    let (next, status) = pc.wait_as(pc.request("next"));
    assert_eq!(status.reason, Some(WaitReason::Alone));
    let (last, _) = pc.wait_as(pc.request("last"));

    // `next` starts at once. The average is low, but it describes `ended`.
    drop(ended);
    let next = next.join().unwrap();
    for age in [0, 10] {
        pc.set_age("compute", age);
        thread::sleep(SEVERAL_ROUNDS);
        assert!(!last.is_finished(), "after {age} s");
        assert_eq!(pc.holders(), ["next"]);
    }
    pc.set_age("compute", 16);
    let last = last.join().unwrap();
    assert_eq!(pc.holders(), ["next", "last"]);
    assert_eq!(names(&last.shared_with()), ["next"]);
    assert_eq!(names(&next.shared_with()), ["last"]);
}

#[test]
fn a_start_that_is_unknown_counts_as_a_missing_average() {
    let tomorrow = (Utc::now() + TimeDelta::days(1)).to_rfc3339();
    for since in ["no time", &tomorrow] {
        let pc = FakePc::with_room();
        let one = pc.running("one");
        pc.edit_record("compute", |record| record["since"] = json!(since));
        pc.assert_waits(one, &pc.request("two"), WaitReason::Measuring);
    }
}

#[test]
fn a_seat_whose_data_cannot_be_read_keeps_the_next_one_waiting() {
    let pc = FakePc::with_room();
    let one = pc.running("one");
    std::fs::write(pc.file("compute.json"), "{ not json").unwrap();
    let compute = pc.queue.snapshot().compute;
    assert!(compute.busy && compute.holders.is_empty());
    pc.assert_waits(one, &pc.request("two"), WaitReason::Unknown);
}

#[test]
fn a_seat_is_given_back_when_the_room_is_gone_after_the_lock() {
    let pc = FakePc::with_room();
    let one = pc.running("one");
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    // Room at the first look, none at the second one, which has the lock.
    let queue = with_load(pc.queue.clone(), move || {
        match counter.fetch_add(1, Ordering::SeqCst) % 2 {
            0 => ROOM,
            _ => FULL_CPU,
        }
    });
    let two = pc.request("two");
    let err = queue.acquire(&two, false, |_| {}).unwrap_err();
    assert_eq!(err.exit_code(), EXIT_LOCK_BUSY, "{err}");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(!is_locked(pc.file("compute.2.lock")).unwrap());
    assert!(!pc.file("compute.2.json").exists());
    assert!(one.shared_with().is_empty());

    // The seat is free for the next one.
    let two = pc.start(&two);
    assert_eq!(pc.holders(), ["one", "two"]);
    drop(two);
}

#[test]
fn a_killed_run_frees_only_its_own_seat() {
    for is_first in [true, false] {
        let pc = FakePc::with_room();
        let (killed, own) = if is_first {
            let killed = pc.helper();
            pc.set_age("compute", 60);
            (killed, pc.start(&pc.request("own")))
        } else {
            let own = pc.running("own");
            (pc.helper(), own)
        };
        drop(killed);
        wait_until(&pc.queue, "the helper's end", |s| {
            names(&s.compute.holders) == ["own"]
        });
        assert_eq!(names(&own.shared_with()), ["helper"]);

        pc.set_age(if is_first { "compute.2" } else { "compute" }, 60);
        let next = pc.start(&pc.request("next"));
        assert_eq!(names(&next.shared_with()), ["own"]);
        assert_eq!(names(&own.shared_with()), ["helper", "next"]);
        assert_eq!(pc.holders().len(), 2);
    }
}

#[test]
fn a_killed_run_frees_the_third_seat_and_its_ticket() {
    let pc = FakePc::with_room();
    let [one, two] = pc.running_all(["one", "two"]);
    let killed = pc.helper();
    assert_eq!(pc.holders(), ["one", "two", "helper"]);
    let tickets = pc.tickets();
    let [ticket] = tickets.as_slice() else {
        panic!("expected only the ticket of the helper, got {tickets:?}");
    };
    assert!(is_locked(ticket).unwrap());

    drop(killed);
    wait_until(&pc.queue, "the helper's end", |s| {
        names(&s.compute.holders) == ["one", "two"] && !is_locked(ticket).unwrap()
    });
    let next = pc.start(&pc.request("next"));
    assert_eq!(pc.holders(), ["one", "two", "next"]);
    assert!(!ticket.exists(), "the next run removes the dead ticket");
    assert_eq!(names(&next.shared_with()), ["one", "two"]);
    assert_eq!(names(&one.shared_with()), ["two", "helper", "next"]);
    assert_eq!(names(&two.shared_with()), ["one", "helper", "next"]);
}

#[test]
fn a_run_inside_any_compute_run_does_not_wait() {
    let pc = FakePc::with_room();
    let [one, two, three, four] = pc.running_all(["one", "two", "three", "four"]);
    let _live = take(&pc.queue, "other", Target::LiveCheck);
    let tokens = [&one, &two, &three, &four].map(|guard| guard.child_token().unwrap());
    for token in &tokens {
        let nested = pc.queue.clone().with_token(token);
        for target in [Target::TestChanged, Target::LiveCheck] {
            let inner = take(&nested, "inner", target);
            assert!(!inner.holds_lane());
            assert!(inner.shared_with().is_empty());
            assert_eq!(inner.child_token().as_ref(), Some(token));
        }
    }

    // The token of a run that has ended opens nothing.
    drop(four);
    let stale = pc.queue.clone().with_token(&tokens[3]);
    assert_busy(&stale, Target::Test);
}
