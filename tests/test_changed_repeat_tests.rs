//! Repeat of failed steps in `phase test-changed`: leaving out always-running
//! (`Untraceable`) units that already passed earlier in the same `phase run test`
//! (T-490, GitHub #87, DEC-101).

#![allow(clippy::duplicate_mod)]

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;

use phase::cmd::retry_alone::{RETRY_ALONE_VAR, RUN_STARTED_AT_VAR};
use phase::config::{CompiledConfig, PhaseConfig};
use phase::select::mark::{SELECTION_PATH_VAR, SelectionFile};
use phase::select::rule;
use phase::select::store::{PassRecord, PassStore, TracedPass, timestamp_now};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use support1::*;
use support2::*;

const PY_C: &str = "python:tests/test_c.py";
const RERUN_STEPS_VAR: &str = "PHASE_RERUN_STEPS";

const VARS: [&str; 4] = [
    RETRY_ALONE_VAR,
    RUN_STARTED_AT_VAR,
    RERUN_STEPS_VAR,
    SELECTION_PATH_VAR,
];

/// Guards the process-wide repeat environment variables so tests in this binary
/// do not interfere with one another and never inherit outer `phase run test`
/// variables.
struct RepeatEnv {
    previous: [Option<OsString>; 4],
    _lock: MutexGuard<'static, ()>,
}

impl RepeatEnv {
    fn new() -> Self {
        static LOCK: Mutex<()> = Mutex::new(());
        let lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let previous = VARS.map(std::env::var_os);
        set_vars([None, None, None, None]);
        Self {
            previous,
            _lock: lock,
        }
    }

    fn set(
        &self,
        retry_alone: Option<&str>,
        started_at: Option<&str>,
        rerun_steps: Option<&str>,
        selection_path: Option<&std::path::Path>,
    ) {
        set_vars([
            retry_alone.map(OsString::from),
            started_at.map(OsString::from),
            rerun_steps.map(OsString::from),
            selection_path.map(|path| path.as_os_str().to_os_string()),
        ]);
    }
}

impl Drop for RepeatEnv {
    fn drop(&mut self) {
        set_vars(std::mem::take(&mut self.previous));
    }
}

fn set_vars(values: [Option<OsString>; 4]) {
    for (name, value) in VARS.into_iter().zip(values) {
        // SAFETY: every test in this binary holds the lock of `RepeatEnv` from
        // its first line to its end, so no other test reads the environment.
        unsafe {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

fn project_with_c() -> PyProject {
    PyProject::new(&["c"], None)
}

fn tracer_for(project: &PyProject, failing: &[&str]) -> FakeTracer {
    FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        reads: BTreeMap::from([
            ("tests/test_a.py".to_string(), vec!["src/a.py".to_string()]),
            ("tests/test_b.py".to_string(), vec!["src/b.py".to_string()]),
            ("tests/test_c.py".to_string(), vec!["src/a.py".to_string()]),
        ]),
        failing: failing.iter().map(ToString::to_string).collect(),
        delay: Duration::ZERO,
        ..FakeState::default()
    })
}

/// First run: `test_a.py` fails everywhere; `test_b.py` fails only under the
/// tracer (recorded as `Untraceable` with `at >= started_at`); `test_c.py`
/// passes traced. Returns `started_at`.
fn run_first_pass(
    env: &RepeatEnv,
    project: &PyProject,
    selection_path: Option<&std::path::Path>,
) -> String {
    let started_at = timestamp_now();
    env.set(None, None, None, selection_path);
    let tracer = tracer_for(project, &["tests/test_a.py", "tests/test_b.py"]);
    let untraced = FakeUntraced::new(&["tests/test_a.py"]);
    let report = project
        .run_with(&args(), &tracer.factory(), &untraced.runner())
        .expect("first run");
    assert!(report.failed.is_some(), "test_a should have failed");
    assert!(!results_passed(&report, PY_A));
    assert!(results_passed(&report, PY_B));
    assert!(results_passed(&report, PY_C));
    started_at
}

#[test]
fn in_a_repeat_only_the_failed_unit_runs_and_mark_stays_complete() {
    let env = RepeatEnv::new();
    let project = project_with_c();
    let run_dir = project.repo.phase_dir().join("run");
    let selection_file = SelectionFile::create(&run_dir).expect("create selection file");

    let started_at = run_first_pass(&env, &project, Some(selection_file.path()));

    // Repeat run: only the failed unit (PY_A) should run; PY_B (Untraceable,
    // passed earlier in this run) is skipped with "passed earlier in this run".
    env.set(
        Some("1"),
        Some(&started_at),
        Some(PY_A),
        Some(selection_file.path()),
    );
    let tracer = tracer_for(&project, &[]);
    let untraced = FakeUntraced::new(&[]);
    let report = project
        .run_with(&args(), &tracer.factory(), &untraced.runner())
        .expect("repeat run");
    assert!(report.failed.is_none(), "{}", report.human);
    assert_eq!(ids(&report, "selected"), vec![PY_A]);
    assert_eq!(ids(&report, "skipped"), vec![PY_B, PY_C]);
    assert_eq!(
        reason_of(&report, "skipped", PY_B),
        "passed earlier in this run"
    );
    let ran_files: Vec<Vec<String>> = tracer
        .calls()
        .iter()
        .map(|call| FakeTracer::test_files(&call.command))
        .collect();
    assert_eq!(ran_files, vec![vec!["tests/test_a.py".to_string()]]);
    assert!(untraced.calls().is_empty());

    // DEC-079: the mark joined across the first run and the repeat keeps
    // `check_selection` complete.
    let selection = selection_file
        .read(project.root())
        .expect("selection mark present");
    assert!(selection.stacks.contains_key("python"));
    assert!(selection.whole.is_empty());
    let config = CompiledConfig::compile(PhaseConfig {
        test_cmd: Some("phase test-changed".to_string()),
        live_check_cmd: "true".to_string(),
        ..PhaseConfig::default()
    })
    .expect("compile config");
    assert_eq!(
        rule::check_selection(project.root(), &config, None, Some(&selection), false).unwrap(),
        None
    );

    // A unit named in PHASE_RERUN_STEPS still runs even when it passed earlier
    // in this run.
    env.set(Some("1"), Some(&started_at), Some(PY_B), None);
    let report = project
        .run_with(&dry_run(), &tracer.factory(), &untraced.runner())
        .expect("dry-run with PY_B in rerun steps");
    assert_eq!(ids(&report, "selected"), vec![PY_B]);
    assert!(reason_of(&report, "selected", PY_B).starts_with("always runs:"));
}

#[test]
fn an_always_running_unit_without_a_pass_from_this_run_still_runs() {
    let env = RepeatEnv::new();
    let project = project_with_c();
    let sha = project.repo.head_sha().expect("head sha");

    // Seed the pass store: PY_A failed, PY_B has an untraceable pass from an
    // earlier run (older than started_at), and PY_C has no pass record at all
    // (as when the first run ended early).
    let mut store = PassStore::load(&project.repo.phase_dir()).expect("load store");
    store.record_fail(PY_A);
    store.record_pass(
        PY_B,
        PassRecord {
            digest: "old-digest".to_string(),
            toolchain: "python".to_string(),
            inputs: BTreeMap::new(),
            trace: Some(TracedPass {
                observations: Default::default(),
                ignored: BTreeSet::new(),
                env: String::new(),
                untraceable: Some("always runs for test".to_string()),
                phase_version: None,
                build_inputs: false,
            }),
            at: "2020-01-01T00:00:00Z".to_string(),
            sha,
        },
    );
    store.save().expect("save store");

    let started_at = timestamp_now();
    env.set(Some("1"), Some(&started_at), Some(PY_A), None);
    let tracer = tracer_for(&project, &[]);
    let report = project
        .run(&dry_run(), &tracer.factory())
        .expect("repeat dry-run");
    assert_eq!(ids(&report, "selected"), vec![PY_A, PY_B, PY_C]);
    assert!(ids(&report, "skipped").is_empty());
}

#[test]
fn without_phase_retry_alone_nothing_changes() {
    let env = RepeatEnv::new();
    let project = project_with_c();
    let started_at = run_first_pass(&env, &project, None);
    let tracer = tracer_for(&project, &[]);

    for retry_alone in [None, Some("0")] {
        env.set(retry_alone, Some(&started_at), Some(PY_A), None);
        let report = project
            .run(&dry_run(), &tracer.factory())
            .expect("dry-run without retry_alone");
        assert_eq!(ids(&report, "selected"), vec![PY_A, PY_B]);
        assert!(reason_of(&report, "selected", PY_B).starts_with("always runs:"));
        assert_eq!(ids(&report, "skipped"), vec![PY_C]);
    }
}

#[test]
fn an_unreadable_start_time_changes_nothing() {
    let env = RepeatEnv::new();
    let project = project_with_c();
    let _started_at = run_first_pass(&env, &project, None);
    let tracer = tracer_for(&project, &[]);

    for started_at in [None, Some(""), Some("not-a-timestamp")] {
        env.set(Some("1"), started_at, Some(PY_A), None);
        let report = project
            .run(&dry_run(), &tracer.factory())
            .expect("dry-run with unreadable started_at");
        assert_eq!(ids(&report, "selected"), vec![PY_A, PY_B]);
        assert!(reason_of(&report, "selected", PY_B).starts_with("always runs:"));
        assert_eq!(ids(&report, "skipped"), vec![PY_C]);
    }
}
