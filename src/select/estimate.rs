//! How long a run of selected test units will take (T-508).
//!
//! Pure functions over the recorded time of each unit
//! ([`PassStore::usual_seconds`](super::store::PassStore::usual_seconds)) and
//! over how the last runs compared to their estimate ([`RunTimes`]).

use super::store::RunTimes;

/// How many of the last runs correct an estimate.
const RUNS_USED: usize = 5;

/// The limits of the correction factor.
const MIN_FACTOR: f64 = 0.5;
const MAX_FACTOR: f64 = 3.0;

/// An estimate below this many seconds is not worth a line.
const MIN_SHOWN_SECONDS: f64 = 30.0;

/// The expected time of a run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Estimate {
    /// The expected time of the whole run with its preparation, corrected by
    /// the last runs.
    pub seconds: f64,
    /// The time of the tests alone, computed from the times of the units.
    pub raw_seconds: f64,
}

/// Estimates a run of the `parallel` units on `workers` workers, followed by
/// the `serial` units one at a time. Each unit is given by its usual seconds; an
/// unknown time counts as the median of the known ones. `history` holds the last
/// runs, newest last. `None` without units, or when less than half of them have
/// a known time.
pub fn estimate(
    parallel: &[Option<f64>],
    serial: &[Option<f64>],
    workers: usize,
    history: &[RunTimes],
) -> Option<Estimate> {
    let known: Vec<f64> = parallel.iter().chain(serial).copied().flatten().collect();
    if known.len() * 2 < parallel.len() + serial.len() {
        return None;
    }
    let usual = median(known)?;

    // When each worker is free. More workers than units change nothing.
    let mut free_at = vec![0.0_f64; workers.clamp(1, parallel.len().max(1))];
    for time in parallel {
        if let Some(first) = free_at.iter_mut().min_by(|a, b| a.total_cmp(b)) {
            *first += time.unwrap_or(usual);
        }
    }
    let parallel_seconds = free_at.into_iter().fold(0.0, f64::max);
    let serial_seconds: f64 = serial.iter().map(|time| time.unwrap_or(usual)).sum();
    let raw_seconds = parallel_seconds + serial_seconds;
    Some(Estimate {
        seconds: raw_seconds * factor(history) + preparation(history),
        raw_seconds,
    })
}

/// The expected seconds before the first test starts: the median of the last
/// runs, 0 without one.
pub fn preparation(history: &[RunTimes]) -> f64 {
    median(last_runs(history).map(|run| run.prepare_seconds).collect()).unwrap_or(0.0)
}

/// How much longer than their raw estimate the last runs took.
fn factor(history: &[RunTimes]) -> f64 {
    let ratios = last_runs(history)
        .filter(|run| run.raw_seconds > 0.0)
        .map(|run| run.actual_seconds / run.raw_seconds)
        .collect();
    median(ratios).map_or(1.0, |ratio| ratio.clamp(MIN_FACTOR, MAX_FACTOR))
}

fn last_runs(history: &[RunTimes]) -> impl Iterator<Item = &RunTimes> {
    history.iter().rev().take(RUNS_USED)
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let upper = *values.get(values.len() / 2)?;
    if values.len().is_multiple_of(2) {
        let lower = *values.get(values.len() / 2 - 1)?;
        Some(f64::midpoint(lower, upper))
    } else {
        Some(upper)
    }
}

/// The line before a run of `tests` units: `About 9 min for 339 tests.` `None`
/// for a run that is too short for it.
pub fn start_line(seconds: f64, tests: usize) -> Option<String> {
    let noun = if tests == 1 { "test" } else { "tests" };
    (seconds >= MIN_SHOWN_SECONDS).then(|| format!("About {} for {tests} {noun}.", spoken(seconds)))
}

/// The line after a run that had a [`start_line`]: `Expected about 9 min, took
/// 10 min.`
pub fn end_line(expected_seconds: f64, seconds: f64) -> Option<String> {
    (expected_seconds >= MIN_SHOWN_SECONDS).then(|| {
        format!(
            "Expected about {}, took {}.",
            spoken(expected_seconds),
            spoken(seconds)
        )
    })
}

/// `45 s`, or whole minutes from one minute on: `9 min`.
fn spoken(seconds: f64) -> String {
    let whole = seconds.round();
    if whole < 60.0 {
        format!("{whole:.0} s")
    } else {
        format!("{:.0} min", (seconds / 60.0).round())
    }
}
