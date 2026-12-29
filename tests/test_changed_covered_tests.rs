//! Which task checks a run of `phase test-changed` reports to the `phase run
//! test` around it (T-386, DEC-071, DEC-087).

#[path = "support/covered_run.rs"]
mod covered_run;
#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use covered_run::RunTest;
use serde_json::json;
use std::fs;
use std::time::Duration;
use support1::*;
use support2::*;
use support3::*;
use tempfile::TempDir;

const A: &str = "pytest tests/test_a.py";
const B: &str = "pytest tests/test_b.py";
const A_AND_B: &str = "pytest tests/test_a.py && pytest tests/test_b.py";

#[test]
fn pytest_checks_are_covered_by_a_run_and_again_when_nothing_changed() {
    let env = RunTest::new();
    let project = PyProject::new(&["c"], None);
    let covered = [
        A,
        A_AND_B,
        "python -m pytest ./tests/test_a.py tests/test_b.py",
        "uv run python -m pytest \"tests/test_c.py\"; python3 -m pytest tests/test_a.py",
        "pytest -q tests/test_a.py",
    ];
    let open = [
        "pytest",
        "pytest tests",
        "pytest tests/missing.py",
        "pytest tests/test_a.py tests/missing.py",
        "pytest -s tests/test_a.py",
        "pytest tests/test_a.py -k it",
        "pytest tests/test_a.py::test_it",
        "pytest tests\\test_a.py",
        "cd tests && pytest test_a.py",
        "uv run --frozen pytest tests/test_a.py",
        "./pytest tests/test_a.py",
        "python tests/test_a.py",
        "pytest tests/test_a.py && ruff check",
        "manual: look at tests/test_a.py",
    ];
    let checks = [covered.as_slice(), &open].concat();
    let file = env.lists(&project.repo.phase_dir(), &checks);
    let tracer = project.tracer(&[], Duration::ZERO);

    let dry = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    file.assert_nothing(&dry);

    let first = project.run(&args(), &tracer.factory()).expect("run");
    assert_eq!(ids(&first, "results").len(), 3, "{}", first.human);
    file.assert_added(&first, &covered);

    // Every unit is skipped as unchanged since its last pass (DEC-087).
    let second = project.run(&args(), &tracer.factory()).expect("run");
    assert!(ids(&second, "results").is_empty(), "{}", second.human);
    file.assert_added(&second, &covered);

    let audited = project.run(&audit(), &tracer.factory()).expect("audit");
    file.assert_added(&audited, &covered);
}

#[test]
fn a_failed_run_reports_only_passed_checks_and_the_next_one_counts_its_passes() {
    let env = RunTest::new();
    let project = PyProject::new(&[], None);
    let file = env.lists(&project.repo.phase_dir(), &[A, B, A_AND_B]);
    let failing = ["tests/test_b.py"];

    let tracer = project.tracer(&failing, Duration::ZERO);
    let untraced = FakeUntraced::new(&failing);
    let failed = project
        .run_with(&args(), &tracer.factory(), &untraced.runner())
        .expect("run");
    assert!(failed.failed.is_some(), "{}", failed.human);
    assert!(results_passed(&failed, PY_A));
    assert_eq!(file.lines(), [A]);
    assert_eq!(failed.data["covered_checks"], json!([A]));
    assert_eq!(
        failed.data["not_covered"],
        json!([
            { "task": B, "reason": format!("{PY_B} did not pass in this run") },
            { "task": A_AND_B, "reason": format!("{PY_B} did not pass in this run") },
        ])
    );
    fs::write(&file.0, "").expect("empty the report");

    let tracer = project.tracer(&[], Duration::ZERO);
    let fixed = project.run(&args(), &tracer.factory()).expect("run");
    assert_eq!(ids(&fixed, "skipped"), [PY_A], "{}", fixed.human);
    file.assert_added(&fixed, &[A, B, A_AND_B]);
}

#[test]
fn each_call_adds_what_it_proves_and_a_unit_that_never_passed_proves_nothing() {
    let env = RunTest::new();
    let project = PyProject::new(&[], None);
    let root = project.root();
    git(root, &["checkout", "-b", "feature"]);
    write(
        root,
        "tests/test_a.py",
        "def test_it():\n    assert 1 == 1\n",
    );
    git(root, &["commit", "-am", "change test a"]);
    let file = env.lists(&project.repo.phase_dir(), &[A, B, A_AND_B]);
    // A script may have left its last line open.
    fs::write(&file.0, "T-000").expect("write the report");
    let tracer = project.tracer(&[], Duration::ZERO);

    // test_b is as in the base commit, so it does not run (DEC-054).
    let first = project.run(&args(), &tracer.factory()).expect("run");
    assert_eq!(ids(&first, "results"), [PY_A], "{}", first.human);
    assert_eq!(first.data["covered_checks"], json!([A]));

    let second = project.run(&all_args(), &tracer.factory()).expect("run");
    assert_eq!(second.data["covered_checks"], json!([A, B, A_AND_B]));
    assert_eq!(file.lines(), ["T-000", A, A, B, A_AND_B]);
}

#[test]
fn a_file_in_which_pytest_may_find_no_test_stays_open() {
    let env = RunTest::new();
    let project = PyProject::new(&[], None);
    let files = [
        ("empty", ""),
        ("comment", "# def test_it():\n"),
        (
            "skip",
            "import pytest\npytest.importorskip(\"x\")\ndef test_it():\n    pass\n",
        ),
        (
            "method",
            "class TestIt:\n    async def test_it(self): ...\n",
        ),
    ];
    for (name, text) in files {
        write(project.root(), &format!("tests/test_{name}.py"), text);
    }
    let checks = files.map(|(name, _)| format!("pytest tests/test_{name}.py"));
    let checks = checks.each_ref().map(String::as_str);
    let file = env.lists(&project.repo.phase_dir(), &checks);

    let tracer = project.tracer(&[], Duration::ZERO);
    let report = project.run(&args(), &tracer.factory()).expect("run");

    assert_eq!(ids(&report, "results").len(), 6, "{}", report.human);
    file.assert_added(&report, &["pytest tests/test_method.py"]);
}

#[test]
fn flutter_checks_are_covered_by_a_shared_call() {
    let env = RunTest::new();
    let project = FlutterProject::new(&["a", "b", "empty"], "jobs = 1");
    project.add_package("tool/", &["a"], "");
    for (path, call) in [
        ("test/a_test.dart", "test"),
        ("test/b_test.dart", "testWidgets"),
        ("tool/test/a_test.dart", "test"),
    ] {
        let text = format!("void main() {{\n  {call}('it', () {{}});\n}}\n");
        write(project.root(), path, &text);
    }
    let covered = [
        "flutter test test/a_test.dart",
        "flutter test ./test/a_test.dart test/b_test.dart",
    ];
    let open = [
        "flutter test",
        "flutter test test",
        "flutter test --name it test/a_test.dart",
        "flutter test test/empty_test.dart",
        "dart test test/a_test.dart",
        // phase runs a package without Flutter with `dart test`.
        "cd tool && flutter test test/a_test.dart",
    ];
    let checks = [covered.as_slice(), &open].concat();
    let file = env.lists(&project.repo.phase_dir(), &checks);

    let tracer = FakeTracer::new(project.state(&[]));
    let report = project.run(&args(), &tracer, &FakeUntraced::new(&[]));

    assert_eq!(ids(&report, "results").len(), 4, "{}", report.human);
    file.assert_added(&report, &covered);
}

#[test]
fn checks_of_another_repository_and_a_broken_report_file_change_nothing() {
    let env = RunTest::new();
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&[], Duration::ZERO);
    let run = || project.run(&args(), &tracer.factory()).expect("run");

    // No `phase run test` around it.
    assert!(run().data.get("covered_checks").is_none());

    // A test or a script of one repository may call phase in another one.
    let other = TempDir::new().expect("tempdir");
    env.lists(other.path(), &[A]).assert_nothing(&run());

    let file = env.lists(&project.repo.phase_dir(), &[A]);
    fs::remove_file(&file.0).expect("remove the report");
    fs::create_dir(&file.0).expect("a folder in its place");
    let report = run();
    assert!(report.failed.is_none(), "{}", report.human);
    assert!(report.data.get("covered_checks").is_none());
}
