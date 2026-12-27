//! Tests of the machine-wide queue (DEC-083). Tests that need another process

#[path = "support/queue.rs"]
mod support;

use phase::lock::{FileLock, is_locked};
use phase::queue::{
    LandCheckLine, LandLine, Lane, Queue, QueueEvent, Snapshot, Target, lower_priority,
};
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use support::*;
use tempfile::TempDir;

/// Not a test by itself: the body of the processes that other tests start.
#[test]
fn helper_process() {
    let Ok(role) = std::env::var(ROLE_ENV) else {
        return;
    };
    let path = std::env::var_os(PATH_ENV).unwrap();
    match role.as_str() {
        "acquire" => {
            let _guard = Queue::at(&path)
                .acquire(&request("helper", Target::Test), true, |_| {})
                .unwrap();
            // The parent kills this process long before.
            thread::sleep(DEADLINE);
        }
        "acquire-beside" => {
            let dir = Path::new(&path);
            let _guard = with_load(Queue::at(dir.join("queue")), || ROOM_FOR_FOUR)
                .acquire(&small_run(dir.join("helper")), true, |_| {})
                .unwrap();
            thread::sleep(DEADLINE);
        }
        "land" => {
            let _guard = LandLine::at(&path).acquire("T-099", |_| {}).unwrap();
            thread::sleep(DEADLINE);
        }
        "land-check" => {
            let _guard = LandCheckLine::at(&path).acquire("T-099", |_| {}).unwrap();
            thread::sleep(DEADLINE);
        }
        #[cfg(windows)]
        "lower" => {
            assert_eq!(lower_priority(), None);
            let status = helper("report", Path::new(&path)).status().unwrap();
            assert!(status.success());
        }
        #[cfg(windows)]
        "report" => {
            use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetPriorityClass};
            // SAFETY: the pseudo handle of the current process is always valid.
            let class = unsafe { GetPriorityClass(GetCurrentProcess()) };
            std::fs::write(&path, class.to_string()).unwrap();
        }
        other => panic!("unknown role {other}"),
    }
}

#[test]
fn targets_choose_their_lane() {
    for target in [
        Target::Test,
        Target::Build,
        Target::Baseline,
        Target::TestChanged,
        Target::Probe,
    ] {
        assert_eq!(target.lane(), Lane::Compute);
    }
    assert_eq!(Target::Probe.as_str(), "probe");
    assert_eq!(Target::LiveCheck.lane(), Lane::Live);
    assert_eq!(Target::LiveTest.lane(), Lane::Live);
    assert_eq!(Target::LiveTest.as_str(), "live-test");
}

#[test]
fn probe_waits_in_compute_lane_behind_a_test() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let first = take(&queue, "first", Target::Test);
    assert_busy(&queue, Target::Probe);

    let (waits, waiting) = mpsc::channel();
    let waiter = {
        let queue = queue.clone();
        thread::spawn(move || {
            let guard = queue
                .acquire(&request("second", Target::Probe), true, |event| {
                    if matches!(event, QueueEvent::Started(_)) {
                        waits.send(()).unwrap();
                    }
                })
                .unwrap();
            guard.waited_ms
        })
    };
    waiting.recv_timeout(DEADLINE).unwrap();
    let snapshot = queue.snapshot();
    assert_eq!(snapshot.compute.waiting.len(), 1);
    assert_eq!(snapshot.compute.waiting[0].target, Target::Probe);

    drop(first);
    let waited_ms = waiter.join().unwrap();
    assert!(waited_ms > 0);
}

#[test]
fn is_locked_sees_a_lock_without_taking_it() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("x.lock");
    assert!(!is_locked(&path).unwrap());
    assert!(!path.exists());
    std::fs::write(&path, b"1").unwrap();
    assert!(!is_locked(&path).unwrap());
    let lock = FileLock::try_acquire(&path).unwrap();
    assert!(is_locked(&path).unwrap());
    drop(lock);
    assert!(!is_locked(&path).unwrap());
}

#[test]
fn three_waiters_run_in_order_of_arrival() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let first = take(&queue, "first", Target::Test);
    assert_eq!(first.waited_ms, 0);

    let (sender, receiver) = mpsc::channel();
    let (waits, waiting) = mpsc::channel();
    let mut threads = Vec::new();
    for (index, name) in ["a", "b", "c"].into_iter().enumerate() {
        let (queue_copy, sender, waits) = (queue.clone(), sender.clone(), waits.clone());
        threads.push(thread::spawn(move || {
            let mut events = Vec::new();
            let guard = queue_copy
                .acquire(&request(name, Target::Build), true, |event| {
                    if matches!(event, QueueEvent::Started(_)) {
                        waits.send(()).unwrap();
                    }
                    events.push(event);
                })
                .unwrap();
            sender.send(name).unwrap();
            assert!(guard.waited_ms > 0);
            drop(guard);
            events
        }));
        wait_until(&queue, "the next waiter", |s| {
            s.compute.waiting.len() == index + 1
        });
        // Its ticket comes first; only this shows that it has seen who is ahead.
        waiting.recv_timeout(DEADLINE).unwrap();
    }

    let snapshot = queue.snapshot();
    let holder = snapshot.compute.holder.unwrap();
    assert_eq!(holder.project, "first");
    assert_eq!(holder.target, Target::Test);
    assert_eq!(holder.pid, std::process::id());
    assert_eq!(holder.expected_ms, Some(1234));
    let names: Vec<_> = snapshot
        .compute
        .waiting
        .iter()
        .map(|entry| entry.project.as_str())
        .collect();
    assert_eq!(names, ["a", "b", "c"]);

    drop(first);
    let events: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(receiver.try_iter().collect::<Vec<_>>(), ["a", "b", "c"]);
    for (index, events) in events.iter().enumerate() {
        let QueueEvent::Started(status) = &events[0] else {
            panic!("expected the start of a wait, got {events:?}");
        };
        assert_eq!(status.ahead, index + 1);
        assert_eq!(status.holder.as_ref().unwrap().project, "first");
        let mut last = status.ahead;
        for event in &events[1..] {
            let QueueEvent::Moved(status) = event else {
                panic!("expected only position changes, got {event:?}");
            };
            assert!(status.ahead < last);
            last = status.ahead;
        }
    }
    assert_eq!(queue.snapshot(), Snapshot::default());
}

#[test]
fn a_long_wait_reports_again() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path()).with_reminder(Duration::ZERO);
    let mut first = Some(take(&queue, "first", Target::Test));
    let mut reminders = 0;
    queue
        .acquire(&request("second", Target::Test), true, |event| {
            if matches!(event, QueueEvent::StillWaiting(_)) {
                reminders += 1;
                first = None;
            }
        })
        .unwrap();
    assert!(reminders >= 1);
}

#[test]
fn compute_and_live_run_together() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let compute = take(&queue, "one", Target::Test);
    let live = take(&queue, "two", Target::LiveCheck);
    assert!(compute.holds_lane() && live.holds_lane());
    let snapshot = queue.snapshot();
    assert_eq!(names(&snapshot.compute.holders), ["one"]);
    assert_eq!(names(&snapshot.live.holders), ["two"]);
    assert_eq!(snapshot.compute.holder.unwrap().project, "one");
    assert_eq!(snapshot.live.holder.unwrap().project, "two");
}

#[test]
fn two_live_runs_take_turns() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let first = take(&queue, "one", Target::LiveCheck);
    let (waits, waiting) = mpsc::channel();
    let waiter = {
        let queue = queue.clone();
        thread::spawn(move || {
            let guard = queue
                .acquire(&request("two", Target::LiveCheck), true, |event| {
                    waits.send(event).unwrap();
                })
                .unwrap();
            (Instant::now(), guard.waited_ms)
        })
    };
    let event = waiting.recv_timeout(DEADLINE).unwrap();
    let QueueEvent::Started(status) = &event else {
        panic!("expected the start of a wait, got {event:?}");
    };
    assert_eq!(status.reason, None);
    assert_eq!(queue.snapshot().live.waiting.len(), 1);
    let released = Instant::now();
    drop(first);
    let (taken, waited_ms) = waiter.join().unwrap();
    assert!(taken >= released);
    assert!(waited_ms > 0);
}

#[test]
fn a_killed_holder_frees_the_lane() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let child = Killed(helper("acquire", dir.path()).spawn().unwrap());
    wait_until(&queue, "the helper", |s| s.compute.holder.is_some());
    assert_busy(&queue, Target::Test);
    drop(child);

    let guard = queue
        .acquire(&request("next", Target::Test), true, |_| {})
        .unwrap();
    assert!(guard.holds_lane());
    assert_eq!(queue.snapshot().compute.holder.unwrap().project, "next");
}

#[test]
fn a_killed_waiter_is_skipped_and_removed() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let first = take(&queue, "first", Target::Test);
    let child = Killed(helper("acquire", dir.path()).spawn().unwrap());
    wait_until(&queue, "the helper", |s| s.compute.waiting.len() == 1);
    drop(child);
    wait_until(&queue, "the helper's end", |s| s.compute.waiting.is_empty());
    let tickets = || {
        std::fs::read_dir(dir.path().join("compute"))
            .unwrap()
            .count()
    };
    assert!(tickets() > 0, "the dead process leaves its ticket behind");

    drop(first);
    let next = queue
        .acquire(&request("next", Target::Test), true, |_| {})
        .unwrap();
    assert!(next.holds_lane());
    assert_eq!(tickets(), 0);
}

#[test]
fn inside_a_compute_run_nothing_waits() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let outer = take(&queue, "outer", Target::Test);
    let _live = take(&queue, "other", Target::LiveCheck);
    let token = outer.child_token().unwrap();
    assert_eq!(outer.token(), Some(token.as_str()));

    let nested = queue.clone().with_token(&token);
    for target in [Target::TestChanged, Target::LiveCheck] {
        let inner = take(&nested, "outer", target);
        assert!(!inner.holds_lane());
        assert_eq!(inner.child_token().as_deref(), Some(token.as_str()));
    }
    // The nested guards are gone; the outer run still holds its lane.
    assert_busy(&queue, Target::Test);
}

#[test]
fn inside_a_live_run_only_compute_waits() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let live = take(&queue, "outer", Target::LiveCheck);
    let live_token = live.child_token().unwrap();
    let nested = queue.clone().with_token(&live_token);
    assert!(!take(&nested, "outer", Target::LiveCheck).holds_lane());

    let other = take(&queue, "other", Target::Build);
    assert_busy(&nested, Target::Test);
    drop(other);

    let compute = take(&nested, "outer", Target::Test);
    assert!(compute.holds_lane());
    let both = compute.child_token().unwrap();
    let own = compute.token().unwrap();
    assert_eq!(both.split(',').collect::<Vec<_>>(), [&live_token, own]);

    let innermost = queue.clone().with_token(&both);
    assert!(!take(&innermost, "outer", Target::Test).holds_lane());
    assert!(!take(&innermost, "outer", Target::LiveCheck).holds_lane());
}

#[test]
fn a_stale_or_unknown_token_is_ignored() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let ended = take(&queue, "ended", Target::Test);
    let stale = ended.child_token().unwrap();
    drop(ended);

    let running = take(&queue, "running", Target::Test);
    assert_ne!(running.token(), Some(stale.as_str()));
    let late = queue.clone().with_token(&format!("{stale},unknown"));
    assert_busy(&late, Target::Test);
    drop(running);

    let guard = take(&late, "late", Target::Test);
    assert!(guard.holds_lane());
    assert_eq!(guard.child_token().as_deref(), guard.token());
}

#[test]
fn no_wait_names_the_holder_and_leaves_no_ticket() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let _first = take(&queue, "Zephium", Target::Build);
    let message = assert_busy(&queue, Target::Test).to_string();
    assert!(message.contains("Zephium"), "{message}");
    assert!(message.contains("build"), "{message}");
    assert!(queue.snapshot().compute.waiting.is_empty());
}

#[test]
fn an_unusable_folder_warns_once_and_runs() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("file");
    std::fs::write(&file, b"not a folder").unwrap();
    let queue = Queue::at(file.join("queue"));
    for wait in [true, false] {
        let mut events = Vec::new();
        let guard = queue
            .acquire(&request("any", Target::Test), wait, |e| events.push(e))
            .unwrap();
        assert!(!guard.holds_lane());
        assert_eq!(guard.child_token(), None);
        assert!(
            matches!(events.as_slice(), [QueueEvent::Unavailable(_)]),
            "{events:?}"
        );
    }
    assert_eq!(queue.snapshot(), Snapshot::default());
}

#[test]
fn a_snapshot_creates_nothing() {
    let dir = TempDir::new().unwrap();
    let missing = dir.path().join("queue");
    assert_eq!(Queue::at(&missing).snapshot(), Snapshot::default());
    assert!(!missing.exists());
}

#[cfg(windows)]
#[test]
fn children_inherit_the_lower_priority() {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
    };

    let dir = TempDir::new().unwrap();
    let report = dir.path().join("class");
    for (start, expected) in [
        (NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS),
        (IDLE_PRIORITY_CLASS, IDLE_PRIORITY_CLASS),
    ] {
        let status = helper("lower", &report)
            .creation_flags(start)
            .status()
            .unwrap();
        assert!(status.success());
        let class = std::fs::read_to_string(&report).unwrap();
        assert_eq!(class, expected.to_string());
    }
}
