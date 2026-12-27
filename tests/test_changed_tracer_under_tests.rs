//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cli::TestChangedArgs;
use phase::cmd::test_changed::TRACER_ONLY_FAILURE_REASON;
use phase::runner::RunOptions;
use phase::select::store::{SerialCause, TracedPass};

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use support1::*;
use support2::*;
use support3::*;

/// A project whose `tests/test_b.py` fails under the returned tracer and has
/// already passed once without it.
fn tracer_only_project(extra: &[&str]) -> (PyProject, FakeTracer) {
    let project = PyProject::new(
        extra,
        Some("live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\n"),
    );
    let failing: Vec<String> = ["b"]
        .iter()
        .chain(extra)
        .map(|name| format!("tests/test_{name}.py"))
        .collect();
    let failing: Vec<&str> = failing.iter().map(String::as_str).collect();
    let tracer = project.tracer(&failing, Duration::ZERO);
    let first = project
        .run_with(&args(), &tracer.factory(), &FakeUntraced::new(&[]).runner())
        .expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);
    assert!(first.data["warning"].is_string(), "{}", first.data);
    (project, tracer)
}

/// How often `tracer` ran the test file `file`.
fn traced_runs_of(tracer: &FakeTracer, file: &str) -> usize {
    tracer
        .calls()
        .iter()
        .filter(|call| FakeTracer::test_files(&call.command) == [file])
        .count()
}

/// Runs `project` with `args` and says whether `tests/test_b.py` was tried
/// under the tracer. It passes either way, and warns only when it was tried.
fn tries_the_tracer(project: &PyProject, tracer: &FakeTracer, args: &TestChangedArgs) -> bool {
    let before = traced_runs_of(tracer, "tests/test_b.py");
    let untraced = FakeUntraced::new(&[]);
    let report = project
        .run_with(args, &tracer.factory(), &untraced.runner())
        .expect("run");
    assert!(report.failed.is_none(), "{}", report.human);
    assert!(results_passed(&report, PY_B));
    assert_eq!(untraced.calls().len(), 1, "{:?}", untraced.calls());
    let tried = traced_runs_of(tracer, "tests/test_b.py") > before;
    // The report of an audit has no warnings of the retry ladder.
    let warns = tried && !args.audit;
    assert_eq!(report.data["warning"].is_string(), warns, "{}", report.data);
    tried
}

fn tracer_only_trace(project: &PyProject) -> TracedPass {
    let trace = project
        .store()
        .get(PY_B)
        .and_then(|record| record.trace.clone())
        .expect("a traced pass");
    assert_eq!(
        trace.untraceable.as_deref(),
        Some(TRACER_ONLY_FAILURE_REASON)
    );
    trace
}

#[test]
fn serial_flag_clears_when_recorded_observations_change() {
    let project = PyProject::new(
        &[],
        Some("live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\n"),
    );
    write(project.root(), "shared/state.txt", "1\n");
    let tracer_clash = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        written: BTreeMap::from([(
            "tests/test_a.py".to_string(),
            vec!["shared/state.txt".to_string()],
        )]),
        reads: BTreeMap::from([
            ("tests/test_a.py".to_string(), vec!["src/a.py".to_string()]),
            (
                "tests/test_b.py".to_string(),
                vec!["shared/state.txt".to_string()],
            ),
        ]),
        ..FakeState::default()
    });
    let untraced = FakeUntraced::new(&[]);

    project
        .run_with(&args(), &tracer_clash.factory(), &untraced.runner())
        .expect("initial run");
    assert!(project.store().is_serial(PY_A));
    assert!(project.store().is_serial(PY_B));

    // Edit src/a.py without changing which paths test_a observes -> stays serial.
    write(project.root(), "src/a.py", "def value():\n    return 2\n");
    project
        .run_with(&args(), &tracer_clash.factory(), &untraced.runner())
        .expect("rerun with same observations");
    assert!(project.store().is_serial(PY_A));

    // Now test_a stops writing shared/state.txt -> observations changed -> serial cleared.
    write(project.root(), "src/a.py", "def value():\n    return 3\n");
    let tracer_clean = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        reads: BTreeMap::from([("tests/test_a.py".to_string(), vec!["src/a.py".to_string()])]),
        ..FakeState::default()
    });
    project
        .run_with(&args(), &tracer_clean.factory(), &untraced.runner())
        .expect("rerun with changed observations");
    assert!(!project.store().is_serial(PY_A));
    assert!(project.store().is_serial(PY_B));
}

#[test]
fn retry_ladder_clash_passes_alone_traced_and_marks_serial() {
    let project = PyProject::new(
        &[],
        Some("live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\n"),
    );
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        reads: BTreeMap::from([
            ("tests/test_a.py".to_string(), vec!["src/a.py".to_string()]),
            ("tests/test_b.py".to_string(), vec!["src/b.py".to_string()]),
        ]),
        fail_when_concurrent: BTreeSet::from(["tests/test_b.py".to_string()]),
        delay: Duration::from_millis(200),
        meet_first: 2,
        ..FakeState::default()
    });
    let untraced = FakeUntraced::new(&[]);

    let report = project
        .run_with(&args(), &tracer.factory(), &untraced.runner())
        .expect("run");
    assert!(report.failed.is_none(), "{}", report.human);
    assert!(results_passed(&report, PY_A));
    assert!(results_passed(&report, PY_B));
    assert!(report.data["warning"].is_null(), "{}", report.data);

    // test_b ran twice under the tracer (once in parallel, once alone), never untraced.
    let b_calls: Vec<Call> = tracer
        .calls()
        .into_iter()
        .filter(|call| FakeTracer::test_files(&call.command) == ["tests/test_b.py"])
        .collect();
    assert_eq!(b_calls.len(), 2, "{b_calls:?}");
    assert!(b_calls[0].concurrent, "first run should have been parallel");
    assert!(!b_calls[1].concurrent, "retry should have run alone");
    assert!(untraced.calls().is_empty(), "{:?}", untraced.calls());

    let store = project.store();
    assert!(store.is_serial(PY_B), "expected {PY_B} marked serial");
    // No path is known, but unlike an old mark this one stays.
    let cause = store.serial_cause(PY_B);
    assert_eq!(cause, Some(&SerialCause::FailedBesideOthers));
    let traced = store
        .get(PY_B)
        .and_then(|record| record.trace.as_ref())
        .expect("traced pass recorded");
    assert_eq!(traced.untraceable, None);
    assert!(!store.is_failed(PY_B));
}

#[test]
fn retry_ladder_tracer_only_failure_records_untraceable_with_warning_and_passes() {
    let project = PyProject::new(
        &[],
        Some("live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\n"),
    );
    let tracer = project.tracer(&["tests/test_b.py"], Duration::ZERO);
    // Untraced runner passes everything -> tracer-only failure for test_b.py.
    let untraced = FakeUntraced::new(&[]);

    let report = project
        .run_with(&args(), &tracer.factory(), &untraced.runner())
        .expect("run");
    assert!(report.failed.is_none(), "{}", report.human);
    assert_eq!(report.data["ok"], true);
    assert!(results_passed(&report, PY_A));
    assert!(results_passed(&report, PY_B));

    let warning = report.data["warning"].as_str().expect("warning");
    assert!(warning.contains(PY_B), "{warning}");
    assert!(warning.contains(TRACER_ONLY_FAILURE_REASON), "{warning}");
    assert!(report.human.contains(warning), "{}", report.human);

    // Tracer ran test_b twice (parallel + alone), then untraced ran it once.
    let b_traced = tracer
        .calls()
        .into_iter()
        .filter(|call| FakeTracer::test_files(&call.command) == ["tests/test_b.py"])
        .count();
    assert_eq!(b_traced, 2);
    assert_eq!(untraced.calls().len(), 1, "{:?}", untraced.calls());

    let store = project.store();
    assert!(!store.is_failed(PY_B));
    let untraceable = store
        .get(PY_B)
        .and_then(|record| record.trace.as_ref())
        .and_then(|trace| trace.untraceable.as_deref());
    assert_eq!(untraceable, Some(TRACER_ONLY_FAILURE_REASON));

    // Next dry run still selects test_b as always running.
    let dry = project
        .run_with(&dry_run(), &tracer.factory(), &untraced.runner())
        .expect("dry run");
    assert_eq!(ids(&dry, "selected"), [PY_B]);
    assert_eq!(
        reason_of(&dry, "selected", PY_B),
        format!("always runs: {TRACER_ONLY_FAILURE_REASON}")
    );
}

#[test]
fn a_unit_that_fails_only_under_the_tracer_runs_once_and_untraced() {
    let (project, tracer) = tracer_only_project(&[]);
    let recorded = tracer_only_trace(&project);
    assert_eq!(
        recorded.phase_version.as_deref(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    for _ in 0..2 {
        assert!(!tries_the_tracer(&project, &tracer, &args()));
        assert_eq!(tracer_only_trace(&project), recorded);
    }
    // It still runs every time, for the same reason.
    let dry = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&dry, "selected"), [PY_B]);
    assert_eq!(
        reason_of(&dry, "selected", PY_B),
        format!("always runs: {TRACER_ONLY_FAILURE_REASON}")
    );
}

#[test]
fn a_unit_that_fails_only_under_the_tracer_is_tried_again_with_all_and_audit() {
    let (project, tracer) = tracer_only_project(&[]);
    assert!(tries_the_tracer(&project, &tracer, &all_args()));
    assert!(!tries_the_tracer(&project, &tracer, &args()));
    assert!(tries_the_tracer(&project, &tracer, &audit()));
    assert!(!tries_the_tracer(&project, &tracer, &args()));
}

#[test]
fn a_unit_that_fails_only_under_the_tracer_is_tried_again_after_an_update() {
    let (project, tracer) = tracer_only_project(&[]);
    // `None` is a record from before the version was written.
    for version in [Some("0.0.1".to_string()), None] {
        let mut store = project.store();
        let mut record = store.get(PY_B).cloned().expect("record");
        record.trace.as_mut().expect("trace").phase_version = version;
        store.record_pass(PY_B, record);
        store.save().expect("save store");
        assert!(tries_the_tracer(&project, &tracer, &args()));
        assert!(!tries_the_tracer(&project, &tracer, &args()));
    }
}

#[test]
fn a_unit_that_fails_only_under_the_tracer_is_tried_again_when_its_test_file_changed() {
    let (project, tracer) = tracer_only_project(&[]);
    write(project.root(), "src/b.py", "def value():\n    return 2\n");
    assert!(!tries_the_tracer(&project, &tracer, &args()));
    write(
        project.root(),
        "tests/test_b.py",
        "def test_it():\n    assert 1\n",
    );
    assert!(tries_the_tracer(&project, &tracer, &args()));
    assert!(!tries_the_tracer(&project, &tracer, &args()));

    // Once it passes under the tracer it is an ordinary unit again.
    let fixed = project.tracer(&[], Duration::ZERO);
    let untraced = FakeUntraced::new(&[]);
    project
        .run_with(&all_args(), &fixed.factory(), &untraced.runner())
        .expect("run");
    assert!(untraced.calls().is_empty());
    let dry = project.run(&dry_run(), &fixed.factory()).expect("dry run");
    assert!(ids(&dry, "selected").is_empty(), "{}", dry.data);
}

#[test]
fn an_untraced_failure_of_a_tracer_only_unit_is_a_real_failure() {
    let (project, tracer) = tracer_only_project(&[]);
    let before = tracer.calls().len();
    let untraced = FakeUntraced::new(&["tests/test_b.py"]);
    let report = project
        .run_with(&args(), &tracer.factory(), &untraced.runner())
        .expect("run");
    let failure = report.failed.as_deref().expect("real failure");
    assert!(failure.contains(PY_B), "{failure}");
    assert_eq!(untraced.calls().len(), 1, "{:?}", untraced.calls());
    assert_eq!(tracer.calls().len(), before);
    assert!(report.data["warning"].is_null(), "{}", report.data);
    let store = project.store();
    assert!(store.is_failed(PY_B));
    assert!(store.get(PY_B).is_none());
}

#[test]
fn tracer_only_units_run_side_by_side_and_one_that_clashes_becomes_serial() {
    const PY_C: &str = "python:tests/test_c.py";
    let (project, tracer) = tracer_only_project(&["c"]);
    let before = tracer.calls().len();

    // The first two runs wait for each other, so they have to overlap; test_b
    // fails in that one and passes alone.
    let passing = FakeUntraced::new(&[]);
    let failing = FakeUntraced::new(&["tests/test_b.py"]);
    let (pass, fail) = (passing.runner(), failing.runner());
    let started = AtomicUsize::new(0);
    let untraced = move |command: &str, options: &RunOptions| {
        if started.fetch_add(1, Ordering::SeqCst) >= 2 {
            return pass(command, options);
        }
        let start = Instant::now();
        while started.load(Ordering::SeqCst) < 2 {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "the units did not run side by side"
            );
            thread::sleep(Duration::from_millis(5));
        }
        fail(command, options)
    };
    let report = project
        .run_with(&args(), &tracer.factory(), &untraced)
        .expect("run");
    assert!(report.failed.is_none(), "{}", report.human);
    assert!(results_passed(&report, PY_B));
    assert!(results_passed(&report, PY_C));
    assert_eq!(failing.calls().len(), 2, "{:?}", failing.calls());
    assert_eq!(passing.calls().len(), 1, "{:?}", passing.calls());
    assert!(passing.calls()[0].contains("test_b.py"));
    assert_eq!(tracer.calls().len(), before);
    let store = project.store();
    assert!(store.is_serial(PY_B));
    assert!(!store.is_serial(PY_C));
    tracer_only_trace(&project);
}

#[test]
fn a_rust_unit_that_fails_only_under_the_tracer_is_tried_again_when_its_test_file_changed() {
    let project = Project::new();
    let root = project.root();
    let tracer = FakeTracer::new(FakeState {
        root: root.to_path_buf(),
        failing_command: Some("a_test".to_string()),
        ..FakeState::default()
    });
    let traced = || {
        tracer
            .calls()
            .iter()
            .filter(|call| call.command.contains("a_test"))
            .count()
    };
    let run = || {
        let before = traced();
        let report = project.run_traced(&args(), &tracer).expect("run");
        assert!(report.failed.is_none(), "{}", report.human);
        assert!(results_passed(&report, A_TEST));
        traced() > before
    };
    assert!(run());
    assert!(!run());
    // Every change in `src` gives a new executable.
    write(root, "src/a.rs", &module(7));
    assert!(!run());
    write(
        root,
        "tests/a_test.rs",
        "#[test]\nfn uses_a() {\n    assert!(demo::a::run() > 1);\n}\n",
    );
    assert!(run());
    assert!(!run());
}
