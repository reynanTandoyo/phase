//! A waiting run estimates its own length and tells the queue (T-511).

#![allow(clippy::duplicate_mod)]

#[path = "support/queue.rs"]
mod queue_support;
#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cli::TestChangedArgs;
use phase::cmd::run::TEST_ALL_VAR;
use phase::queue::{Queue, QueueEvent, RunEstimate, Target};
use queue_support::{DEADLINE, Killed, request, take, wait_until};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;
use support2::{PY_A, PY_B, PyProject};
use support3::{install_fake_prereqs, path_with_prefix};
use tempfile::TempDir;

/// The time that [`request`] expects.
const LAST_RUN_MS: Option<u64> = Some(1234);

/// The expected time in the ticket of the first waiter.
fn expected_in_line(queue: &Queue) -> Option<u64> {
    queue.snapshot().compute.waiting.first()?.expected_ms
}

#[test]
fn the_ticket_gets_the_estimate_while_the_run_waits() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let first = take(&queue, "first", Target::Test);
    let has_reported = Arc::new(AtomicBool::new(false));

    let (own, reported) = (queue.clone(), Arc::clone(&has_reported));
    let waiter = thread::spawn(move || {
        let seen = Arc::clone(&reported);
        let estimate: RunEstimate = Box::new(move || {
            assert!(seen.load(Ordering::SeqCst), "before the wait was reported");
            Some(90_000)
        });
        let on_event = |event| {
            if matches!(event, QueueEvent::Started(_)) {
                reported.store(true, Ordering::SeqCst);
            }
        };
        let own_request = request("second", Target::Test);
        own.acquire_with_estimate(&own_request, true, on_event, Some(estimate))
            .unwrap()
            .holds_lane()
    });
    wait_until(&queue, "the estimate", |snapshot| {
        let waiting = snapshot.compute.waiting.first();
        waiting.is_some_and(|entry| entry.expected_ms == Some(90_000))
    });
    drop(first);
    assert!(waiter.join().unwrap());
}

#[test]
fn a_slow_estimate_does_not_delay_the_start() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let first = take(&queue, "first", Target::Test);
    let (begins, begun) = mpsc::channel();
    let (finish, finished) = mpsc::channel::<()>();

    let own = queue.clone();
    let waiter = thread::spawn(move || {
        let estimate: RunEstimate = Box::new(move || {
            begins.send(()).unwrap();
            // Ends only when the test drops the other side.
            let _ = finished.recv();
            Some(90_000)
        });
        let own_request = request("second", Target::Test);
        own.acquire_with_estimate(&own_request, true, |_| {}, Some(estimate))
            .unwrap()
    });
    begun.recv_timeout(DEADLINE).unwrap();
    assert_eq!(expected_in_line(&queue), LAST_RUN_MS);
    drop(first);
    wait_until(&queue, "the start of the second run", |snapshot| {
        let holder = snapshot.compute.holder.as_ref();
        holder.is_some_and(|entry| entry.project == "second")
    });
    let guard = waiter.join().unwrap();
    assert!(guard.holds_lane());
    drop(finish);
}

#[test]
fn an_estimate_that_fails_changes_nothing() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path()).with_reminder(Duration::ZERO);
    let mut first = Some(take(&queue, "first", Target::Test));
    let (answers, answered) = mpsc::channel();
    let estimate: RunEstimate = Box::new(move || {
        answers.send(()).unwrap();
        None
    });
    let mut rounds_after = 0;
    let on_event = |_| {
        if rounds_after > 0 || answered.try_recv().is_ok() {
            rounds_after += 1;
        }
        // The first round after the answer has written what it got.
        if rounds_after == 3 {
            assert_eq!(expected_in_line(&queue), LAST_RUN_MS);
            first = None;
        }
    };
    let own_request = request("second", Target::Test);
    let guard = queue
        .acquire_with_estimate(&own_request, true, on_event, Some(estimate))
        .unwrap();
    assert!(guard.holds_lane());
    assert!(rounds_after >= 3);
}

#[test]
fn a_run_that_does_not_wait_estimates_nothing() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let estimate: RunEstimate = Box::new(|| panic!("nobody waits"));
    let own_request = request("only", Target::Test);
    let guard = queue
        .acquire_with_estimate(&own_request, true, |_| {}, Some(estimate))
        .unwrap();
    assert!(guard.holds_lane());
}

/// A project whose two units take two minutes each, one after the other.
fn four_minute_project() -> PyProject {
    let toml =
        "live_check_cmd = \"true\"\ntest_cmd = \"phase test-changed\"\n\n[test_select]\njobs = 1\n";
    let project = PyProject::new(&[], Some(toml));
    let all = TestChangedArgs {
        all: true,
        ..TestChangedArgs::default()
    };
    // The store keeps times only for units that ran before.
    let tracer = project.tracer(&[], Duration::ZERO);
    project.run(&all, &tracer.factory()).expect("run");
    let mut store = project.store();
    for unit in [PY_A, PY_B] {
        for _ in 0..5 {
            store.record_seconds(unit, 120.0);
        }
    }
    store.save().expect("save store");
    project
}

#[test]
fn a_dry_run_reports_the_expected_time() {
    let project = four_minute_project();
    let tracer = project.tracer(&[], Duration::ZERO);
    let dry_run = |all| {
        let args = TestChangedArgs {
            all,
            dry_run: true,
            ..TestChangedArgs::default()
        };
        project.run(&args, &tracer.factory()).expect("dry run").data
    };
    assert_eq!(dry_run(true)["expected_seconds"], 240.0);
    let nothing = dry_run(false);
    assert!(nothing["expected_seconds"].is_null(), "{nothing}");
}

#[test]
fn waiting_test_runs_show_their_own_estimate() {
    let project = four_minute_project();
    let accepted = phase::accepted::accepted_path(&project.repo);
    std::fs::create_dir_all(accepted.parent().unwrap()).unwrap();
    std::fs::copy(project.root().join("phase.toml"), accepted).unwrap();

    let tools = TempDir::new().unwrap();
    install_fake_prereqs(tools.path());

    for args in [&["test-changed", "--all"][..], &["run", "test", "--all"]] {
        let dir = TempDir::new().unwrap();
        let queue = Queue::at(dir.path());
        let _first = take(&queue, "first", Target::Test);
        let _waiter = Killed(
            Command::new(env!("CARGO_BIN_EXE_phase"))
                .arg("--dir")
                .arg(project.root())
                .args(args)
                .env("PATH", path_with_prefix(tools.path()))
                .env("PHASE_QUEUE_DIR", dir.path())
                .env_remove("PHASE_QUEUE_TOKEN")
                .env_remove(TEST_ALL_VAR)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        wait_until(&queue, &format!("the estimate of {args:?}"), |snapshot| {
            let waiting = snapshot.compute.waiting.first();
            waiting.is_some_and(|entry| entry.expected_ms == Some(240_000))
        });
    }
}
