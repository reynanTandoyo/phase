//! Tests of the machine-wide queue (DEC-083). Tests that need another process

#[path = "support/queue.rs"]
mod support;

use phase::lock::is_locked;
use phase::queue::{Load, QueueGuard, Request, Snapshot, WaitReason};
use serde_json::Value;
use std::thread;
use support::*;

/// A PC where `one`, which usually needs up to 6 GiB, started with 14 GiB free
/// and has run for a minute.
fn pc_with_a_large_run() -> (FakePc, QueueGuard) {
    let pc = FakePc::with_room();
    pc.set_load(free(14 * GIB));
    let one = pc.start(&large_run(&pc, "one"));
    pc.set_age("compute", 60);
    (pc, one)
}

/// A PC where `one` and `two`, which usually need up to 6 GiB each, started
/// with 20 GiB free and have run for a minute.
fn pc_with_two_large_runs() -> (FakePc, Vec<QueueGuard>) {
    let pc = FakePc::with_room();
    pc.set_load(free(20 * GIB));
    let running = ["one", "two"]
        .into_iter()
        .zip(SEATS)
        .map(|(project, seat)| {
            let guard = pc.start(&large_run(&pc, project));
            pc.set_age(seat, 60);
            guard
        });
    let running = running.collect();
    (pc, running)
}

#[test]
fn two_repositories_run_together_when_the_pc_has_room() {
    let pc = FakePc::with_room();
    let one = pc.running("one");
    assert!(one.shared_with().is_empty());
    let two = pc.start(&pc.request("two"));
    assert!(two.holds_lane());
    assert_eq!(two.waited_ms, 0);
    for seat in ["compute.lock", "compute.2.lock"] {
        assert!(is_locked(pc.file(seat)).unwrap(), "{seat}");
    }

    let compute = pc.queue.snapshot().compute;
    assert!(compute.busy);
    assert_eq!(compute.holder.unwrap().project, "one");
    assert_eq!(names(&compute.holders), ["one", "two"]);
    assert!(compute.waiting.is_empty());
    assert_eq!(names(&one.shared_with()), ["two"]);
    assert_eq!(names(&two.shared_with()), ["one"]);

    // The next one takes the seat that is free again, beside `two`.
    drop(one);
    assert_eq!(pc.queue.snapshot().compute.holder.unwrap().project, "two");
    pc.set_age("compute.2", 60);
    let three = pc.start(&pc.request("three"));
    assert_eq!(pc.holders(), ["three", "two"]);
    // A run that has ended still counts as a neighbour.
    assert_eq!(names(&two.shared_with()), ["one", "three"]);
    assert_eq!(names(&three.shared_with()), ["two"]);

    drop(two);
    drop(three);
    assert_eq!(pc.queue.snapshot(), Snapshot::default());
}

#[test]
fn the_second_run_waits_when_the_pc_has_no_room_or_does_not_know() {
    for (load, reason) in [
        (
            Load {
                cpu_use: Some(0.51),
                ..ROOM
            },
            WaitReason::BusyCpu,
        ),
        (
            Load {
                cpu_use: None,
                ..ROOM
            },
            WaitReason::Measuring,
        ),
        (
            // `one` has taken its whole peak, so 1 + 2 GiB are needed.
            Load {
                free_memory: Some(3 * GIB - 1),
                ..ROOM
            },
            WaitReason::LowMemory,
        ),
        (
            Load {
                free_memory: None,
                ..ROOM
            },
            WaitReason::Unknown,
        ),
    ] {
        let pc = FakePc::with_room();
        let one = pc.running("one");
        pc.set_load(load);
        pc.assert_waits(one, &pc.request("two"), reason);
    }
}

#[test]
fn a_run_without_a_known_peak_counts_as_4_gib() {
    let pc = FakePc::with_room();
    let one = pc.running("one");
    let unknown = Request {
        expected_peak_bytes: None,
        ..pc.request("two")
    };
    pc.set_load(free(7 * GIB));
    drop(pc.start(&unknown));
    drop(one);

    pc.set_load(ROOM);
    let one = pc.running("one");
    pc.set_load(free(7 * GIB - 1));
    pc.assert_waits(one, &unknown, WaitReason::LowMemory);
}

#[test]
fn memory_that_the_running_command_has_taken_is_not_counted_twice() {
    // `one` has its 6 GiB, so 6 + 2 are enough. Both whole peaks would need 14.
    let (pc, _one) = pc_with_a_large_run();
    pc.set_load(free(8 * GIB));
    let two = pc.start(&large_run(&pc, "two"));
    assert_eq!(names(&two.shared_with()), ["one"]);

    let (pc, one) = pc_with_a_large_run();
    pc.set_load(free(8 * GIB - 1));
    pc.assert_waits(one, &large_run(&pc, "two"), WaitReason::LowMemory);
}

#[test]
fn a_running_command_that_has_taken_nothing_yet_counts_in_full() {
    let (pc, _one) = pc_with_a_large_run();
    drop(pc.start(&large_run(&pc, "two")));

    let (pc, one) = pc_with_a_large_run();
    let larger = Request {
        expected_peak_bytes: Some(6 * GIB + 1),
        ..pc.request("two")
    };
    pc.assert_waits(one, &larger, WaitReason::LowMemory);
}

#[test]
fn memory_that_became_free_does_not_raise_the_need_above_the_peak() {
    let pc = FakePc::with_room();
    pc.set_load(free(5 * GIB));
    let _one = pc.start(&large_run(&pc, "one"));
    pc.set_age("compute", 60);
    pc.set_load(free(14 * GIB));
    drop(pc.start(&large_run(&pc, "two")));
}

#[test]
fn an_unknown_free_memory_at_the_start_counts_the_whole_peak() {
    let pc = FakePc::with_room();
    let start_one = || {
        pc.set_load(Load {
            free_memory: None,
            ..ROOM
        });
        let one = pc.start(&large_run(&pc, "one"));
        pc.set_age("compute", 60);
        one
    };
    let one = start_one();
    pc.set_load(free(14 * GIB));
    drop(pc.start(&large_run(&pc, "two")));
    drop(one);

    let one = start_one();
    pc.set_load(free(14 * GIB - 1));
    pc.assert_waits(one, &large_run(&pc, "two"), WaitReason::LowMemory);
}

#[test]
fn two_runs_of_one_repository_never_run_together() {
    let pc = FakePc::with_room();
    let one = pc.running("one");
    pc.assert_waits(one, &pc.request("one"), WaitReason::SameRepository);

    // A linked worktree has another folder but the same repository.
    let root = pc.repo("one");
    let identity = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
    let commit = ["-c", "commit.gpgsign=false", "commit", "--quiet"];
    let empty = ["--allow-empty", "-m", "init"];
    git(&root, &[&identity[..], &commit, &empty].concat());
    git(&root, &["worktree", "add", "--quiet", "../linked"]);
    let one = pc.running("one");
    pc.assert_waits(one, &pc.request("linked"), WaitReason::SameRepository);

    // Git cannot name the repository of this folder.
    let one = pc.running("one");
    let nowhere = small_run(pc.dir.path().join("nowhere"));
    pc.assert_waits(one, &nowhere, WaitReason::Unknown);
}

#[test]
fn a_run_that_asked_to_be_alone_has_no_neighbour() {
    let pc = FakePc::with_room();
    let alone = |project| Request {
        alone: true,
        ..pc.request(project)
    };
    let one = pc.running("one");
    pc.assert_waits(one, &alone("two"), WaitReason::Alone);

    let first = pc.start(&alone("one"));
    pc.set_age("compute", 60);
    pc.assert_waits(first, &pc.request("two"), WaitReason::Alone);
}

#[test]
fn four_runs_share_the_pc_and_the_fifth_waits_for_a_free_seat() {
    let pc = FakePc::with_room();
    let [one, two, three, four] = pc.running_all(["one", "two", "three", "four"]);
    for seat in SEATS {
        assert!(
            is_locked(pc.file(&format!("{seat}.lock"))).unwrap(),
            "{seat}"
        );
    }
    let compute = pc.queue.snapshot().compute;
    assert_eq!(names(&compute.holders), ["one", "two", "three", "four"]);
    // Only the runs in the last two seats keep their tickets.
    assert_eq!(pc.tickets().len(), 2);
    assert!(compute.waiting.is_empty());

    let (five, status) = pc.wait_as(pc.request("five"));
    assert_eq!(status.reason, Some(WaitReason::NoFreeSeat));
    assert_eq!(status.ahead, 4);
    assert_eq!(status.holder.unwrap().project, "one");
    let compute = pc.queue.snapshot().compute;
    assert_eq!(names(&compute.waiting), ["five"]);
    assert_eq!(compute.reason, Some(WaitReason::NoFreeSeat));
    thread::sleep(SEVERAL_ROUNDS);
    assert!(!five.is_finished());
    assert_eq!(pc.holders(), ["one", "two", "three", "four"]);

    drop(two);
    let five = five.join().unwrap();
    assert_eq!(pc.holders(), ["one", "five", "three", "four"]);
    for (guard, others) in [
        (&one, ["two", "three", "four", "five"].as_slice()),
        (&three, &["one", "two", "four", "five"]),
        (&four, &["one", "two", "three", "five"]),
        (&five, &["one", "three", "four"]),
    ] {
        assert_eq!(names(&guard.shared_with()), others);
    }

    drop([one, three, four, five]);
    assert_eq!(pc.queue.snapshot(), Snapshot::default());
    assert!(pc.tickets().is_empty());
}

#[test]
fn the_memory_must_be_enough_for_all_runs_together() {
    let pc = FakePc::with_room();
    let _one = pc.running("one");
    let _two = pc.start(&pc.request("two"));
    pc.set_age("compute.2", 60);
    // It was enough for two, but a third run needs 1 + 2 + 2 GiB.
    let (three, status) = pc.wait_as(pc.request("three"));
    assert_eq!(status.reason, Some(WaitReason::LowMemory));
    assert_eq!(status.ahead, 2);
    pc.set_load(free(5 * GIB - 1));
    thread::sleep(SEVERAL_ROUNDS);
    assert!(!three.is_finished());
    pc.set_load(free(5 * GIB));
    assert_eq!(names(&three.join().unwrap().shared_with()), ["one", "two"]);
}

#[test]
fn memory_that_a_later_run_has_taken_counts_only_once() {
    // One of them has its 6 GiB and the other one still needs them, whichever
    // it is. So a third run may need 14 - 6 - 2 GiB.
    let (pc, _running) = pc_with_two_large_runs();
    pc.set_load(free(14 * GIB));
    drop(pc.start(&large_run(&pc, "three")));

    let (pc, running) = pc_with_two_large_runs();
    pc.set_load(free(14 * GIB));
    let larger = Request {
        expected_peak_bytes: Some(6 * GIB + 1),
        ..pc.request("three")
    };
    pc.assert_waits_for_all(running, &larger, WaitReason::LowMemory);
}

#[test]
fn the_earliest_run_tells_how_much_memory_is_gone() {
    let pc = FakePc::with_room();
    pc.set_load(free(20 * GIB));
    let ended = pc.running("ended");
    let _two = pc.start(&large_run(&pc, "two"));
    pc.set_age("compute.2", 60);
    drop(ended);
    // `two` has its 6 GiB when `one` starts in the first seat.
    pc.set_load(free(14 * GIB));
    let _one = pc.start(&large_run(&pc, "one"));
    pc.set_age("compute", 30);

    let _three = pc.start(&large_run(&pc, "three"));
    assert_eq!(pc.holders(), ["one", "two", "three"]);
}

#[test]
fn one_unknown_start_is_enough_to_count_all_whole_peaks() {
    for seat in ["compute", "compute.2"] {
        let (pc, _running) = pc_with_two_large_runs();
        pc.edit_record(seat, |record| record["free_memory_at_start"] = Value::Null);
        pc.set_load(free(15 * GIB - 1));
        let (three, status) = pc.wait_as(pc.request("three"));
        assert_eq!(status.reason, Some(WaitReason::LowMemory), "{seat}");
        pc.set_load(free(15 * GIB));
        assert!(three.join().unwrap().holds_lane());
    }
}

#[test]
fn a_busy_cpu_keeps_the_third_run_waiting() {
    let pc = FakePc::with_room();
    let running = pc.running_all(["one", "two"]);
    pc.set_load(Load {
        cpu_use: Some(0.51),
        ..ROOM_FOR_FOUR
    });
    pc.assert_waits_for_all(running.into(), &pc.request("three"), WaitReason::BusyCpu);
}

#[test]
fn every_neighbour_must_have_run_for_15_seconds() {
    for young in ["compute", "compute.2"] {
        let pc = FakePc::with_room();
        let _running = pc.running_all(["one", "two"]);
        let three = pc.request("three");
        pc.set_age(young, 5);
        let (three, status) = pc.wait_as(three);
        assert_eq!(status.reason, Some(WaitReason::Measuring), "{young}");
        pc.set_age(young, 16);
        assert_eq!(names(&three.join().unwrap().shared_with()), ["one", "two"]);
    }
}

#[test]
fn a_run_that_asked_to_be_alone_waits_for_all_and_lets_nobody_in() {
    let pc = FakePc::with_room();
    let [one, two, three] = pc.running_all(["one", "two", "three"]);
    let alone = Request {
        alone: true,
        ..pc.request("alone")
    };
    let (alone, status) = pc.wait_as(alone);
    assert_eq!(status.reason, Some(WaitReason::Alone));
    assert_eq!(status.ahead, 3);
    drop(one);
    drop(two);
    thread::sleep(SEVERAL_ROUNDS);
    assert!(!alone.is_finished());
    assert_eq!(pc.holders(), ["three"]);

    drop(three);
    let alone = alone.join().unwrap();
    assert!(alone.shared_with().is_empty());
    pc.set_age("compute", 60);
    pc.assert_waits(alone, &pc.request("late"), WaitReason::Alone);
}

#[test]
fn a_repository_with_a_run_in_any_seat_waits() {
    let pc = FakePc::with_room();
    for project in ["one", "two", "three"] {
        let running = pc.running_all(["one", "two", "three"]);
        let again = pc.request(project);
        pc.assert_waits_for_all(running.into(), &again, WaitReason::SameRepository);
    }
}

#[test]
fn one_seat_that_cannot_be_read_is_enough_to_wait() {
    let pc = FakePc::with_room();
    for (project, reason) in [
        ("three", WaitReason::Unknown),
        // This lasts as long as `one` runs, whatever is in the other seat.
        ("one", WaitReason::SameRepository),
    ] {
        let running = pc.running_all(["one", "two"]);
        std::fs::write(pc.file("compute.2.json"), "{ not json").unwrap();
        pc.assert_waits_for_all(running.into(), &pc.request(project), reason);
    }
}
