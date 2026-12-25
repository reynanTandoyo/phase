//! Time per phase of each delivery cycle, computed from the journal (DEC-066).
//!
//! Every `start` and every phase transition is journaled with its time and its
//! to-phase, so the duration of CODE, TEST, BUILD and LIVE_TEST follows from
//! the journal alone, past cycles included. This module holds the rules in one
//! place for `phase status`, the DONE report, `phase finish` and
//! `phase log --cycles`.
//!
//! The functions here are pure: they never fail. Entries that cannot be read
//! (no first `start`, unreadable time, unknown to-phase, unknown action) are
//! skipped.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

use crate::state::{JournalEntry, PhaseKind};

/// The time one cycle spent in each phase, with its run counts.
///
/// Times are RFC 3339 UTC strings, like every other time in the journal.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CycleTimes {
    /// The cycle id from the `start` entry, when the entry carries one.
    pub cycle_id: Option<String>,
    /// When the cycle started (the `start` entry's time).
    pub started_at: String,
    /// When the cycle reached DONE, was turned off or was replaced by a new
    /// `start`; `None` while it still runs.
    pub ended_at: Option<String>,
    /// The phase the cycle is in while it still runs; `None` once it ended.
    pub current: Option<PhaseKind>,
    /// Seconds spent in CODE.
    pub code_seconds: f64,
    /// Seconds spent in TEST.
    pub test_seconds: f64,
    /// Seconds spent in BUILD.
    pub build_seconds: f64,
    /// Seconds spent in LIVE_TEST.
    pub live_test_seconds: f64,
    /// The sum of the four phase times (leaves out queue waiting).
    pub total_seconds: f64,
    /// Seconds spent waiting in the machine-wide queue across the cycle.
    pub waited_seconds: f64,
    /// Number of `run_test` entries inside the cycle.
    pub test_runs: u32,
    /// Number of `run_build` and `build_bounce` entries inside the cycle.
    pub build_runs: u32,
    /// Number of `run_live_check` entries inside the cycle.
    pub live_check_runs: u32,
}

impl CycleTimes {
    /// Seconds spent in `phase`; 0 for OFF and DONE, which are never counted.
    pub fn seconds_in(&self, phase: PhaseKind) -> f64 {
        match phase {
            PhaseKind::Code => self.code_seconds,
            PhaseKind::Test => self.test_seconds,
            PhaseKind::Build => self.build_seconds,
            PhaseKind::LiveTest => self.live_test_seconds,
            PhaseKind::Off | PhaseKind::Done => 0.0,
        }
    }
}

/// A cycle that has started and not yet ended.
struct Open {
    times: CycleTimes,
    phase: PhaseKind,
    since: DateTime<Utc>,
    waited_code: f64,
    waited_test: f64,
    waited_build: f64,
    waited_live_test: f64,
}

impl Open {
    fn new(cycle_id: Option<String>, at: DateTime<Utc>) -> Self {
        Self {
            times: CycleTimes {
                cycle_id,
                started_at: at.to_rfc3339(),
                ended_at: None,
                current: None,
                code_seconds: 0.0,
                test_seconds: 0.0,
                build_seconds: 0.0,
                live_test_seconds: 0.0,
                total_seconds: 0.0,
                waited_seconds: 0.0,
                test_runs: 0,
                build_runs: 0,
                live_check_runs: 0,
            },
            phase: PhaseKind::Code,
            since: at,
            waited_code: 0.0,
            waited_test: 0.0,
            waited_build: 0.0,
            waited_live_test: 0.0,
        }
    }

    /// Adds the time from `since` up to `until` to the phase the cycle is in.
    /// A negative interval (clock change) counts as 0.
    fn account(&mut self, until: DateTime<Utc>) {
        let seconds = (until - self.since).num_milliseconds().max(0) as f64 / 1000.0;
        let slot = match self.phase {
            PhaseKind::Code => &mut self.times.code_seconds,
            PhaseKind::Test => &mut self.times.test_seconds,
            PhaseKind::Build => &mut self.times.build_seconds,
            PhaseKind::LiveTest => &mut self.times.live_test_seconds,
            PhaseKind::Off | PhaseKind::Done => return,
        };
        *slot += seconds;
        self.since = until;
    }

    /// Records `waited_ms` from a run, baseline or advance entry against the
    /// phase the cycle is currently in and adds it to `waited_seconds`.
    fn record_wait(&mut self, details: &Value) {
        let waited = waited_seconds(details);
        if waited <= 0.0 {
            return;
        }
        let slot = match self.phase {
            PhaseKind::Code => &mut self.waited_code,
            PhaseKind::Test => &mut self.waited_test,
            PhaseKind::Build => &mut self.waited_build,
            PhaseKind::LiveTest => &mut self.waited_live_test,
            PhaseKind::Off | PhaseKind::Done => return,
        };
        *slot += waited;
        self.times.waited_seconds += waited;
    }

    /// Ends the cycle at `at`.
    fn end(mut self, at: DateTime<Utc>) -> CycleTimes {
        self.account(at);
        self.times.ended_at = Some(at.to_rfc3339());
        self.finish()
    }

    /// Reports the cycle as still running, counted up to `now`.
    fn running(mut self, now: DateTime<Utc>) -> CycleTimes {
        self.account(now);
        self.times.current = Some(self.phase);
        self.finish()
    }

    fn finish(self) -> CycleTimes {
        let mut times = self.times;
        times.code_seconds = (times.code_seconds - self.waited_code).max(0.0);
        times.test_seconds = (times.test_seconds - self.waited_test).max(0.0);
        times.build_seconds = (times.build_seconds - self.waited_build).max(0.0);
        times.live_test_seconds = (times.live_test_seconds - self.waited_live_test).max(0.0);
        times.total_seconds =
            times.code_seconds + times.test_seconds + times.build_seconds + times.live_test_seconds;
        times
    }
}

/// Computes the time per phase of every cycle in `entries`, oldest cycle first.
///
/// A `start` opens a cycle in CODE. `advance`, `back` and `set` move it to
/// `details.to` and add the elapsed time to the phase it left, so returning to
/// a phase adds to that phase's total. Reaching DONE (or OFF, with `off`) ends
/// the cycle at that time; DONE and OFF themselves are not counted. A new
/// `start` while a cycle is still open ends the open one at that start. A
/// cycle that still runs counts its current phase until `now`.
pub fn cycle_times(entries: &[JournalEntry], now: DateTime<Utc>) -> Vec<CycleTimes> {
    let mut cycles = Vec::new();
    let mut open: Option<Open> = None;

    for entry in entries {
        let Some(at) = parse_time(&entry.at) else {
            continue;
        };
        match entry.action.as_str() {
            "start" => {
                if let Some(previous) = open.take() {
                    cycles.push(previous.end(at));
                }
                let cycle_id = entry
                    .details
                    .get("cycle_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                open = Some(Open::new(cycle_id, at));
            }
            "advance" | "back" | "set" | "off" => {
                let Some(to) = to_phase(&entry.details) else {
                    continue;
                };
                let Some(mut cycle) = open.take() else {
                    continue;
                };
                if entry.action == "advance" {
                    cycle.record_wait(&entry.details);
                }
                if matches!(to, PhaseKind::Done | PhaseKind::Off) {
                    cycles.push(cycle.end(at));
                } else {
                    cycle.account(at);
                    cycle.phase = to;
                    open = Some(cycle);
                }
            }
            "run_test" => {
                if let Some(cycle) = open.as_mut() {
                    cycle.record_wait(&entry.details);
                    cycle.times.test_runs = cycle.times.test_runs.saturating_add(1);
                }
            }
            "run_build" => {
                if let Some(cycle) = open.as_mut() {
                    cycle.record_wait(&entry.details);
                    cycle.times.build_runs = cycle.times.build_runs.saturating_add(1);
                }
            }
            "build_bounce" => {
                if let Some(mut cycle) = open.take() {
                    cycle.record_wait(&entry.details);
                    cycle.times.build_runs = cycle.times.build_runs.saturating_add(1);
                    cycle.account(at);
                    cycle.phase = PhaseKind::Code;
                    open = Some(cycle);
                }
            }
            "run_live_check" => {
                if let Some(cycle) = open.as_mut() {
                    cycle.record_wait(&entry.details);
                    cycle.times.live_check_runs = cycle.times.live_check_runs.saturating_add(1);
                }
            }
            "baseline_record" => {
                if let Some(cycle) = open.as_mut() {
                    cycle.record_wait(&entry.details);
                }
            }
            _ => {}
        }
    }

    if let Some(cycle) = open {
        cycles.push(cycle.running(now));
    }
    cycles
}

fn parse_time(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

fn to_phase(details: &Value) -> Option<PhaseKind> {
    serde_json::from_value(details.get("to")?.clone()).ok()
}

fn waited_seconds(details: &Value) -> f64 {
    match details.get("waited_ms").and_then(Value::as_f64) {
        Some(ms) if ms.is_finite() && ms > 0.0 => ms / 1000.0,
        _ => 0.0,
    }
}

/// Formats a duration for humans: `45s` under a minute, `10m40s` under an
/// hour, `1h02m` from an hour on. Fractions of a second are dropped; a
/// negative or non-finite value counts as 0.
pub fn format_duration(seconds: f64) -> String {
    let whole = if seconds.is_finite() && seconds > 0.0 {
        seconds.floor() as u64
    } else {
        0
    };
    if whole < 60 {
        format!("{whole}s")
    } else if whole < 3600 {
        format!("{}m{:02}s", whole / 60, whole % 60)
    } else {
        format!("{}h{:02}m", whole / 3600, (whole % 3600) / 60)
    }
}
