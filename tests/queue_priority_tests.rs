//! Tests of the priority levels in the machine-wide queue: the order in line,
//! the order beside an older phase, and a start while a more urgent run arrives.

#[path = "support/queue.rs"]
mod support;

use chrono::Utc;
use phase::atomic::write_atomic;
use phase::lock::FileLock;
use phase::queue::{DEFAULT_PRIORITY, LaneSnapshot, Queue, QueueEvent, Target, WaitReason};
use phase::state::{CycleState, PhaseKind, StateStore};
use serde_json::json;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use support::*;
use tempfile::TempDir;

/// The longest time that one test may take.
const TIME_LIMIT: Duration = Duration::from_secs(60);

/// Runs `test` and fails when it takes longer than [`TIME_LIMIT`].
fn in_time(test: impl FnOnce() + Send + 'static) {
    let (done, ended) = mpsc::channel();
    let thread = thread::spawn(move || {
        test();
        let _ = done.send(());
    });
    if ended.recv_timeout(TIME_LIMIT) == Err(mpsc::RecvTimeoutError::Timeout) {
        panic!("the test takes longer than {TIME_LIMIT:?}");
    }
    if let Err(panic) = thread.join() {
        std::panic::resume_unwind(panic);
    }
}

/// Waiters that note their name when they have the lane and leave it at once.
/// Their folders are no repositories, so only one of them runs at a time.
struct Waiters {
    queue: Queue,
    target: Target,
    names: mpsc::Sender<&'static str>,
    order: mpsc::Receiver<&'static str>,
}

impl Waiters {
    fn new(queue: &Queue, target: Target) -> Self {
        let (names, order) = mpsc::channel();
        Self {
            queue: queue.clone(),
            target,
            names,
            order,
        }
    }

    /// Adds a waiter and returns the number of runs ahead once it waits.
    fn add(&self, project: &'static str, level: u8) -> usize {
        let queue = self.queue.clone().with_priority(level);
        let (target, names) = (self.target, self.names.clone());
        let (events, started) = mpsc::channel();
        thread::spawn(move || {
            let guard = queue
                .acquire(&request(project, target), true, |event| {
                    let _ = events.send(event);
                })
                .unwrap();
            names.send(project).unwrap();
            drop(guard);
        });
        match started.recv_timeout(DEADLINE).unwrap() {
            QueueEvent::Started(status) => status.ahead,
            other => panic!("expected the start of a wait, got {other:?}"),
        }
    }

    /// The names of the next `N` runs that got the lane.
    fn next<const N: usize>(&self) -> [&'static str; N] {
        std::array::from_fn(|_| self.order.recv_timeout(DEADLINE).unwrap())
    }
}

/// The ticket of a waiter of an older phase, whose data has no level.
fn older_waiter(queue_dir: &Path) -> FileLock {
    let arrival = Utc::now().timestamp_micros();
    let pid = std::process::id();
    let name = format!("{arrival:020}-{pid:010}.ticket");
    let ticket = queue_dir.join("compute").join(name);
    std::fs::write(&ticket, b"1").unwrap();
    let lock = FileLock::try_acquire(&ticket).unwrap();
    let data = json!({
        "pid": pid,
        "repo_root": "C:/repos/older",
        "project": "older",
        "target": "test",
        "since": Utc::now().to_rfc3339(),
        "expected_ms": null,
        "token": "older",
    });
    write_atomic(ticket_data(&ticket), data.to_string().as_bytes()).unwrap();
    lock
}

fn assert_order_by_level(target: Target, lane: fn(&Queue) -> LaneSnapshot) {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let first = take(&queue, "first", target);
    let waiters = Waiters::new(&queue, target);
    assert_eq!(waiters.add("five", 5), 1);
    assert_eq!(waiters.add("five again", 5), 2);
    assert_eq!(waiters.add("zero", 0), 1);
    assert_eq!(waiters.add("three", 3), 2);
    assert_eq!(waiters.add("zero again", 0), 2);

    let expected = ["zero", "zero again", "three", "five", "five again"];
    let snapshot = lane(&queue);
    assert_eq!(names(&snapshot.waiting), expected);
    assert_eq!(snapshot.waiting[0].priority, Some(0));
    // The most urgent waiter stops nobody.
    thread::sleep(SEVERAL_ROUNDS);
    assert_eq!(lane(&queue).holder.unwrap().project, "first");

    drop(first);
    assert_eq!(waiters.next::<5>(), expected);
}

#[test]
fn the_compute_lane_goes_by_level_and_then_by_arrival() {
    in_time(|| assert_order_by_level(Target::Test, |queue| queue.snapshot().compute));
}

#[test]
fn the_live_lane_goes_by_level_and_then_by_arrival() {
    in_time(|| assert_order_by_level(Target::LiveCheck, |queue| queue.snapshot().live));
}

#[test]
fn a_run_that_asks_for_no_level_has_the_last_one() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let _guard = take(&queue, "any", Target::Test);
    let holder = queue.snapshot().compute.holder.unwrap();
    assert_eq!(DEFAULT_PRIORITY, 5);
    assert_eq!(holder.priority, Some(DEFAULT_PRIORITY));
}

#[test]
fn a_waiter_of_an_older_phase_makes_everybody_go_by_arrival() {
    in_time(|| {
        let dir = TempDir::new().unwrap();
        let queue = Queue::at(dir.path());
        let waiting = || queue.snapshot().compute.waiting;
        let first = take(&queue, "first", Target::Test);
        let waiters = Waiters::new(&queue, Target::Test);
        waiters.add("five", 5);
        waiters.add("three", 3);
        assert_eq!(names(&waiting()), ["three", "five"]);

        // It is not the next one, but the others have to agree on one order.
        let older = older_waiter(dir.path());
        assert_eq!(names(&waiting()), ["five", "three", "older"]);
        assert_eq!(waiters.add("zero", 0), 4);
        assert_eq!(waiters.add("one", 1), 5);
        let all = waiting();
        assert_eq!(names(&all), ["five", "three", "older", "zero", "one"]);
        assert_eq!(all[2].priority, None);

        drop(first);
        assert_eq!(waiters.next::<2>(), ["five", "three"]);
        // Nobody passes the older phase, whatever its level.
        thread::sleep(SEVERAL_ROUNDS);
        assert!(waiters.order.try_recv().is_err());
        drop(older);
        assert_eq!(waiters.next::<2>(), ["zero", "one"]);
    });
}

#[test]
fn a_ticket_that_cannot_be_read_makes_everybody_go_by_arrival() {
    in_time(|| {
        let dir = TempDir::new().unwrap();
        let queue = Queue::at(dir.path());
        let first = take(&queue, "first", Target::Test);
        let waiters = Waiters::new(&queue, Target::Test);
        waiters.add("five", 5);
        waiters.add("zero", 0);
        let broken = older_waiter(dir.path());
        std::fs::write(ticket_data(broken.path()), "{ not json").unwrap();
        assert_eq!(names(&queue.snapshot().compute.waiting), ["five", "zero"]);

        drop(first);
        assert_eq!(waiters.next::<2>(), ["five", "zero"]);
    });
}

#[test]
fn a_later_ticket_that_is_not_locked_is_ignored_and_stays() {
    in_time(|| {
        let dir = TempDir::new().unwrap();
        let queue = Queue::at(dir.path());
        let first = take(&queue, "first", Target::Test);
        let waiters = Waiters::new(&queue, Target::Test);
        waiters.add("five", 5);
        // As if its process were between the creation and the lock.
        let name = format!("{:020}-{:010}.ticket", u64::MAX / 2, 1);
        let ticket = dir.path().join("compute").join(name);
        std::fs::write(&ticket, b"1").unwrap();
        thread::sleep(SEVERAL_ROUNDS);
        drop(first);
        assert_eq!(waiters.next::<1>(), ["five"]);
        assert!(ticket.exists());
    });
}

#[test]
fn an_urgent_run_that_arrives_during_a_start_does_not_start_with_it() {
    in_time(|| {
        let pc = FakePc::with_room();
        let urgent_request = pc.request("urgent");
        let urgent_queue = pc.queue.clone().with_priority(0);
        let (guards, urgent_guard) = mpsc::channel();
        let (events, urgent_events) = mpsc::channel();
        let urgent_events = Mutex::new(urgent_events);
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let start_lock = pc.file("compute.start");
        // The second measurement comes after the seat is locked and after the
        // last look at the line. The urgent run arrives there and waits.
        let queue = with_load(pc.queue.clone(), move || {
            if counter.fetch_add(1, Ordering::SeqCst) == 1 {
                let (queue, request) = (urgent_queue.clone(), urgent_request.clone());
                let (guards, events) = (guards.clone(), events.clone());
                thread::spawn(move || {
                    let guard = queue
                        .acquire(&request, true, |event| {
                            let _ = events.send(event);
                        })
                        .unwrap();
                    let _ = guards.send((guard, Instant::now()));
                });
                let event = urgent_events.lock().unwrap().recv_timeout(DEADLINE);
                let QueueEvent::Started(status) = event.unwrap() else {
                    panic!("expected the start of a wait");
                };
                assert_eq!(status.reason, Some(WaitReason::Unknown));
                // Nobody else can start until this start is over.
                assert!(FileLock::try_acquire(&start_lock).is_err());
            }
            ROOM
        });

        let five = queue.acquire(&pc.request("five"), false, |_| {}).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(pc.holders(), ["five"]);
        wait_until(&pc.queue, "the urgent run's own reason", |s| {
            s.compute.reason == Some(WaitReason::Measuring)
        });
        assert!(urgent_guard.try_recv().is_err());

        let aged = Instant::now();
        pc.set_age("compute", 60);
        let (urgent, started) = urgent_guard.recv_timeout(DEADLINE).unwrap();
        assert!(started >= aged);
        assert_eq!(pc.holders(), ["five", "urgent"]);
        assert_eq!(names(&five.shared_with()), ["urgent"]);
        assert_eq!(names(&urgent.shared_with()), ["five"]);
    });
}

#[test]
fn the_owner_of_the_screen_goes_before_level_0() {
    in_time(|| {
        let dir = TempDir::new().unwrap();
        let queue = Queue::at(dir.path().join("queue"));
        let common_dir = dir.path().join("Zephium.git");
        let set_phase = |phase| {
            let state = CycleState {
                phase,
                cycle_id: Some("c1".to_owned()),
                ..CycleState::default()
            };
            let store = StateStore::open(&common_dir);
            std::fs::create_dir_all(store.state_path().parent().unwrap()).unwrap();
            std::fs::write(store.state_path(), serde_json::to_string(&state).unwrap()).unwrap();
        };
        let guard = take(&queue, "Zephium", Target::LiveTest);
        assert!(guard.claim_screen(&common_dir, "c1").unwrap());
        set_phase(PhaseKind::LiveTest);
        drop(guard);

        let waiters = Waiters::new(&queue, Target::LiveCheck);
        waiters.add("zero", 0);
        let own = take(
            &queue.clone().with_priority(5),
            "Zephium",
            Target::LiveCheck,
        );
        assert!(own.holds_lane());
        drop(own);
        thread::sleep(SEVERAL_ROUNDS);
        assert!(waiters.order.try_recv().is_err());

        set_phase(PhaseKind::Done);
        assert_eq!(waiters.next::<1>(), ["zero"]);
    });
}
