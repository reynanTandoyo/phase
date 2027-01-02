//! `phase test-changed` estimates its time from the recorded times of the units
//! (T-508).

#![allow(clippy::duplicate_mod)]

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;

use phase::cli::TestChangedArgs;
use phase::cmd::Report;
use std::collections::BTreeSet;
use std::time::Duration;
use support1::*;
use support2::*;

const ONE_JOB: &str = "live_check_cmd = \"true\"\n\n[test_select]\njobs = 1\n";

fn run_all(project: &PyProject, tracer: &FakeTracer) -> Report {
    let args = TestChangedArgs {
        all: true,
        ..TestChangedArgs::default()
    };
    project.run(&args, &tracer.factory()).expect("run")
}

/// Makes two minutes the usual time of both units.
fn usually_two_minutes(project: &PyProject) {
    let mut store = project.store();
    for unit in [PY_A, PY_B] {
        for _ in 0..5 {
            store.record_seconds(unit, 120.0);
        }
    }
    store.save().expect("save store");
}

#[test]
fn the_second_run_has_an_estimate_and_records_how_good_it_was() {
    let project = PyProject::new(&[], Some(ONE_JOB));
    let tracer = project.tracer(&[], Duration::ZERO);

    let first = run_all(&project, &tracer);
    assert!(first.data["expected_seconds"].is_null(), "{}", first.data);
    assert!(first.data["seconds"].is_number(), "{}", first.data);
    assert!(!first.human.contains("Expected about"), "{}", first.human);
    assert!(project.store().run_times().is_empty());

    usually_two_minutes(&project);
    let second = run_all(&project, &tracer);
    assert_eq!(second.data["expected_seconds"], 240.0);
    assert!(
        second.human.contains("Expected about 4 min, took "),
        "{}",
        second.human
    );
    let store = project.store();
    let [times] = store.run_times() else {
        panic!("not one run: {:?}", store.run_times());
    };
    assert_eq!(times.raw_seconds, 240.0);
    assert!(times.actual_seconds > 0.0 && times.actual_seconds < 240.0);
}

#[test]
fn a_run_with_a_unit_that_did_not_start_is_not_recorded() {
    let project = PyProject::new(&[], Some(ONE_JOB));
    // The store keeps times only for units that ran before.
    run_all(&project, &project.tracer(&[], Duration::ZERO));
    usually_two_minutes(&project);
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        not_startable: BTreeSet::from(["tests/test_a.py".to_string()]),
        ..FakeState::default()
    });

    let report = run_all(&project, &tracer);
    assert!(!results_passed(&report, PY_A));
    assert_eq!(report.data["expected_seconds"], 240.0);
    assert!(project.store().run_times().is_empty());
}
