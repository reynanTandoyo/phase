//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cmd::Ctx;
use phase::cmd::test_changed::run_with_tracer;
use phase::git::Repo;

use std::time::Duration;
use support1::*;
use support2::*;
use tempfile::TempDir;

#[test]
fn retry_ladder_real_failure_fails_when_untraced_also_fails() {
    let project = PyProject::new(
        &[],
        Some("live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\n"),
    );
    let tracer = project.tracer(&["tests/test_b.py"], Duration::ZERO);
    let untraced = FakeUntraced::new(&["tests/test_b.py"]);

    let report = project
        .run_with(&args(), &tracer.factory(), &untraced.runner())
        .expect("run");
    let failure = report.failed.as_deref().expect("real failure");
    assert!(failure.contains(PY_B), "{failure}");
    assert_eq!(report.data["ok"], false);
    assert_eq!(report.data["failed"], 1);
    assert!(results_passed(&report, PY_A));
    assert!(!results_passed(&report, PY_B));
    assert!(report.data["warning"].is_null(), "{}", report.data);

    // Tracer ran test_b twice (parallel + alone), then untraced ran it once and failed.
    let b_traced = tracer
        .calls()
        .into_iter()
        .filter(|call| FakeTracer::test_files(&call.command) == ["tests/test_b.py"])
        .count();
    assert_eq!(b_traced, 2);
    assert_eq!(untraced.calls().len(), 1, "{:?}", untraced.calls());

    let store = project.store();
    assert!(store.is_failed(PY_B));
    assert!(store.get(PY_B).is_none());
}

#[test]
fn dart_units_of_one_package_never_overlap_while_python_runs_concurrently() {
    // 1. Two Dart/Flutter units in one package with jobs = 4 never overlap,
    // here with a call for each file.
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test User"]);
    write(
        root,
        "pubspec.yaml",
        "name: demo_app\ndependencies:\n  flutter:\n    sdk: flutter\n",
    );
    write(root, "test/a_test.dart", "void main() {}\n");
    write(root, "test/b_test.dart", "void main() {}\n");
    write(
        root,
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\njobs = 4\ndart_batch = false\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial commit"]);
    let repo = Repo::discover(root).expect("discover repo");

    let dart_tracer = FakeTracer::new(FakeState {
        root: repo.root().to_path_buf(),
        delay: Duration::from_millis(150),
        ..FakeState::default()
    });
    let ctx = Ctx {
        json: true,
        dir: root.to_path_buf(),
        quiet: true,
    };
    let dart_report = run_with_tracer(&args(), &ctx, &dart_tracer.factory()).expect("dart run");
    assert!(dart_report.failed.is_none(), "{}", dart_report.human);
    assert!(results_passed(&dart_report, "dart:test/a_test.dart"));
    assert!(results_passed(&dart_report, "dart:test/b_test.dart"));

    let dart_calls = dart_tracer.calls();
    assert_eq!(dart_calls.len(), 2, "{dart_calls:?}");
    assert_eq!(dart_tracer.peak(), 1, "{dart_calls:?}");
    for call in &dart_calls {
        assert!(
            !call.concurrent,
            "Dart units of one package overlapped: {call:?}"
        );
    }

    // 2. Python units with jobs = 4 still run concurrently.
    let py_project = PyProject::new(
        &[],
        Some("live_check_cmd = \"true\"\n\n[test_select]\njobs = 4\n"),
    );
    let py_tracer = FakeTracer::new(FakeState {
        root: py_project.repo.root().to_path_buf(),
        meet_first: 2,
        ..FakeState::default()
    });
    let py_report = py_project
        .run(&args(), &py_tracer.factory())
        .expect("python run");
    assert!(py_report.failed.is_none(), "{}", py_report.human);
    assert!(results_passed(&py_report, PY_A));
    assert!(results_passed(&py_report, PY_B));

    let py_calls = py_tracer.calls();
    assert_eq!(py_calls.len(), 2, "{py_calls:?}");
    assert!(py_tracer.peak() >= 2, "{py_calls:?}");
    assert!(
        py_calls.iter().any(|call| call.concurrent),
        "Python units did not run concurrently: {py_calls:?}"
    );
}
