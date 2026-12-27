//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::state::PhaseKind;
use serde_json::json;
use std::time::Duration;
use support1::*;
use support2::*;
use support3::*;

#[test]
fn audit_reports_a_failing_unit_the_selection_would_have_skipped() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&[], Duration::ZERO);
    let first = project.run(&args(), &tracer.factory()).expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);
    assert_eq!(tracer.calls().len(), 2);

    // test_b now fails although nothing it observed changed: the selection
    // skips it, the audit runs it and finds it.
    let failing = project.tracer(&["tests/test_b.py"], Duration::ZERO);
    let plain = project
        .run(&args(), &failing.factory())
        .expect("a normal run");
    assert!(plain.failed.is_none(), "{}", plain.human);
    assert!(failing.calls().is_empty());

    // test_b fails untraced too, so the retry ladder keeps it failed.
    let untraced = FakeUntraced::new(&["tests/test_b.py"]);
    let report = project
        .run_with(&audit(), &failing.factory(), &untraced.runner())
        .expect("report of a failed audit");
    let failure = report
        .failed
        .as_deref()
        .expect("the audit is marked failed");
    assert!(failure.contains(PY_B), "{failure}");
    assert!(
        report
            .human
            .lines()
            .any(|line| line == format!("MISSED {PY_B}")),
        "{}",
        report.human
    );
    assert!(!report.human.contains(&format!("MISSED {PY_A}")));
    assert!(!report.human.contains("audit: no failing unit"));
    assert_eq!(report.data["audit"], true);
    assert_eq!(report.data["missed"], json!([PY_B]));
    assert_eq!(report.data["ok"], false);
    // The selection was computed first: both units were skipped.
    assert!(ids(&report, "selected").is_empty(), "{}", report.data);
    assert_eq!(ids(&report, "skipped"), [PY_A, PY_B]);
    // Every unit ran traced; the failing one ran again alone under the
    // tracer (retry ladder, T-216) before its untraced retry also failed.
    assert_eq!(failing.calls().len(), 3);
    assert_eq!(untraced.calls().len(), 1, "{:?}", untraced.calls());
    assert!(results_passed(&report, PY_A));
    assert!(!results_passed(&report, PY_B));
    // The results are recorded as in a normal run.
    let store = project.store();
    assert!(store.get(PY_A).is_some_and(|record| record.trace.is_some()));
    assert!(store.is_failed(PY_B));
}

#[test]
fn a_clean_audit_passes_and_counts_the_selected_and_skipped_units() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&[], Duration::ZERO);
    project.run(&args(), &tracer.factory()).expect("first run");

    // test_a's input changed: it is selected, test_b is skipped.
    write(project.root(), "src/a.py", "def value():\n    return 2\n");
    let report = project.run(&audit(), &tracer.factory()).expect("audit");
    assert!(report.failed.is_none(), "{}", report.human);
    assert!(
        report
            .human
            .contains("audit: no failing unit was outside the selection (1 selected, 1 skipped)"),
        "{}",
        report.human
    );
    assert!(!report.human.contains("MISSED"), "{}", report.human);
    assert_eq!(report.data["ok"], true);
    assert_eq!(ids(&report, "selected"), [PY_A]);
    assert_eq!(ids(&report, "skipped"), [PY_B]);
    // Two traced runs for the first run, two more for the audit.
    assert_eq!(tracer.calls().len(), 4);
    assert!(results_passed(&report, PY_A));
    assert!(results_passed(&report, PY_B));
}

#[test]
fn an_audit_failure_of_a_selected_unit_fails_the_audit_but_is_not_missed() {
    let project = PyProject::new(&[], None);
    let failing = project.tracer(&["tests/test_b.py"], Duration::ZERO);

    // Nothing has passed yet, so every unit is selected: no unit is missed,
    // but the failing selected unit still fails the audit.
    let untraced = FakeUntraced::new(&["tests/test_b.py"]);
    let report = project
        .run_with(&audit(), &failing.factory(), &untraced.runner())
        .expect("audit");
    let failure = report
        .failed
        .as_deref()
        .expect("a failing selected unit fails the audit");
    assert_eq!(
        failure,
        "1 selected test unit(s) failed: python:tests/test_b.py"
    );
    assert!(!report.human.contains("MISSED"), "{}", report.human);
    assert!(
        report
            .human
            .lines()
            .any(|line| line == format!("failed {PY_B}  (it was selected)")),
        "{}",
        report.human
    );
    assert!(
        report
            .human
            .contains("audit: no failing unit was outside the selection (2 selected, 0 skipped)"),
        "{}",
        report.human
    );
    assert_eq!(report.data["audit"], true);
    assert_eq!(report.data["missed"], json!([]));
    assert_eq!(report.data["failed_selected"], json!([PY_B]));
    assert_eq!(report.data["ok"], false);
    assert!(results_passed(&report, PY_A));
    assert!(!results_passed(&report, PY_B));
}

#[test]
fn audit_is_refused_in_code_phase() {
    let project = Project::new();
    project.set_phase(PhaseKind::Code);
    let error = project.run(&audit()).expect_err("refused in CODE");
    assert!(error.to_string().contains("phase CODE"), "{error}");
}
