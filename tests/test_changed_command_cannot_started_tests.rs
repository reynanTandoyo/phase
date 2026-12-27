//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cmd::Report;
use phase::error::PhaseError;
use phase::runner::{RunOptions, RunOutcome, start_failure};

use serde_json::json;
use std::collections::BTreeSet;
use std::time::Duration;
use support1::*;
use support2::*;
use support3::*;

const PY_D: &str = "python:tests/test_d.py";

const ONE_JOB: &str = "live_check_cmd = \"true\"\n\n[test_select]\njobs = 1\n";

const TWO_JOBS: &str = "live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\n";

/// The only warning that names `id`.
fn warning_about(report: &Report, id: &str) -> String {
    let warnings = report.data["warnings"].as_array().expect("warnings");
    let found: Vec<&str> = warnings
        .iter()
        .filter_map(|warning| warning.as_str())
        .filter(|warning| warning.contains(id))
        .collect();
    assert_eq!(found.len(), 1, "{warnings:?}");
    found[0].to_string()
}

fn without_result(report: &Report) -> Vec<&str> {
    report.data["units_without_result"]
        .as_array()
        .expect("units_without_result")
        .iter()
        .filter_map(|id| id.as_str())
        .collect()
}

/// The compiler of a call for one file reads the sources of earlier calls again
/// from its build cache. They are no inputs of that file (GitHub #61).
#[test]
fn a_flutter_file_that_runs_alone_leaves_out_what_only_others_import() {
    for jobs in ["jobs = 1", "jobs = 4"] {
        let names = ["a", "b"];
        let project = FlutterProject::new(&names, jobs);
        let none = FakeUntraced::new(&[]);
        project.run(&args(), &FakeTracer::new(project.state(&names)), &none);

        let warm = || {
            let mut state = project.state(&names);
            state.shared_reads.push("lib/a.dart".to_string());
            FakeTracer::new(state)
        };
        let test_b = "import 'package:demo/b.dart';\n\nvoid main() {}\n// new\n";
        write(project.root(), "test/b_test.dart", test_b);
        let report = project.run(&args(), &warm(), &none);
        assert_eq!(ids(&report, "selected"), [dart_id("b")]);

        write(project.root(), "lib/a.dart", "int value() => 2;\n");
        let report = project.run(&args(), &warm(), &none);
        assert_eq!(ids(&report, "selected"), [dart_id("a")], "{jobs}");
    }
}

#[test]
fn only_a_command_that_cannot_be_started_is_a_start_failure() {
    let failure = start_failure(&start_error()).expect("a start failure");
    if cfg!(windows) {
        assert!(failure.reason.contains("206"), "{}", failure.reason);
    }
    assert!(start_failure(&disk_full()).is_none());
    assert!(start_failure(&PhaseError::command_failed(failure.reason)).is_none());
}

#[test]
fn a_unit_that_cannot_be_started_fails_alone_and_the_run_goes_on() {
    for toml in [ONE_JOB, TWO_JOBS] {
        let project = PyProject::new(&["c", "d"], Some(toml));
        let tracer = FakeTracer::new(FakeState {
            root: project.repo.root().to_path_buf(),
            failing: BTreeSet::from(["tests/test_c.py".to_string()]),
            not_startable: BTreeSet::from(["tests/test_b.py".to_string()]),
            ..FakeState::default()
        });
        let untraced = FakeUntraced::new(&["tests/test_c.py"]);

        let report = project
            .run_with(&args(), &tracer.factory(), &untraced.runner())
            .expect("the run goes on");
        assert!(report.failed.is_some(), "{}", report.human);
        assert!(results_passed(&report, PY_A));
        assert!(!results_passed(&report, PY_B));
        assert!(!results_passed(&report, PY_C));
        assert!(results_passed(&report, PY_D));
        assert_eq!(ids(&report, "results").len(), 4, "{}", report.data);
        assert!(without_result(&report).is_empty(), "{}", report.data);
        // test_c had its second try, test_b needs none.
        assert_eq!(untraced.calls().len(), 1, "{:?}", untraced.calls());

        let warning = warning_about(&report, PY_B);
        assert!(warning.contains("could not be started"), "{warning}");
        let shown = warning.split('`').nth(1).expect("the command");
        assert!(shown.chars().count() <= 203, "{shown}");

        let store = project.store();
        assert!(store.is_failed(PY_B) && store.is_failed(PY_C));
        assert!(!store.is_failed(PY_A) && !store.is_failed(PY_D));
    }
}

#[test]
fn a_second_try_that_cannot_be_started_fails_the_unit() {
    let project = PyProject::new(&[], Some(TWO_JOBS));
    let tracer = project.tracer(&["tests/test_b.py"], Duration::ZERO);
    let untraced =
        |_: &str, _: &RunOptions| -> Result<RunOutcome, PhaseError> { Err(start_error()) };

    let report = project
        .run_with(&args(), &tracer.factory(), &untraced)
        .expect("the run goes on");
    assert!(results_passed(&report, PY_A));
    assert!(!results_passed(&report, PY_B));
    assert_eq!(ids(&report, "results").len(), 2, "{}", report.data);
    assert!(warning_about(&report, PY_B).contains("could not be started"));
}

#[test]
fn a_shared_call_that_cannot_be_started_runs_its_files_one_by_one() {
    let names = ["a", "b", "c"];
    let project = FlutterProject::new(&names, "jobs = 4");
    let tracer = FakeTracer::new(FakeState {
        shared_not_startable: true,
        not_startable: files_of(&["b"]),
        ..project.state(&names)
    });

    let report = project.run(&args(), &tracer, &FakeUntraced::new(&[]));
    assert_eq!(calls_of(&tracer), ["a b c", "a", "b", "c"]);
    assert!(results_passed(&report, &dart_id("a")));
    assert!(!results_passed(&report, &dart_id("b")));
    assert!(results_passed(&report, &dart_id("c")));
    assert_eq!(ids(&report, "results").len(), 3, "{}", report.data);
    assert_eq!(project.serial(), Vec::<String>::new());
    assert!(warning_about(&report, "a call of 3 test units").contains("one at a time"));
}

#[test]
fn a_project_without_the_tracer_whose_command_is_too_long_fails_its_units() {
    // Longer than a command line can be, so neither run can be started.
    let command = "x".repeat(40_000);
    let toml = format!(
        "live_check_cmd = \"true\"\n\n[test_select]\ntracer = \"off\"\npython_runner = \"{command}\"\n"
    );
    let project = PyProject::new(&[], Some(&toml));

    let report = project.run(&args(), &no_tracer).expect("the run goes on");
    assert!(!results_passed(&report, PY_A));
    assert!(!results_passed(&report, PY_B));
    assert!(warning_about(&report, "a call of 2 test units").contains("one at a time"));
    let warning = warning_about(&report, PY_A);
    assert!(warning.len() < 500, "{warning}");
    let listing = warning_about(&report, "cannot list its test files");
    assert!(listing.len() < 500, "{listing}");
}

#[test]
fn another_error_ends_the_run_and_names_what_has_no_result() {
    let project = PyProject::new(&["c", "d"], Some(ONE_JOB));
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        failing: BTreeSet::from(["tests/test_b.py".to_string()]),
        broken: BTreeSet::from(["tests/test_c.py".to_string()]),
        ..FakeState::default()
    });
    let untraced = FakeUntraced::new(&["tests/test_b.py"]);

    let report = project
        .run_with(&args(), &tracer.factory(), &untraced.runner())
        .expect("a report");
    let failure = report.failed.as_deref().expect("a failed run");
    assert!(failure.contains("the disk is full"), "{failure}");
    assert_eq!(report.data["ok"], false);
    assert_eq!(report.data["error"]["code"], "io_error");
    assert_eq!(without_result(&report), [PY_C, PY_D]);
    assert_eq!(ids(&report, "results"), [PY_A, PY_B]);
    let last: Vec<&str> = report.human.lines().rev().take(2).collect();
    assert_eq!(last[0], format!("  failed {PY_B}"));
    assert_eq!(
        last[1],
        format!(
            "The run ended early: 1 passed, 1 failed, 2 of 4 selected test units have no result: {PY_C}, {PY_D}"
        )
    );
    // The pass is saved.
    assert!(project.store().get(PY_A).is_some());
}

#[test]
fn an_early_end_names_the_units_that_waited_for_their_second_try() {
    let project = PyProject::new(&[], Some(TWO_JOBS));
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        failing: BTreeSet::from(["tests/test_a.py".to_string()]),
        broken: BTreeSet::from(["tests/test_b.py".to_string()]),
        meet_first: 2,
        ..FakeState::default()
    });

    let report = project
        .run_with(&args(), &tracer.factory(), &FakeUntraced::new(&[]).runner())
        .expect("a report");
    assert_eq!(without_result(&report), [PY_A, PY_B]);
    assert_eq!(report.data["failed_once"], json!([PY_A]));
    assert!(
        report.human.ends_with(&format!(
            "  failed {PY_A} beside other tests; its second try did not run"
        )),
        "{}",
        report.human
    );
}
