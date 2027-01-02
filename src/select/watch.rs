//! Names a test that runs far longer than usual (T-509).
//!
//! A test has no time limit, and phase never stops one. A [`Watch`] looks at the
//! running test commands on a thread of its own and warns about each that takes
//! much longer than usual, because it may hang.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use chrono::{SecondsFormat, Utc};

use crate::queue::SlowTest;

/// When a running test counts as slow, and how often the watch looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// Slow is more than this many times the usual time,
    pub factor: f64,
    /// and at least this long.
    pub at_least: Duration,
    /// The limit of a test whose usual time is not known.
    pub unknown: Duration,
    /// The time between two looks.
    pub tick: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            factor: 3.0,
            at_least: Duration::from_secs(120),
            unknown: Duration::from_secs(300),
            tick: Duration::from_secs(1),
        }
    }
}

impl Limits {
    /// True when a test that has run for `elapsed` and usually takes `usual`
    /// seconds is slow.
    pub fn is_slow(&self, elapsed: Duration, usual: Option<f64>) -> bool {
        match usual {
            Some(usual) => elapsed >= self.at_least && elapsed.as_secs_f64() > usual * self.factor,
            None => elapsed >= self.unknown,
        }
    }
}

/// [`Limits::is_slow`] with the limits of a real run.
pub fn is_slow(elapsed: Duration, usual: Option<f64>) -> bool {
    Limits::default().is_slow(elapsed, usual)
}

/// The warning about the test `name` that has run for `elapsed`.
pub fn warning(name: &str, elapsed: Duration, usual: Option<f64>) -> String {
    let usual = usual.map_or_else(
        || "its usual time is not known".to_string(),
        |usual| format!("usually {}", spoken(usual)),
    );
    format!(
        "warning: {name} has run for {}, {usual}. It may hang; phase does not stop it.",
        spoken(elapsed.as_secs_f64())
    )
}

/// `under 1 s`, `45 s`, or whole minutes from one minute on: `4 min`.
fn spoken(seconds: f64) -> String {
    let whole = seconds.round();
    if whole < 1.0 {
        "under 1 s".to_string()
    } else if whole < 60.0 {
        format!("{whole:.0} s")
    } else {
        format!("{:.0} min", (seconds / 60.0).round())
    }
}

/// Watches the running test commands until it is dropped.
pub struct Watch {
    shared: Arc<Shared>,
    /// `None` when the system gave no thread; then nothing is watched.
    thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

#[derive(Default)]
struct State {
    /// The running commands, in the order they started.
    running: BTreeMap<u64, Entry>,
    next_id: u64,
    /// A command that was slow has ended since the last report.
    slow_ended: bool,
    stop: bool,
}

struct Entry {
    name: String,
    usual: Option<f64>,
    start: Instant,
    /// The start as the queue shows it (RFC 3339, UTC).
    since: String,
    /// When the next warning is due; `None` until the command is slow.
    warn_again: Option<Duration>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    /// The warnings that are due now. Each puts off the next one of its command
    /// until the time has doubled.
    fn due(&mut self, limits: &Limits) -> Vec<String> {
        let mut lines = Vec::new();
        for entry in self.running.values_mut() {
            let elapsed = entry.start.elapsed();
            let is_due = match entry.warn_again {
                Some(next) => elapsed >= next,
                None => limits.is_slow(elapsed, entry.usual),
            };
            if is_due {
                entry.warn_again = Some(elapsed.saturating_mul(2));
                lines.push(warning(&entry.name, elapsed, entry.usual));
            }
        }
        lines
    }

    fn slow(&self) -> Vec<SlowTest> {
        self.running
            .values()
            .filter(|entry| entry.warn_again.is_some())
            .map(|entry| SlowTest {
                name: entry.name.clone(),
                since: entry.since.clone(),
                usual_seconds: entry.usual,
            })
            .collect()
    }
}

impl Watch {
    /// Starts the thread of the watch. It gives every warning to `warn` and then
    /// all commands that are slow now to `report`, also when one of them ended.
    pub fn start(
        limits: Limits,
        warn: impl Fn(&str) + Send + 'static,
        report: impl Fn(&[SlowTest]) + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let of_thread = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("slow-tests".to_string())
            .spawn(move || look(&of_thread, &limits, &warn, &report))
            .ok();
        Self { shared, thread }
    }

    /// Watches the command `name`, which usually takes `usual_seconds`, until
    /// the guard is dropped.
    pub fn running(&self, name: impl Into<String>, usual_seconds: Option<f64>) -> Running {
        let mut state = self.shared.lock();
        let id = state.next_id;
        state.next_id += 1;
        state.running.insert(
            id,
            Entry {
                name: name.into(),
                usual: usual_seconds,
                start: Instant::now(),
                since: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
                warn_again: None,
            },
        );
        Running {
            shared: Arc::clone(&self.shared),
            id,
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.wake.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A command that runs; dropping it ends its watch.
#[must_use = "the command is watched only while this lives"]
pub struct Running {
    shared: Arc<Shared>,
    id: u64,
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        let ended = state.running.remove(&self.id);
        if ended.is_some_and(|entry| entry.warn_again.is_some()) {
            state.slow_ended = true;
            self.shared.wake.notify_all();
        }
    }
}

/// The thread of a [`Watch`]. It calls `warn` and `report` without the lock, so
/// a slow disk never holds up a test.
fn look(shared: &Shared, limits: &Limits, warn: &impl Fn(&str), report: &impl Fn(&[SlowTest])) {
    let mut state = shared.lock();
    while !state.stop {
        let lines = state.due(limits);
        let has_ended = std::mem::take(&mut state.slow_ended);
        if lines.is_empty() && !has_ended {
            state = shared
                .wake
                .wait_timeout(state, limits.tick)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            continue;
        }
        let slow = state.slow();
        drop(state);
        for line in &lines {
            warn(line);
        }
        report(&slow);
        state = shared.lock();
    }
}
