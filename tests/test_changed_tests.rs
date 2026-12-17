//! Integration tests for `phase test-changed` (T-185): selection, running,
//! the pass store, `--dry-run`, `--explain`, `--all` and the CODE refusal,
//! against a temporary Cargo project without a tracer (every unit runs).
//!
//! Traced runs (M25, T-204) use a fake tracer that runs nothing: it writes
//! the report the stack's runner reads and returns a fixed trace log, on
//! temporary Python and JS/TS projects.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use phase::cli::TestChangedArgs;
use phase::cmd::test_changed::{TracerFactory, run, run_with_tracer};
use phase::cmd::{Ctx, Report};
use phase::error::PhaseError;
use phase::git::Repo;
use phase::runner::{RunOptions, RunOutcome};
use phase::select::store::{PassRecord, PassStore, TracedPass};
use phase::select::trace::{NoTracer, Observation, TraceLog, Tracer, current_env_digest};
use phase::state::{JournalEntry, PhaseKind, StateStore};
use serde_json::json;
use tempfile::TempDir;

const A_TEST: &str = "rust:demo:test:a_test";
const B_TEST: &str = "rust:demo:test:b_test";
const LIB_A: &str = "rust:demo:lib:a::tests";
const LIB_B: &str = "rust:demo:lib:b::tests";
const DOC: &str = "rust:demo:doc";

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, content).expect("write file");
}

fn module(value: i32) -> String {
    format!(
        "pub fn run() -> i32 {{\n    {value}\n}}\n\n#[cfg(test)]\nmod tests {{\n    use super::*;\n\n    #[test]\n    fn is_positive() {{\n        assert!(run() > 0);\n    }}\n}}\n"
    )
}

/// A temporary git repository with a small Cargo package: modules `a` and
/// `b`, and one integration test for each.
struct Project {
    dir: TempDir,
    repo: Repo,
}

impl Project {
    fn new() -> Self {
        let dir = TempDir::new().expect("tempdir");
        let root = dir.path();
        git(root, &["init", "-b", "main"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "Test User"]);

        write(
            root,
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        );
        write(root, ".gitignore", "target/\n");
        write(root, "src/lib.rs", "pub mod a;\npub mod b;\n");
        write(root, "src/a.rs", &module(1));
        write(root, "src/b.rs", &module(1));
        write(
            root,
            "tests/a_test.rs",
            "#[test]\nfn uses_a() {\n    assert!(demo::a::run() > 0);\n}\n",
        );
        write(
            root,
            "tests/b_test.rs",
            "#[test]\nfn uses_b() {\n    assert!(demo::b::run() > 0);\n}\n",
        );

        // Cargo writes Cargo.lock on first use; make it exist up front so it
        // is not a change between two runs.
        let output = Command::new("cargo")
            .arg("generate-lockfile")
            .current_dir(root)
            .output()
            .expect("run cargo");
        assert!(
            output.status.success(),
            "cargo generate-lockfile failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        git(root, &["add", "."]);
        git(root, &["commit", "-m", "initial commit"]);
        let repo = Repo::discover(root).expect("discover repo");
        Self { dir, repo }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn ctx(&self) -> Ctx {
        Ctx {
            json: true,
            dir: self.root().to_path_buf(),
            quiet: true,
        }
    }

    /// Runs without a tracer: every unit runs, untraced.
    fn run(&self, args: &TestChangedArgs) -> Result<Report, PhaseError> {
        run_with_tracer(args, &self.ctx(), &no_tracer)
    }

    fn run_traced(
        &self,
        args: &TestChangedArgs,
        tracer: &FakeTracer,
    ) -> Result<Report, PhaseError> {
        run_with_tracer(args, &self.ctx(), &tracer.factory())
    }

    fn set_phase(&self, phase: PhaseKind) {
        let entry = JournalEntry::new("test", "setup", json!({ "phase": phase }));
        StateStore::from_repo(&self.repo)
            .mutate_locked_with_journal(entry, |state| {
                state.phase = phase;
                Ok(())
            })
            .expect("set state");
    }

    fn store_path(&self) -> std::path::PathBuf {
        PassStore::path_in(&self.repo.phase_dir())
    }
}

fn ids(report: &Report, key: &str) -> Vec<String> {
    report.data[key]
        .as_array()
        .unwrap_or_else(|| panic!("data.{key} is not an array: {}", report.data))
        .iter()
        .map(|item| item["id"].as_str().expect("unit id").to_string())
        .collect()
}

fn reason_of(report: &Report, key: &str, id: &str) -> String {
    report.data[key]
        .as_array()
        .expect("array")
        .iter()
        .find(|item| item["id"] == id)
        .and_then(|item| item["reason"].as_str())
        .unwrap_or_else(|| panic!("no unit {id} in data.{key}: {}", report.data))
        .to_string()
}

fn args() -> TestChangedArgs {
    TestChangedArgs::default()
}

fn dry_run() -> TestChangedArgs {
    TestChangedArgs {
        dry_run: true,
        ..TestChangedArgs::default()
    }
}

fn explain(paths: &[&str]) -> TestChangedArgs {
    TestChangedArgs {
        explain: paths.iter().map(ToString::to_string).collect(),
        ..TestChangedArgs::default()
    }
}

fn all_units() -> [&'static str; 5] {
    [A_TEST, B_TEST, LIB_A, LIB_B, DOC]
}

fn results_passed(report: &Report, id: &str) -> bool {
    report.data["results"]
        .as_array()
        .expect("results")
        .iter()
        .find(|item| item["id"] == id)
        .and_then(|item| item["passed"].as_bool())
        .unwrap_or_else(|| panic!("no result for {id}: {}", report.data))
}

#[test]
fn without_a_tracer_every_unit_runs_with_a_warning() {
    let project = Project::new();

    let first = project.run(&args()).expect("first run");
    assert_eq!(first.command, "test-changed");
    assert!(first.failed.is_none(), "{}", first.human);
    let selected = ids(&first, "selected");
    for id in all_units() {
        assert!(
            selected.iter().any(|s| s == id),
            "{id} missing: {selected:?}"
        );
        assert!(results_passed(&first, id), "{id} did not pass");
        assert_eq!(reason_of(&first, "selected", id), "new");
    }
    assert!(ids(&first, "skipped").is_empty());
    assert_eq!(first.data["ok"], true);
    assert_eq!(first.data["traced"], false);
    let warning = first.data["warning"].as_str().expect("a warning");
    assert!(
        warning.starts_with("warning: no tracer (") && warning.ends_with("): every unit runs"),
        "{warning}"
    );
    assert!(first.human.contains(warning), "{}", first.human);
    assert!(project.store_path().is_file(), "pass store was not written");

    // Nothing is skipped without a tracer, not even an unchanged unit that
    // passed: there is no static-only guess (DEC-044).
    let second = project.run(&args()).expect("second run");
    assert!(second.failed.is_none(), "{}", second.human);
    assert_eq!(ids(&second, "selected").len(), selected.len());
    assert!(ids(&second, "skipped").is_empty());
    assert!(
        reason_of(&second, "selected", A_TEST).starts_with("always runs: no tracer ("),
        "{}",
        reason_of(&second, "selected", A_TEST)
    );
}

#[test]
fn explain_lists_the_units_with_the_path_and_why() {
    let project = Project::new();
    project.run(&args()).expect("first run");
    write(project.root(), "src/a.rs", &module(2));

    let report = project
        .run(&explain(&["src/a.rs", "src\\b.rs"]))
        .expect("explain");
    let entries = report.data["explain"].as_array().expect("explain array");
    assert_eq!(entries.len(), 2);

    let a = &entries[0];
    assert_eq!(a["path"], "src/a.rs");
    let units: Vec<&str> = a["units"]
        .as_array()
        .expect("units")
        .iter()
        .map(|unit| unit["id"].as_str().expect("id"))
        .collect();
    for id in [A_TEST, LIB_A] {
        assert!(units.contains(&id), "{id} missing: {units:?}");
    }
    for id in [B_TEST, LIB_B] {
        assert!(!units.contains(&id), "{id} listed: {units:?}");
    }
    let a_unit = a["units"]
        .as_array()
        .expect("units")
        .iter()
        .find(|unit| unit["id"] == A_TEST)
        .expect("a_test entry");
    assert_eq!(a_unit["selected"], true);
    assert!(a_unit["why"].as_str().is_some_and(|why| !why.is_empty()));

    // The backslash path is normalized and names the other module's units.
    assert_eq!(entries[1]["path"], "src/b.rs");
    let b_units: Vec<&str> = entries[1]["units"]
        .as_array()
        .expect("units")
        .iter()
        .map(|unit| unit["id"].as_str().expect("id"))
        .collect();
    assert!(b_units.contains(&B_TEST), "{b_units:?}");
    assert!(!b_units.contains(&A_TEST), "{b_units:?}");

    assert!(report.human.contains("src/a.rs"), "{}", report.human);
    assert!(report.human.contains(A_TEST), "{}", report.human);

    // A path no unit reads says so.
    let none = project
        .run(&explain(&["no/such/file.txt"]))
        .expect("explain");
    assert!(
        none.data["explain"][0]["units"]
            .as_array()
            .expect("units")
            .is_empty()
    );
    assert_eq!(none.data["explain"][0]["in_repository"], false);

    // Explaining ran nothing: the edit is still selected afterwards.
    let report = project.run(&dry_run()).expect("dry run");
    assert!(ids(&report, "selected").iter().any(|id| id == A_TEST));
}

#[test]
fn dry_run_prints_the_selection_and_runs_nothing() {
    let project = Project::new();

    let report = project.run(&dry_run()).expect("dry run");
    assert_eq!(report.data["dry_run"], true);
    let selected = ids(&report, "selected");
    for id in all_units() {
        assert!(
            selected.iter().any(|s| s == id),
            "{id} missing: {selected:?}"
        );
    }
    assert!(
        report.data["results"]
            .as_array()
            .expect("results")
            .is_empty()
    );
    assert!(report.human.contains(A_TEST), "{}", report.human);
    assert!(report.human.contains("new"), "{}", report.human);
    assert!(
        !project.store_path().exists(),
        "a dry run wrote the pass store"
    );

    // Nothing passed, so a real run still selects everything.
    let run = project.run(&args()).expect("run");
    assert_eq!(ids(&run, "selected").len(), selected.len());
}

#[test]
fn all_selects_every_unit_even_when_unchanged() {
    let project = Project::new();
    project.run(&args()).expect("first run");

    let report = project
        .run(&TestChangedArgs {
            all: true,
            dry_run: true,
            ..TestChangedArgs::default()
        })
        .expect("dry run with --all");
    let selected = ids(&report, "selected");
    for id in all_units() {
        assert!(
            selected.iter().any(|s| s == id),
            "{id} missing: {selected:?}"
        );
    }
    assert!(ids(&report, "skipped").is_empty());
    assert_eq!(
        reason_of(&report, "selected", A_TEST),
        "all tests requested"
    );
}

#[test]
fn a_failing_unit_fails_the_run_and_stays_selected() {
    let project = Project::new();
    project.run(&args()).expect("first run");

    write(
        project.root(),
        "tests/b_test.rs",
        "#[test]\nfn uses_b() {\n    assert_eq!(demo::b::run(), 100);\n}\n",
    );
    let report = project.run(&args()).expect("report of a failed run");
    let failure = report.failed.as_deref().expect("the run is marked failed");
    assert!(failure.contains(B_TEST), "{failure}");
    assert_eq!(report.data["ok"], false);
    assert_eq!(report.data["failed"], 1);
    assert!(!results_passed(&report, B_TEST));
    assert!(results_passed(&report, A_TEST));

    // The failure removed the pass record and recorded the failure:
    // the unit is selected again as failed last run.
    let again = project.run(&dry_run()).expect("dry run");
    assert_eq!(reason_of(&again, "selected", B_TEST), "failed last run");
    assert!(
        reason_of(&again, "selected", A_TEST).starts_with("always runs: no tracer"),
        "{}",
        reason_of(&again, "selected", A_TEST)
    );

    // Fixed, it passes and is recorded.
    write(
        project.root(),
        "tests/b_test.rs",
        "#[test]\nfn uses_b() {\n    assert_eq!(demo::b::run(), 1);\n}\n",
    );
    let fixed = project.run(&args()).expect("run after the fix");
    assert!(fixed.failed.is_none(), "{}", fixed.human);
    assert!(results_passed(&fixed, B_TEST));
    let store = PassStore::load(&project.repo.phase_dir()).expect("load store");
    assert!(store.get(B_TEST).is_some());
    assert!(!store.is_failed(B_TEST));
}

#[test]
fn code_phase_refuses_to_run_tests_but_allows_dry_run_and_explain() {
    let project = Project::new();
    project.set_phase(PhaseKind::Code);

    let error = project.run(&args()).expect_err("refused in CODE");
    assert_eq!(error.exit_code(), 1);
    assert_eq!(error.code(), "gate_refused");
    assert!(error.to_string().contains("CODE"), "{error}");
    assert!(
        error.fixes().iter().any(|fix| fix == "phase advance"),
        "{:?}",
        error.fixes()
    );
    assert!(
        !project.store_path().exists(),
        "a refused run wrote the pass store"
    );

    let report = project.run(&dry_run()).expect("dry run is allowed in CODE");
    assert!(ids(&report, "selected").iter().any(|id| id == A_TEST));
    let report = project
        .run(&explain(&["src/a.rs"]))
        .expect("explain is allowed in CODE");
    assert!(
        report.data["explain"][0]["units"]
            .as_array()
            .expect("units")
            .iter()
            .any(|unit| unit["id"] == A_TEST)
    );

    // From TEST on, tests run.
    project.set_phase(PhaseKind::Test);
    let report = project.run(&args()).expect("run in TEST");
    assert!(report.failed.is_none(), "{}", report.human);
    assert!(ids(&report, "selected").iter().any(|id| id == A_TEST));
}

#[test]
fn a_repository_without_test_units_runs_nothing_and_passes() {
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test User"]);
    write(root, "notes.txt", "nothing to test\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial commit"]);

    let ctx = Ctx {
        json: true,
        dir: root.to_path_buf(),
        quiet: true,
    };
    let report = run(&args(), &ctx).expect("run");
    assert!(report.failed.is_none());
    assert_eq!(report.data["units"], 0);
    assert!(report.human.contains("No test units"), "{}", report.human);
}

#[test]
fn v1_pass_store_selects_every_unit_as_new() {
    let project = Project::new();
    let first = project.run(&args()).expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);

    // Overwrite the v2 store with a v1 store; every unit must be selected as new.
    let v1 = r#"{
  "version": 1,
  "units": {
    "rust:demo:test:a_test": {
      "digest": "d",
      "toolchain": "t",
      "inputs": {},
      "at": "2026-12-16T20:00:00Z",
      "sha": "aaaaaaaa11111111aaaaaaaa11111111aaaaaaaa"
    }
  }
}
"#;
    fs::write(project.store_path(), v1).expect("write v1 store");

    let report = project.run(&dry_run()).expect("dry run");
    let selected = ids(&report, "selected");
    for id in all_units() {
        assert!(
            selected.iter().any(|s| s == id),
            "{id} missing: {selected:?}"
        );
        assert_eq!(reason_of(&report, "selected", id), "new");
    }
    assert!(ids(&report, "skipped").is_empty());
}

// ---------------------------------------------------------------- traced runs

/// A tracer for [`Project::run`] whose check fails: every unit runs.
fn no_tracer() -> Box<dyn Tracer> {
    Box::new(NoTracer)
}

/// One run the fake tracer was asked for.
#[derive(Debug, Clone)]
struct Call {
    command: String,
    cwd: PathBuf,
    log_dir: PathBuf,
    log_dir_existed: bool,
}

/// What every copy of one fake tracer shares.
#[derive(Default)]
struct FakeState {
    /// The work tree root the trace paths are made absolute against.
    root: PathBuf,
    /// The error of the check, `None` when the check passes.
    check_error: Option<String>,
    /// Test file (repository-relative) -> other repository files it reads.
    reads: BTreeMap<String, Vec<String>>,
    /// Test file -> repository folders it lists.
    listed: BTreeMap<String, Vec<String>>,
    /// Test file -> repository paths it looks up that do not exist.
    absent: BTreeMap<String, Vec<String>>,
    /// Test files whose run fails.
    failing: BTreeSet<String>,
    /// How long each run takes.
    delay: Duration,
    calls: Mutex<Vec<Call>>,
    active: AtomicUsize,
    peak: AtomicUsize,
}

/// A tracer that runs nothing: it writes the pytest JUnit or Vitest JSON
/// report the command asks for and returns a fixed trace log (the test file
/// and the files listed in `reads`).
#[derive(Clone)]
struct FakeTracer(Arc<FakeState>);

impl FakeTracer {
    fn new(state: FakeState) -> Self {
        Self(Arc::new(state))
    }

    fn factory(&self) -> impl Fn() -> Box<dyn Tracer> + Sync + use<> {
        let tracer = self.clone();
        move || Box::new(tracer.clone()) as Box<dyn Tracer>
    }

    fn calls(&self) -> Vec<Call> {
        self.0.calls.lock().unwrap().clone()
    }

    fn peak(&self) -> usize {
        self.0.peak.load(Ordering::SeqCst)
    }

    /// The test files of one command (the arguments ending in a test file
    /// extension), as written in the command.
    fn test_files(command: &str) -> Vec<String> {
        command
            .split_whitespace()
            .map(unquote)
            .filter(|arg| arg.ends_with(".py") || arg.ends_with(".js"))
            .collect()
    }
}

fn unquote(arg: &str) -> String {
    arg.trim_matches('"').trim_matches('\'').to_string()
}

/// `root` joined with the `/`-separated relative path `rel`.
fn under(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

impl Tracer for FakeTracer {
    fn check(&self) -> Result<(), String> {
        match &self.0.check_error {
            Some(reason) => Err(reason.clone()),
            None => Ok(()),
        }
    }

    fn run(
        &self,
        command: &str,
        options: &RunOptions,
        log_dir: &Path,
    ) -> Result<(RunOutcome, TraceLog), PhaseError> {
        let state = &self.0;
        let now = state.active.fetch_add(1, Ordering::SeqCst) + 1;
        state.peak.fetch_max(now, Ordering::SeqCst);
        let cwd = options.cwd.clone().unwrap_or_default();
        state.calls.lock().unwrap().push(Call {
            command: command.to_string(),
            cwd: cwd.clone(),
            log_dir: log_dir.to_path_buf(),
            log_dir_existed: log_dir.is_dir(),
        });
        thread::sleep(state.delay);

        let files = Self::test_files(command);
        let failed = files.iter().any(|file| state.failing.contains(file));
        let args: Vec<String> = command.split_whitespace().map(unquote).collect();
        if let Some(report) = args.iter().find_map(|arg| arg.strip_prefix("--junitxml=")) {
            let cases: String = files
                .iter()
                .map(|file| {
                    let class = file.trim_end_matches(".py").replace('/', ".");
                    let body = if state.failing.contains(file) {
                        "<failure message=\"boom\">assert False</failure>"
                    } else {
                        ""
                    };
                    format!(
                        "<testcase classname=\"{class}\" name=\"test_it\" file=\"{file}\" line=\"1\" time=\"0.01\">{body}</testcase>"
                    )
                })
                .collect();
            let xml = format!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?><testsuites><testsuite name=\"pytest\">{cases}</testsuite></testsuites>"
            );
            fs::write(report, xml).unwrap();
        } else if let Some(report) = args
            .iter()
            .find_map(|arg| arg.strip_prefix("--outputFile="))
        {
            let suites: Vec<serde_json::Value> = files
                .iter()
                .map(|file| {
                    let status = if state.failing.contains(file) {
                        "failed"
                    } else {
                        "passed"
                    };
                    json!({ "name": file, "status": status, "startTime": 1000, "endTime": 1010 })
                })
                .collect();
            fs::write(report, json!({ "testResults": suites }).to_string()).unwrap();
        }

        let mut log = TraceLog::default();
        for file in &files {
            log.opened
                .insert(under(&cwd, file).to_string_lossy().into_owned());
            for read in state.reads.get(file).into_iter().flatten() {
                log.opened
                    .insert(under(&state.root, read).to_string_lossy().into_owned());
            }
            for folder in state.listed.get(file).into_iter().flatten() {
                log.listed
                    .insert(under(&state.root, folder).to_string_lossy().into_owned());
            }
            for missing in state.absent.get(file).into_iter().flatten() {
                log.absent
                    .insert(under(&state.root, missing).to_string_lossy().into_owned());
            }
        }
        state.active.fetch_sub(1, Ordering::SeqCst);
        let outcome = RunOutcome {
            exit_code: i32::from(failed),
            stdout: format!("fake run of {}\n", files.join(" ")),
            stderr: String::new(),
            duration_ms: 10,
        };
        Ok((outcome, log))
    }
}

const PY_A: &str = "python:tests/test_a.py";
const PY_B: &str = "python:tests/test_b.py";

/// A temporary git repository with a Python project: `src/a.py`, `src/b.py`
/// and one test file for each (`tests/test_<name>.py`), plus the extra test
/// files in `extra`. `phase_toml` is written as `phase.toml` when given.
struct PyProject {
    dir: TempDir,
    repo: Repo,
}

impl PyProject {
    fn new(extra: &[&str], phase_toml: Option<&str>) -> Self {
        let dir = TempDir::new().expect("tempdir");
        let root = dir.path();
        git(root, &["init", "-b", "main"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "Test User"]);
        write(
            root,
            "pyproject.toml",
            "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        );
        write(root, "src/__init__.py", "");
        write(root, "src/a.py", "def value():\n    return 1\n");
        write(root, "src/b.py", "def value():\n    return 1\n");
        for name in ["a", "b"].iter().chain(extra) {
            write(
                root,
                &format!("tests/test_{name}.py"),
                "def test_it():\n    assert True\n",
            );
        }
        if let Some(text) = phase_toml {
            write(root, "phase.toml", text);
        }
        git(root, &["add", "."]);
        git(root, &["commit", "-m", "initial commit"]);
        let repo = Repo::discover(root).expect("discover repo");
        Self { dir, repo }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn ctx(&self) -> Ctx {
        Ctx {
            json: true,
            dir: self.root().to_path_buf(),
            quiet: true,
        }
    }

    /// A fake tracer for this project: `tests/test_a.py` reads `src/a.py`
    /// and `tests/test_b.py` reads `src/b.py`.
    fn tracer(&self, failing: &[&str], delay: Duration) -> FakeTracer {
        FakeTracer::new(FakeState {
            root: self.repo.root().to_path_buf(),
            reads: BTreeMap::from([
                ("tests/test_a.py".to_string(), vec!["src/a.py".to_string()]),
                ("tests/test_b.py".to_string(), vec!["src/b.py".to_string()]),
            ]),
            failing: failing.iter().map(ToString::to_string).collect(),
            delay,
            ..FakeState::default()
        })
    }

    fn run(&self, args: &TestChangedArgs, tracers: &TracerFactory) -> Result<Report, PhaseError> {
        run_with_tracer(args, &self.ctx(), tracers)
    }

    fn store(&self) -> PassStore {
        PassStore::load(&self.repo.phase_dir()).expect("load store")
    }

    fn trace_dir(&self) -> PathBuf {
        self.repo.phase_dir().join("test-select").join("trace")
    }
}

#[test]
fn traced_run_runs_each_unit_alone_and_records_what_it_observed() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&[], Duration::ZERO);

    let first = project.run(&args(), &tracer.factory()).expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);
    assert_eq!(first.data["traced"], true);
    assert!(first.data["warning"].is_null(), "{}", first.data);
    assert_eq!(ids(&first, "selected"), [PY_A, PY_B]);
    assert!(results_passed(&first, PY_A));
    assert!(results_passed(&first, PY_B));
    assert!(!first.human.contains("no tracer"), "{}", first.human);

    // One traced run per unit, each with only its own test file, its own
    // report and its own fresh log folder under test-select/trace.
    let calls = tracer.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    let mut files: Vec<Vec<String>> = calls
        .iter()
        .map(|call| FakeTracer::test_files(&call.command))
        .collect();
    files.sort();
    assert_eq!(
        files,
        [
            vec!["tests/test_a.py".to_string()],
            vec!["tests/test_b.py".to_string()]
        ]
    );
    let trace_dir = project.trace_dir();
    for call in &calls {
        assert!(call.command.contains("--junitxml="), "{}", call.command);
        assert_eq!(call.cwd, project.repo.root());
        assert!(call.log_dir_existed, "{:?} did not exist", call.log_dir);
        assert!(call.log_dir.starts_with(&trace_dir), "{:?}", call.log_dir);
    }
    assert_ne!(calls[0].log_dir, calls[1].log_dir);
    assert_ne!(
        calls[0].command.split("--junitxml=").nth(1),
        calls[1].command.split("--junitxml=").nth(1)
    );
    // One unit at a time by default.
    assert_eq!(tracer.peak(), 1);
    // The folders of the runs are cleaned up.
    for call in &calls {
        assert!(!call.log_dir.exists(), "{:?} was left behind", call.log_dir);
    }

    // Each pass records what its own run observed, with digests.
    let store = project.store();
    let record = store.get(PY_A).expect("test_a passed");
    let traced = record.trace.as_ref().expect("a traced pass");
    assert_eq!(traced.untraceable, None);
    assert!(!traced.env.is_empty());
    let observed: Vec<&Observation> = traced.observations.keys().collect();
    assert!(
        observed.contains(&&Observation::Read("tests/test_a.py".to_string())),
        "{observed:?}"
    );
    assert!(
        observed.contains(&&Observation::Read("src/a.py".to_string())),
        "{observed:?}"
    );
    assert!(
        !observed.contains(&&Observation::Read("src/b.py".to_string())),
        "{observed:?}"
    );
    assert!(
        traced
            .observations
            .values()
            .all(|digest| !digest.is_empty())
    );

    // Nothing changed: nothing runs.
    let second = project.run(&args(), &tracer.factory()).expect("second run");
    assert!(second.failed.is_none(), "{}", second.human);
    assert!(ids(&second, "selected").is_empty(), "{}", second.data);
    assert_eq!(ids(&second, "skipped"), [PY_A, PY_B]);
    assert!(
        reason_of(&second, "skipped", PY_A).starts_with("unchanged since it passed at "),
        "{}",
        reason_of(&second, "skipped", PY_A)
    );
    assert_eq!(tracer.calls().len(), 2);

    // A file only test_a observed changed: only test_a runs, and the reason
    // names the file.
    write(project.root(), "src/a.py", "def value():\n    return 2\n");
    let third = project.run(&args(), &tracer.factory()).expect("third run");
    assert!(third.failed.is_none(), "{}", third.human);
    assert_eq!(ids(&third, "selected"), [PY_A]);
    assert!(
        reason_of(&third, "selected", PY_A).contains("src/a.py"),
        "{}",
        reason_of(&third, "selected", PY_A)
    );
    assert_eq!(ids(&third, "skipped"), [PY_B]);
    assert_eq!(tracer.calls().len(), 3);

    // The new pass is recorded: nothing is left to run.
    let last = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert!(ids(&last, "selected").is_empty(), "{}", last.data);
}

#[test]
fn a_failing_traced_unit_is_recorded_and_runs_again() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&["tests/test_b.py"], Duration::ZERO);

    let report = project
        .run(&args(), &tracer.factory())
        .expect("report of a failed run");
    let failure = report.failed.as_deref().expect("the run is marked failed");
    assert!(failure.contains(PY_B), "{failure}");
    assert!(results_passed(&report, PY_A));
    assert!(!results_passed(&report, PY_B));
    assert_eq!(report.data["failed"], 1);

    let store = project.store();
    assert!(store.get(PY_A).is_some_and(|record| record.trace.is_some()));
    assert!(store.get(PY_B).is_none());
    assert!(store.is_failed(PY_B));

    let again = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&again, "selected"), [PY_B]);
    assert_eq!(reason_of(&again, "selected", PY_B), "failed last run");
}

#[test]
fn jobs_two_runs_two_units_at_a_time() {
    let project = PyProject::new(
        &["c", "d"],
        Some("live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\n"),
    );
    let tracer = project.tracer(&[], Duration::from_millis(400));

    let report = project.run(&args(), &tracer.factory()).expect("run");
    assert!(report.failed.is_none(), "{}", report.human);
    assert_eq!(ids(&report, "selected").len(), 4);
    let calls = tracer.calls();
    assert_eq!(calls.len(), 4, "{calls:?}");
    // Every unit ran alone in its own folder, two at a time and never more.
    let dirs: BTreeSet<&PathBuf> = calls.iter().map(|call| &call.log_dir).collect();
    assert_eq!(dirs.len(), 4);
    assert_eq!(tracer.peak(), 2);
    for id in ids(&report, "selected") {
        assert!(results_passed(&report, &id), "{id}");
        assert!(
            project.store().get(&id).is_some_and(|r| r.trace.is_some()),
            "{id}"
        );
    }
}

#[test]
fn a_tracer_whose_check_fails_runs_every_unit_with_the_warning() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&[], Duration::ZERO);
    project.run(&args(), &tracer.factory()).expect("traced run");

    let broken = FakeTracer::new(FakeState {
        check_error: Some("broken for the test".to_string()),
        ..FakeState::default()
    });
    let report = project.run(&dry_run(), &broken.factory()).expect("dry run");
    let warning = "warning: no tracer (broken for the test): every unit runs";
    assert_eq!(report.data["warning"], warning);
    assert_eq!(report.data["traced"], false);
    assert!(report.human.starts_with(warning), "{}", report.human);
    // The traced passes do not skip anything without a tracer.
    assert_eq!(ids(&report, "selected"), [PY_A, PY_B]);
    assert!(ids(&report, "skipped").is_empty());
    assert_eq!(
        reason_of(&report, "selected", PY_A),
        "always runs: no tracer (broken for the test)"
    );
    assert!(broken.calls().is_empty());
}

#[test]
fn tracer_off_runs_every_unit_even_with_a_working_tracer() {
    let project = PyProject::new(
        &[],
        Some("live_check_cmd = \"true\"\n\n[test_select]\ntracer = \"off\"\n"),
    );
    let tracer = project.tracer(&[], Duration::ZERO);

    let report = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(
        report.data["warning"],
        "warning: no tracer (tracer = off): every unit runs"
    );
    assert_eq!(report.data["traced"], false);
    assert_eq!(ids(&report, "selected"), [PY_A, PY_B]);
    assert!(tracer.calls().is_empty());
}

#[test]
fn units_of_a_stack_that_cannot_run_alone_always_run_under_the_tracer() {
    let project = Project::new();
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        ..FakeState::default()
    });

    // Passes recorded without a tracer do not skip a unit under the tracer.
    project.run(&args()).expect("untraced run");
    let report = project.run_traced(&dry_run(), &tracer).expect("dry run");
    assert_eq!(report.data["traced"], true);
    assert!(ids(&report, "skipped").is_empty(), "{}", report.data);
    assert_eq!(
        reason_of(&report, "selected", A_TEST),
        "always runs: its last pass was not traced"
    );

    // Rust units cannot run one unit alone yet: they run untraced through
    // the stack's runner and are recorded as always running.
    let run = project.run_traced(&args(), &tracer).expect("traced run");
    assert!(run.failed.is_none(), "{}", run.human);
    for id in all_units() {
        assert!(results_passed(&run, id), "{id}");
    }
    assert!(tracer.calls().is_empty(), "{:?}", tracer.calls());
    let store = PassStore::load(&project.repo.phase_dir()).expect("load store");
    let untraceable = store
        .get(A_TEST)
        .and_then(|record| record.trace.as_ref())
        .and_then(|trace| trace.untraceable.clone())
        .expect("an untraceable traced pass");
    assert!(untraceable.contains("rust"), "{untraceable}");

    let again = project.run_traced(&dry_run(), &tracer).expect("dry run");
    assert!(ids(&again, "skipped").is_empty(), "{}", again.data);
    assert_eq!(
        reason_of(&again, "selected", A_TEST),
        format!("always runs: {untraceable}")
    );
}

#[test]
fn js_units_run_alone_under_the_tracer() {
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test User"]);
    write(
        root,
        "package.json",
        r#"{"name":"demo","devDependencies":{"vitest":"^2.0.0"}}"#,
    );
    write(root, "src/a.js", "export const a = 1;\n");
    write(root, "src/a.test.js", "import { a } from './a.js';\n");
    write(root, "src/b.test.js", "export {};\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial commit"]);
    let repo = Repo::discover(root).expect("discover repo");
    let ctx = Ctx {
        json: true,
        dir: root.to_path_buf(),
        quiet: true,
    };
    let tracer = FakeTracer::new(FakeState {
        root: repo.root().to_path_buf(),
        reads: BTreeMap::from([("src/a.test.js".to_string(), vec!["src/a.js".to_string()])]),
        ..FakeState::default()
    });

    let first = run_with_tracer(&args(), &ctx, &tracer.factory()).expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);
    let selected = ids(&first, "selected");
    assert_eq!(selected.len(), 2, "{selected:?}");
    assert!(
        selected.iter().all(|id| id.starts_with("js:")),
        "{selected:?}"
    );
    let calls = tracer.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    for call in &calls {
        assert_eq!(
            FakeTracer::test_files(&call.command).len(),
            1,
            "{}",
            call.command
        );
        assert!(call.command.contains(" run "), "{}", call.command);
        assert!(call.command.contains("--reporter=json"), "{}", call.command);
        assert!(call.command.contains("--outputFile="), "{}", call.command);
    }
    for id in &selected {
        assert!(results_passed(&first, id), "{id}");
    }
    let store = PassStore::load(&repo.phase_dir()).expect("load store");
    let a_id = selected
        .iter()
        .find(|id| id.contains("a.test.js"))
        .expect("the a unit");
    let traced = store
        .get(a_id)
        .and_then(|record| record.trace.clone())
        .expect("a traced pass");
    assert_eq!(traced.untraceable, None);
    assert!(
        traced
            .observations
            .contains_key(&Observation::Read("src/a.js".to_string())),
        "{:?}",
        traced.observations
    );

    let second = run_with_tracer(&args(), &ctx, &tracer.factory()).expect("second run");
    assert!(ids(&second, "selected").is_empty(), "{}", second.data);
    assert_eq!(tracer.calls().len(), 2);
}

// ---------------------------------------------------------------- explain

/// The `(unit id, why)` pairs of the `index`-th explained path.
fn explained(report: &Report, index: usize) -> Vec<(String, String)> {
    report.data["explain"][index]["units"]
        .as_array()
        .unwrap_or_else(|| panic!("no units: {}", report.data))
        .iter()
        .map(|unit| {
            (
                unit["id"].as_str().expect("id").to_string(),
                unit["why"].as_str().expect("why").to_string(),
            )
        })
        .collect()
}

fn pair(id: &str, why: &str) -> (String, String) {
    (id.to_string(), why.to_string())
}

/// Records a pass of unit `id` that carries `trace` (`None`: an untraced pass).
fn record_pass(project: &Project, id: &str, trace: Option<TracedPass>) {
    let mut store = PassStore::load(&project.repo.phase_dir()).expect("load store");
    store.record_pass(
        id,
        PassRecord {
            digest: "digest".to_string(),
            toolchain: String::new(),
            inputs: BTreeMap::new(),
            trace,
            at: "2026-01-01T00:00:00Z".to_string(),
            sha: "0123456789abcdef".to_string(),
        },
    );
    store.save().expect("save store");
}

fn traced_pass(observations: &[Observation], untraceable: Option<&str>) -> TracedPass {
    TracedPass {
        observations: observations
            .iter()
            .map(|observation| (observation.clone(), "digest".to_string()))
            .collect(),
        env: current_env_digest(),
        untraceable: untraceable.map(ToString::to_string),
    }
}

#[test]
fn explain_says_a_unit_read_a_path_and_what_the_selection_does_with_it() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&[], Duration::ZERO);
    project.run(&args(), &tracer.factory()).expect("traced run");

    let report = project
        .run(
            &explain(&["src/a.py", "tests/test_a.py", "src/b.py", "pyproject.toml"]),
            &tracer.factory(),
        )
        .expect("explain");

    // A file the run opened but the graph does not name: read it.
    assert_eq!(explained(&report, 0), [pair(PY_A, "read it")]);
    // The unit's own test file is both read and a static import of the graph.
    assert_eq!(
        explained(&report, 1),
        [pair(PY_A, "read it, static import")]
    );
    assert_eq!(explained(&report, 2), [pair(PY_B, "read it")]);
    assert_eq!(
        report.data["explain"][0]["units"][0]["how"],
        json!(["read"])
    );
    assert_eq!(
        report.data["explain"][1]["units"][0]["how"],
        json!(["read", "static-import"])
    );
    assert_eq!(report.data["explain"][0]["units"][0]["selected"], false);
    assert!(
        report.human.contains(&format!(
            "{PY_A}: read it (skipped: unchanged since it passed at "
        )),
        "{}",
        report.human
    );

    // A file no traced run observed is an input of no unit, even though the
    // project holds it.
    assert!(explained(&report, 3).is_empty(), "{}", report.data);
    assert!(
        report.human.contains("no test unit has it as an input"),
        "{}",
        report.human
    );

    // Every unit has a traced pass: none always runs.
    assert_eq!(report.data["always_run"], json!([]));
    assert!(!report.human.contains("always run"), "{}", report.human);

    // After an edit the same line says the unit is selected, and why.
    write(project.root(), "src/a.py", "def value():\n    return 2\n");
    let report = project
        .run(&explain(&["src/a.py"]), &tracer.factory())
        .expect("explain");
    assert_eq!(report.data["explain"][0]["units"][0]["selected"], true);
    assert!(
        report.data["explain"][0]["units"][0]["reason"]
            .as_str()
            .is_some_and(|reason| reason.starts_with("changed: src/a.py")),
        "{}",
        report.data
    );
    assert_eq!(tracer.calls().len(), 2, "explain ran a unit");
}

#[test]
fn explain_says_a_unit_listed_the_folder_of_a_path() {
    let project = PyProject::new(&[], None);
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        reads: BTreeMap::from([
            ("tests/test_a.py".to_string(), vec!["src/a.py".to_string()]),
            ("tests/test_b.py".to_string(), vec!["src/b.py".to_string()]),
        ]),
        listed: BTreeMap::from([("tests/test_a.py".to_string(), vec!["src".to_string()])]),
        ..FakeState::default()
    });
    project.run(&args(), &tracer.factory()).expect("traced run");

    let report = project
        .run(&explain(&["src/b.py", "src"]), &tracer.factory())
        .expect("explain");
    // test_a listed `src`, the folder of the path, and read nothing in it
    // under that name; test_b read the file itself.
    assert_eq!(
        explained(&report, 0),
        [pair(PY_A, "listed its folder"), pair(PY_B, "read it")]
    );
    // The folder itself was listed, not read.
    assert_eq!(explained(&report, 1), [pair(PY_A, "listed it")]);
}

#[test]
fn explain_says_a_unit_looked_for_a_path_while_it_was_missing() {
    let project = PyProject::new(&[], None);
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        absent: BTreeMap::from([(
            "tests/test_a.py".to_string(),
            vec!["conftest.py".to_string()],
        )]),
        ..FakeState::default()
    });
    project.run(&args(), &tracer.factory()).expect("traced run");

    let report = project
        .run(&explain(&["conftest.py"]), &tracer.factory())
        .expect("explain");
    assert_eq!(
        explained(&report, 0),
        [pair(PY_A, "looked for it while it was missing")]
    );
    assert_eq!(
        report.data["explain"][0]["units"][0]["how"],
        json!(["absent"])
    );
    assert_eq!(report.data["explain"][0]["units"][0]["selected"], false);

    // Creating the file shows in the same line: the unit is now selected.
    write(project.root(), "conftest.py", "");
    let report = project
        .run(&explain(&["conftest.py"]), &tracer.factory())
        .expect("explain");
    assert_eq!(report.data["explain"][0]["units"][0]["selected"], true);
}

#[test]
fn explain_says_a_rust_unit_compiled_a_source_and_a_unit_wrote_a_path() {
    let project = Project::new();
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        ..FakeState::default()
    });
    record_pass(
        &project,
        A_TEST,
        Some(traced_pass(
            &[
                Observation::Read("src/a.rs".to_string()),
                Observation::Read("Cargo.lock".to_string()),
                Observation::Written("out/result.txt".to_string()),
            ],
            None,
        )),
    );

    let report = project
        .run_traced(
            &explain(&["src/a.rs", "Cargo.lock", "out/result.txt"]),
            &tracer,
        )
        .expect("explain");
    // rustc compiled the source into the test binary: the program never
    // opened it, and the graph names it too.
    let a = explained(&report, 0);
    assert!(
        a.contains(&pair(A_TEST, "compiled it, static import")),
        "{a:?}"
    );
    let a_unit = report.data["explain"][0]["units"]
        .as_array()
        .expect("units")
        .iter()
        .find(|unit| unit["id"] == A_TEST)
        .expect("a_test entry");
    assert_eq!(a_unit["how"], json!(["compiled", "static-import"]));
    // A file outside the unit's module tree stays a plain read.
    let lock = explained(&report, 1);
    assert!(
        lock.iter()
            .any(|(id, why)| id == A_TEST && why.starts_with("read it")),
        "{lock:?}"
    );
    assert_eq!(explained(&report, 2), [pair(A_TEST, "wrote it")]);
}

#[test]
fn explain_lists_the_units_that_always_run() {
    let project = Project::new();
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        ..FakeState::default()
    });
    record_pass(
        &project,
        A_TEST,
        Some(traced_pass(
            &[Observation::Read("tests/a_test.rs".to_string())],
            Some("a child process was not followed"),
        )),
    );
    record_pass(&project, B_TEST, None);
    record_pass(
        &project,
        LIB_A,
        Some(traced_pass(
            &[Observation::Read("src/a.rs".to_string())],
            None,
        )),
    );

    let report = project
        .run_traced(&explain(&["src/a.rs"]), &tracer)
        .expect("explain");
    let always: BTreeMap<String, String> = report.data["always_run"]
        .as_array()
        .expect("always_run")
        .iter()
        .map(|unit| {
            (
                unit["id"].as_str().expect("id").to_string(),
                unit["why"].as_str().expect("why").to_string(),
            )
        })
        .collect();
    assert_eq!(
        always.get(A_TEST).map(String::as_str),
        Some("untraceable: a child process was not followed")
    );
    // A last pass without a trace and no pass at all: no traced pass yet.
    for id in [B_TEST, LIB_B, DOC] {
        assert_eq!(
            always.get(id).map(String::as_str),
            Some("no traced pass yet"),
            "{id}"
        );
    }
    assert!(!always.contains_key(LIB_A), "{always:?}");
    assert!(
        report.human.contains("Units that always run:"),
        "{}",
        report.human
    );
    assert!(
        report.human.contains(&format!(
            "{A_TEST}: untraceable: a child process was not followed"
        )),
        "{}",
        report.human
    );
    assert!(
        report
            .human
            .contains(&format!("{B_TEST}: no traced pass yet")),
        "{}",
        report.human
    );
}

#[test]
fn explain_without_a_tracer_says_every_unit_is_untraceable() {
    let project = Project::new();
    let report = project.run(&explain(&["src/a.rs"])).expect("explain");
    let always = report.data["always_run"].as_array().expect("always_run");
    assert_eq!(always.len(), all_units().len(), "{}", report.data);
    for unit in always {
        let why = unit["why"].as_str().expect("why");
        assert!(why.starts_with("untraceable: no tracer ("), "{why}");
    }
    assert!(
        report.human.contains("Units that always run:"),
        "{}",
        report.human
    );
}

// ---------------------------------------------------------------- audit

fn audit() -> TestChangedArgs {
    TestChangedArgs {
        audit: true,
        ..TestChangedArgs::default()
    }
}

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

    let report = project
        .run(&audit(), &failing.factory())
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
    // Every unit ran, traced and alone.
    assert_eq!(failing.calls().len(), 2);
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
fn an_audit_failure_of_a_selected_unit_is_not_missed() {
    let project = PyProject::new(&[], None);
    let failing = project.tracer(&["tests/test_b.py"], Duration::ZERO);

    // Nothing has passed yet, so every unit is selected: no unit is missed.
    let report = project.run(&audit(), &failing.factory()).expect("audit");
    assert!(report.failed.is_none(), "{}", report.human);
    assert!(!report.human.contains("MISSED"), "{}", report.human);
    assert!(
        report.human.contains("failed python:tests/test_b.py"),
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
}

#[test]
fn audit_is_refused_in_code_phase() {
    let project = Project::new();
    project.set_phase(PhaseKind::Code);
    let error = project.run(&audit()).expect_err("refused in CODE");
    assert!(error.to_string().contains("phase CODE"), "{error}");
}
