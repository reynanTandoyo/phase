//! Covered task checks when a run has a failing unit, uncovered reasons and
//! runs where failed steps pass alone (T-464, GitHub #83, DEC-087).

#![allow(clippy::duplicate_mod)]

#[path = "support/covered_run.rs"]
mod covered_run;
#[path = "support/retry_alone.rs"]
mod retry;
#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use covered_run::{CheckReport, RunTest};
use phase::select::covered::{COVERED_CHECKS_PATH_VAR, TASK_CHECKS_PATH_VAR};
use serde_json::json;
use std::fs;
use std::path::Path;
use std::time::Duration;
use support1::*;
use support2::*;
use support3::*;

/// Writes `checks` as `(task, verify)` pairs to `phase_dir/run/task-checks.jsonl`
/// and points the coverage environment variables at them.
fn list_named_checks(_env: &RunTest, phase_dir: &Path, checks: &[(&str, &str)]) -> CheckReport {
    let run_dir = phase_dir.join("run");
    fs::create_dir_all(&run_dir).expect("create the run folder");
    let list = run_dir.join("task-checks.jsonl");
    let lines: Vec<String> = checks
        .iter()
        .map(|(task, verify)| json!({ "task": task, "verify": verify }).to_string())
        .collect();
    fs::write(&list, lines.join("\n")).expect("write the list");
    let report = run_dir.join("covered-checks.txt");
    fs::write(&report, "").expect("write the report");
    // SAFETY: `_env` holds the `RunTest` mutex for the whole test.
    unsafe {
        std::env::set_var(TASK_CHECKS_PATH_VAR, &list);
        std::env::set_var(COVERED_CHECKS_PATH_VAR, &report);
    }
    CheckReport(report)
}

#[test]
fn failed_python_unit_still_reports_passed_dart_check_and_names_the_failed_unit() {
    let env = RunTest::new();
    let project = FlutterProject::new(&["a", "b"], "jobs = 1");
    let root = project.root();
    for path in ["test/a_test.dart", "test/b_test.dart"] {
        write(root, path, "void main() {\n  test('it', () {});\n}\n");
    }
    write(root, "pyproject.toml", "[project]\nname = \"demo\"\n");
    write(
        root,
        "tests/test_fail.py",
        "def test_it():\n    assert False\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add python test"]);

    let file = list_named_checks(
        &env,
        &project.repo.phase_dir(),
        &[
            ("T-001", "flutter test test/a_test.dart test/b_test.dart"),
            ("T-002", "pytest tests/test_fail.py"),
        ],
    );

    let failing = ["tests/test_fail.py"];
    let mut state = project.state(&["a", "b"]);
    state.failing.extend(failing.map(str::to_owned));
    let tracer = FakeTracer::new(state);
    let untraced = FakeUntraced::new(&failing);
    let report = project.run(&args(), &tracer, &untraced);

    assert!(report.failed.is_some(), "{}", report.human);
    assert_eq!(file.lines(), ["T-001"]);
    assert_eq!(report.data["covered_checks"], json!(["T-001"]));
    let reason = "python:.:tests/test_fail.py did not pass in this run";
    assert_eq!(
        report.data["not_covered"],
        json!([{ "task": "T-002", "reason": reason }])
    );
    assert!(
        report
            .human
            .contains("Task checks covered by this run: T-001"),
        "{}",
        report.human
    );
    assert!(
        report
            .human
            .contains(&format!("T-002: runs again, {reason}")),
        "{}",
        report.human
    );
}

#[test]
fn more_than_five_uncovered_reasons_are_cut_in_human_output_but_kept_in_json() {
    let env = RunTest::new();
    let project = PyProject::new(&[], None);
    let checks = [
        ("T-000", "pytest tests/test_a.py"),
        ("T-001", "pytest tests/missing_1.py"),
        ("T-002", "pytest tests/missing_2.py"),
        ("T-003", "pytest tests/missing_3.py"),
        ("T-004", "pytest tests/missing_4.py"),
        ("T-005", "pytest tests/missing_5.py"),
        ("T-006", "pytest tests/missing_6.py"),
        ("T-007", "pytest tests/missing_7.py"),
    ];
    let file = list_named_checks(&env, &project.repo.phase_dir(), &checks);

    let tracer = project.tracer(&[], Duration::ZERO);
    let report = project.run(&args(), &tracer.factory()).expect("run");

    assert!(report.failed.is_none(), "{}", report.human);
    assert_eq!(file.lines(), ["T-000"]);
    assert_eq!(report.data["covered_checks"], json!(["T-000"]));
    let not_covered = report.data["not_covered"]
        .as_array()
        .expect("not_covered array");
    assert_eq!(not_covered.len(), 7, "{not_covered:?}");
    for i in 1..=7 {
        assert_eq!(not_covered[i - 1]["task"], format!("T-00{i}"));
        assert_eq!(
            not_covered[i - 1]["reason"],
            format!("tests/missing_{i}.py has no test unit")
        );
    }
    for i in 1..=5 {
        assert!(
            report.human.contains(&format!(
                "\nT-00{i}: runs again, tests/missing_{i}.py has no test unit"
            )),
            "{}",
            report.human
        );
    }
    assert!(
        !report.human.contains("T-006: runs again"),
        "{}",
        report.human
    );
    assert!(
        !report.human.contains("T-007: runs again"),
        "{}",
        report.human
    );
    assert!(report.human.contains("\nand 2 more"), "{}", report.human);
}

#[test]
fn a_run_where_a_step_passed_only_alone_marks_covered_checks() {
    let first = format!("cover T-001\n{}", retry::TWO_FAIL);
    let second = format!("cover T-002\n{}", retry::BOTH_PASS);
    let env = retry::Env::new(retry::RETRY_ON, &[&first, &second]);
    env.set_state(|state| {
        state.open_at_start = vec!["T-001".to_owned(), "T-002".to_owned(), "T-003".to_owned()];
    });
    let checks = retry::Checks {
        tasks: vec!["T-001", "T-002", "T-003"],
        ..retry::Checks::default()
    };

    let report = env.run_with(&checks).unwrap();

    assert_eq!(*checks.marked.borrow(), ["T-001", "T-002"]);
    assert_eq!(*checks.ran.borrow(), ["T-003"]);
    assert_eq!(
        report.data["deferred_checks"]["covered"],
        json!(["T-001", "T-002"])
    );
    assert!(
        report
            .human
            .contains("task checks: 2 covered by this run, 1 to run"),
        "{}",
        report.human
    );
}
