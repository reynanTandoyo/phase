//! Shared helpers of the `run_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use super::support2::*;
use phase::accepted;
use phase::cli::{RunArgs, RunTarget, RunTestArgs};
use phase::cmd::Ctx;
use phase::cmd::run::{WaveVerifier, run_with_verifier};
use phase::error::PhaseError;
use phase::gates::TodoInspector;
use phase::git::Repo;
use phase::state::{JournalEntry, PhaseKind, Stamp, StampOutcome, StateStore};
use phase::steps::{StepResult, StepStatus};
use phase::todo_cli::{PendingCheck, TaskInfo, VerifyFailure, VerifyWaveOutcome};
use serde_json::json;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;
use tempfile::TempDir;

pub type WaveOutcomeFn = Box<dyn Fn(&str) -> Result<VerifyWaveOutcome, PhaseError>>;

/// The `only` one check step received: `None` for every task, `Some(ids)` for
/// the listed tasks (DEC-038).
pub type Scope = Option<Vec<String>>;

pub struct FakeWave {
    pub outcome: WaveOutcomeFn,
    /// What `retry_given_back` returns; `Off` by default, so nothing is retried.
    pub retry: VerifyWaveOutcome,
    /// Per-call `retry_given_back` outcomes; once empty, falls back to `retry`.
    pub retry_outcomes: RefCell<VecDeque<VerifyWaveOutcome>>,
    /// Optional delay inside `verify_wave` and `retry_given_back` for timing tests.
    pub wave_delay: Option<Duration>,
    pub retry_delay: Option<Duration>,
    /// The `only` of each `verify_wave` call, in call order.
    pub wave_only: RefCell<Vec<Scope>>,
    /// The `only` of each `retry_given_back` call, in call order.
    pub retry_only: RefCell<Vec<Scope>>,
    /// The tasks todo knows: the done ones with a pending check (T-161).
    pub tasks: Vec<TaskInfo>,
    /// The IDs and the note of each `mark_verified` call (DEC-071).
    pub marked: RefCell<Vec<(Vec<String>, String)>>,
    /// Makes `mark_verified` fail.
    pub refuse_mark: bool,
    /// A file that gets the line `retry` when `retry_given_back` runs.
    pub retry_log: Option<PathBuf>,
}

impl FakeWave {
    pub fn new(outcome: impl Fn(&str) -> Result<VerifyWaveOutcome, PhaseError> + 'static) -> Self {
        Self {
            outcome: Box::new(outcome),
            retry: VerifyWaveOutcome::Off,
            retry_outcomes: RefCell::new(VecDeque::new()),
            wave_delay: None,
            retry_delay: None,
            wave_only: RefCell::new(Vec::new()),
            retry_only: RefCell::new(Vec::new()),
            tasks: Vec::new(),
            marked: RefCell::new(Vec::new()),
            refuse_mark: false,
            retry_log: None,
        }
    }

    /// Makes todo know `tasks`, all done with a pending deferred check, so the
    /// verifier can place a task created during the cycle (T-161).
    pub fn with_pending_tasks(mut self, tasks: Vec<TaskInfo>) -> Self {
        self.tasks = tasks;
        self
    }

    pub fn passing(checked: usize, passed: &[&str]) -> Self {
        let passed: Vec<String> = passed.iter().map(|s| (*s).to_owned()).collect();
        Self::new(move |_| {
            Ok(VerifyWaveOutcome::Ran {
                checked,
                passed: passed.clone(),
                failed: Vec::new(),
                given_back: Vec::new(),
            })
        })
    }

    /// Makes `retry_given_back` return `outcome` (todo 1.5.0).
    pub fn with_retry(mut self, outcome: VerifyWaveOutcome) -> Self {
        self.retry = outcome;
        self
    }

    /// Makes successive `retry_given_back` calls return `outcomes` in order.
    pub fn with_retry_outcomes(self, outcomes: Vec<VerifyWaveOutcome>) -> Self {
        *self.retry_outcomes.borrow_mut() = VecDeque::from(outcomes);
        self
    }

    /// Sleeps for `delay` inside `verify_wave`.
    pub fn with_wave_delay(mut self, delay: Duration) -> Self {
        self.wave_delay = Some(delay);
        self
    }

    /// Sleeps for `delay` inside `retry_given_back`.
    pub fn with_retry_delay(mut self, delay: Duration) -> Self {
        self.retry_delay = Some(delay);
        self
    }

    pub fn call_count(&self) -> usize {
        self.wave_only.borrow().len()
    }

    /// The `only` of each `verify_wave` call, in call order.
    pub fn wave_only_args(&self) -> Vec<Scope> {
        self.wave_only.borrow().clone()
    }

    /// The `only` of each `retry_given_back` call, in call order.
    pub fn retry_only_args(&self) -> Vec<Scope> {
        self.retry_only.borrow().clone()
    }
}

impl TodoInspector for FakeWave {
    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        self.tasks
            .iter()
            .find(|task| task.id.eq_ignore_ascii_case(id))
            .cloned()
            .ok_or_else(|| PhaseError::gate_refused(format!("task {id} not found in todo")))
    }

    fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        Ok(Vec::new())
    }

    fn max_task_id(&self) -> Result<u32, PhaseError> {
        Ok(0)
    }

    fn pending_deferred_checks(&self) -> Result<Vec<String>, PhaseError> {
        Ok(self.tasks.iter().map(|task| task.id.clone()).collect())
    }
}

impl WaveVerifier for FakeWave {
    fn inspector(&self) -> Option<&dyn TodoInspector> {
        Some(self)
    }

    fn verify_wave(
        &self,
        agent: &str,
        only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        self.wave_only
            .borrow_mut()
            .push(only.map(<[String]>::to_vec));
        if let Some(delay) = self.wave_delay {
            thread::sleep(delay);
        }
        (self.outcome)(agent)
    }

    fn retry_given_back(
        &self,
        _agent: &str,
        only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        self.retry_only
            .borrow_mut()
            .push(only.map(<[String]>::to_vec));
        if let Some(delay) = self.retry_delay {
            thread::sleep(delay);
        }
        if let Some(order) = &self.retry_log {
            append_line(order, "retry");
        }
        if let Some(next) = self.retry_outcomes.borrow_mut().pop_front() {
            return Ok(next);
        }
        Ok(self.retry.clone())
    }

    fn pending_checks(&self) -> Result<Vec<PendingCheck>, PhaseError> {
        Ok(self
            .tasks
            .iter()
            .map(|task| PendingCheck {
                task: task.id.clone(),
                verify: format!("check \"{}\"", task.id),
            })
            .collect())
    }

    fn mark_verified(
        &self,
        agent: &str,
        ids: &[String],
        note: &str,
    ) -> Result<Vec<String>, PhaseError> {
        assert_eq!(agent, "phase");
        if self.refuse_mark {
            return Err(PhaseError::command_failed("TODO.md is locked"));
        }
        self.marked
            .borrow_mut()
            .push((ids.to_vec(), note.to_owned()));
        Ok(ids.to_vec())
    }
}

pub struct TestRepo {
    pub _tmp: TempDir,
    pub repo: Repo,
    pub store: StateStore,
}

impl TestRepo {
    pub fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        new_repo(
            root,
            &[
                ("user.name", "Test User"),
                ("user.email", "test@example.com"),
            ],
        );

        fs::write(root.join("app.txt"), "initial\n").unwrap();
        git(root, &["add", "app.txt"]);
        git(root, &["commit", "-m", "initial commit"]);

        let repo = Repo::discover(root).unwrap();
        let store = StateStore::from_repo(&repo);
        Self {
            _tmp: tmp,
            repo,
            store,
        }
    }

    pub fn write_accepted_config(&self, test_cmd: &str, build_cmd: &str, live_check_cmd: &str) {
        let toml = format!(
            "test_cmd = \"{test_cmd}\"\nbuild_cmd = \"{build_cmd}\"\nlive_check_cmd = \"{live_check_cmd}\"\n"
        );
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }

    pub fn set_state(&self, mutate: impl FnOnce(&mut phase::state::CycleState)) {
        let entry = JournalEntry::new("test", "setup", json!({}));
        self.store
            .mutate_locked_with_journal(entry, |state| {
                mutate(state);
                Ok(())
            })
            .unwrap();
    }

    pub fn ctx(&self) -> Ctx {
        Ctx {
            json: true,
            dir: self.repo.root().to_path_buf(),
            quiet: true,
        }
    }

    /// Puts the cycle in TEST with one task open at start, so the retry and the
    /// wave have a task of this cycle to check (DEC-038).
    pub fn enter_test_with_cycle_task(&self) {
        self.set_state(|s| {
            s.phase = PhaseKind::Test;
            s.open_at_start = vec!["T-001".to_owned()];
        });
    }

    pub fn commit_file(&self, rel: &str, content: &str, msg: &str) -> String {
        let path = self.repo.root().join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, content).unwrap();
        git(self.repo.root(), &["add", rel]);
        git(self.repo.root(), &["commit", "-m", msg]);
        self.repo.head_sha().unwrap()
    }
}

pub fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

pub fn pass_stamp(sha: &str, command: &str) -> Stamp {
    Stamp {
        sha: sha.to_owned(),
        at: "2026-01-01T00:00:00Z".to_owned(),
        command: command.to_owned(),
        exit_code: 0,
        outcome: StampOutcome::Pass,
    }
}

/// A `test_cmd` that creates `marker.txt` in the repo root, so a test can tell
/// whether the command ran.
pub fn marker_cmd() -> &'static str {
    if cfg!(windows) {
        "type nul > marker.txt"
    } else {
        "touch marker.txt"
    }
}

/// Two failed task checks, as `todo verify --wave` reports them.
pub fn two_failing_checks_wave() -> FakeWave {
    FakeWave::new(|_| {
        Ok(VerifyWaveOutcome::Ran {
            checked: 3,
            passed: vec!["T-001".to_owned()],
            failed: vec![
                VerifyFailure {
                    task: "T-002".to_owned(),
                    exit_code: Some(1),
                    last_line: "test foo failed".to_owned(),
                    timed_out: false,
                    log: Some(".todo/logs/T-002.log".to_owned()),
                },
                VerifyFailure {
                    task: "T-003".to_owned(),
                    exit_code: Some(2),
                    last_line: "assertion failed".to_owned(),
                    timed_out: false,
                    log: None,
                },
            ],
            given_back: vec!["T-002".to_owned(), "T-003".to_owned()],
        })
    })
}

/// A done task of `milestone` with a pending check.
pub fn done_in(id: &str, milestone: &str) -> TaskInfo {
    TaskInfo {
        id: id.to_owned(),
        title: format!("Task {id}"),
        status: "done".to_owned(),
        milestone: Some(milestone.to_owned()),
        ancestors: vec![milestone.to_owned()],
        ..TaskInfo::default()
    }
}

pub fn live_check_run() -> RunArgs {
    RunArgs {
        target: RunTarget::LiveCheck,
        no_wait: false,
        priority: None,
    }
}

// ------------------------------------------------------------ run clean (DEC-024)

impl TestRepo {
    pub fn write_accepted_toml(&self, toml: &str) {
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }
}

// ------------------------------------------------------------ run records & steps (T-166)

/// A `test_cmd` that prints two PHASE-STEP lines (one ok, one failed) and exits 1.
pub fn failing_steps_cmd() -> &'static str {
    if cfg!(windows) {
        "echo PHASE-STEP unit ok 1.5& echo PHASE-STEP lint failed 0.25& echo PHASE-STEP e2e failed 2& exit 1"
    } else {
        "printf 'PHASE-STEP unit ok 1.5\\nPHASE-STEP lint failed 0.25\\nPHASE-STEP e2e failed 2\\n' && exit 1"
    }
}

/// A `test_cmd` that prints ok and skipped PHASE-STEP lines and exits 0.
pub fn passing_steps_cmd() -> &'static str {
    if cfg!(windows) {
        "echo PHASE-STEP unit ok 1.25& echo PHASE-STEP e2e skipped 0& exit 0"
    } else {
        "printf 'PHASE-STEP unit ok 1.25\\nPHASE-STEP e2e skipped 0\\n' && exit 0"
    }
}

/// A `test_cmd` that writes `PHASE_CHANGED_SINCE` and `PHASE_RERUN_STEPS` to
/// `env.txt` and exits 0.
pub fn dump_env_cmd() -> &'static str {
    if cfg!(windows) {
        "(if defined PHASE_CHANGED_SINCE (echo since=%PHASE_CHANGED_SINCE%) else (echo since=UNSET))> env.txt & (if defined PHASE_RERUN_STEPS (echo rerun=[%PHASE_RERUN_STEPS%]) else (echo rerun=[]))>> env.txt"
    } else {
        "printf 'since=%s\\nrerun=[%s]\\n' \"${PHASE_CHANGED_SINCE-UNSET}\" \"$PHASE_RERUN_STEPS\" > env.txt"
    }
}

pub fn step(name: &str, status: StepStatus, seconds: f64) -> StepResult {
    StepResult {
        name: name.to_owned(),
        status,
        seconds,
    }
}

// ------------------------------------------------------------ changed files (T-168)

impl TestRepo {
    /// Commits every path in `files`, each written with one line of text, in one commit.
    pub fn commit_files(&self, files: &[String], msg: &str) {
        for rel in files {
            let path = self.repo.root().join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "x\n").unwrap();
        }
        let mut add = vec!["add", "--"];
        add.extend(files.iter().map(String::as_str));
        git(self.repo.root(), &add);
        git(self.repo.root(), &["commit", "-m", msg]);
    }
}

/// Runs `phase run test` with `wave` and returns its report.
pub fn run_test_report(env: &TestRepo, wave: &FakeWave) -> phase::cmd::Report {
    run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
        wave,
    )
    .unwrap()
}
