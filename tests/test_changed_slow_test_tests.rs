//! `phase test-changed` names a test that runs far longer than usual (T-509).

#![allow(clippy::duplicate_mod)]

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;

use phase::cli::TestChangedArgs;
use phase::cmd::Report;
use phase::cmd::test_changed::run_with_limits;
use phase::runner::run_shell;
use phase::select::watch::Limits;
use std::time::Duration;
use support1::*;
use support2::*;

/// Runs both units, each for `delay`, and calls one slow after `limit`.
fn run_all(project: &PyProject, delay: Duration, limit: Duration) -> Report {
    let args = TestChangedArgs {
        all: true,
        ..TestChangedArgs::default()
    };
    let limits = Limits {
        at_least: limit,
        unknown: limit,
        tick: Duration::from_millis(1),
        ..Limits::default()
    };
    let tracer = project.tracer(&[], delay);
    run_with_limits(&args, &project.ctx(), &tracer.factory(), &run_shell, limits).expect("run")
}

fn project(jobs: usize) -> PyProject {
    let toml = format!("live_check_cmd = \"true\"\n\n[test_select]\njobs = {jobs}\n");
    PyProject::new(&[], Some(&toml))
}

/// The warnings about slow tests that name `unit`.
fn slow_warnings(report: &Report, unit: &str) -> Vec<String> {
    let start = format!("warning: {unit} has run for ");
    report.data["warnings"]
        .as_array()
        .expect("warnings")
        .iter()
        .filter_map(|line| line.as_str())
        .filter(|line| line.starts_with(&start))
        .map(ToString::to_string)
        .collect()
}

#[test]
fn a_slow_test_is_named_beside_others_and_alone_and_still_passes() {
    for jobs in [2, 1] {
        let project = project(jobs);
        let report = run_all(
            &project,
            Duration::from_millis(400),
            Duration::from_millis(10),
        );
        for unit in [PY_A, PY_B] {
            let lines = slow_warnings(&report, unit);
            assert!(!lines.is_empty(), "jobs {jobs}: {}", report.data);
            assert!(lines[0].contains("its usual time is not known"));
            assert!(results_passed(&report, unit));
        }
    }
}

#[test]
fn a_slow_test_with_a_known_time_is_compared_with_it() {
    let project = project(1);
    run_all(&project, Duration::ZERO, Duration::from_secs(3600));
    let mut store = project.store();
    for _ in 0..5 {
        store.record_seconds(PY_A, 0.01);
        store.record_seconds(PY_B, 3600.0);
    }
    store.save().expect("save store");

    let report = run_all(
        &project,
        Duration::from_millis(400),
        Duration::from_millis(10),
    );
    let lines = slow_warnings(&report, PY_A);
    assert!(!lines.is_empty(), "{}", report.data);
    assert!(lines[0].contains("usually under 1 s"), "{}", lines[0]);
    assert!(slow_warnings(&report, PY_B).is_empty(), "{}", report.data);
}

#[test]
fn a_normal_test_gives_no_warning() {
    let project = project(2);
    let report = run_all(&project, Duration::ZERO, Duration::from_secs(3600));
    assert!(slow_warnings(&report, PY_A).is_empty(), "{}", report.data);
    assert!(slow_warnings(&report, PY_B).is_empty(), "{}", report.data);
}
