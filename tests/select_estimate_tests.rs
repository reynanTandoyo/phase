//! The estimate of a test run from the times of its units (T-508).

use phase::select::estimate::{end_line, estimate, preparation, start_line};
use phase::select::store::RunTimes;

fn known(times: &[f64]) -> Vec<Option<f64>> {
    times.iter().copied().map(Some).collect()
}

fn run(raw_seconds: f64, actual_seconds: f64, prepare_seconds: f64) -> RunTimes {
    RunTimes {
        raw_seconds,
        actual_seconds,
        prepare_seconds,
    }
}

fn raw(parallel: &[Option<f64>], serial: &[Option<f64>], workers: usize) -> f64 {
    let estimate = estimate(parallel, serial, workers, &[]).expect("an estimate");
    assert_eq!(
        estimate.seconds, estimate.raw_seconds,
        "nothing to correct without history"
    );
    estimate.raw_seconds
}

/// The corrected estimate of one unit of 100 seconds.
fn corrected(history: &[RunTimes]) -> f64 {
    let estimate = estimate(&known(&[100.0]), &[], 1, history).expect("an estimate");
    assert_eq!(estimate.raw_seconds, 100.0);
    estimate.seconds
}

#[test]
fn one_worker_runs_everything_in_a_row() {
    assert_eq!(raw(&known(&[10.0, 20.0, 30.0]), &known(&[5.0]), 1), 65.0);
    assert_eq!(raw(&known(&[10.0, 20.0]), &[], 0), 30.0);
}

#[test]
fn each_unit_goes_to_the_worker_that_is_free_first() {
    // Worker 1: 10 + 30, worker 2: 20 + 5.
    assert_eq!(raw(&known(&[10.0, 20.0, 30.0, 5.0]), &[], 2), 40.0);
}

#[test]
fn more_workers_than_units_take_as_long_as_the_longest_unit() {
    let units = known(&[10.0, 20.0]);
    assert_eq!(raw(&units, &known(&[1.0, 2.0]), usize::MAX), 23.0);
}

#[test]
fn one_long_unit_decides_the_time() {
    let units = known(&[1.0, 1.0, 1.0, 1.0, 300.0]);
    assert_eq!(raw(&units, &[], 4), 301.0);
}

#[test]
fn an_unknown_time_counts_as_the_median_of_the_known_ones() {
    let units = [Some(10.0), Some(20.0), Some(90.0), None];
    assert_eq!(raw(&units, &[None], 1), 160.0);
    assert_eq!(raw(&[Some(10.0), Some(20.0)], &[None], 1), 45.0);
}

#[test]
fn there_is_no_estimate_when_less_than_half_is_known() {
    assert_eq!(estimate(&[Some(1.0), None], &[None], 1, &[]), None);
    assert!(estimate(&[Some(1.0), None], &[], 1, &[]).is_some());
    assert_eq!(estimate(&[None], &[], 1, &[]), None);
    assert_eq!(estimate(&[], &[], 1, &[]), None);
}

#[test]
fn the_last_runs_correct_the_estimate() {
    let history = [
        run(10.0, 20.0, 7.0),
        run(10.0, 12.0, 1.0),
        run(10.0, 15.0, 30.0),
    ];
    assert_eq!(corrected(&history), 157.0);
    assert_eq!(preparation(&history), 7.0);
    assert_eq!(preparation(&[]), 0.0);
}

#[test]
fn only_the_last_five_runs_count() {
    let mut history = vec![run(10.0, 30.0, 50.0); 6];
    history.extend([run(10.0, 20.0, 4.0); 5]);
    assert_eq!(corrected(&history), 204.0);
}

#[test]
fn the_correction_has_limits() {
    assert_eq!(corrected(&[run(1.0, 100.0, 0.0)]), 300.0);
    assert_eq!(corrected(&[run(100.0, 1.0, 0.0)]), 50.0);
}

#[test]
fn the_lines_speak_in_seconds_and_whole_minutes() {
    let start = |seconds, tests| start_line(seconds, tests).unwrap_or_default();
    assert_eq!(start(560.0, 339), "About 9 min for 339 tests.");
    assert_eq!(start(45.2, 1), "About 45 s for 1 test.");
    assert_eq!(start(59.7, 2), "About 1 min for 2 tests.");
    assert_eq!(start_line(29.9, 2), None);
    assert_eq!(
        end_line(540.0, 600.0).as_deref(),
        Some("Expected about 9 min, took 10 min.")
    );
    assert_eq!(end_line(5.0, 600.0), None);
}
