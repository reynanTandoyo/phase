//! Integration tests for `phase test-changed` (T-185): selection, running,
//! the pass store, `--dry-run`, `--explain`, `--all` and the CODE refusal,
//! against a temporary Cargo project without a tracer (every unit runs).
//!
//! Traced runs (M25, T-204) use a fake tracer that runs nothing: it writes
//! the report the stack's runner reads and returns a fixed trace log, on
//! temporary Python, JS/TS and Flutter projects.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use phase::cli::TestChangedArgs;
use phase::cmd::run::TEST_ALL_VAR;
use phase::cmd::test_changed::{
    NO_BUILD_INPUTS_REASON, OLD_ENV_DIGEST_NOTE, TRACER_ONLY_FAILURE_REASON, TracerFactory,
    UntracedRunner, run, run_with_runners, run_with_tracer,
};
use phase::cmd::{Ctx, Report};
use phase::error::PhaseError;
use phase::git::Repo;
use phase::queue::{Queue, QueueGuard, Request, Target};
use phase::runner::{RunOptions, RunOutcome, run_shell, start_failure};
use phase::select::Stack;
use phase::select::dart_run::MAX_COMMAND_CHARS;
use phase::select::mark::{LastAudit, Mark, SELECTION_PATH_VAR, root_key};
use phase::select::store::{ClashKind, PassRecord, PassStore, SerialCause, TracedPass};
use phase::select::trace::{
    NoTracer, Observation, SplitTrace, TraceLog, Tracer, current_env_digest,
};
use phase::state::{JournalEntry, PhaseKind, StateStore};
use serde_json::json;
use tempfile::TempDir;

const A_TEST: &str = "rust:demo:test:a_test";
const B_TEST: &str = "rust:demo:test:b_test";
const LIB_REST: &str = "rust:demo:lib";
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

fn all_units() -> [&'static str; 6] {
    [A_TEST, B_TEST, LIB_REST, LIB_A, LIB_B, DOC]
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
    /// True when another unit was running at the same time.
    concurrent: bool,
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
    /// Test file -> repository files its own process reads while it runs, also
    /// Dart sources.
    runtime_reads: BTreeMap<String, Vec<String>>,
    /// Test file -> repository paths it writes.
    written: BTreeMap<String, Vec<String>>,
    /// Test file -> raw absolute paths it reads (e.g. under temp dir).
    raw_reads: BTreeMap<String, Vec<String>>,
    /// Test file -> raw absolute paths it writes (e.g. under temp dir).
    raw_written: BTreeMap<String, Vec<String>>,
    /// Test file -> repository folders it lists.
    listed: BTreeMap<String, Vec<String>>,
    /// Test file -> repository paths it looks up that do not exist.
    absent: BTreeMap<String, Vec<String>>,
    /// Test files whose run fails.
    failing: BTreeSet<String>,
    /// A command that holds this text fails.
    failing_command: Option<String>,
    /// A command that holds the text writes this repository file, for real when
    /// it does not exist.
    creates: Option<(String, String)>,
    /// Test files whose command cannot be started, alone or in a call.
    not_startable: BTreeSet<String>,
    /// A call with several test files cannot be started.
    shared_not_startable: bool,
    /// Test files whose run ends with another error, as when the disk is full.
    broken: BTreeSet<String>,
    /// Test files whose run fails only when another unit runs concurrently.
    fail_when_concurrent: BTreeSet<String>,
    /// Test files that fail only in a call with other test files.
    fail_when_shared: BTreeSet<String>,
    /// Test files without a process of their own: they do not compile when
    /// they are in `failing` too, else they are skipped as a whole.
    without_process: BTreeSet<String>,
    /// Repository paths the tool and the compiler read in every call.
    shared_reads: Vec<String>,
    /// Repository paths the tool writes in every call.
    shared_written: Vec<String>,
    /// A call with several test files ends before it is done.
    dies_when_shared: bool,
    /// Why no call can be split by test file.
    split_error: Option<String>,
    /// With `split_error`: the tracer does not know the test programs either.
    testers_unknown: bool,
    /// A test file that a process of every call ran, although no call names it.
    stray_file: Option<String>,
    /// How long each run takes.
    delay: Duration,
    /// This many first runs wait for each other, so they overlap for certain,
    /// however slowly a busy PC starts them.
    meet_first: usize,
    started: AtomicUsize,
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
            .filter(|arg| arg.ends_with(".py") || arg.ends_with(".js") || arg.ends_with(".dart"))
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
        let (outcome, split) = self.run_split(command, options, log_dir)?;
        Ok((outcome, split.whole()))
    }

    /// Only a Flutter run is split. The test files and the Dart sources are in
    /// its shared log, as the compiler reads them; everything else belongs to
    /// its test file.
    fn run_split(
        &self,
        command: &str,
        options: &RunOptions,
        log_dir: &Path,
    ) -> Result<(RunOutcome, SplitTrace), PhaseError> {
        let state = &self.0;
        let now = state.active.fetch_add(1, Ordering::SeqCst) + 1;
        state.peak.fetch_max(now, Ordering::SeqCst);
        let cwd = options.cwd.clone().unwrap_or_default();
        let place = state.started.fetch_add(1, Ordering::SeqCst) + 1;
        let meets = place <= state.meet_first;
        let start = Instant::now();
        while meets && state.started.load(Ordering::SeqCst) < state.meet_first {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "only {} of {} runs started together",
                state.started.load(Ordering::SeqCst),
                state.meet_first
            );
            thread::sleep(Duration::from_millis(5));
        }
        let half = state.delay / 2;
        if !half.is_zero() {
            thread::sleep(half);
        }
        let mut concurrent =
            (meets && state.meet_first > 1) || now > 1 || state.active.load(Ordering::SeqCst) > 1;
        if !half.is_zero() {
            thread::sleep(state.delay - half);
        }
        concurrent |= state.active.load(Ordering::SeqCst) > 1;
        state.calls.lock().unwrap().push(Call {
            command: command.to_string(),
            cwd: cwd.clone(),
            log_dir: log_dir.to_path_buf(),
            log_dir_existed: log_dir.is_dir(),
            concurrent,
        });

        let files = Self::test_files(command);
        let shared = files.len() > 1;
        let has = |set: &BTreeSet<String>| files.iter().any(|file| set.contains(file));
        let error = if (shared && state.shared_not_startable) || has(&state.not_startable) {
            Some(start_error())
        } else if has(&state.broken) {
            Some(disk_full())
        } else {
            None
        };
        if let Some(error) = error {
            state.active.fetch_sub(1, Ordering::SeqCst);
            return Err(error);
        }
        let file_failed = |file: &str| {
            state.failing.contains(file)
                || (concurrent && state.fail_when_concurrent.contains(file))
                || (shared && state.fail_when_shared.contains(file))
        };
        let died = shared && state.dies_when_shared;
        let failed = died
            || files.iter().any(|file| file_failed(file))
            || state
                .failing_command
                .as_ref()
                .is_some_and(|text| command.contains(text));
        write_fake_report(command, &files, &file_failed);

        let absolute = |rel: &str| under(&state.root, rel).to_string_lossy().into_owned();
        let mut split = SplitTrace::default();
        split
            .shared
            .opened
            .extend(state.shared_reads.iter().map(|rel| absolute(rel)));
        split
            .shared
            .written
            .extend(state.shared_written.iter().map(|rel| absolute(rel)));
        for file in &files {
            let test_file = under(&cwd, file).to_string_lossy().into_owned();
            split.shared.opened.insert(test_file.clone());
            let mut log = TraceLog::default();
            for read in state.reads.get(file).into_iter().flatten() {
                if read.ends_with(".dart") {
                    split.shared.opened.insert(absolute(read));
                } else {
                    log.opened.insert(absolute(read));
                }
            }
            for read in state.runtime_reads.get(file).into_iter().flatten() {
                log.opened.insert(absolute(read));
            }
            for write_path in state.written.get(file).into_iter().flatten() {
                log.written.insert(absolute(write_path));
            }
            for raw in state.raw_reads.get(file).into_iter().flatten() {
                log.opened.insert(raw.clone());
            }
            for raw in state.raw_written.get(file).into_iter().flatten() {
                log.written.insert(raw.clone());
            }
            for folder in state.listed.get(file).into_iter().flatten() {
                log.listed.insert(absolute(folder));
            }
            for missing in state.absent.get(file).into_iter().flatten() {
                log.absent.insert(absolute(missing));
            }
            if !state.without_process.contains(file) {
                split.files.insert(test_file, log);
            }
        }
        if let Some((text, file)) = &state.creates
            && command.contains(text)
        {
            if !under(&state.root, file).exists() {
                write(&state.root, file, "made by a test\n");
            }
            split.shared.written.insert(absolute(file));
        }
        if let Some(stray) = &state.stray_file {
            split.files.insert(absolute(stray), TraceLog::default());
        }
        if let Some(reason) = &state.split_error {
            let testers =
                (!state.testers_unknown).then(|| TraceLog::merged(split.files.values().cloned()));
            split = SplitTrace::not_split(split.whole(), testers, reason);
        }
        if !command.starts_with("flutter ") {
            split = SplitTrace {
                shared: split.whole(),
                ..SplitTrace::default()
            };
        }
        state.active.fetch_sub(1, Ordering::SeqCst);
        let mut stdout = fake_stdout(command, &files, &file_failed);
        if died {
            stdout = stdout.replace("\"type\":\"done\"", "\"type\":\"lost\"");
        }
        let outcome = RunOutcome {
            exit_code: i32::from(failed),
            stdout,
            stderr: String::new(),
            duration_ms: 10,
            cpu_ms: None,
            peak_memory_bytes: None,
            timed_out: false,
        };
        Ok((outcome, split))
    }
}

/// The real error of a command that is too long for the system.
fn start_error() -> PhaseError {
    let error = run_shell(&"x".repeat(200_000), &RunOptions::new()).expect_err("too long");
    assert!(start_failure(&error).is_some(), "{error:?}");
    error
}

fn disk_full() -> PhaseError {
    PhaseError::from(std::io::Error::other("the disk is full"))
}

/// What a run of `files` prints: the JSON event stream of `dart test` and
/// `flutter test`, one line for every other command.
fn fake_stdout(command: &str, files: &[String], file_failed: &impl Fn(&str) -> bool) -> String {
    if command.starts_with("dart ") || command.starts_with("flutter ") {
        fake_dart_stdout(files, file_failed)
    } else {
        format!("fake run of {}\n", files.join(" "))
    }
}

fn write_fake_report(command: &str, files: &[String], file_failed: &impl Fn(&str) -> bool) {
    let args: Vec<String> = command.split_whitespace().map(unquote).collect();
    if let Some(report) = args.iter().find_map(|arg| arg.strip_prefix("--junitxml=")) {
        let cases: String = files
            .iter()
            .map(|file| {
                let class = file.trim_end_matches(".py").replace('/', ".");
                let body = if file_failed(file) {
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
                let status = if file_failed(file) {
                    "failed"
                } else {
                    "passed"
                };
                json!({ "name": file, "status": status, "startTime": 1000, "endTime": 1010 })
            })
            .collect();
        fs::write(report, json!({ "testResults": suites }).to_string()).unwrap();
    }
}

fn fake_dart_stdout(files: &[String], file_failed: &impl Fn(&str) -> bool) -> String {
    let mut lines = Vec::new();
    let mut all_ok = true;
    for (idx, file) in files.iter().enumerate() {
        let suite_id = idx as i64;
        let test_id = suite_id + 1;
        lines.push(
            json!({ "type": "suite", "suite": { "id": suite_id, "path": file } }).to_string(),
        );
        lines.push(
            json!({
                "type": "testStart",
                "test": { "id": test_id, "suiteID": suite_id, "name": "test_it" },
                "time": 0
            })
            .to_string(),
        );
        let result = if file_failed(file) {
            all_ok = false;
            "failure"
        } else {
            "success"
        };
        lines.push(
            json!({ "type": "testDone", "testID": test_id, "result": result, "time": 10 })
                .to_string(),
        );
    }
    lines.push(json!({ "type": "done", "success": all_ok, "time": 10 }).to_string());
    lines.join("\n")
}

/// A fake untraced runner for testing the retry ladder without invoking pytest.
#[derive(Clone)]
struct FakeUntraced {
    failing: Arc<BTreeSet<String>>,
    calls: Arc<Mutex<Vec<String>>>,
}

impl FakeUntraced {
    fn new(failing: &[&str]) -> Self {
        Self {
            failing: Arc::new(failing.iter().map(ToString::to_string).collect()),
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn runner(
        &self,
    ) -> impl Fn(&str, &RunOptions) -> Result<RunOutcome, PhaseError> + Sync + use<> {
        let failing = Arc::clone(&self.failing);
        let calls = Arc::clone(&self.calls);
        move |command: &str, _options: &RunOptions| {
            calls.lock().unwrap().push(command.to_string());
            let files = FakeTracer::test_files(command);
            let file_failed = |file: &str| failing.contains(file);
            let failed = files.iter().any(|file| file_failed(file));
            write_fake_report(command, &files, &file_failed);
            Ok(RunOutcome {
                exit_code: i32::from(failed),
                stdout: fake_stdout(command, &files, &file_failed),
                stderr: String::new(),
                duration_ms: 10,
                cpu_ms: None,
                peak_memory_bytes: None,
                timed_out: false,
            })
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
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

    fn run_with(
        &self,
        args: &TestChangedArgs,
        tracers: &TracerFactory,
        untraced: &UntracedRunner,
    ) -> Result<Report, PhaseError> {
        run_with_runners(args, &self.ctx(), tracers, untraced)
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
    let untraced = FakeUntraced::new(&["tests/test_b.py"]);

    let report = project
        .run_with(&args(), &tracer.factory(), &untraced.runner())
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
fn a_doc_unit_without_doc_tests_runs_untraced_once() {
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

    // Rust test executables run alone under the tracer (T-205). Doc tests
    // cannot: they run untraced through the stack's runner. This crate has
    // none, so the unit is recorded with its files (T-357).
    let run = project.run_traced(&args(), &tracer).expect("traced run");
    assert!(run.failed.is_none(), "{}", run.human);
    for id in all_units() {
        assert!(results_passed(&run, id), "{id}");
    }
    let calls = tracer.calls();
    assert_eq!(calls.len(), 5, "{calls:?}");
    assert!(
        calls.iter().all(|call| !call.command.contains("--doc")),
        "{calls:?}"
    );
    let store = PassStore::load(&project.repo.phase_dir()).expect("load store");
    let trace = store
        .get(DOC)
        .and_then(|record| record.trace.as_ref())
        .expect("a pass with inputs");
    assert_eq!(trace.untraceable, None);

    let again = project.run_traced(&args(), &tracer).expect("second run");
    assert!(
        ids(&again, "skipped").contains(&DOC.to_string()),
        "{}",
        again.data
    );

    // A new file may be a module that a macro declares.
    write(project.root(), "src/c.rs", "");
    let added = project.run_traced(&dry_run(), &tracer).expect("dry run");
    assert_eq!(reason_of(&added, "selected", DOC), "changed: src");
}

#[test]
fn a_change_in_todo_or_dossier_does_not_run_a_doc_unit_without_doc_tests() {
    let project = Project::new();
    let root = project.root();
    write(root, "TODO.md", "# Tasks\n");
    write(root, "DOSSIER/findings/a.md", "a\n");
    write(root, "NOTES.md", "notes\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "documents"]);
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        ..FakeState::default()
    });
    project.run_traced(&args(), &tracer).expect("traced run");

    write(root, "TODO.md", "# Tasks\n\n- one more\n");
    write(root, "DOSSIER/findings/a.md", "changed\n");
    write(root, "DOSSIER/findings/b.md", "new\n");
    let same = project.run_traced(&dry_run(), &tracer).expect("dry run");
    assert!(
        ids(&same, "skipped").contains(&DOC.to_string()),
        "{}",
        same.data
    );
    write(root, "NOTES.md", "changed\n");
    let changed = project.run_traced(&dry_run(), &tracer).expect("dry run");
    assert_eq!(reason_of(&changed, "selected", DOC), "changed: NOTES.md");
}

const DOC_TEST: &str = "```\nassert_eq!(1 + 1, 2);\n```\n";

/// Runs under the tracer and returns why the doc unit was selected.
fn run_doc_unit(project: &Project, tracer: &FakeTracer) -> String {
    let report = project.run_traced(&args(), tracer).expect("traced run");
    assert!(report.failed.is_none(), "{}", report.human);
    assert!(results_passed(&report, DOC));
    reason_of(&report, "selected", DOC)
}

#[test]
fn a_new_doc_test_is_found_in_a_source_file_and_in_an_included_document() {
    let new_source = module(1).replace("pub fn", "/// ```\n/// assert!(true);\n/// ```\npub fn");
    for (path, content) in [
        ("src/a.rs", new_source.as_str()),
        ("docs/guide.md", DOC_TEST),
    ] {
        let project = Project::new();
        let root = project.root();
        write(root, "docs/guide.md", "No test yet.\n");
        write(
            root,
            "src/lib.rs",
            "#![doc = include_str!(\"../docs/guide.md\")]\npub mod a;\npub mod b;\n",
        );
        let tracer = FakeTracer::new(FakeState {
            root: project.repo.root().to_path_buf(),
            ..FakeState::default()
        });
        run_doc_unit(&project, &tracer);
        let same = project.run_traced(&dry_run(), &tracer).expect("dry run");
        assert!(ids(&same, "skipped").contains(&DOC.to_string()), "{path}");

        write(root, path, content);
        assert_eq!(run_doc_unit(&project, &tracer), format!("changed: {path}"));
        // Now it has a doc test, so it runs every time.
        let after = project.run_traced(&dry_run(), &tracer).expect("dry run");
        assert_eq!(
            reason_of(&after, "selected", DOC),
            "always runs: it ran 1 doc test, and rustdoc cannot be traced"
        );
    }
}

#[test]
fn the_doc_unit_of_a_crate_with_a_build_script_always_runs() {
    let project = Project::new();
    write(project.root(), "build.rs", "fn main() {}\n");
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        ..FakeState::default()
    });
    run_doc_unit(&project, &tracer);
    assert_eq!(
        run_doc_unit(&project, &tracer),
        "always runs: the build script of `demo` may change its docs"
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
    // Asked for its test files, this runner prints an empty list.
    write(
        root,
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\njs_runner = \"echo [] vitest\"\n",
    );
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

// ------------------------------- test files only the runner knows (DEC-081)

const JS_A: &str = "js:src/a.test.js";
const JS_CHECK: &str = "js:checks/a.js";

/// A Vitest project with one test file that phase knows by its name
/// (`src/a.test.js`) and one that only the config names (`checks/a.js`). Its
/// Vitest is a script that prints the files of [`ListProject::lists`] and writes
/// down every call; the units run in a fake tracer.
struct ListProject {
    dir: TempDir,
    tools: TempDir,
    repo: Repo,
}

impl ListProject {
    fn new() -> Self {
        let dir = TempDir::new().expect("tempdir");
        let tools = TempDir::new().expect("tools dir");
        let root = dir.path();
        git(root, &["init", "-b", "main"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "Test User"]);
        write(
            root,
            "package.json",
            r#"{"name":"demo","devDependencies":{"vitest":"^2.0.0"}}"#,
        );
        write(
            root,
            "vitest.config.js",
            "export default { test: { include: ['src/**/*.test.js', 'checks/**/*.js'] } };\n",
        );
        write(root, "src/a.js", "export const a = 1;\n");
        write(root, "src/a.test.js", "import { a } from './a.js';\n");
        write(root, "checks/a.js", "import { a } from '../src/a.js';\n");

        let file = |name: &str| tools.path().join(name).to_string_lossy().into_owned();
        let (calls, fail, list) = (file("calls.txt"), file("fail"), file("list.json"));
        let (script, text, start) = if cfg!(windows) {
            let text = format!(
                "@echo off\r\necho %*>> \"{calls}\"\r\nif exist \"{fail}\" goto fail\r\ntype \"{list}\"\r\nexit /b 0\r\n:fail\r\necho CACError: Unknown option --filesOnly 1>&2\r\nexit /b 1\r\n"
            );
            ("vitest.cmd", text, "")
        } else {
            let text = format!(
                "echo \"$*\" >> '{calls}'\nif [ -e '{fail}' ]; then\n  echo 'CACError: Unknown option --filesOnly' >&2\n  exit 1\nfi\ncat '{list}'\n"
            );
            ("vitest.sh", text, "sh ")
        };
        write(tools.path(), script, &text);
        let runner = format!("{start}\"{}\"", file(script));
        write(
            root,
            "phase.toml",
            &format!("live_check_cmd = \"true\"\n\n[test_select]\njs_runner = {runner:?}\n"),
        );
        git(root, &["add", "."]);
        git(root, &["commit", "-m", "initial commit"]);
        let repo = Repo::discover(root).expect("discover repo");
        let project = Self { dir, tools, repo };
        project.lists(&["src/a.test.js", "checks/a.js"]);
        project
    }

    fn write(&self, rel: &str, content: &str) {
        write(self.dir.path(), rel, content);
    }

    /// The runner answers with these files from now on.
    fn lists(&self, files: &[&str]) {
        let entries: Vec<serde_json::Value> = files
            .iter()
            .map(|file| json!({ "file": under(self.repo.root(), file).to_string_lossy() }))
            .collect();
        write(self.tools.path(), "list.json", &json!(entries).to_string());
        let _ = fs::remove_file(self.tools.path().join("fail"));
    }

    /// The runner cannot list its test files from now on.
    fn cannot_list(&self) {
        write(self.tools.path(), "fail", "");
    }

    /// How many times the runner was asked.
    fn asked(&self) -> usize {
        let calls = fs::read_to_string(self.tools.path().join("calls.txt")).unwrap_or_default();
        for call in calls.lines() {
            assert_eq!(call.trim(), "list --filesOnly --json");
        }
        calls.lines().count()
    }

    fn run(&self, args: &TestChangedArgs) -> Report {
        let ctx = Ctx {
            json: true,
            dir: self.dir.path().to_path_buf(),
            quiet: true,
        };
        let tracer = FakeTracer::new(FakeState {
            root: self.repo.root().to_path_buf(),
            ..FakeState::default()
        });
        let report = run_with_tracer(args, &ctx, &tracer.factory()).expect("run");
        assert!(report.failed.is_none(), "{}", report.human);
        report
    }

    /// The ids of every unit that a dry run knows, sorted.
    fn units(&self) -> Vec<String> {
        let report = self.run(&dry_run());
        let mut units = ids(&report, "selected");
        units.extend(ids(&report, "skipped"));
        units.sort();
        units
    }
}

#[test]
fn a_test_file_that_only_the_runner_names_gets_a_unit_and_the_runner_is_asked_once() {
    let project = ListProject::new();

    // No dry run asks the runner: it says what it does not know.
    let before = project.run(&dry_run());
    assert_eq!(ids(&before, "selected"), [JS_A]);
    assert!(
        before.human.contains(
            "The runner of the js project in the repository root was not asked for its test files yet; the next run asks it."
        ),
        "{}",
        before.human
    );
    let explained = project.run(&explain(&["checks/a.js"]));
    assert!(
        explained.human.contains("was not asked for its test files"),
        "{}",
        explained.human
    );
    assert_eq!(project.asked(), 0);

    let first = project.run(&args());
    assert_eq!(ids(&first, "selected"), [JS_CHECK, JS_A]);
    assert!(results_passed(&first, JS_CHECK), "{}", first.data);
    assert_eq!(project.asked(), 1);
    let listed = &first.data["test_files"][0];
    assert_eq!(listed["asked"], true, "{listed}");
    assert_eq!(listed["files"], 2, "{listed}");
    assert_eq!(listed["error"], json!(null), "{listed}");

    // Nothing the answer depends on changed: neither a run nor a dry run asks.
    let second = project.run(&args());
    assert!(ids(&second, "selected").is_empty(), "{}", second.data);
    assert_eq!(project.units(), [JS_CHECK, JS_A]);
    let quiet = project.run(&dry_run());
    assert!(
        !quiet.human.contains("the next run asks"),
        "{}",
        quiet.human
    );
    // The unit has the import graph of a normal test file.
    let explained = project.run(&explain(&["src/a.js"]));
    assert!(
        explained
            .human
            .contains(&format!("{JS_CHECK}: static import")),
        "{}",
        explained.human
    );
    assert_eq!(project.asked(), 1);

    // --all and --audit always ask.
    let all = project.run(&all_args());
    assert_eq!(project.asked(), 2);
    assert_eq!(all.data["not_proven"], json!([]));
    assert!(!all.human.contains("not proven"), "{}", all.human);
    project.run(&audit());
    assert_eq!(project.asked(), 3);
}

#[test]
fn the_runner_is_asked_again_when_the_config_or_a_file_name_changed() {
    let project = ListProject::new();
    project.run(&args());
    assert_eq!(project.asked(), 1);

    // The content of a source and a new text file say nothing about tests.
    project.write("src/a.js", "export const a = 2;\n");
    project.write("notes.md", "# Notes\n");
    project.run(&args());
    assert_eq!(project.asked(), 1);

    project.write("checks/b.js", "export {};\n");
    project.lists(&["src/a.test.js", "checks/a.js", "checks/b.js"]);
    let dry = project.run(&dry_run());
    assert!(
        dry.human.contains(
            "The list of test files of the js project in the repository root is out of date (from "
        ),
        "{}",
        dry.human
    );
    assert_eq!(project.asked(), 1);
    // The last answer still counts.
    assert_eq!(project.units(), [JS_CHECK, JS_A]);
    let new_file = project.run(&args());
    assert_eq!(ids(&new_file, "selected"), ["js:checks/b.js"]);
    assert_eq!(project.asked(), 2);

    project.write(
        "vitest.config.js",
        "export default { test: { include: ['src/**/*.test.js'] } };\n",
    );
    project.lists(&["src/a.test.js"]);
    project.run(&args());
    assert_eq!(project.asked(), 3);
    assert_eq!(project.units(), [JS_A]);
}

#[test]
fn a_file_that_the_runner_does_not_list_keeps_its_unit() {
    let project = ListProject::new();
    project.lists(&["checks/a.js"]);
    let report = project.run(&args());
    assert_eq!(ids(&report, "selected"), [JS_CHECK, JS_A]);

    project.lists(&[]);
    project.run(&all_args());
    assert_eq!(project.units(), [JS_A]);
}

#[test]
fn a_runner_that_cannot_list_is_a_warning_and_nothing_is_proven() {
    let project = ListProject::new();
    project.cannot_list();

    let run = project.run(&args());
    let warning =
        "warning: the runner of the js project in the repository root cannot list its test files";
    assert!(run.human.contains(warning), "{}", run.human);
    assert!(
        run.human.contains("CACError: Unknown option --filesOnly"),
        "{}",
        run.human
    );
    assert!(!run.human.contains("not proven"), "{}", run.human);
    assert_eq!(ids(&run, "selected"), [JS_A]);
    assert_eq!(project.asked(), 1);

    // The failure is not kept as an answer.
    let again = project.run(&args());
    assert!(again.human.contains(warning), "{}", again.human);
    assert_eq!(project.asked(), 2);

    for whole in [all_args(), audit()] {
        let report = project.run(&whole);
        assert!(report.human.contains(warning), "{}", report.human);
        assert!(
            report.human.contains(
                "It is not proven that every test file was found: the runner cannot list those of the js project in the repository root"
            ),
            "{}",
            report.human
        );
        assert_eq!(
            report.data["not_proven"],
            json!(["the js project in the repository root"])
        );
    }

    // The last good answer stays in use when a later one fails.
    project.lists(&["src/a.test.js", "checks/a.js"]);
    project.run(&args());
    assert_eq!(project.units(), [JS_CHECK, JS_A]);
    project.write("vitest.config.js", "export default {};\n");
    project.cannot_list();
    let stale = project.run(&args());
    assert!(stale.human.contains(warning), "{}", stale.human);
    assert_eq!(project.units(), [JS_CHECK, JS_A]);
}

#[test]
fn listed_files_without_a_unit_are_named() {
    let project = ListProject::new();
    project.write(".gitignore", "dist/\n");
    project.write("dist/a.js", "export {};\n");
    project.write("legacy/old.js", "export {};\n");
    // Known by its name, so it has a unit in an ignored folder too.
    project.write("legacy/b.test.js", "export {};\n");
    let toml = fs::read_to_string(project.dir.path().join("phase.toml")).expect("phase.toml");
    project.write("phase.toml", &format!("{toml}ignore = [\"legacy/\"]\n"));
    project.lists(&[
        "src/a.test.js",
        "dist/a.js",
        "legacy/old.js",
        "legacy/b.test.js",
    ]);

    // The second run names them too, although it does not ask.
    for _ in 0..2 {
        let report = project.run(&args());
        for line in [
            "Test files of the js project in the repository root without a unit, because git does not list them: dist/a.js",
            "Test files of the js project in the repository root without a unit, because [test_select] ignore matches them: legacy/old.js",
        ] {
            assert!(report.human.contains(line), "{}", report.human);
        }
    }
    assert_eq!(project.asked(), 1);
    assert_eq!(project.units(), ["js:legacy/b.test.js", JS_A]);
}

#[test]
fn the_stamp_rule_counts_a_stack_whose_only_tests_the_runner_names() {
    let project = ListProject::new();
    fs::remove_file(project.dir.path().join("src/a.test.js")).expect("remove the named test");
    project.lists(&["checks/a.js"]);
    let has_js = || {
        let config = phase::config::load_discovered(project.repo.root())
            .expect("load phase.toml")
            .expect("phase.toml");
        let found = phase::select::rule::found_stacks(project.repo.root(), &config, |_| true)
            .expect("search the tests");
        found.iter().any(|found| found.stack == Stack::Js)
    };

    assert!(!has_js());
    let report = project.run(&args());
    assert_eq!(ids(&report, "selected"), [JS_CHECK]);
    assert!(has_js());
    assert_eq!(project.asked(), 1);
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
        ignored: BTreeSet::new(),
        env: current_env_digest(),
        untraceable: untraceable.map(ToString::to_string),
        phase_version: None,
        build_inputs: true,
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

// ------------------------------------ clash detection & retry ladder (T-216)

fn all_args() -> TestChangedArgs {
    TestChangedArgs {
        all: true,
        ..TestChangedArgs::default()
    }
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

fn wrote(path: &str) -> SerialCause {
    SerialCause::Clash {
        path: path.to_string(),
        kind: ClashKind::Wrote,
    }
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

    run_both_writing(&project, &["other/.lock"], &[]);
    assert_eq!(
        project.store().serial_cause(PY_A),
        Some(&wrote("other/.lock"))
    );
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
fn a_rust_unit_that_fails_only_under_the_tracer_is_tried_again_with_a_new_executable() {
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
    write(root, "src/a.rs", &module(7));
    assert!(run());
    assert!(!run());
}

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

// ----------------------------- shared Flutter calls (T-329, DEC-078)

const FLUTTER_PUBSPEC: &str = "dependencies:\n  flutter:\n    sdk: flutter\n";

/// A temporary git repository with a Flutter package in its root. Each test
/// file `test/<name>_test.dart` imports `lib/<name>.dart` and reads
/// `test/fixtures/<name>.json`. No file imports `lib/registrant.dart`, which
/// the compiler reads in every call.
struct FlutterProject {
    dir: TempDir,
    repo: Repo,
}

impl FlutterProject {
    /// `select` is the content of `[test_select]`.
    fn new(names: &[&str], select: &str) -> Self {
        Self::with_pubspec(names, select, FLUTTER_PUBSPEC)
    }

    fn with_pubspec(names: &[&str], select: &str, dependencies: &str) -> Self {
        let dir = TempDir::new().expect("tempdir");
        let root = dir.path();
        git(root, &["init", "-b", "main"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "Test User"]);
        write(
            root,
            "phase.toml",
            &format!("live_check_cmd = \"true\"\n\n[test_select]\n{select}\n"),
        );
        write(root, "lib/registrant.dart", "void register() {}\n");
        let project = Self {
            repo: Repo::discover(root).expect("discover repo"),
            dir,
        };
        project.add_package("", names, dependencies);
        project
    }

    /// Commits a package in folder `folder` (empty or ending with `/`).
    fn add_package(&self, folder: &str, names: &[&str], dependencies: &str) {
        let root = self.root();
        write(
            root,
            &format!("{folder}pubspec.yaml"),
            &format!("name: demo\n{dependencies}"),
        );
        for name in names {
            write(
                root,
                &format!("{folder}lib/{name}.dart"),
                "int value() => 1;\n",
            );
            write(
                root,
                &format!("{folder}test/{name}_test.dart"),
                &format!("import 'package:demo/{name}.dart';\n\nvoid main() {{}}\n"),
            );
            write(root, &format!("{folder}test/fixtures/{name}.json"), "{}\n");
        }
        git(root, &["add", "."]);
        git(root, &["commit", "-m", "add a package"]);
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    /// What the runs of the test files `names` in the root package observe.
    fn state(&self, names: &[&str]) -> FakeState {
        FakeState {
            root: self.repo.root().to_path_buf(),
            reads: names
                .iter()
                .map(|name| {
                    let reads = [
                        format!("lib/{name}.dart"),
                        format!("test/fixtures/{name}.json"),
                    ];
                    (test_file(name), reads.to_vec())
                })
                .collect(),
            shared_reads: strings(&["pubspec.yaml", "lib/registrant.dart"]),
            shared_written: strings(&["build/unit_test_assets/manifest.json"]),
            ..FakeState::default()
        }
    }

    fn run(&self, args: &TestChangedArgs, tracer: &FakeTracer, untraced: &FakeUntraced) -> Report {
        let ctx = Ctx {
            json: true,
            dir: self.root().to_path_buf(),
            quiet: true,
        };
        run_with_runners(args, &ctx, &tracer.factory(), &untraced.runner()).expect("run")
    }

    fn store(&self) -> PassStore {
        PassStore::load(&self.repo.phase_dir()).expect("load store")
    }

    /// The repository files the last pass of `name` read.
    fn reads(&self, name: &str) -> BTreeSet<String> {
        let store = self.store();
        let record = store
            .get(&dart_id(name))
            .unwrap_or_else(|| panic!("{name} has no pass record"));
        let traced = record.trace.as_ref().expect("a traced pass");
        assert_eq!(traced.untraceable, None, "{name}");
        traced
            .observations
            .keys()
            .filter_map(|observation| match observation {
                Observation::Read(path) => Some(path.clone()),
                _ => None,
            })
            .collect()
    }

    /// The names of the test files marked serial.
    fn serial(&self) -> Vec<String> {
        let store = self.store();
        let serial = store.serial().iter();
        serial
            .map(|id| {
                let file = id.rsplit('/').next().unwrap_or(id);
                file.trim_end_matches("_test.dart").to_string()
            })
            .collect()
    }
}

fn test_file(name: &str) -> String {
    format!("test/{name}_test.dart")
}

fn dart_id(name: &str) -> String {
    format!("dart:{}", test_file(name))
}

fn dart_ids(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| dart_id(name)).collect()
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(ToString::to_string).collect()
}

fn files_of(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| test_file(name)).collect()
}

/// What a test file `name` read when its trace is exact.
fn own_reads(name: &str) -> BTreeSet<String> {
    BTreeSet::from([
        "lib/registrant.dart".to_string(),
        format!("lib/{name}.dart"),
        "pubspec.yaml".to_string(),
        test_file(name),
        format!("test/fixtures/{name}.json"),
    ])
}

/// The names of the test files of each traced call, in the order of the calls.
fn calls_of(tracer: &FakeTracer) -> Vec<String> {
    tracer
        .calls()
        .iter()
        .map(|call| {
            FakeTracer::test_files(&call.command)
                .iter()
                .map(|file| {
                    file.trim_start_matches("test/")
                        .trim_end_matches("_test.dart")
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

#[test]
fn flutter_files_share_one_traced_call_and_each_has_its_own_record() {
    let names = ["a", "b", "c", "d", "e", "f"];
    let project = FlutterProject::new(&names, "jobs = 4");
    let tracer = FakeTracer::new(project.state(&names));
    let untraced = FakeUntraced::new(&[]);

    let first = project.run(&args(), &tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);
    assert!(first.data["warning"].is_null(), "{}", first.data);
    assert_eq!(calls_of(&tracer), ["a b c d e f"]);
    let command = &tracer.calls()[0].command;
    assert!(
        command.starts_with("flutter test --reporter json test/a_test.dart "),
        "{command}"
    );
    assert_eq!(ids(&first, "results"), dart_ids(&names));
    for name in names {
        assert!(results_passed(&first, &dart_id(name)), "{name}");
        assert_eq!(project.reads(name), own_reads(name), "{name}");
    }
    // Every file has the path the tool writes: that is no clash.
    assert_eq!(project.serial(), Vec::<String>::new());

    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert!(ids(&dry, "selected").is_empty(), "{}", dry.human);

    // A fixture that one file reads selects only that file.
    write(project.root(), "test/fixtures/c.json", "{\"changed\": 1}\n");
    let second = project.run(&args(), &tracer, &untraced);
    assert_eq!(ids(&second, "results"), [dart_id("c")], "{}", second.human);
    // So does a source that only one file imports.
    write(project.root(), "lib/b.dart", "int value() => 2;\n");
    let third = project.run(&args(), &tracer, &untraced);
    assert_eq!(ids(&third, "results"), [dart_id("b")], "{}", third.human);
    assert_eq!(calls_of(&tracer), ["a b c d e f", "c", "b"]);

    // The compiler read a source that no file imports for all of them.
    write(
        project.root(),
        "lib/registrant.dart",
        "void register() {}\n\n",
    );
    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), dart_ids(&names));

    let audited = project.run(&audit(), &tracer, &untraced);
    assert!(audited.failed.is_none(), "{}", audited.human);
    assert_eq!(calls_of(&tracer)[3..], ["a b c d e f"]);
    assert!(untraced.calls().is_empty(), "{:?}", untraced.calls());
}

#[test]
fn a_dart_source_only_an_unselected_test_imports_does_not_count_for_the_call() {
    let names = ["a", "b", "c"];
    let project = FlutterProject::new(&names, "jobs = 4");
    let tracer = FakeTracer::new(project.state(&names));
    let untraced = FakeUntraced::new(&[]);

    let first = project.run(&args(), &tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);
    assert_eq!(calls_of(&tracer), ["a b c"]);

    // Edit a and b so only they run in the next shared call; c stays unselected.
    // With a warm build cache, the compiler also reads lib/c.dart (imported only
    // by c) as well as lib/registrant.dart (imported by nobody).
    write(project.root(), "lib/a.dart", "int value() => 2;\n");
    write(project.root(), "lib/b.dart", "int value() => 2;\n");
    let mut warm_state = project.state(&names);
    warm_state.shared_reads.push("lib/c.dart".to_string());
    let warm = FakeTracer::new(warm_state);

    let second = project.run(&args(), &warm, &untraced);
    assert!(second.failed.is_none(), "{}", second.human);
    assert_eq!(calls_of(&warm), ["a b"]);
    assert_eq!(project.reads("a"), own_reads("a"));
    assert_eq!(project.reads("b"), own_reads("b"));

    // Changing lib/c.dart selects only c, not a or b.
    write(project.root(), "lib/c.dart", "int value() => 2;\n");
    let dry = project.run(&dry_run(), &warm, &untraced);
    assert_eq!(ids(&dry, "selected"), [dart_id("c")], "{}", dry.human);
    assert_eq!(ids(&dry, "skipped"), dart_ids(&["a", "b"]), "{}", dry.human);

    // Changing lib/registrant.dart (in nobody's graph) still selects every file.
    write(
        project.root(),
        "lib/registrant.dart",
        "void register() {}\n\n",
    );
    let dry = project.run(&dry_run(), &warm, &untraced);
    assert_eq!(ids(&dry, "selected"), dart_ids(&names), "{}", dry.human);
}

#[test]
fn a_failing_file_and_one_that_does_not_compile_do_not_touch_the_others() {
    let names = ["a", "b", "c", "d"];
    let project = FlutterProject::new(&names, "jobs = 4");
    let tracer = FakeTracer::new(FakeState {
        failing: files_of(&["b", "c"]),
        without_process: files_of(&["c"]),
        ..project.state(&names)
    });
    let untraced = FakeUntraced::new(&["test/b_test.dart", "test/c_test.dart"]);

    let report = project.run(&args(), &tracer, &untraced);
    let failure = report.failed.as_deref().expect("the run failed");
    assert!(failure.starts_with("2 test unit(s) failed"), "{failure}");
    assert!(report.data["warning"].is_null(), "{}", report.data);
    // Only the two failed files run again: alone traced, then alone untraced.
    assert_eq!(calls_of(&tracer), ["a b c d", "b", "c"]);
    assert_eq!(untraced.calls().len(), 2, "{:?}", untraced.calls());
    for (name, passed) in names.into_iter().zip([true, false, false, true]) {
        assert_eq!(results_passed(&report, &dart_id(name)), passed, "{name}");
        assert_eq!(project.store().is_failed(&dart_id(name)), !passed, "{name}");
    }
    assert_eq!(project.reads("a"), own_reads("a"));
    assert_eq!(project.reads("d"), own_reads("d"));
    assert_eq!(project.serial(), Vec::<String>::new());

    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), dart_ids(&["b", "c"]));
}

#[test]
fn a_file_that_fails_only_in_the_shared_call_is_marked_serial_and_then_runs_alone() {
    // One worker: the files of one call still run side by side.
    for jobs in ["jobs = 1", "jobs = 4"] {
        let names = ["a", "b", "c"];
        let project = FlutterProject::new(&names, jobs);
        let tracer = FakeTracer::new(FakeState {
            fail_when_shared: files_of(&["b"]),
            ..project.state(&names)
        });
        let untraced = FakeUntraced::new(&[]);

        let first = project.run(&args(), &tracer, &untraced);
        assert!(first.failed.is_none(), "{}", first.human);
        assert_eq!(calls_of(&tracer), ["a b c", "b"], "{jobs}");
        assert_eq!(project.serial(), ["b"], "{jobs}");
        assert_eq!(project.reads("b"), own_reads("b"));

        let second = project.run(&all_args(), &tracer, &untraced);
        assert!(second.failed.is_none(), "{}", second.human);
        assert_eq!(calls_of(&tracer)[2..], ["a c", "b"], "{jobs}");
        assert!(untraced.calls().is_empty(), "{:?}", untraced.calls());
    }
}

#[test]
fn a_shared_call_that_dies_records_nothing_and_its_files_run_one_by_one() {
    let names = ["a", "b", "c"];
    let project = FlutterProject::new(&names, "jobs = 4");
    let tracer = FakeTracer::new(FakeState {
        dies_when_shared: true,
        failing: files_of(&["c"]),
        ..project.state(&names)
    });
    let untraced = FakeUntraced::new(&["test/c_test.dart"]);

    let report = project.run(&args(), &tracer, &untraced);
    assert_eq!(calls_of(&tracer), ["a b c", "a", "b", "c"]);
    assert!(results_passed(&report, &dart_id("a")));
    assert!(results_passed(&report, &dart_id("b")));
    assert!(!results_passed(&report, &dart_id("c")));
    assert_eq!(ids(&report, "results").len(), 3, "{}", report.data);
    // Nothing shows which file is to blame.
    assert_eq!(project.serial(), Vec::<String>::new());
}

#[test]
fn only_dart_sources_are_divided_when_the_trace_cannot_be_split() {
    let names = ["a", "b", "c"];
    let unusable = |state: FakeState| FakeState {
        split_error: Some("a tester hides its file".to_string()),
        ..state
    };
    let stray = |state: FakeState| FakeState {
        stray_file: Some("elsewhere/x_test.dart".to_string()),
        ..state
    };
    let cases: [(&str, &dyn Fn(FakeState) -> FakeState); 2] = [
        ("a tester hides its file", &unusable),
        ("which is not a file of the call", &stray),
    ];
    for (reason, change) in cases {
        let project = FlutterProject::new(&names, "jobs = 4");
        // a and b would clash, but without a split nobody knows who wrote it.
        let mut state = project.state(&names);
        state
            .written
            .insert(test_file("a"), strings(&["shared/state.txt"]));
        state
            .absent
            .insert(test_file("b"), strings(&["shared/state.txt"]));
        let tracer = FakeTracer::new(change(state));
        let untraced = FakeUntraced::new(&[]);

        let report = project.run(&args(), &tracer, &untraced);
        assert!(report.failed.is_none(), "{}", report.human);
        assert_eq!(calls_of(&tracer), ["a b c"]);
        let warning = report.data["warning"].as_str().expect("a warning");
        assert!(warning.contains(reason), "{warning}");
        assert!(warning.contains("divided by imports"), "{warning}");
        // Every data file, but not the Dart sources of the other tests.
        for name in names {
            let mut expected = own_reads(name);
            expected.extend(names.map(|other| format!("test/fixtures/{other}.json")));
            assert_eq!(project.reads(name), expected, "{name}");
        }
        assert_eq!(project.serial(), Vec::<String>::new());

        write(project.root(), "lib/b.dart", "int value() => 2;\n");
        let dry = project.run(&dry_run(), &tracer, &untraced);
        assert_eq!(ids(&dry, "selected"), [dart_id("b")], "{}", dry.human);
        write(project.root(), "lib/b.dart", "int value() => 1;\n");

        write(project.root(), "test/fixtures/c.json", "{\"changed\": 1}\n");
        let dry = project.run(&dry_run(), &tracer, &untraced);
        assert_eq!(ids(&dry, "selected"), dart_ids(&names));
    }
}

#[test]
fn a_dart_source_read_while_a_test_runs_counts_for_every_file_of_an_unsplit_call() {
    let names = ["a", "b", "c"];
    let unusable = |state: FakeState| FakeState {
        split_error: Some("a tester hides its file".to_string()),
        ..state
    };
    let stray = |state: FakeState| FakeState {
        stray_file: Some("elsewhere/x_test.dart".to_string()),
        ..state
    };
    let cases: [&dyn Fn(FakeState) -> FakeState; 2] = [&unusable, &stray];
    for change in cases {
        let project = FlutterProject::new(&names, "jobs = 4");
        // The test in a reads lib/b.dart as text and does not import it.
        let tracer = FakeTracer::new(change(FakeState {
            runtime_reads: BTreeMap::from([(test_file("a"), strings(&["lib/b.dart"]))]),
            ..project.state(&names)
        }));
        let untraced = FakeUntraced::new(&[]);

        let report = project.run(&args(), &tracer, &untraced);
        assert!(report.failed.is_none(), "{}", report.human);
        assert_eq!(calls_of(&tracer), ["a b c"]);
        let warning = report.data["warning"].as_str().expect("a warning");
        assert!(warning.contains("divided by imports"), "{warning}");

        write(project.root(), "lib/b.dart", "int value() => 2;\n");
        let dry = project.run(&dry_run(), &tracer, &untraced);
        assert_eq!(ids(&dry, "selected"), dart_ids(&names), "{}", dry.human);
        write(project.root(), "lib/b.dart", "int value() => 1;\n");

        // lib/c.dart was only compiled.
        write(project.root(), "lib/c.dart", "int value() => 2;\n");
        let dry = project.run(&dry_run(), &tracer, &untraced);
        assert_eq!(ids(&dry, "selected"), [dart_id("c")], "{}", dry.human);
    }
}

#[test]
fn no_dart_source_is_left_out_when_the_test_programs_are_not_known() {
    let names = ["a", "b", "c"];
    let project = FlutterProject::new(&names, "jobs = 4");
    let tracer = FakeTracer::new(FakeState {
        split_error: Some("this tracer cannot split".to_string()),
        testers_unknown: true,
        ..project.state(&names)
    });
    let untraced = FakeUntraced::new(&[]);

    let report = project.run(&args(), &tracer, &untraced);
    assert!(report.failed.is_none(), "{}", report.human);
    assert_eq!(calls_of(&tracer), ["a b c"]);
    let warning = report.data["warning"].as_str().expect("a warning");
    assert!(warning.contains("this tracer cannot split"), "{warning}");
    assert!(
        warning.ends_with("each file gets everything the call observed"),
        "{warning}"
    );
    let everything: BTreeSet<String> = names.iter().flat_map(|name| own_reads(name)).collect();
    for name in names {
        assert_eq!(project.reads(name), everything, "{name}");
    }

    write(project.root(), "lib/b.dart", "int value() => 2;\n");
    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), dart_ids(&names), "{}", dry.human);
}

#[test]
fn a_file_that_is_skipped_as_a_whole_has_no_process_and_the_call_is_still_split() {
    let names = ["a", "b", "c"];
    let project = FlutterProject::new(&names, "jobs = 4");
    let tracer = FakeTracer::new(FakeState {
        without_process: files_of(&["c"]),
        ..project.state(&names)
    });

    let report = project.run(&args(), &tracer, &FakeUntraced::new(&[]));
    assert!(report.failed.is_none(), "{}", report.human);
    assert!(report.data["warning"].is_null(), "{}", report.data);
    assert_eq!(calls_of(&tracer), ["a b c"]);
    assert_eq!(project.reads("a"), own_reads("a"));
    assert_eq!(project.reads("b"), own_reads("b"));
    let mut without_fixture = own_reads("c");
    without_fixture.remove("test/fixtures/c.json");
    assert_eq!(project.reads("c"), without_fixture);
}

#[test]
fn files_that_clash_in_a_call_or_across_calls_are_marked_serial() {
    let names = ["a", "b", "c", "d"];
    let project = FlutterProject::new(&names, "jobs = 4");
    project.add_package("second/", &["x", "y"], FLUTTER_PUBSPEC);
    let state = |project: &FlutterProject| {
        let mut state = project.state(&names);
        // a and b clash in one call; c clashes with x of the other package.
        for (file, path) in [("a", "shared/one.txt"), ("c", "shared/two.txt")] {
            state.written.insert(test_file(file), strings(&[path]));
        }
        for (file, path) in [("b", "shared/one.txt"), ("x", "shared/two.txt")] {
            state.absent.insert(test_file(file), strings(&[path]));
        }
        state
    };
    let tracer = FakeTracer::new(state(&project));
    let untraced = FakeUntraced::new(&[]);

    let first = project.run(&args(), &tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);
    let calls: BTreeSet<String> = calls_of(&tracer).into_iter().collect();
    assert_eq!(
        calls,
        BTreeSet::from(["a b c d".to_string(), "x y".to_string()])
    );
    assert_eq!(project.serial(), ["x", "a", "b", "c"]);

    // Alone, the compiler reads other sources (its cache holds those of every
    // test file). That is no reason to lift the mark.
    let mut warm = state(&project);
    warm.shared_reads
        .extend(strings(&["lib/b.dart", "lib/c.dart", "lib/d.dart"]));
    let warm = FakeTracer::new(warm);
    project.run(&all_args(), &warm, &untraced);
    let mut calls = calls_of(&warm);
    calls.sort();
    assert_eq!(calls, ["a", "b", "c", "d", "x", "y"]);
    assert_eq!(project.serial(), ["x", "a", "b", "c"]);

    // a no longer writes the file: its mark goes.
    let mut quiet = state(&project);
    quiet.written.remove(&test_file("a"));
    project.run(&all_args(), &FakeTracer::new(quiet), &untraced);
    assert_eq!(project.serial(), ["x", "b", "c"]);
}

#[test]
fn a_long_list_of_flutter_files_runs_in_several_calls_that_never_overlap() {
    let names: Vec<String> = (0..120)
        .map(|n| format!("some_feature_page_with_a_rather_long_name_and_number_{n:03}"))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let project = FlutterProject::new(&names, "jobs = 4");
    let tracer = FakeTracer::new(FakeState {
        delay: Duration::from_millis(100),
        ..project.state(&names)
    });

    let report = project.run(&args(), &tracer, &FakeUntraced::new(&[]));
    assert!(report.failed.is_none(), "{}", report.human);
    let calls = tracer.calls();
    assert!(calls.len() > 1, "{calls:?}");
    assert!(
        calls
            .iter()
            .all(|call| call.command.len() <= MAX_COMMAND_CHARS)
    );
    assert_eq!(tracer.peak(), 1, "two calls of one package overlapped");
    let mut files: Vec<String> = calls
        .iter()
        .flat_map(|call| FakeTracer::test_files(&call.command))
        .collect();
    files.sort();
    let expected: Vec<String> = names.iter().map(|name| test_file(name)).collect();
    assert_eq!(files, expected);
}

#[test]
fn dart_packages_and_dart_batch_off_keep_one_call_per_file() {
    let names = ["a", "b", "c"];
    let dart = "dev_dependencies:\n  test: ^1.25.0\n";
    for (select, pubspec, tool) in [
        ("jobs = 4", dart, "dart test "),
        (
            "jobs = 4\ndart_batch = false",
            FLUTTER_PUBSPEC,
            "flutter test ",
        ),
    ] {
        let project = FlutterProject::with_pubspec(&names, select, pubspec);
        let tracer = FakeTracer::new(project.state(&names));
        let report = project.run(&args(), &tracer, &FakeUntraced::new(&[]));
        assert!(report.failed.is_none(), "{}", report.human);
        assert_eq!(calls_of(&tracer), names, "{select}");
        assert_eq!(tracer.peak(), 1, "{select}");
        for call in tracer.calls() {
            assert!(call.command.starts_with(tool), "{}", call.command);
        }
        if pubspec == FLUTTER_PUBSPEC {
            // Every call writes the build cache of the package. Marked serial
            // for it, the files could not share a call later.
            assert_eq!(project.serial(), Vec::<String>::new());
        }
    }
}

#[test]
fn serial_marks_of_phase_1_8_do_not_keep_flutter_files_out_of_a_shared_call() {
    let names = ["a", "b", "c"];
    let project = FlutterProject::new(&names, "jobs = 4");
    let tracer = FakeTracer::new(project.state(&names));
    let untraced = FakeUntraced::new(&[]);
    project.run(&args(), &tracer, &untraced);

    let path = PassStore::path_in(&project.repo.phase_dir());
    let text = fs::read_to_string(&path).expect("the pass store");
    let mut store: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    store["serial"] = json!(dart_ids(&names));
    fs::write(&path, store.to_string()).expect("write the pass store");

    let report = project.run(&all_args(), &tracer, &untraced);
    assert!(report.failed.is_none(), "{}", report.human);
    assert_eq!(calls_of(&tracer), ["a b c", "a b c"]);
}

/// `tracer = "off"` with the real shell and a `flutter.bat` that reports every
/// file it is given as passed.
#[cfg(windows)]
#[test]
fn an_untraced_flutter_run_splits_a_long_list_too() {
    let names: Vec<String> = (0..120)
        .map(|n| format!("some_feature_page_with_a_rather_long_name_and_number_{n:03}"))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let project = FlutterProject::new(&names, "tracer = \"off\"");
    let tools = TempDir::new().expect("tempdir");
    write(
        tools.path(),
        "flutter.bat",
        "@echo off\r\n\
         setlocal enabledelayedexpansion\r\n\
         echo call>>\"%~dp0calls.txt\"\r\n\
         set /a id=0\r\n\
         for %%f in (%*) do if \"%%~xf\"==\".dart\" (\r\n\
         \x20 echo {\"type\":\"suite\",\"suite\":{\"id\":!id!,\"path\":\"%%~f\"},\"time\":0}\r\n\
         \x20 set /a id+=1\r\n\
         )\r\n\
         echo {\"type\":\"done\",\"success\":true,\"time\":1}\r\n",
    );
    // phase needs todo and dossier; bare names only find programs on Windows.
    let source = tools.path().join("fake_tool.rs");
    fs::write(
        &source,
        r#"fn main() { println!("{{\"ok\": true, \"data\": {{\"running_version\": \"99.0.0\"}}}}"); }"#,
    )
    .expect("write the fake tool");
    let todo = tools.path().join("todo.exe");
    let built = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg("--edition=2021")
        .arg("-o")
        .arg(&todo)
        .arg(&source)
        .output()
        .expect("run rustc");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    fs::copy(&todo, tools.path().join("dossier.exe")).expect("copy the fake tool");
    let mut paths = vec![tools.path().to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));

    let output = Command::new(env!("CARGO_BIN_EXE_phase"))
        .arg("--dir")
        .arg(project.root())
        .arg("test-changed")
        .env("PATH", std::env::join_paths(paths).expect("PATH"))
        .env("PHASE_QUEUE_DIR", tools.path().join("queue"))
        .env_remove("PHASE_QUEUE_TOKEN")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run phase");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let steps: Vec<&str> = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("PHASE-STEP "))
        .collect();
    let expected: Vec<String> = names
        .iter()
        .map(|name| format!("{} ok 0.000", dart_id(name)))
        .collect();
    assert_eq!(steps, expected);
    let calls = fs::read_to_string(tools.path().join("calls.txt")).expect("the calls");
    assert_eq!(calls.lines().count(), 2, "{calls}");
}

// ------------------------------- outputs are not inputs (T-228)

/// A file outside the repository (and outside the temp folder, which the
/// trace drops) that belongs to one test of this project, created with
/// `content`.
fn outside_log(project: &PyProject, content: &str) -> PathBuf {
    let name = project
        .root()
        .file_name()
        .expect("project folder name")
        .to_string_lossy()
        .into_owned();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("t228-{name}"));
    fs::create_dir_all(&dir).expect("create the log folder");
    let log = dir.join("app.log");
    fs::write(&log, content).expect("write the log");
    log
}

#[test]
fn a_file_a_unit_reads_and_writes_is_its_output_and_does_not_select_it() {
    let project = PyProject::new(&[], None);
    let log = outside_log(&project, "run 1\n");
    let raw = log.to_string_lossy().into_owned();
    let state = |project: &PyProject| FakeState {
        root: project.repo.root().to_path_buf(),
        reads: BTreeMap::from([
            ("tests/test_a.py".to_string(), vec!["src/a.py".to_string()]),
            ("tests/test_b.py".to_string(), vec!["src/b.py".to_string()]),
        ]),
        // test_a reads and rewrites the log on every run; test_b only reads it.
        raw_reads: BTreeMap::from([
            ("tests/test_a.py".to_string(), vec![raw.clone()]),
            ("tests/test_b.py".to_string(), vec![raw.clone()]),
        ]),
        raw_written: BTreeMap::from([("tests/test_a.py".to_string(), vec![raw.clone()])]),
        ..FakeState::default()
    };
    let tracer = FakeTracer::new(state(&project));

    let first = project.run(&args(), &tracer.factory()).expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);
    assert!(results_passed(&first, PY_A));
    assert!(results_passed(&first, PY_B));

    // The log changes after the runs (another unit, the app, a later run).
    fs::write(&log, "a much longer second line of log text\n").expect("rewrite the log");
    let second = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&second, "skipped"), [PY_A], "{}", second.human);
    assert_eq!(ids(&second, "selected"), [PY_B], "{}", second.human);
    let _ = fs::remove_dir_all(log.parent().expect("log folder"));
}

#[test]
fn a_unit_keeps_its_own_test_file_as_a_read_even_when_the_run_writes_it() {
    let project = PyProject::new(&[], None);
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        reads: BTreeMap::from([("tests/test_a.py".to_string(), vec!["src/a.py".to_string()])]),
        written: BTreeMap::from([(
            "tests/test_a.py".to_string(),
            vec!["tests/test_a.py".to_string()],
        )]),
        ..FakeState::default()
    });

    let first = project.run(&args(), &tracer.factory()).expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);

    let store = project.store();
    let record = store.get(PY_A).expect("a pass record");
    let traced = record.trace.as_ref().expect("a traced record");
    assert_eq!(traced.untraceable, None, "{traced:?}");
    let own = "tests/test_a.py".to_string();
    assert!(
        traced
            .observations
            .contains_key(&Observation::Read(own.clone())),
        "{:?}",
        traced.observations
    );
    // The write itself stays recorded, as an output.
    assert_eq!(
        traced.observations.get(&Observation::Written(own)),
        Some(&phase::select::trace::OUTPUT.to_string())
    );
}

#[test]
fn a_project_in_an_ignored_folder_is_not_discovered() {
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test User"]);
    for project in ["app", "vendor/lib"] {
        write(
            root,
            &format!("{project}/pyproject.toml"),
            "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        );
        write(
            root,
            &format!("{project}/tests/test_x.py"),
            "def test_it():\n    assert True\n",
        );
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial commit"]);
    let repo = Repo::discover(root).expect("discover repo");
    let ctx = Ctx {
        json: true,
        dir: repo.root().to_path_buf(),
        quiet: true,
    };

    let report = run_with_tracer(&dry_run(), &ctx, &no_tracer).expect("dry run");
    assert_eq!(
        ids(&report, "selected"),
        [
            "python:app/tests/test_x.py",
            "python:vendor/lib/tests/test_x.py"
        ]
    );

    write(
        root,
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\nignore = [\"vendor/\"]\n",
    );
    let report = run_with_tracer(&dry_run(), &ctx, &no_tracer).expect("dry run");
    assert_eq!(ids(&report, "selected"), ["python:app/tests/test_x.py"]);
    assert!(ids(&report, "skipped").is_empty());
}

/// A `phase.toml` whose `[test_select] ignore` has `entries`.
fn ignoring(entries: &[&str]) -> String {
    format!("live_check_cmd = \"true\"\n\n[test_select]\nignore = {entries:?}\n")
}

/// A project that ignores `node_modules/`, whose `test_a` reads a file there.
fn project_with_packages() -> (PyProject, FakeTracer) {
    let project = PyProject::new(&[], Some(&ignoring(&["node_modules/"])));
    write(project.root(), ".gitignore", "node_modules/\n");
    write(project.root(), PACKAGE_FILE, "one\n");
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        reads: BTreeMap::from([(
            "tests/test_a.py".to_string(),
            vec!["src/a.py".to_string(), PACKAGE_FILE.to_string()],
        )]),
        ..FakeState::default()
    });
    let first = project.run(&args(), &tracer.factory()).expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);
    (project, tracer)
}

const PACKAGE_FILE: &str = "node_modules/pkg/index.js";

#[test]
fn an_ignored_file_is_not_stored_and_a_removed_entry_runs_the_unit_again() {
    let (project, tracer) = project_with_packages();
    let stored = |project: &PyProject| {
        let store = project.store();
        let trace = store.get(PY_A).and_then(|record| record.trace.clone());
        let trace = trace.expect("a traced pass");
        let file = Observation::Read(PACKAGE_FILE.to_string());
        (trace.observations.contains_key(&file), trace.ignored)
    };
    let entry = BTreeSet::from(["node_modules/".to_string()]);
    assert_eq!(stored(&project), (false, entry));

    // A change there selects nothing, and neither does a new entry.
    write(project.root(), PACKAGE_FILE, "one and two\n");
    write(
        project.root(),
        "phase.toml",
        &ignoring(&["docs/", "node_modules/"]),
    );
    let same = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&same, "skipped"), [PY_A, PY_B], "{}", same.human);

    // Only the unit that the entry left something out of runs again.
    write(project.root(), "phase.toml", &ignoring(&["docs/"]));
    let removed = project.run(&args(), &tracer.factory()).expect("run");
    assert_eq!(ids(&removed, "selected"), [PY_A], "{}", removed.human);
    assert_eq!(
        reason_of(&removed, "selected", PY_A),
        "ignore no longer has node_modules/"
    );
    assert_eq!(stored(&project), (true, BTreeSet::new()));
    let after = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&after, "skipped"), [PY_A, PY_B], "{}", after.human);

    // Now the file counts, until an entry matches it again.
    write(project.root(), PACKAGE_FILE, "one, two and three\n");
    let changed = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(
        reason_of(&changed, "selected", PY_A),
        format!("changed: {PACKAGE_FILE}")
    );
    write(project.root(), "phase.toml", &ignoring(&["node_modules/"]));
    let added = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&added, "skipped"), [PY_A, PY_B], "{}", added.human);
}

#[test]
fn explain_says_that_ignore_leaves_a_path_out() {
    let (project, tracer) = project_with_packages();
    let report = project
        .run(&explain(&[PACKAGE_FILE, "src/a.py"]), &tracer.factory())
        .expect("explain");
    assert!(explained(&report, 0).is_empty(), "{}", report.data);
    assert_eq!(report.data["explain"][0]["ignored_by"], "node_modules/");
    assert!(
        report.human.contains(&format!(
            "{PACKAGE_FILE}\n  [test_select] ignore leaves it out: `node_modules/` matches it\n"
        )),
        "{}",
        report.human
    );
    assert_eq!(explained(&report, 1), [pair(PY_A, "read it")]);
    assert!(report.data["explain"][1]["ignored_by"].is_null());
}

// ------------------------------------------- no pass history (DEC-054)

/// The first 8 characters of a commit id, as the reports show it.
fn short(sha: &str) -> String {
    sha.chars().take(8).collect()
}

#[test]
fn outside_a_cycle_the_base_is_the_merge_base_with_the_target_branch() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&[], Duration::ZERO);
    let root = project.root();

    // On the target branch itself there is no base: every unit is new.
    let on_main = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert!(
        on_main.data["no_history"]["base"].is_null(),
        "{}",
        on_main.data
    );
    assert_eq!(reason_of(&on_main, "selected", PY_A), "new");
    assert_eq!(reason_of(&on_main, "selected", PY_B), "new");
    assert!(
        !on_main.human.contains("without history"),
        "{}",
        on_main.human
    );

    // On a feature branch the merge-base with main is the base, and only the
    // units whose inputs changed since then run.
    let fork = project.repo.head_sha().expect("head");
    git(root, &["checkout", "-b", "feature"]);
    write(
        root,
        "tests/test_a.py",
        "def test_it():\n    assert 1 == 1\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "change test a"]);

    let report = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    let short = short(&fork);
    assert_eq!(ids(&report, "selected"), [PY_A]);
    assert_eq!(ids(&report, "skipped"), [PY_B]);
    assert_eq!(
        reason_of(&report, "selected", PY_A),
        format!("new, changed since {short}")
    );
    assert_eq!(
        reason_of(&report, "skipped", PY_B),
        format!("no history, unchanged since {short}")
    );
    assert_eq!(report.data["no_history"]["base"], fork.as_str());
    assert_eq!(report.data["no_history"]["selected"], 1);
    assert_eq!(report.data["no_history"]["skipped"], 1);
    assert!(
        report.human.contains(&format!(
            "2 without history: 1 selected (changed since {short}), 1 skipped (unchanged)"
        )),
        "{}",
        report.human
    );

    // A skipped unit gets no pass record; a selected one gets the normal one.
    let run = project.run(&args(), &tracer.factory()).expect("run");
    assert!(run.failed.is_none(), "{}", run.human);
    assert_eq!(ids(&run, "selected"), [PY_A]);
    assert!(results_passed(&run, PY_A));
    let store = project.store();
    assert!(store.get(PY_A).is_some_and(|record| record.trace.is_some()));
    assert!(store.get(PY_B).is_none());
    assert!(
        run.human.contains("2 without history"),
        "the run summary says it: {}",
        run.human
    );
    assert_eq!(run.data["no_history"]["selected"], 1);

    // The unit with a record is decided by it (DEC-044) and stays skipped; the
    // other one has still no record and is judged by the base again.
    write(
        root,
        "tests/test_b.py",
        "def test_it():\n    assert 2 == 2\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "change test b"]);
    let later = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&later, "selected"), [PY_B]);
    assert_eq!(ids(&later, "skipped"), [PY_A]);
    assert!(
        reason_of(&later, "selected", PY_B).starts_with("new, changed since"),
        "{}",
        later.data
    );
}

#[test]
fn in_a_cycle_the_base_is_the_start_commit_and_the_dirty_files_count() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&[], Duration::ZERO);
    let start = project.repo.head_sha().expect("head");
    let entry = JournalEntry::new("test", "setup", json!({ "phase": PhaseKind::Test }));
    StateStore::from_repo(&project.repo)
        .mutate_locked_with_journal(entry, |state| {
            state.phase = PhaseKind::Test;
            state.start_sha = Some(start.clone());
            Ok(())
        })
        .expect("set state");

    // Nothing changed since the cycle start: no unit without history runs.
    let clean = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert!(ids(&clean, "selected").is_empty(), "{}", clean.data);
    assert_eq!(ids(&clean, "skipped"), [PY_A, PY_B]);
    assert_eq!(clean.data["no_history"]["base"], start.as_str());
    assert_eq!(clean.data["no_history"]["skipped"], 2);

    // A dirty (uncommitted) change to a unit's own test file selects it.
    write(
        project.root(),
        "tests/test_b.py",
        "def test_it():\n    assert 3 == 3\n",
    );
    let dirty = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&dirty, "selected"), [PY_B]);
    assert_eq!(ids(&dirty, "skipped"), [PY_A]);
    assert_eq!(
        reason_of(&dirty, "selected", PY_B),
        format!("new, changed since {}", short(&start))
    );

    // --all still selects every unit.
    let all = project
        .run(
            &TestChangedArgs {
                dry_run: true,
                ..all_args()
            },
            &tracer.factory(),
        )
        .expect("dry run --all");
    assert_eq!(ids(&all, "selected"), [PY_A, PY_B]);
}

#[test]
fn a_rust_test_that_starts_the_program_is_skipped_on_the_second_run() {
    let project = Project::new();
    let root = project.root();
    write(root, "src/bin/my-tool.rs", "fn main() {}\n");
    write(
        root,
        "tests/a_test.rs",
        "#[test]\nfn uses_a() {\n    let exe = std::env::var(\"CARGO_BIN_EXE_my-tool\").unwrap();\n    assert!(std::process::Command::new(exe).status().unwrap().success());\n    assert!(demo::a::run() > 0);\n}\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add program"]);
    let tracer = FakeTracer::new(FakeState {
        root: root.to_path_buf(),
        ..FakeState::default()
    });

    let first = project.run_traced(&args(), &tracer).expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);
    let second = project.run_traced(&args(), &tracer).expect("second run");
    assert!(second.failed.is_none(), "{}", second.human);
    assert!(
        ids(&second, "skipped").iter().any(|id| id == A_TEST),
        "{}",
        second.data
    );
}

#[test]
fn rust_args_find_run_and_record_the_tests_of_a_feature() {
    const EXTRA: &str = "rust:demo:lib:extra::tests";
    const X_TEST: &str = "rust:demo:test:x_test";
    let project = Project::new();
    let root = project.root();
    write(
        root,
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\nx = []\n",
    );
    write(
        root,
        "src/lib.rs",
        "pub mod a;\npub mod b;\n#[cfg(feature = \"x\")]\npub mod extra;\n",
    );
    write(root, "src/extra.rs", &module(1));
    write(
        root,
        "tests/x_test.rs",
        "#[cfg(feature = \"x\")]\n#[test]\nfn uses_extra() {\n    assert!(demo::extra::run() > 0);\n}\n",
    );
    write(root, "phase.toml", "live_check_cmd = \"true\"\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add a feature"]);
    let tracer = FakeTracer::new(FakeState {
        root: root.to_path_buf(),
        ..FakeState::default()
    });
    let run = |args: &TestChangedArgs| project.run_traced(args, &tracer).expect("run");
    let skipped = |report: &Report, id: &str| ids(report, "skipped").iter().any(|s| s == id);

    // Without the option the feature's tests are not built: units pass empty.
    let first = run(&args());
    assert!(first.failed.is_none(), "{}", first.human);
    let again = run(&dry_run());
    for id in [A_TEST, LIB_A, EXTRA, X_TEST] {
        assert!(skipped(&again, id), "{id}: {}", again.data);
    }

    // A changed rust_args selects every unit.
    write(
        root,
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\nrust_args = [\"--all-features\"]\n",
    );
    let changed = run(&args());
    assert!(changed.failed.is_none(), "{}", changed.human);
    assert!(ids(&changed, "skipped").is_empty(), "{}", changed.data);
    for id in [A_TEST, B_TEST, LIB_A, LIB_B, EXTRA, X_TEST] {
        assert_eq!(reason_of(&changed, "selected", id), "toolchain changed");
        assert!(results_passed(&changed, id), "{id}");
    }
    let again = run(&dry_run());
    for id in [A_TEST, LIB_A, EXTRA, X_TEST] {
        assert!(skipped(&again, id), "{id}: {}", again.data);
    }

    // A change of the feature's source selects its tests.
    write(root, "src/extra.rs", &module(2));
    let edited = run(&dry_run());
    let selected = ids(&edited, "selected");
    for id in [EXTRA, X_TEST] {
        assert!(selected.iter().any(|s| s == id), "{id}: {}", edited.data);
    }
}

#[test]
fn a_test_whose_feature_a_dev_dependency_on_itself_turns_on_runs() {
    const X_TEST: &str = "rust:demo:test:x_test";
    let project = Project::new();
    let root = project.root();
    write(
        root,
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\nx = []\n\n[dev-dependencies]\ndemo = { path = \".\", features = [\"x\"] }\n\n[[test]]\nname = \"x_test\"\nrequired-features = [\"x\"]\n",
    );
    write(root, "tests/x_test.rs", "#[test]\nfn runs() {}\n");
    // The package now depends on itself, which Cargo.lock records.
    let lock = Command::new("cargo")
        .args(["generate-lockfile", "--offline"])
        .current_dir(root)
        .output()
        .expect("cargo generate-lockfile");
    assert!(lock.status.success(), "{lock:?}");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add a gated test"]);
    let tracer = FakeTracer::new(FakeState {
        root: root.to_path_buf(),
        ..FakeState::default()
    });

    let first = project.run_traced(&args(), &tracer).expect("run");
    assert!(first.failed.is_none(), "{}", first.human);
    assert!(results_passed(&first, X_TEST), "{}", first.data);
}

// ------------------------------------------- the Rust rest unit (T-352)

/// Adds a module `report` that a macro declares, with `count` tests, and a
/// module that is never compiled.
fn add_hidden_module(project: &Project, count: usize) {
    let root = project.root();
    write(
        root,
        "src/lib.rs",
        "pub mod a;\npub mod b;\n\nmacro_rules! declare {\n    ($name:ident) => {\n        pub mod $name;\n    };\n}\ndeclare!(report);\n\n#[cfg(any())]\nmod gone {\n    #[cfg(test)]\n    mod tests {\n        #[test]\n        fn never() {}\n    }\n}\n",
    );
    let tests: String = (0..count)
        .map(|i| format!("    #[test]\n    fn t{i:02}() {{}}\n"))
        .collect();
    write(
        root,
        "src/report.rs",
        &format!("#[cfg(test)]\nmod tests {{\n{tests}}}\n"),
    );
}

#[test]
fn a_run_names_the_tests_of_the_rest_unit_that_lie_in_a_module() {
    let project = Project::new();
    let first = project.run(&args()).expect("first run");
    assert_eq!(first.data["rest_tests"], json!([]));
    assert!(!first.human.contains("also runs"), "{}", first.human);

    add_hidden_module(&project, 1);
    let report = project.run(&args()).expect("run");
    assert!(report.failed.is_none(), "{}", report.human);
    let line = "rust:demo:lib also runs 1 test in modules that phase does not see in the source: report::tests::t00";
    assert!(report.human.lines().any(|l| l == line), "{}", report.human);
    assert_eq!(
        report.data["rest_tests"],
        json!([{ "unit": LIB_REST, "tests": ["report::tests::t00"] }])
    );
    // Only a run of every unit names the units without tests.
    assert!(report.data["units_without_tests"].is_null());
    assert!(
        !report.human.contains("matched no test"),
        "{}",
        report.human
    );
}

#[test]
fn all_and_audit_name_the_units_without_tests_and_a_long_list_is_cut() {
    const GONE: &str = "rust:demo:lib:gone::tests";
    let project = Project::new();
    add_hidden_module(&project, 12);
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        ..FakeState::default()
    });
    for args in [all_args(), audit()] {
        let report = project.run_traced(&args, &tracer).expect("run");
        assert!(report.failed.is_none(), "{}", report.human);
        assert!(
            report.human.contains(
                "rust:demo:lib also runs 12 tests in modules that phase does not see in the source: report::tests::t00, "
            ),
            "{}",
            report.human
        );
        assert!(
            report.human.contains("report::tests::t09 and 2 more"),
            "{}",
            report.human
        );
        assert!(!report.human.contains("t10"), "{}", report.human);
        let tests = report.data["rest_tests"][0]["tests"].as_array();
        assert_eq!(tests.map(Vec::len), Some(12), "{}", report.data);

        let line = format!("1 module unit matched no test: {GONE}");
        assert!(report.human.lines().any(|l| l == line), "{}", report.human);
        assert_eq!(report.data["units_without_tests"], json!([GONE]));
    }
}

// ------------------------- Dart import path & config hint (T-330)

fn explain_unit<'a>(report: &'a Report, path_index: usize, id: &str) -> &'a serde_json::Value {
    report.data["explain"][path_index]["units"]
        .as_array()
        .unwrap_or_else(|| panic!("no units: {}", report.data))
        .iter()
        .find(|unit| unit["id"] == id)
        .unwrap_or_else(|| panic!("unit {id} missing: {}", report.data))
}

#[test]
fn explain_shows_dart_import_path_for_direct_three_files_and_flutter_test_config() {
    let project = FlutterProject::new(&["a", "b"], "jobs = 4");
    let root = project.root();

    write(
        root,
        "test/flutter_test_config.dart",
        "import 'package:demo/library_access.dart';\n",
    );
    write(
        root,
        "lib/library_access.dart",
        "import 'package:demo/settings.dart';\n",
    );
    write(root, "lib/settings.dart", "const setting = 1;\n");
    write(root, "lib/step1.dart", "import 'step2.dart';\n");
    write(root, "lib/step2.dart", "import 'step3.dart';\n");
    write(root, "lib/step3.dart", "const s3 = 3;\n");
    write(
        root,
        "test/a_test.dart",
        "import 'package:demo/a.dart';\n\
         import 'package:demo/step1.dart';\n\
         void main() {}\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add import chains and config"]);

    let mut state = project.state(&["a", "b"]);
    state.shared_reads.extend(strings(&[
        "test/flutter_test_config.dart",
        "lib/library_access.dart",
        "lib/settings.dart",
        "lib/step1.dart",
        "lib/step2.dart",
        "lib/step3.dart",
    ]));
    let tracer = FakeTracer::new(state);
    let untraced = FakeUntraced::new(&[]);

    // Before any pass (untraced static explanation: `a dependency of the unit`).
    let before = project.run(
        &explain(&[
            "lib/a.dart",
            "lib/step3.dart",
            "lib/settings.dart",
            "test/a_test.dart",
            "pubspec.yaml",
        ]),
        &tracer,
        &untraced,
    );

    // Direct import.
    let direct = explain_unit(&before, 0, &dart_id("a"));
    assert_eq!(
        direct["why"],
        "a dependency of the unit, via test/a_test.dart -> lib/a.dart"
    );
    assert_eq!(
        direct["import_path"],
        json!(["test/a_test.dart", "lib/a.dart"])
    );
    assert!(
        before.human.contains("via test/a_test.dart -> lib/a.dart"),
        "{}",
        before.human
    );

    // Path over three imported files.
    let three = explain_unit(&before, 1, &dart_id("a"));
    assert_eq!(
        three["why"],
        "a dependency of the unit, via test/a_test.dart -> lib/step1.dart -> lib/step2.dart -> lib/step3.dart"
    );
    assert_eq!(
        three["import_path"],
        json!([
            "test/a_test.dart",
            "lib/step1.dart",
            "lib/step2.dart",
            "lib/step3.dart"
        ])
    );

    // Path over flutter_test_config.dart (both units).
    for name in ["a", "b"] {
        let cfg = explain_unit(&before, 2, &dart_id(name));
        assert_eq!(
            cfg["why"],
            "a dependency of the unit, via test/flutter_test_config.dart -> lib/library_access.dart -> lib/settings.dart"
        );
        assert_eq!(
            cfg["import_path"],
            json!([
                "test/flutter_test_config.dart",
                "lib/library_access.dart",
                "lib/settings.dart"
            ])
        );
    }
    assert!(
        before.human.contains(
            "via test/flutter_test_config.dart -> lib/library_access.dart -> lib/settings.dart"
        ),
        "{}",
        before.human
    );

    // The unit's own test file and a global file carry no `via` or `import_path`.
    let own = explain_unit(&before, 3, &dart_id("a"));
    assert_eq!(own["why"], "a dependency of the unit");
    assert!(own.get("import_path").is_none(), "{own}");

    let global = explain_unit(&before, 4, &dart_id("a"));
    assert_eq!(global["why"], "a global file of the project");
    assert!(global.get("import_path").is_none(), "{global}");

    // After a traced pass: traced facts and import path appear together; a
    // runtime-only fixture has no import path.
    let first = project.run(&args(), &tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);

    let after = project.run(
        &explain(&["lib/settings.dart", "test/fixtures/a.json"]),
        &tracer,
        &untraced,
    );
    let traced_cfg = explain_unit(&after, 0, &dart_id("b"));
    assert_eq!(
        traced_cfg["why"],
        "read it, static import, via test/flutter_test_config.dart -> lib/library_access.dart -> lib/settings.dart"
    );
    assert_eq!(
        traced_cfg["import_path"],
        json!([
            "test/flutter_test_config.dart",
            "lib/library_access.dart",
            "lib/settings.dart"
        ])
    );
    let fixture = explain_unit(&after, 1, &dart_id("a"));
    assert_eq!(fixture["why"], "read it");
    assert!(fixture.get("import_path").is_none(), "{fixture}");
}

#[test]
fn dry_run_hints_for_flutter_test_config_and_stays_quiet_for_ordinary_shared_file() {
    let names = ["settings", "a", "b"];
    let project = FlutterProject::new(&names, "jobs = 4");
    let root = project.root();

    write(
        root,
        "test/flutter_test_config.dart",
        "import 'package:demo/library_access.dart';\n",
    );
    write(
        root,
        "lib/library_access.dart",
        "import 'package:demo/settings.dart';\n",
    );
    write(root, "lib/shared.dart", "const shared = 1;\n");
    for name in names {
        write(
            root,
            &format!("test/{name}_test.dart"),
            &format!(
                "import 'package:demo/{name}.dart';\n\
                 import 'package:demo/shared.dart';\n\
                 void main() {{}}\n"
            ),
        );
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add config chain and shared file"]);

    let mut state = project.state(&names);
    state.shared_reads.extend(strings(&[
        "test/flutter_test_config.dart",
        "lib/library_access.dart",
        "lib/settings.dart",
        "lib/shared.dart",
    ]));
    let tracer = FakeTracer::new(state);
    let untraced = FakeUntraced::new(&[]);

    let first = project.run(&args(), &tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);

    // 1. Editing `lib/settings.dart` selects every unit (`settings_test` directly,
    // `a_test` and `b_test` only through `flutter_test_config.dart`): one hint line.
    write(root, "lib/settings.dart", "int value() => 2;\n");
    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), dart_ids(&["a", "b", "settings"]));
    let hints = dry.data["hints"].as_array().expect("hints array");
    assert_eq!(hints.len(), 1, "{}", dry.data);
    assert_eq!(hints[0]["project"], "");
    assert_eq!(hints[0]["file"], "lib/settings.dart");
    assert_eq!(hints[0]["config"], "test/flutter_test_config.dart");
    assert_eq!(hints[0]["import"], "lib/library_access.dart");
    assert_eq!(
        hints[0]["import_path"],
        json!([
            "test/flutter_test_config.dart",
            "lib/library_access.dart",
            "lib/settings.dart"
        ])
    );
    let expected_hint = "hint: lib/settings.dart selects all 3 test units via test/flutter_test_config.dart -> lib/library_access.dart -> lib/settings.dart";
    assert_eq!(hints[0]["message"], expected_hint);
    let hint_lines: Vec<&str> = dry
        .human
        .lines()
        .filter(|line| line.starts_with("hint:"))
        .collect();
    assert_eq!(hint_lines, [expected_hint], "{}", dry.human);

    // 2. Reverting `lib/settings.dart` and editing an ordinary shared file
    // (`lib/shared.dart`) selects every unit too, but prints no hint.
    write(root, "lib/settings.dart", "int value() => 1;\n");
    write(root, "lib/shared.dart", "const shared = 2;\n");
    let shared_dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(
        ids(&shared_dry, "selected"),
        dart_ids(&["a", "b", "settings"])
    );
    assert_eq!(shared_dry.data["hints"], json!([]), "{}", shared_dry.data);
    assert!(!shared_dry.human.contains("hint:"), "{}", shared_dry.human);

    // 3. Editing `test/flutter_test_config.dart` itself prints no hint.
    write(root, "lib/shared.dart", "const shared = 1;\n");
    write(
        root,
        "test/flutter_test_config.dart",
        "import 'package:demo/library_access.dart';\n// edited\n",
    );
    let config_dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(
        ids(&config_dry, "selected"),
        dart_ids(&["a", "b", "settings"])
    );
    assert_eq!(config_dry.data["hints"], json!([]), "{}", config_dry.data);
    assert!(!config_dry.human.contains("hint:"), "{}", config_dry.human);

    // 4. `--dry-run --all` with nothing changed prints no hint.
    write(
        root,
        "test/flutter_test_config.dart",
        "import 'package:demo/library_access.dart';\n",
    );
    let all_dry = project.run(
        &TestChangedArgs {
            dry_run: true,
            ..all_args()
        },
        &tracer,
        &untraced,
    );
    assert_eq!(all_dry.data["hints"], json!([]), "{}", all_dry.data);
    assert!(!all_dry.human.contains("hint:"), "{}", all_dry.human);
}

#[test]
fn dry_run_hints_also_work_without_pass_history_on_a_feature_branch() {
    let project = FlutterProject::new(&["a", "b"], "jobs = 4");
    let root = project.root();

    write(
        root,
        "test/flutter_test_config.dart",
        "import 'package:demo/library_access.dart';\n",
    );
    write(
        root,
        "lib/library_access.dart",
        "import 'package:demo/settings.dart';\n",
    );
    write(root, "lib/settings.dart", "const setting = 1;\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add config chain"]);

    git(root, &["checkout", "-b", "feature"]);
    write(root, "lib/settings.dart", "const setting = 2;\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "edit settings"]);

    let tracer = FakeTracer::new(project.state(&["a", "b"]));
    let untraced = FakeUntraced::new(&[]);
    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), dart_ids(&["a", "b"]));
    let hints = dry.data["hints"].as_array().expect("hints array");
    assert_eq!(hints.len(), 1, "{}", dry.data);
    assert_eq!(hints[0]["config"], "test/flutter_test_config.dart");
    assert_eq!(hints[0]["import"], "lib/library_access.dart");
    assert!(
        dry.human.contains(
            "hint: lib/settings.dart selects all 2 test units via test/flutter_test_config.dart -> lib/library_access.dart -> lib/settings.dart"
        ),
        "{}",
        dry.human
    );
}

#[test]
fn other_stacks_are_unchanged_by_dart_import_path_and_config_hints() {
    // Rust: `--explain` has no `via` / `import_path`, `--dry-run` has no hints.
    let rust_project = Project::new();
    let rust_explain = rust_project
        .run(&explain(&["src/a.rs"]))
        .expect("rust explain");
    let rust_unit = explain_unit(&rust_explain, 0, A_TEST);
    assert_eq!(rust_unit["why"], "a dependency of the unit");
    assert!(rust_unit.get("import_path").is_none(), "{rust_unit}");
    assert!(
        !rust_explain.human.contains("via "),
        "{}",
        rust_explain.human
    );
    let rust_dry = rust_project.run(&dry_run()).expect("rust dry run");
    assert_eq!(rust_dry.data["hints"], json!([]), "{}", rust_dry.data);
    assert!(!rust_dry.human.contains("hint:"), "{}", rust_dry.human);

    // Python: editing a shared file imported by every unit produces no hint
    // and no `import_path` in `--explain`.
    let py = PyProject::new(&[], None);
    let root = py.root();
    write(root, "src/shared.py", "V = 1\n");
    write(
        root,
        "tests/test_a.py",
        "from src import shared\ndef test_it():\n    assert shared.V == 1\n",
    );
    write(
        root,
        "tests/test_b.py",
        "from src import shared\ndef test_it():\n    assert shared.V == 1\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "shared python file"]);

    let tracer = FakeTracer::new(FakeState {
        root: py.repo.root().to_path_buf(),
        reads: BTreeMap::from([
            (
                "tests/test_a.py".to_string(),
                vec!["src/shared.py".to_string()],
            ),
            (
                "tests/test_b.py".to_string(),
                vec!["src/shared.py".to_string()],
            ),
        ]),
        ..FakeState::default()
    });
    py.run(&args(), &tracer.factory()).expect("first run");

    write(root, "src/shared.py", "V = 2\n");
    let py_dry = py.run(&dry_run(), &tracer.factory()).expect("py dry run");
    assert_eq!(ids(&py_dry, "selected"), [PY_A, PY_B]);
    assert_eq!(py_dry.data["hints"], json!([]), "{}", py_dry.data);
    assert!(!py_dry.human.contains("hint:"), "{}", py_dry.human);

    let py_explain = py
        .run(&explain(&["src/shared.py"]), &tracer.factory())
        .expect("py explain");
    for id in [PY_A, PY_B] {
        let unit = explain_unit(&py_explain, 0, id);
        assert_eq!(unit["why"], "read it, static import");
        assert!(unit.get("import_path").is_none(), "{unit}");
    }
    assert!(!py_explain.human.contains("via "), "{}", py_explain.human);
}

// ------------------------- session env stripping & env diff (T-340)

#[test]
fn old_store_with_another_env_digest_prints_one_line_update_note() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&[], Duration::ZERO);

    // Record normal traced passes, then rewrite passes.json into a pre-T-340
    // v3 store (no `envs` table and an older env digest).
    let first = project.run(&args(), &tracer.factory()).expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);

    let store_path = PassStore::path_in(&project.repo.phase_dir());
    let text = fs::read_to_string(&store_path).expect("read store");
    let mut json_store: serde_json::Value = serde_json::from_str(&text).expect("parse store");
    json_store.as_object_mut().expect("object").remove("envs");
    for record in json_store["units"]
        .as_object_mut()
        .expect("units")
        .values_mut()
    {
        record["trace"]["env"] = json!("old-pre-t340-env-digest");
    }
    fs::write(
        &store_path,
        serde_json::to_string_pretty(&json_store).expect("serialize"),
    )
    .expect("write legacy store");

    // Dry run loads the old store, selects every unit with plain
    // "environment changed", and explains the one-time rerun in one line.
    let dry = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&dry, "selected"), [PY_A, PY_B]);
    assert_eq!(reason_of(&dry, "selected", PY_A), "environment changed");
    assert_eq!(reason_of(&dry, "selected", PY_B), "environment changed");
    assert_eq!(dry.data["note"], OLD_ENV_DIGEST_NOTE);
    assert_eq!(
        dry.human
            .lines()
            .filter(|line| *line == OLD_ENV_DIGEST_NOTE)
            .count(),
        1,
        "{}",
        dry.human
    );

    // Running updates the store; the run report also carries the one-line note.
    let rerun = project.run(&args(), &tracer.factory()).expect("rerun");
    assert!(rerun.failed.is_none(), "{}", rerun.human);
    assert_eq!(rerun.data["note"], OLD_ENV_DIGEST_NOTE);
    assert!(rerun.human.contains(OLD_ENV_DIGEST_NOTE), "{}", rerun.human);

    // After the update, everything is skipped and the note is gone.
    let after = project
        .run(&dry_run(), &tracer.factory())
        .expect("dry run after");
    assert!(ids(&after, "selected").is_empty(), "{}", after.data);
    assert!(after.data.get("note").is_none(), "{}", after.data);
    assert!(
        !after.human.contains(OLD_ENV_DIGEST_NOTE),
        "{}",
        after.human
    );

    // When a real variable (PATH) changes and `envs` knows the old digest,
    // the reason names PATH and the old-digest update note is NOT printed.
    let text = fs::read_to_string(&store_path).expect("read updated store");
    let mut json_store: serde_json::Value = serde_json::from_str(&text).expect("parse store");
    let current_digest = current_env_digest();
    let old_vars = json_store["envs"][&current_digest]
        .as_object()
        .expect("stored current env")
        .clone();
    let mut modified_vars = old_vars;
    let path_key = modified_vars
        .keys()
        .find(|key| key.eq_ignore_ascii_case("PATH"))
        .cloned()
        .unwrap_or_else(|| "PATH".to_string());
    modified_vars.insert(path_key.clone(), json!("0000000000000000"));
    json_store["envs"] = json!({ "other-known-env-digest": modified_vars });
    for record in json_store["units"]
        .as_object_mut()
        .expect("units")
        .values_mut()
    {
        record["trace"]["env"] = json!("other-known-env-digest");
    }
    fs::write(
        &store_path,
        serde_json::to_string_pretty(&json_store).expect("serialize"),
    )
    .expect("write modified store");

    let path_changed = project
        .run(&dry_run(), &tracer.factory())
        .expect("dry run with changed PATH");
    assert_eq!(ids(&path_changed, "selected"), [PY_A, PY_B]);
    assert_eq!(
        reason_of(&path_changed, "selected", PY_A),
        format!("environment changed: {path_key}")
    );
    assert!(
        path_changed.data.get("note").is_none(),
        "{}",
        path_changed.data
    );
    assert!(
        !path_changed.human.contains(OLD_ENV_DIGEST_NOTE),
        "{}",
        path_changed.human
    );
}

/// Compiles minimal `todo` and `dossier` binaries into `tools_dir` so
/// `CARGO_BIN_EXE_phase` passes prerequisite checks without relying on global
/// installations.
fn install_fake_prereqs(tools_dir: &Path) {
    let source = tools_dir.join("fake_tool.rs");
    fs::write(
        &source,
        r#"fn main() { println!("{{\"ok\": true, \"data\": {{\"running_version\": \"99.0.0\"}}}}"); }"#,
    )
    .expect("write fake tool");
    let suffix = std::env::consts::EXE_SUFFIX;
    let todo = tools_dir.join(format!("todo{suffix}"));
    let built = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg("--edition=2021")
        .arg("-o")
        .arg(&todo)
        .arg(&source)
        .output()
        .expect("run rustc for fake prereq");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    fs::copy(&todo, tools_dir.join(format!("dossier{suffix}"))).expect("copy fake dossier");
}

/// Representative session variables covering every group in
/// `SESSION_ENV_RULES`.
const SESSION_GROUP_SAMPLES: [(&str, &str, &str); 34] = [
    ("CLAUDE_CODE_SESSION_ID", "claude-a", "claude-b"),
    ("CLAUDECODE", "1", "2"),
    ("AI_AGENT", "claude", "antigravity"),
    ("ORCA_AGENT_SESSION_ID", "orca-a", "orca-b"),
    ("ANTIGRAVITY_SESSION_ID", "ag-a", "ag-b"),
    ("GEMINI_CLI_SESSION_ID", "gem-a", "gem-b"),
    ("CODEX_SESSION_ID", "codex-a", "codex-b"),
    ("TODO_AGENT", "agent-a", "agent-b"),
    ("TODO_SESSION", "ts-a", "ts-b"),
    ("DOSSIER_AGENT", "dos-a", "dos-b"),
    ("SHLVL", "7", "9"),
    ("PWD", "/fake/pwd/a", "/fake/pwd/b"),
    ("OLDPWD", "/fake/oldpwd/a", "/fake/oldpwd/b"),
    ("_", "/fake/cmd/a", "/fake/cmd/b"),
    ("EFC_99999", "efc-a", "efc-b"),
    ("CHROME_CRASHPAD_PIPE_NAME", "pipe-a", "pipe-b"),
    ("WT_SESSION", "wt-a", "wt-b"),
    ("WT_PROFILE_ID", "prof-a", "prof-b"),
    ("TERM_SESSION_ID", "term-a", "term-b"),
    ("VSCODE_IPC_HOOK_CLI", "vs-a", "vs-b"),
    ("SESSIONNAME", "sess-a", "sess-b"),
    ("FPS_BROWSER_APP_PROFILE_STRING", "fps-a", "fps-b"),
    ("SHELL", "shell-a", "shell-b"),
    ("EXEPATH", "exe-a", "exe-b"),
    ("MSYSTEM", "MINGW64", "MSYS"),
    ("PLINK_PROTOCOL", "ssh", "telnet"),
    ("TERM", "xterm", "dumb"),
    ("COLORTERM", "truecolor", "24bit"),
    ("GIT_ASKPASS", "ask-a", "ask-b"),
    ("SSH_ASKPASS", "ssh-a", "ssh-b"),
    ("GCM_INTERACTIVE", "never", "auto"),
    ("GIT_TERMINAL_PROMPT", "0", "1"),
    ("POWERSHELL_DISTRIBUTION_CHANNEL", "ps-a", "ps-b"),
    ("!EXITCODE", "00000000", "00000001"),
];

fn path_with_prefix(dir: &Path) -> std::ffi::OsString {
    let mut paths = vec![dir.to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    std::env::join_paths(paths).expect("join PATH")
}

#[test]
fn subprocess_rust_builds_and_tests_do_not_see_session_vars_and_keep_phase_vars() {
    let tools = TempDir::new().expect("tools tempdir");
    install_fake_prereqs(tools.path());

    let dir = TempDir::new().expect("project tempdir");
    let root = dir.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test User"]);

    write(
        root,
        "Cargo.toml",
        "[package]\nname = \"envcheck\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(root, ".gitignore", "target/\n");

    let forbidden_list: String = SESSION_GROUP_SAMPLES
        .iter()
        .map(|(name, _, _)| format!("{name:?}"))
        // On Windows a HOME equal to USERPROFILE is removed too (T-396).
        .chain(cfg!(windows).then(|| format!("{:?}", "HOME")))
        .collect::<Vec<_>>()
        .join(", ");
    let check_fn = r#"const FORBIDDEN: &[&str] = &[__FORBIDDEN__];
fn assert_clean_env(where_from: &str) {
    for name in FORBIDDEN {
        assert!(
            std::env::var_os(name).is_none(),
            "{where_from} unexpectedly saw session var {name}={:?}",
            std::env::var_os(name)
        );
    }
    assert_eq!(
        std::env::var("PHASE_TEST_KEEP").ok().as_deref(),
        Some("keep-phase-var"),
        "{where_from} lost PHASE_* variable"
    );
    assert_eq!(
        std::env::var("ENVCHECK_SECRET").ok().as_deref(),
        Some("super-secret-value-not-in-store"),
        "{where_from} lost normal variable"
    );
}
"#
    .replace("__FORBIDDEN__", &forbidden_list);
    write(
        root,
        "build.rs",
        &format!("{check_fn}\nfn main() {{ assert_clean_env(\"build.rs\"); }}\n"),
    );
    write(
        root,
        "src/lib.rs",
        &format!(
            "pub fn ok() -> bool {{ true }}\n\n#[cfg(test)]\nmod tests {{\n    {check_fn}\n    #[test]\n    fn lib_sees_no_session_vars() {{ assert_clean_env(\"lib test\"); }}\n}}\n"
        ),
    );
    write(
        root,
        "tests/env_test.rs",
        &format!(
            "{check_fn}\n#[test]\nfn integration_sees_no_session_vars() {{ assert_clean_env(\"integration test\"); }}\n"
        ),
    );
    write(
        root,
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\ntracer = \"off\"\n",
    );

    let lock = Command::new("cargo")
        .arg("generate-lockfile")
        .current_dir(root)
        .output()
        .expect("generate lockfile");
    assert!(lock.status.success());
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial commit"]);

    let run_phase = |extra_args: &[&str], use_second: bool, extra_path: Option<&Path>| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_phase"));
        cmd.arg("--dir")
            .arg(root)
            .arg("--json")
            .arg("test-changed")
            .args(extra_args)
            .env("PHASE_QUEUE_DIR", tools.path().join("queue"))
            .env_remove("PHASE_QUEUE_TOKEN")
            .env(
                "PHASE_TEST_KEEP",
                if use_second {
                    "keep-phase-var-2"
                } else {
                    "keep-phase-var"
                },
            )
            .env("ENVCHECK_SECRET", "super-secret-value-not-in-store")
            .stdin(std::process::Stdio::null());
        let mut paths = vec![tools.path().to_path_buf()];
        if let Some(extra) = extra_path {
            paths.push(extra.to_path_buf());
        }
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let joined_path = std::env::join_paths(paths).expect("join PATH");
        if cfg!(windows) && use_second && extra_path.is_none() {
            // Exercise mixed-case `Path` vs `PATH` end-to-end on Windows.
            cmd.env_remove("PATH").env("Path", joined_path);
        } else {
            cmd.env("PATH", joined_path);
        }
        if cfg!(windows) {
            let profile = std::env::var("USERPROFILE").expect("USERPROFILE");
            let home = if use_second {
                profile.replace('\\', "/")
            } else {
                profile
            };
            cmd.env("HOME", home);
        }
        for (name, first, second) in SESSION_GROUP_SAMPLES {
            cmd.env(name, if use_second { second } else { first });
        }
        cmd.output().expect("run phase")
    };

    // 1. Untraced run (`RustRunner::run`: cargo build, lib listing, lib test,
    // integration test, doc test) strips every session var while keeping
    // PHASE_* and normal vars.
    let untraced = run_phase(&[], false, None);
    let stdout = String::from_utf8_lossy(&untraced.stdout);
    let stderr = String::from_utf8_lossy(&untraced.stderr);
    assert!(untraced.status.success(), "{stdout}\n{stderr}");

    // 2. When this platform has a working tracer (Windows), verify traced
    // runs (`RustBuild::build`, `list_lib_tests`, direct test binaries),
    // zero re-selection across different session vars, PATH change naming,
    // and no raw secret values in passes.json.
    if phase::select::trace::tracer().check().is_ok() {
        write(
            root,
            "build.rs",
            &format!(
                "{check_fn}\n// trigger rebuild under RustBuild::build\nfn main() {{ assert_clean_env(\"build.rs\"); }}\n"
            ),
        );
        write(root, "phase.toml", "live_check_cmd = \"true\"\n");
        git(root, &["add", "build.rs", "phase.toml"]);
        git(root, &["commit", "-m", "enable tracer"]);

        let first = run_phase(&[], false, None);
        let stdout = String::from_utf8_lossy(&first.stdout);
        let stderr = String::from_utf8_lossy(&first.stderr);
        assert!(first.status.success(), "{stdout}\n{stderr}");

        // Raw secret value is never stored in passes.json.
        let repo = Repo::discover(root).expect("discover repo");
        let store_text =
            fs::read_to_string(PassStore::path_in(&repo.phase_dir())).expect("read store");
        assert!(store_text.contains("ENVCHECK_SECRET"), "{store_text}");
        assert!(
            !store_text.contains("super-secret-value-not-in-store"),
            "secret value leaked into passes.json: {store_text}"
        );

        // Changing every session variable group (and PHASE_TEST_KEEP, plus
        // mixed-case Path on Windows) selects none of the traced units.
        let second = run_phase(&["--dry-run"], true, None);
        let second_stdout = String::from_utf8_lossy(&second.stdout);
        let second_stderr = String::from_utf8_lossy(&second.stderr);
        assert!(second.status.success(), "{second_stdout}\n{second_stderr}");
        let env_json: serde_json::Value =
            serde_json::from_str(&second_stdout).expect("parse dry-run json");
        let skipped: Vec<&str> = env_json["data"]["skipped"]
            .as_array()
            .expect("skipped")
            .iter()
            .filter_map(|item| item["id"].as_str())
            .collect();
        assert!(
            skipped.contains(&"rust:envcheck:test:env_test"),
            "env_test should be skipped across session change: {env_json}"
        );
        assert!(
            skipped.contains(&"rust:envcheck:lib:tests"),
            "lib:tests should be skipped across session change: {env_json}"
        );

        // Changing PATH selects the traced units and names PATH in the reason.
        let extra_bin = TempDir::new().expect("extra PATH dir");
        let third = run_phase(&["--dry-run"], true, Some(extra_bin.path()));
        let third_stdout = String::from_utf8_lossy(&third.stdout);
        let third_stderr = String::from_utf8_lossy(&third.stderr);
        assert!(third.status.success(), "{third_stdout}\n{third_stderr}");
        let path_json: serde_json::Value =
            serde_json::from_str(&third_stdout).expect("parse path-change json");
        let env_test_reason = path_json["data"]["selected"]
            .as_array()
            .expect("selected")
            .iter()
            .find(|item| item["id"] == "rust:envcheck:test:env_test")
            .and_then(|item| item["reason"].as_str())
            .expect("env_test selected on PATH change");
        assert_eq!(env_test_reason, "environment changed: PATH");
    }
}

#[test]
fn subprocess_python_js_and_flutter_runs_strip_session_variables() {
    let tools = TempDir::new().expect("tools tempdir");
    install_fake_prereqs(tools.path());

    // One tiny Rust probe binary masquerades as fake pytest, fake vitest and
    // fake flutter: it checks that none of the parent's session variables
    // reached the child (and that PHASE_TEST_KEEP stayed), then emits the
    // report format the caller asked for.
    let probe_src = tools.path().join("env_probe.rs");
    let forbidden_pairs: String = SESSION_GROUP_SAMPLES
        .iter()
        .map(|(name, first, _)| format!("({name:?}, {first:?})"))
        .collect::<Vec<_>>()
        .join(", ");
    let probe_code = r#"use std::env;
use std::fs;
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("env_probe 1.0.0");
        return;
    }
    let samples: &[(&str, &str)] = &[__SAMPLES__];
    let shell_managed = ["SHLVL", "PWD", "OLDPWD", "_"];
    for (name, sentinel) in samples {
        if let Ok(val) = env::var(name) {
            if cfg!(windows) || !shell_managed.contains(name) || val == *sentinel {
                eprintln!("leaked session var {name}={val}");
                std::process::exit(9);
            }
        }
    }
    if env::var("PHASE_TEST_KEEP").ok().as_deref() != Some("keep-phase-var") {
        eprintln!("missing PHASE_TEST_KEEP");
        std::process::exit(10);
    }
    if let Some(report) = args.iter().find_map(|a| a.strip_prefix("--junitxml=")) {
        let xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?><testsuites><testsuite name=\"pytest\"><testcase classname=\"tests.test_a\" name=\"test_ok\" file=\"tests/test_a.py\" line=\"1\" time=\"0.01\"/></testsuite></testsuites>";
        fs::write(report, xml).expect("write junit");
    } else if let Some(report) = args.iter().find_map(|a| a.strip_prefix("--outputFile=")) {
        let json = "{\"testResults\":[{\"name\":\"src/a.test.js\",\"status\":\"passed\",\"startTime\":1,\"endTime\":2}]}";
        fs::write(report, json).expect("write js report");
    } else if args.iter().any(|a| a == "--collect-only") {
        println!("tests/test_a.py::test_ok");
    } else if args.first().map(String::as_str) == Some("list") {
        println!("[]");
    } else if args.first().map(String::as_str) == Some("test") {
        let files: Vec<&str> = args.iter().map(String::as_str).filter(|a| a.ends_with(".dart")).collect();
        for (i, file) in files.iter().enumerate() {
            let id = i as i64;
            println!("{{\"type\":\"suite\",\"suite\":{{\"id\":{id},\"path\":\"{file}\"}},\"time\":0}}");
            println!("{{\"type\":\"testStart\",\"test\":{{\"id\":{},\"suiteID\":{id},\"name\":\"ok\"}},\"time\":0}}", id + 100);
            println!("{{\"type\":\"testDone\",\"testID\":{},\"result\":\"success\",\"time\":1}}", id + 100);
        }
        println!("{{\"type\":\"done\",\"success\":true,\"time\":2}}");
    }
}
"#
    .replace("__SAMPLES__", &forbidden_pairs);
    fs::write(&probe_src, probe_code).expect("write env_probe.rs");
    let suffix = std::env::consts::EXE_SUFFIX;
    let probe_bin = tools.path().join(format!("env_probe{suffix}"));
    let built = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg("--edition=2021")
        .arg("-o")
        .arg(&probe_bin)
        .arg(&probe_src)
        .output()
        .expect("compile env_probe");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    fs::copy(&probe_bin, tools.path().join(format!("flutter{suffix}"))).expect("copy flutter");

    let run_repo = |root: &Path| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_phase"));
        cmd.arg("--dir")
            .arg(root)
            .arg("--json")
            .arg("test-changed")
            .env("PATH", path_with_prefix(tools.path()))
            .env("PHASE_QUEUE_DIR", tools.path().join("queue"))
            .env_remove("PHASE_QUEUE_TOKEN")
            .env("PHASE_TEST_KEEP", "keep-phase-var")
            .stdin(std::process::Stdio::null());
        for (name, first, _) in SESSION_GROUP_SAMPLES {
            cmd.env(name, first);
        }
        let output = cmd.output().expect("run phase");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stdout}\n{stderr}");
        // The question for the test files starts without them as well.
        assert!(!stdout.contains("cannot list"), "{stdout}\n{stderr}");
    };

    // Untraced Python, JS/TS and Flutter runs + traced runs (alone and shared)
    // when this host has a working tracer.
    let py_dir = TempDir::new().expect("py tempdir");
    let py_root = py_dir.path();
    git(py_root, &["init", "-b", "main"]);
    git(py_root, &["config", "user.email", "test@example.com"]);
    git(py_root, &["config", "user.name", "Test User"]);
    write(
        py_root,
        "pyproject.toml",
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    );
    write(py_root, "tests/test_a.py", "def test_ok(): pass\n");
    write(
        py_root,
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\ntracer = \"off\"\npython_runner = \"env_probe\"\n",
    );
    git(py_root, &["add", "."]);
    git(py_root, &["commit", "-m", "init"]);
    run_repo(py_root);

    let js_dir = TempDir::new().expect("js tempdir");
    let js_root = js_dir.path();
    git(js_root, &["init", "-b", "main"]);
    git(js_root, &["config", "user.email", "test@example.com"]);
    git(js_root, &["config", "user.name", "Test User"]);
    write(
        js_root,
        "package.json",
        r#"{"name":"demo","devDependencies":{"vitest":"^2.0.0"}}"#,
    );
    write(js_root, "src/a.test.js", "export {};\n");
    write(
        js_root,
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\ntracer = \"off\"\njs_runner = \"env_probe\"\n",
    );
    git(js_root, &["add", "."]);
    git(js_root, &["commit", "-m", "init"]);
    run_repo(js_root);

    let fl_dir = FlutterProject::new(&["a", "b"], "tracer = \"off\"");
    run_repo(fl_dir.root());

    if phase::select::trace::tracer().check().is_ok() {
        write(
            py_root,
            "phase.toml",
            "live_check_cmd = \"true\"\n\n[test_select]\npython_runner = \"env_probe\"\n",
        );
        run_repo(py_root);

        write(
            js_root,
            "phase.toml",
            "live_check_cmd = \"true\"\n\n[test_select]\njs_runner = \"env_probe\"\n",
        );
        run_repo(js_root);

        let fl_traced = FlutterProject::new(&["a", "b"], "jobs = 2");
        run_repo(fl_traced.root());
    }
}

// ------------------------------- the mark for phase run test (DEC-079)

/// The real binary in an untraced Python project of two test files. Its runner
/// is a fake tool that writes no report, so every unit fails; a failed run
/// leaves its mark too.
struct MarkProject {
    project: PyProject,
    tools: TempDir,
}

impl MarkProject {
    fn new() -> Self {
        let tools = TempDir::new().expect("tools dir");
        install_fake_prereqs(tools.path());
        let toml = "live_check_cmd = \"exit 0\"\n\n[test_select]\ntracer = \"off\"\npython_runner = \"todo\"\n";
        Self {
            project: PyProject::new(&[], Some(toml)),
            tools,
        }
    }

    fn phase(&self, args: &[&str], selection_path: Option<&Path>) -> std::process::Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_phase"));
        cmd.arg("--dir")
            .arg(self.project.root())
            .args(args)
            .env("PATH", path_with_prefix(self.tools.path()))
            .env("PHASE_QUEUE_DIR", self.tools.path().join("queue"))
            .env_remove("PHASE_QUEUE_TOKEN")
            .env_remove(SELECTION_PATH_VAR)
            .stdin(std::process::Stdio::null());
        if let Some(path) = selection_path {
            cmd.env(SELECTION_PATH_VAR, path);
        }
        cmd.output().expect("run phase")
    }
}

#[test]
fn a_run_with_the_variable_appends_one_line_and_a_dry_run_none() {
    let env = MarkProject::new();
    let file = env.tools.path().join("marks.jsonl");
    let marks = || -> Vec<Mark> {
        fs::read_to_string(&file)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).expect("a mark"))
            .collect()
    };

    env.phase(&["test-changed", "--dry-run"], Some(&file));
    env.phase(&["test-changed", "--explain", "src/a.py"], Some(&file));
    assert!(marks().is_empty());

    env.phase(&["test-changed"], Some(&file));
    env.phase(&["test-changed", "--all"], Some(&file));
    env.phase(&["test-changed", "--audit"], Some(&file));
    let marks = marks();
    let flags: Vec<(bool, bool)> = marks.iter().map(|mark| (mark.all, mark.audit)).collect();
    assert_eq!(flags, [(false, false), (true, false), (false, true)]);
    for mark in &marks {
        assert_eq!(mark.root, root_key(env.project.root()));
        assert!(!mark.traced);
        let python = &mark.stacks["python"];
        assert_eq!(mark.stacks.len(), 1);
        assert_eq!(
            (
                python.counts.units,
                python.counts.picked,
                python.counts.skipped
            ),
            (2, 2, 0)
        );
        assert_eq!(
            python.picked_ids,
            [PY_A, PY_B].map(ToString::to_string).into()
        );
    }
}

#[test]
fn a_selection_file_that_cannot_be_written_is_only_a_warning() {
    let env = MarkProject::new();
    let file = env.tools.path().join("no-such-folder").join("marks.jsonl");

    let plain = env.phase(&["test-changed"], None);
    let output = env.phase(&["test-changed"], Some(&file));

    let warning = "`phase run test` will not know what this run picked";
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(warning), "{stderr}");
    assert!(!String::from_utf8_lossy(&plain.stderr).contains(warning));
    assert_eq!(output.status.code(), plain.status.code());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Ran 2 of 2 test units"), "{stdout}");
}

#[test]
fn phase_run_test_sees_a_direct_call_and_a_call_inside_a_script() {
    let env = MarkProject::new();
    let root = env.project.root();
    let call = format!("\"{}\" test-changed", env!("CARGO_BIN_EXE_phase"));
    let script = if cfg!(windows) {
        write(root, "check.cmd", &format!("@echo off\r\n{call}\r\n"));
        ".\\check.cmd"
    } else {
        write(root, "check.sh", &format!("{call}\n"));
        "sh ./check.sh"
    };
    let config = fs::read_to_string(root.join("phase.toml")).expect("phase.toml");
    for cmd in [call.as_str(), script] {
        let toml = format!("test_cmd = {cmd:?}\n{config}");
        phase::accepted::write_accepted_bytes(&env.project.repo, toml.as_bytes())
            .expect("accept the config");

        let output = env.phase(&["run", "test"], None);

        let state = StateStore::from_repo(&env.project.repo)
            .read_unlocked()
            .expect("state");
        let selection = state
            .after_cycle
            .test
            .and_then(|run| run.selection)
            .unwrap_or_else(|| panic!("no selection for {cmd}: {output:?}"));
        assert_eq!(selection.line(), "tests: 2 of 2 picked, 0 skipped");
        assert!(!selection.all && !selection.traced);
    }
}

#[test]
fn an_audit_writes_its_result_next_to_the_pass_store() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&[], Duration::ZERO);
    project.run(&args(), &tracer.factory()).expect("first run");
    let path = LastAudit::path_in(&project.repo.phase_dir());
    assert_eq!(path.file_name().expect("name"), "last-audit.json");
    assert_eq!(path.parent(), project.store().path().parent());
    assert!(!path.exists(), "only an audit writes it");
    let read = || -> LastAudit {
        serde_json::from_str(&fs::read_to_string(&path).expect("last-audit.json"))
            .expect("an audit")
    };

    let failing = project.tracer(&["tests/test_b.py"], Duration::ZERO);
    let untraced = FakeUntraced::new(&["tests/test_b.py"]);
    project
        .run_with(&audit(), &failing.factory(), &untraced.runner())
        .expect("report of a failed audit");
    let missed = read();
    assert_eq!(missed.commit, project.repo.head_sha().expect("HEAD"));
    assert_eq!((missed.units, missed.missed), (2, vec![PY_B.to_string()]));
    assert!(!missed.at.is_empty());

    project.run(&audit(), &tracer.factory()).expect("audit");
    assert!(read().missed.is_empty());
}

/// Compiles a fake pytest executable into `tools_dir` that reads each `.py`
/// test file passed to it and writes a passing JUnit XML report.
fn install_passing_pytest(tools_dir: &Path) {
    let src = tools_dir.join("passing_pytest.rs");
    fs::write(
        &src,
        r#"use std::env;
use std::fs;
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("passing_pytest 1.0.0");
        return;
    }
    if let Some(report) = args.iter().find_map(|a| a.strip_prefix("--junitxml=")) {
        let mut cases = String::new();
        for arg in args.iter().filter(|a| a.ends_with(".py")) {
            let _ = fs::read_to_string(arg);
            let cls = arg.trim_end_matches(".py").replace(['/', '\\'], ".");
            cases.push_str(&format!(
                "<testcase classname=\"{cls}\" name=\"test_ok\" file=\"{arg}\" line=\"1\" time=\"0.01\"/>"
            ));
        }
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><testsuites><testsuite name=\"pytest\">{cases}</testsuite></testsuites>"
        );
        fs::write(report, xml).expect("write junit");
    }
}
"#,
    )
    .expect("write passing_pytest.rs");
    let suffix = std::env::consts::EXE_SUFFIX;
    let bin = tools_dir.join(format!("passing_pytest{suffix}"));
    let built = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg("--edition=2021")
        .arg("-o")
        .arg(&bin)
        .arg(&src)
        .output()
        .expect("compile passing_pytest");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
}

#[test]
fn phase_run_test_all_passes_env_var_directly_and_through_a_script_and_runs_every_unit() {
    let tools = TempDir::new().expect("tools dir");
    install_fake_prereqs(tools.path());
    install_passing_pytest(tools.path());

    let tracer_works = phase::select::trace::tracer().check().is_ok();
    let tracer_line = if tracer_works {
        ""
    } else {
        "tracer = \"off\"\n"
    };
    let base_toml = format!(
        "live_check_cmd = \"exit 0\"\n\n[test_select]\n{tracer_line}python_runner = \"passing_pytest\"\n"
    );
    let project = PyProject::new(&[], Some(&base_toml));
    let root = project.root();

    let run_phase = |args: &[&str], extra_env: Option<(&str, &str)>| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_phase"));
        cmd.arg("--dir")
            .arg(root)
            .args(args)
            .env("PATH", path_with_prefix(tools.path()))
            .env("PHASE_QUEUE_DIR", tools.path().join("queue"))
            .env_remove("PHASE_QUEUE_TOKEN")
            .env_remove(SELECTION_PATH_VAR)
            .env_remove(TEST_ALL_VAR)
            .stdin(std::process::Stdio::null());
        if let Some((key, value)) = extra_env {
            cmd.env(key, value);
        }
        cmd.output().expect("run phase")
    };

    // Put the repo in DONE so `phase run test --all` is allowed without a terminal.
    let store = StateStore::from_repo(&project.repo);
    store
        .mutate_locked_with_journal(JournalEntry::new("test", "setup", json!({})), |state| {
            state.phase = PhaseKind::Done;
            Ok(())
        })
        .expect("set DONE");

    // 1. Direct `PHASE_TEST_ALL=1` on `phase test-changed --dry-run` selects
    // every unit with the reason of `--all`, while `"0"` or unset does not.
    let dry_all = run_phase(
        &["--json", "test-changed", "--dry-run"],
        Some((TEST_ALL_VAR, "1")),
    );
    assert!(
        dry_all.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&dry_all.stdout),
        String::from_utf8_lossy(&dry_all.stderr)
    );
    let dry_json: serde_json::Value =
        serde_json::from_slice(&dry_all.stdout).expect("dry-run json");
    assert_eq!(dry_json["data"]["all"], true);
    let reasons: Vec<&str> = dry_json["data"]["selected"]
        .as_array()
        .expect("selected")
        .iter()
        .map(|item| item["reason"].as_str().expect("reason"))
        .collect();
    assert_eq!(reasons, ["all tests requested", "all tests requested"]);

    let dry_zero = run_phase(
        &["--json", "test-changed", "--dry-run"],
        Some((TEST_ALL_VAR, "0")),
    );
    assert!(dry_zero.status.success());
    let zero_json: serde_json::Value =
        serde_json::from_slice(&dry_zero.stdout).expect("dry-run zero json");
    assert_eq!(zero_json["data"]["all"], false);

    // 2. End-to-end `phase run test --all` directly and via a wrapper script.
    let call = format!("\"{}\" test-changed", env!("CARGO_BIN_EXE_phase"));
    let script = if cfg!(windows) {
        write(root, "check.cmd", &format!("@echo off\r\n{call}\r\n"));
        ".\\check.cmd"
    } else {
        write(root, "check.sh", &format!("{call}\n"));
        "sh ./check.sh"
    };
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add check script"]);

    for cmd in [call.as_str(), script] {
        let toml = format!("test_cmd = {cmd:?}\n{base_toml}");
        write(root, "phase.toml", &toml);
        git(root, &["add", "phase.toml"]);
        git(root, &["commit", "-m", "configure test_cmd"]);
        phase::accepted::write_accepted_bytes(&project.repo, toml.as_bytes())
            .expect("accept config");

        // Warm the pass store so unchanged units would be skipped on a normal run.
        let first = run_phase(&["--json", "run", "test"], None);
        assert!(
            first.status.success(),
            "first run for {cmd}: {}\n{}",
            String::from_utf8_lossy(&first.stdout),
            String::from_utf8_lossy(&first.stderr)
        );

        // Normal `phase run test`: on hosts with a tracer, unchanged units are skipped.
        let normal = run_phase(&["--json", "run", "test"], None);
        assert!(normal.status.success());
        let normal_json: serde_json::Value =
            serde_json::from_slice(&normal.stdout).expect("normal json");
        assert!(normal_json["data"].get("all").is_none(), "{normal_json}");
        assert_eq!(normal_json["data"]["selection"]["all"], false);
        if tracer_works {
            assert_eq!(
                normal_json["data"]["selection"]["stacks"]["python"]["picked"], 0,
                "normal run should skip unchanged units: {normal_json}"
            );
            assert_eq!(
                normal_json["data"]["selection"]["stacks"]["python"]["skipped"], 2,
                "{normal_json}"
            );
        }

        // `phase run test --all`: selects and runs every unit even though nothing changed,
        // both when `test_cmd` calls `phase test-changed` directly and through a script.
        let all_out = run_phase(&["--json", "run", "test", "--all"], None);
        assert!(
            all_out.status.success(),
            "--all run for {cmd}: {}\n{}",
            String::from_utf8_lossy(&all_out.stdout),
            String::from_utf8_lossy(&all_out.stderr)
        );
        let all_json: serde_json::Value =
            serde_json::from_slice(&all_out.stdout).expect("all json");
        assert_eq!(all_json["data"]["all"], true, "{all_json}");
        assert_eq!(all_json["data"]["selection"]["all"], true, "{all_json}");
        assert_eq!(
            all_json["data"]["selection"]["stacks"]["python"],
            json!({ "units": 2, "picked": 2, "skipped": 0 }),
            "{all_json}"
        );
        assert_eq!(all_json["data"]["warnings"], json!([]), "{all_json}");

        let entry = store.read_journal().expect("journal").pop().expect("entry");
        assert_eq!(entry.action, "plain_run");
        assert_eq!(entry.details["all"], true);
        assert_eq!(entry.details["selection"]["all"], true);

        let state = store.read_unlocked().expect("state");
        let selection = state
            .after_cycle
            .test
            .and_then(|run| run.selection)
            .expect("recorded selection");
        assert!(selection.all);
        assert_eq!(selection.line(), "tests: 2 of 2 picked, 0 skipped");
    }
}

// ------------------------------- the queue (T-368)

/// Only a run that hangs gets here: generous, because the PC may be busy.
const QUEUE_DEADLINE: Duration = Duration::from_secs(300);

/// A queue folder of its own in which another project holds the compute lane.
struct BusyQueue {
    dir: TempDir,
    _other: TempDir,
    seat: Option<QueueGuard>,
}

impl BusyQueue {
    fn new() -> Self {
        let dir = TempDir::new().expect("queue dir");
        let other = TempDir::new().expect("other project");
        let request = Request {
            target: Target::Test,
            repo_root: other.path().to_path_buf(),
            expected_ms: None,
            alone: true,
            expected_peak_bytes: None,
        };
        let seat = Queue::at(dir.path())
            .acquire(&request, false, |_| {})
            .expect("the free lane");
        assert!(seat.holds_lane());
        Self {
            dir,
            _other: other,
            seat: Some(seat),
        }
    }

    /// Starts the real `phase` in `root` with the fake tools in `tools`.
    fn spawn(&self, root: &Path, tools: &Path, args: &[&str]) -> QueuedRun {
        let child = Command::new(env!("CARGO_BIN_EXE_phase"))
            .arg("--dir")
            .arg(root)
            .args(args)
            .env("PATH", path_with_prefix(tools))
            .env("PHASE_QUEUE_DIR", self.dir.path())
            .env_remove("PHASE_QUEUE_TOKEN")
            .env_remove(TEST_ALL_VAR)
            .env(SELECTION_PATH_VAR, tools.join("marks.jsonl"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("start phase");
        QueuedRun(Some(child))
    }

    /// Lets the other project end.
    fn free(&mut self) {
        self.seat = None;
    }
}

/// A started `phase`, killed when an assertion fails first.
struct QueuedRun(Option<std::process::Child>);

impl QueuedRun {
    /// Waits until this run stands in line.
    fn wait_until_queued(&mut self, queue: &BusyQueue) {
        let start = Instant::now();
        while Queue::at(queue.dir.path())
            .snapshot()
            .compute
            .waiting
            .is_empty()
        {
            let child = self.0.as_mut().expect("child");
            if child.try_wait().expect("child status").is_some() {
                let child = self.0.take().expect("child");
                panic!("phase did not wait: {:?}", child.wait_with_output());
            }
            assert!(start.elapsed() < QUEUE_DEADLINE, "phase does not queue");
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// The exit code and everything the run printed.
    fn finish(mut self) -> (Option<i32>, String) {
        let output = self
            .0
            .take()
            .expect("child")
            .wait_with_output()
            .expect("phase output");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        (output.status.code(), text)
    }
}

impl Drop for QueuedRun {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Moves to a branch with one commit that no test depends on: a unit without
/// pass history then has nothing to run for (DEC-054).
fn start_feature_branch(root: &Path) {
    git(root, &["checkout", "-b", "feature"]);
    write(root, "notes.txt", "a note\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "a note"]);
}

/// A Python project of two test files on such a branch. Its runner is a fake
/// tool that writes no report, so a unit that runs fails.
fn unchanged_project(tools: &Path) -> PyProject {
    install_fake_prereqs(tools);
    let toml = "live_check_cmd = \"exit 0\"\n\n[test_select]\npython_runner = \"todo\"\n";
    let project = PyProject::new(&[], Some(toml));
    start_feature_branch(project.root());
    project
}

/// Without a tracer every unit runs, so nothing can be skipped here.
fn has_tracer() -> bool {
    phase::select::trace::tracer().check().is_ok()
}

#[test]
fn a_run_with_nothing_to_run_does_not_queue_and_leaves_its_mark() {
    if !has_tracer() {
        return;
    }
    let project = ListProject::new();
    let (root, tools) = (project.dir.path(), project.tools.path());
    install_fake_prereqs(tools);
    start_feature_branch(root);
    // The first run asks the runner for its test files, so it needs a turn.
    let mut free_queue = BusyQueue::new();
    free_queue.free();
    let (code, text) = free_queue.spawn(root, tools, &["test-changed"]).finish();
    assert_eq!(code, Some(0), "{text}");
    fs::remove_file(tools.join("marks.jsonl")).expect("the mark of the first run");

    let queue = BusyQueue::new();
    // With --no-wait a run that wants a turn ends with exit code 3 at once.
    let run = |args: &[&str]| queue.spawn(root, tools, args).finish();

    let (code, text) = run(&["test-changed", "--no-wait"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("Nothing to run"), "{text}");
    let marks = fs::read_to_string(tools.join("marks.jsonl")).expect("marks");
    let marks: Vec<Mark> = marks
        .lines()
        .map(|line| serde_json::from_str(line).expect("a mark"))
        .collect();
    assert_eq!(marks.len(), 1);
    let counts = &marks[0].stacks["js"].counts;
    assert_eq!((counts.units, counts.picked, counts.skipped), (2, 0, 2));

    for flag in ["--all", "--audit"] {
        let (code, text) = run(&["test-changed", flag, "--no-wait"]);
        assert_eq!(code, Some(3), "{flag}: {text}");
    }
}

#[test]
fn a_selected_unit_waits_and_a_file_changed_during_the_wait_is_seen() {
    if !has_tracer() {
        return;
    }
    let tools = TempDir::new().expect("tools dir");
    let project = unchanged_project(tools.path());
    let mut queue = BusyQueue::new();
    let changed = "def test_it():\n    assert 1\n";
    write(project.root(), "tests/test_b.py", changed);

    let mut run = queue.spawn(project.root(), tools.path(), &["test-changed"]);
    run.wait_until_queued(&queue);
    write(project.root(), "tests/test_a.py", changed);
    queue.free();

    let (_, text) = run.finish();
    assert!(text.contains("Ran 2 of 2 test units"), "{text}");
}

#[test]
fn an_outdated_list_of_test_files_waits() {
    if !has_tracer() {
        return;
    }
    let project = ListProject::new();
    let (root, tools) = (project.dir.path(), project.tools.path());
    install_fake_prereqs(tools);
    start_feature_branch(root);
    let mut queue = BusyQueue::new();

    let mut run = queue.spawn(root, tools, &["test-changed"]);
    run.wait_until_queued(&queue);
    assert_eq!(project.asked(), 0, "the runner is asked after the turn");
    queue.free();
    let (code, text) = run.finish();
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("Nothing to run"), "{text}");
    assert_eq!(project.asked(), 1);

    // Now the answer is known, so the next run has nothing to wait for.
    let queue = BusyQueue::new();
    let (code, text) = queue
        .spawn(root, tools, &["test-changed", "--no-wait"])
        .finish();
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(project.asked(), 1);
}

// ------------------------- targets left out by required features (T-390)

#[test]
fn a_dry_run_names_the_targets_left_out_because_of_required_features() {
    let project = Project::new();
    let root = project.root();
    write(
        root,
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\nx = []\n\n[[bin]]\nname = \"gated_bin\"\npath = \"src/bin/gated_bin.rs\"\nrequired-features = [\"x\"]\n\n[[test]]\nname = \"gated_it\"\nrequired-features = [\"x\"]\n",
    );
    write(root, "src/bin/gated_bin.rs", "fn main() {}\n");
    write(root, "tests/gated_it.rs", "#[test]\nfn t() {}\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add gated targets"]);

    let report = project.run(&dry_run()).expect("dry run");
    assert!(
        report
            .human
            .contains("Left out, because a required feature is off: gated_bin (x), gated_it (x)"),
        "{}",
        report.human
    );
    assert_eq!(report.data["left_out_targets"][1]["target"], "gated_it");
}

// ------------------------- saving a large pass store (GitHub #51)

#[test]
fn a_save_that_takes_long_is_followed_by_a_long_pause() {
    use phase::cmd::test_changed::pause_after_save;
    let seconds = Duration::from_secs;
    assert_eq!(pause_after_save(Duration::from_millis(5)), seconds(2));
    assert_eq!(pause_after_save(Duration::from_millis(100)), seconds(2));
    assert_eq!(pause_after_save(seconds(17)), seconds(340));
}

// ------------------ a command that cannot be started (GitHub #66, T-395)

const PY_C: &str = "python:tests/test_c.py";
const PY_D: &str = "python:tests/test_d.py";
const ONE_JOB: &str = "live_check_cmd = \"true\"\n\n[test_select]\njobs = 1\n";
const TWO_JOBS: &str = "live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\n";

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

// ------------------------------ what a Rust build depends on (T-399)

/// A repository with the package `app`, whose build script reads files, and the
/// package `other` without a build script. Neither has a doc unit: the one of
/// `app` would always run, and the one of `other` depends on the whole workspace.
struct BuildProject {
    dir: TempDir,
    repo: Repo,
}

impl BuildProject {
    /// In the folder `repo` of `dir`.
    fn new(dir: TempDir) -> Self {
        let root = dir.path().join("repo");
        let manifest = |name: &str| {
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\ndoctest = false\n"
            )
        };
        for (path, content) in [
            (
                "Cargo.toml",
                "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"other\"]\n",
            ),
            (".gitignore", "target/\nmade.txt\n"),
            (
                "phase.toml",
                "live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\n",
            ),
            ("app/Cargo.toml", &manifest("app")),
            (
                "app/build.rs",
                r#"fn main() {
    let value = std::fs::read_to_string("gen.txt").unwrap();
    let out = std::env::var("OUT_DIR").unwrap();
    let source = format!("pub const VALUE: i32 = {};\n", value.trim());
    std::fs::write(std::path::Path::new(&out).join("gen.rs"), source).unwrap();
    for path in ["gen.txt", "data", "later.txt", "made.txt"] {
        println!("cargo:rerun-if-changed={path}");
    }
}
"#,
            ),
            ("app/gen.txt", "1\n"),
            ("app/data/a.txt", "1\n"),
            (
                "app/src/lib.rs",
                "include!(concat!(env!(\"OUT_DIR\"), \"/gen.rs\"));\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn is_one() {\n        assert_eq!(super::VALUE, 1);\n    }\n}\n",
            ),
            (
                "app/tests/pure.rs",
                "#[test]\nfn is_one() {\n    assert_eq!(app::VALUE, 1);\n}\n",
            ),
            ("other/Cargo.toml", &manifest("other")),
            ("other/src/lib.rs", ""),
            ("other/tests/plain.rs", "#[test]\nfn runs() {}\n"),
        ] {
            write(&root, path, content);
        }
        git(&root, &["init", "-b", "main"]);
        git(&root, &["config", "user.email", "test@example.com"]);
        git(&root, &["config", "user.name", "Test User"]);
        let lock = Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(&root)
            .output()
            .expect("run cargo");
        assert!(lock.status.success(), "{lock:?}");
        git(&root, &["add", "."]);
        git(&root, &["commit", "-m", "initial commit"]);
        let repo = Repo::discover(&root).expect("discover repo");
        Self { dir, repo }
    }

    fn root(&self) -> &Path {
        self.repo.root()
    }

    fn tracer(&self) -> FakeTracer {
        FakeTracer::new(FakeState {
            root: self.root().to_path_buf(),
            ..FakeState::default()
        })
    }

    fn run(&self, args: &TestChangedArgs, tracer: &FakeTracer) -> Report {
        let ctx = Ctx {
            json: true,
            dir: self.root().to_path_buf(),
            quiet: true,
        };
        run_with_tracer(args, &ctx, &tracer.factory()).expect("run")
    }

    /// Runs `args` and checks that every selected unit passed.
    fn pass(&self, args: &TestChangedArgs, tracer: &FakeTracer) -> Report {
        let report = self.run(args, tracer);
        assert!(report.failed.is_none(), "{}", report.human);
        report
    }

    /// The units a run would select now, each with the reason.
    fn selected(&self) -> BTreeMap<String, String> {
        let report = self.run(&dry_run(), &self.tracer());
        ids(&report, "selected")
            .into_iter()
            .map(|id| (id.clone(), reason_of(&report, "selected", &id)))
            .collect()
    }
}

/// `units` with one reason for all of them.
fn each(units: &[String], reason: &str) -> BTreeMap<String, String> {
    let units = units.iter().cloned();
    units.map(|id| (id, reason.to_string())).collect()
}

#[test]
fn a_file_that_a_build_script_reads_selects_the_units_built_with_it() {
    let project = BuildProject::new(TempDir::new().expect("tempdir"));
    let root = project.root();
    let first = project.pass(&all_args(), &project.tracer());
    let (app, other): (Vec<String>, Vec<String>) = ids(&first, "selected")
        .into_iter()
        .partition(|id| id.starts_with("rust:app:"));
    for id in ["rust:app:lib", "rust:app:test:pure"] {
        assert!(app.iter().any(|unit| unit == id), "{app:?}");
    }
    assert!(!other.is_empty());
    assert_eq!(project.selected(), BTreeMap::new());

    // A named file, a new and a removed file in a named folder, and a named path
    // that did not exist.
    for (path, content, reason) in [
        ("app/gen.txt", Some("2\n"), "changed: app/gen.txt"),
        ("app/data/b.txt", Some("1\n"), "changed: app/data"),
        ("app/data/a.txt", None, "changed: app/data, app/data/a.txt"),
        ("app/later.txt", Some("1\n"), "changed: app/later.txt"),
    ] {
        let before = fs::read_to_string(root.join(path)).ok();
        let set = |content: Option<&str>| match content {
            Some(content) => write(root, path, content),
            None => fs::remove_file(root.join(path)).expect("remove file"),
        };
        set(content);
        assert_eq!(project.selected(), each(&app, reason), "{path}");
        set(before.as_deref());
        assert_eq!(project.selected(), BTreeMap::new(), "{path}");
    }

    write(root, "app/gen.txt", "2\n");
    let explained_units = explained(
        &project.run(&explain(&["app/gen.txt"]), &project.tracer()),
        0,
    );
    let read: Vec<_> = app.iter().map(|id| pair(id, "read it")).collect();
    assert_eq!(explained_units, read);

    // The test fails now, and the audit agrees with the selection.
    let failing = FakeTracer::new(FakeState {
        root: root.to_path_buf(),
        failing_command: Some("pure".to_string()),
        ..FakeState::default()
    });
    let report = project.run(&audit(), &failing);
    assert_eq!(report.data["missed"], json!([]), "{}", report.human);
    assert_eq!(
        report.data["failed_selected"],
        json!(["rust:app:test:pure"])
    );

    // `ignore` applies to what a build script reads.
    write(root, "app/gen.txt", "1\n");
    project.pass(&args(), &project.tracer());
    write(root, "app/gen.txt", "3\n");
    assert_eq!(project.selected(), each(&app, "changed: app/gen.txt"));
    write(
        root,
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\nignore = [\"app/gen.txt\"]\n",
    );
    assert_eq!(project.selected(), BTreeMap::new());
}

#[test]
fn a_rust_record_of_an_older_phase_runs_once() {
    let project = BuildProject::new(TempDir::new().expect("tempdir"));
    let first = project.pass(&all_args(), &project.tracer());
    let units = ids(&first, "selected");
    assert_eq!(project.selected(), BTreeMap::new());

    let path = PassStore::path_in(&project.repo.phase_dir());
    let text = fs::read_to_string(&path).expect("read store");
    let mut store: serde_json::Value = serde_json::from_str(&text).expect("parse store");
    let records = store["units"].as_object_mut().expect("units");
    for record in records.values_mut() {
        let trace = record["trace"].as_object_mut().expect("trace");
        assert_eq!(trace.remove("build_inputs"), Some(json!(true)));
    }
    fs::write(&path, store.to_string()).expect("write store");

    let reason = format!("always runs: {NO_BUILD_INPUTS_REASON}");
    assert_eq!(project.selected(), each(&units, &reason));
    let again = project.pass(&args(), &project.tracer());
    assert_eq!(ids(&again, "selected"), units);
    assert_eq!(project.selected(), BTreeMap::new());
}

#[test]
fn a_file_that_a_test_creates_was_missing_for_the_build_and_is_no_clash() {
    let project = BuildProject::new(TempDir::new().expect("tempdir"));
    // Git ignores the file, so its digest is the one of its content.
    let tracer = FakeTracer::new(FakeState {
        root: project.root().to_path_buf(),
        creates: Some(("pure".to_string(), "app/made.txt".to_string())),
        ..FakeState::default()
    });
    let first = project.pass(&all_args(), &tracer);
    let app: Vec<String> = ids(&first, "selected")
        .into_iter()
        .filter(|id| id.starts_with("rust:app:"))
        .collect();
    let serial = || {
        let store = PassStore::load(&project.repo.phase_dir()).expect("load store");
        store.serial().clone()
    };

    // The build script would find it now. The other units of the package were
    // only built with it, so they do not disturb the test that writes it.
    assert_eq!(project.selected(), each(&app, "changed: app/made.txt"));
    assert_eq!(serial(), BTreeSet::new());

    project.pass(&args(), &tracer);
    assert_eq!(project.selected(), BTreeMap::new());
    assert_eq!(serial(), BTreeSet::new());
}

#[test]
fn cargo_settings_are_inputs_of_every_rust_unit() {
    // Not in the temp folder, whose files are no inputs of a test.
    let dir = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).expect("tempdir");
    let project = BuildProject::new(dir);
    let root = project.root();
    // With a doc unit.
    let manifest = fs::read_to_string(root.join("other/Cargo.toml")).expect("read manifest");
    let manifest = manifest.replace("doctest = false", "doctest = true");
    write(root, "other/Cargo.toml", &manifest);
    let first = project.pass(&all_args(), &project.tracer());
    let units = ids(&first, "selected");
    assert!(units.contains(&"rust:other:doc".to_string()), "{units:?}");
    assert_eq!(project.selected(), BTreeMap::new());
    let all_name = |part: &str| {
        let selected = project.selected();
        assert!(selected.keys().eq(&units), "{selected:?}");
        for (id, reason) in &selected {
            assert!(
                reason.starts_with("changed: ") && reason.contains(part),
                "{id}: {reason}"
            );
        }
    };

    // A new file above the repository.
    let above = project.dir.path().join(".cargo");
    write(&above, "config.toml", "[env]\nFOO = \"1\"\n");
    all_name("config.toml");
    fs::remove_dir_all(&above).expect("remove settings");
    assert_eq!(project.selected(), BTreeMap::new());

    // A new one in the workspace, then a change of it.
    write(root, ".cargo/config.toml", "[env]\nFOO = \"1\"\n");
    all_name(".cargo/config.toml");
    project.pass(&args(), &project.tracer());
    assert_eq!(project.selected(), BTreeMap::new());
    write(root, ".cargo/config.toml", "[env]\nFOO = \"2\"\n");
    all_name(".cargo/config.toml");
}
