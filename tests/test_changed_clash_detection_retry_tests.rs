//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cli::TestChangedArgs;
use phase::cmd::Report;
use phase::select::store::PassStore;

use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::time::Duration;
use support1::*;
use support2::*;
use support3::*;

/// A project with `test_a.py`, `test_b.py` and `[test_select]` with two jobs
/// and the lines `select`.
fn clash_project(select: &str) -> PyProject {
    PyProject::new(
        &[],
        Some(&format!(
            "live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\n{select}\n"
        )),
    )
}

/// Runs every unit; both test files write the repository paths `written` and
/// the absolute paths `raw`.
fn run_both_writing(project: &PyProject, written: &[&str], raw: &[&str]) -> (Report, FakeTracer) {
    let both = |paths: &[&str]| {
        ["a", "b"]
            .map(|name| (format!("tests/test_{name}.py"), strings(paths)))
            .into()
    };
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        written: both(written),
        raw_written: both(raw),
        ..FakeState::default()
    });
    let report = project
        .run_with(
            &all_args(),
            &tracer.factory(),
            &FakeUntraced::new(&[]).runner(),
        )
        .expect("run");
    assert!(report.failed.is_none(), "{}", report.human);
    (report, tracer)
}

#[test]
fn clash_from_traces_marks_both_units_serial_and_next_run_runs_them_serially() {
    let project = PyProject::new(
        &["c", "d"],
        Some("live_check_cmd = \"true\"\n\n[test_select]\njobs = 4\n"),
    );
    write(project.root(), "shared/state.txt", "initial\n");
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        written: BTreeMap::from([(
            "tests/test_a.py".to_string(),
            vec!["shared/state.txt".to_string()],
        )]),
        reads: BTreeMap::from([
            (
                "tests/test_b.py".to_string(),
                vec!["shared/state.txt".to_string()],
            ),
            ("tests/test_c.py".to_string(), vec!["src/a.py".to_string()]),
            ("tests/test_d.py".to_string(), vec!["src/b.py".to_string()]),
        ]),
        delay: Duration::from_millis(200),
        meet_first: 4,
        ..FakeState::default()
    });
    let untraced = FakeUntraced::new(&[]);

    // Run 1: all 4 run in parallel; test_a wrote shared/state.txt that test_b read.
    let first = project
        .run_with(&all_args(), &tracer.factory(), &untraced.runner())
        .expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);
    assert!(
        tracer.peak() >= 2,
        "expected parallel batch, peak={}",
        tracer.peak()
    );

    let store = project.store();
    assert!(
        store.is_serial(PY_A),
        "expected {PY_A} serial: {:?}",
        store.serial()
    );
    assert!(
        store.is_serial(PY_B),
        "expected {PY_B} serial: {:?}",
        store.serial()
    );
    assert!(
        !store.is_serial("python:tests/test_c.py"),
        "{:?}",
        store.serial()
    );
    assert!(
        !store.is_serial("python:tests/test_d.py"),
        "{:?}",
        store.serial()
    );

    // Run 2: c and d run in parallel first; a and b run afterwards, one at a time.
    let tracer2 = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        written: BTreeMap::from([(
            "tests/test_a.py".to_string(),
            vec!["shared/state.txt".to_string()],
        )]),
        reads: BTreeMap::from([
            (
                "tests/test_b.py".to_string(),
                vec!["shared/state.txt".to_string()],
            ),
            ("tests/test_c.py".to_string(), vec!["src/a.py".to_string()]),
            ("tests/test_d.py".to_string(), vec!["src/b.py".to_string()]),
        ]),
        delay: Duration::from_millis(200),
        meet_first: 2,
        ..FakeState::default()
    });
    let second = project
        .run_with(&all_args(), &tracer2.factory(), &untraced.runner())
        .expect("second run");
    assert!(second.failed.is_none(), "{}", second.human);

    let calls = tracer2.calls();
    assert_eq!(calls.len(), 4, "{calls:?}");
    let call_files: Vec<String> = calls
        .iter()
        .map(|call| FakeTracer::test_files(&call.command).join(","))
        .collect();
    // First two calls are c and d (parallel batch); last two are a and b (serial).
    let first_two: BTreeSet<&str> = call_files[..2].iter().map(String::as_str).collect();
    let last_two: BTreeSet<&str> = call_files[2..].iter().map(String::as_str).collect();
    assert_eq!(
        first_two,
        BTreeSet::from(["tests/test_c.py", "tests/test_d.py"]),
        "{call_files:?}"
    );
    assert_eq!(
        last_two,
        BTreeSet::from(["tests/test_a.py", "tests/test_b.py"]),
        "{call_files:?}"
    );
    assert!(
        !calls[2].concurrent,
        "serial unit ran concurrently: {:?}",
        calls[2]
    );
    assert!(
        !calls[3].concurrent,
        "serial unit ran concurrently: {:?}",
        calls[3]
    );
    assert!(untraced.calls().is_empty());
}

#[test]
fn files_that_disturb_no_test_are_no_clash() {
    // Repository paths: ignore, shared_files and the lock of a Python
    // environment, which is one only with a pyvenv.cfg beside it.
    let project = clash_project("ignore = [\"logs/\"]\nshared_files = [\"debug.log\"]");
    write(project.root(), ".venv/pyvenv.cfg", "home = x\n");
    let harmless = ["logs/run.txt", "web/debug.log", ".venv/.lock"];
    let (report, _) = run_both_writing(&project, &harmless, &[]);
    assert!(project.store().serial().is_empty(), "{}", report.human);
    assert!(report.data["warning"].is_null(), "{}", report.data);

    // What every Vitest process makes for itself.
    let vitest = [
        "web/node_modules/.vite",
        "web/node_modules/.vite/vitest",
        "web/node_modules/.vite/vitest/da39a3ee",
        "web/node_modules/.vitest-cache",
        "web/node_modules/.vitest-cache/1e23f49f",
    ];
    for folder in vitest {
        let (report, _) = run_both_writing(&project, &[folder], &[]);
        assert!(project.store().serial().is_empty(), "{}", report.human);
    }

    run_both_writing(&project, &["other/.lock"], &[]);
    assert_eq!(
        project.store().serial_cause(PY_A),
        Some(&wrote("other/.lock"))
    );

    // What Vite itself keeps beside them is no such folder.
    let project = clash_project("");
    let bundled = "web/node_modules/.vite/deps/a.js";
    run_both_writing(&project, &[bundled], &[]);
    assert_eq!(project.store().serial_cause(PY_A), Some(&wrote(bundled)));
}

#[cfg(windows)]
#[test]
fn absolute_files_that_disturb_no_test_are_no_clash() {
    let project = clash_project("shared_files = [\"Q:/Cache/**\"]");
    // Every `uv run` writes these in its own cache (GitHub #60).
    let local = std::env::var("LOCALAPPDATA").expect("LOCALAPPDATA");
    let uv = [r"uv\cache\.lock", r"uv\cache\sdists-v9\.git"];
    let uv = uv.map(|file| format!(r"{local}\{file}"));
    let harmless = [
        uv[0].as_str(),
        uv[1].as_str(),
        r"C:\ProgramData\NVIDIA Corporation\Drs\nvAppTimestamps",
        r"C:\Users\x\AppData\Local\ms-playwright\chromium-1200\chrome-win\debug.log",
        r"q:\cache\sub\state.bin",
    ];
    let (report, _) = run_both_writing(&project, &[], &harmless);
    assert!(project.store().serial().is_empty(), "{}", report.human);

    // The same names elsewhere do clash, and the warning shows the path in the
    // form that shared_files takes.
    let (report, _) = run_both_writing(&project, &[], &[r"Q:\other\debug.log"]);
    assert!(project.store().is_serial(PY_A));
    assert!(
        report
            .human
            .contains("they all write Q:/other/debug.log (if"),
        "{}",
        report.human
    );
}

#[test]
fn units_that_write_one_file_are_marked_and_the_file_is_named() {
    let project = clash_project("");
    let (report, _) = run_both_writing(&project, &["Shared/State.txt"], &[]);
    let line = "warning: 2 units run one at a time from now on: they all write Shared/State.txt";
    assert_eq!(report.human.matches(line).count(), 1, "{}", report.human);
    assert!(report.human.contains("shared_files"), "{}", report.human);
    for id in [PY_A, PY_B] {
        assert_eq!(
            project.store().serial_cause(id),
            Some(&wrote("Shared/State.txt"))
        );
    }
    let expected = json!({ "path": "Shared/State.txt", "kind": "wrote" });
    assert_eq!(report.data["selected"][0]["one_at_a_time"], expected);

    // Marked already: no second warning, but the dry run still names the file.
    let (again, tracer) = run_both_writing(&project, &["Shared/State.txt"], &[]);
    assert!(again.data["warning"].is_null(), "{}", again.data);
    assert_eq!(tracer.peak(), 1);
    let dry = project
        .run(
            &TestChangedArgs {
                all: true,
                ..dry_run()
            },
            &tracer.factory(),
        )
        .expect("dry run");
    assert_eq!(dry.data["selected"][0]["one_at_a_time"], expected);
    assert!(
        dry.human.contains("[one at a time: Shared/State.txt]"),
        "{}",
        dry.human
    );
}

#[test]
fn a_mark_whose_path_is_in_shared_files_now_is_lifted() {
    let project = clash_project("");
    run_both_writing(&project, &["shared/state.txt"], &[]);
    assert!(project.store().is_serial(PY_A));

    write(
        project.root(),
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\nshared_files = [\"shared/\"]\n",
    );
    let (report, _) = run_both_writing(&project, &["shared/state.txt"], &[]);
    assert!(project.store().serial().is_empty(), "{}", report.human);
    assert!(report.data["selected"][0]["one_at_a_time"].is_null());
}

#[test]
fn an_old_mark_without_a_path_is_tried_in_parallel_once() {
    for (written, stays) in [(vec![], false), (vec!["shared/state.txt"], true)] {
        let project = clash_project("");
        run_both_writing(&project, &["shared/state.txt"], &[]);
        let path = PassStore::path_in(&project.repo.phase_dir());
        let text = fs::read_to_string(&path).expect("the pass store");
        let mut store: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        store
            .as_object_mut()
            .expect("an object")
            .remove("serial_causes")
            .expect("the causes");
        fs::write(&path, format!("{store}\n")).expect("write the pass store");
        assert!(project.store().is_serial(PY_A));
        assert_eq!(project.store().serial_cause(PY_A), None);

        run_both_writing(&project, &written, &[]);
        let cause = stays.then(|| wrote("shared/state.txt"));
        assert_eq!(project.store().is_serial(PY_A), stays);
        assert_eq!(project.store().serial_cause(PY_A), cause.as_ref());
    }
}

#[test]
fn clash_detects_write_listed_absent_and_ignores_temp_dir() {
    let project = PyProject::new(
        &["c", "d", "e", "f"],
        Some("live_check_cmd = \"true\"\n\n[test_select]\njobs = 6\n"),
    );
    write(project.root(), "shared/file.txt", "x\n");
    let temp_shared = std::env::temp_dir()
        .join("phase-t216-shared-temp-file.txt")
        .to_string_lossy()
        .into_owned();

    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        // a writes shared/file.txt, b lists shared -> clash!
        // c writes missing/x.txt, d looked up missing/x.txt as absent -> clash!
        // e writes temp_shared, f reads temp_shared -> temp dir excluded, NO clash!
        written: BTreeMap::from([
            (
                "tests/test_a.py".to_string(),
                vec!["shared/file.txt".to_string()],
            ),
            (
                "tests/test_c.py".to_string(),
                vec!["missing/x.txt".to_string()],
            ),
        ]),
        listed: BTreeMap::from([("tests/test_b.py".to_string(), vec!["shared".to_string()])]),
        absent: BTreeMap::from([(
            "tests/test_d.py".to_string(),
            vec!["missing/x.txt".to_string()],
        )]),
        raw_written: BTreeMap::from([("tests/test_e.py".to_string(), vec![temp_shared.clone()])]),
        raw_reads: BTreeMap::from([("tests/test_f.py".to_string(), vec![temp_shared])]),
        ..FakeState::default()
    });
    let untraced = FakeUntraced::new(&[]);

    let report = project
        .run_with(&all_args(), &tracer.factory(), &untraced.runner())
        .expect("run");
    assert!(report.failed.is_none(), "{}", report.human);

    let store = project.store();
    assert!(store.is_serial(PY_A), "{:?}", store.serial());
    assert!(store.is_serial(PY_B), "{:?}", store.serial());
    assert!(
        store.is_serial("python:tests/test_c.py"),
        "{:?}",
        store.serial()
    );
    assert!(
        store.is_serial("python:tests/test_d.py"),
        "{:?}",
        store.serial()
    );
    assert!(
        !store.is_serial("python:tests/test_e.py"),
        "{:?}",
        store.serial()
    );
    assert!(
        !store.is_serial("python:tests/test_f.py"),
        "{:?}",
        store.serial()
    );
}
