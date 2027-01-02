//! The watch that names a test that runs far longer than usual (T-509).

use phase::queue::SlowTest;
use phase::select::watch::{Limits, Watch, is_slow, warning};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Only a test that hangs gets here: generous, because the PC may be busy.
const DEADLINE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3600);

#[derive(Debug, PartialEq)]
enum Event {
    Warning(String),
    Slow(Vec<SlowTest>),
}

/// A watch that calls a test slow after `limit` and sends what it does.
fn watch(limit: Duration, tick: Duration) -> (Watch, Receiver<Event>) {
    let limits = Limits {
        at_least: limit,
        unknown: limit,
        tick,
        ..Limits::default()
    };
    let (sender, receiver) = mpsc::channel();
    let warnings = sender.clone();
    let watch = Watch::start(
        limits,
        move |line| drop(warnings.send(Event::Warning(line.to_string()))),
        move |slow| drop(sender.send(Event::Slow(slow.to_vec()))),
    );
    (watch, receiver)
}

fn next_warning(events: &Receiver<Event>) -> String {
    match events.recv_timeout(DEADLINE).expect("a warning") {
        Event::Warning(line) => line,
        other => panic!("not a warning: {other:?}"),
    }
}

fn next_slow(events: &Receiver<Event>) -> Vec<SlowTest> {
    match events.recv_timeout(DEADLINE).expect("a report") {
        Event::Slow(slow) => slow,
        other => panic!("not a report: {other:?}"),
    }
}

#[test]
fn slow_is_three_times_the_usual_time_and_two_minutes() {
    let secs = Duration::from_secs;
    assert!(!is_slow(secs(119), Some(3.0)));
    assert!(is_slow(secs(120), Some(3.0)));
    assert!(!is_slow(secs(300), Some(100.0)));
    assert!(is_slow(secs(301), Some(100.0)));
    assert!(!is_slow(secs(299), None));
    assert!(is_slow(secs(300), None));
}

#[test]
fn the_warning_names_the_test_and_both_times() {
    let four_minutes = Duration::from_secs(240);
    assert_eq!(
        warning("rust:demo:test:a", four_minutes, Some(3.0)),
        "warning: rust:demo:test:a has run for 4 min, usually 3 s. \
         It may hang; phase does not stop it."
    );
    assert!(warning("a", four_minutes, Some(0.2)).contains("4 min, usually under 1 s."));
    assert!(warning("a", four_minutes, None).contains("4 min, its usual time is not known."));
}

#[test]
fn a_slow_test_is_named_again_after_each_doubling_until_it_ends() {
    let limit = Duration::from_millis(20);
    let (watch, events) = watch(limit, Duration::from_millis(1));
    // Usually an hour, so this one is never slow.
    let normal = watch.running("normal", Some(3600.0));
    let start = Instant::now();
    let slow = watch.running("slow", Some(0.001));

    assert!(next_warning(&events).contains("slow has run for"));
    assert!(start.elapsed() >= limit);
    let listed = next_slow(&events);
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].name, "slow");
    assert_eq!(listed[0].usual_seconds, Some(0.001));

    assert!(next_warning(&events).contains("slow has run for"));
    assert!(start.elapsed() >= limit * 2);
    assert_eq!(next_slow(&events), listed);

    drop(slow);
    // A busy PC may have let it double once more before it ended.
    let mut last = events.recv_timeout(DEADLINE).expect("the end");
    while last != Event::Slow(Vec::new()) {
        last = events.recv_timeout(DEADLINE).expect("the end");
    }
    drop(normal);
    drop(watch);
    assert_eq!(
        events.recv_timeout(DEADLINE),
        Err(RecvTimeoutError::Disconnected)
    );
}

#[test]
fn a_normal_test_gives_no_warning_and_the_thread_ends_at_once() {
    let (watch, events) = watch(HOUR, HOUR);
    drop(watch.running("known", Some(1.0)));
    drop(watch.running("unknown", None));
    let start = Instant::now();
    drop(watch);
    assert!(start.elapsed() < DEADLINE, "the thread slept on");
    // The sender is gone, so the thread is too, and it never sent anything.
    assert_eq!(
        events.recv_timeout(DEADLINE),
        Err(RecvTimeoutError::Disconnected)
    );
}
