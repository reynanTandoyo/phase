//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use phase::accepted;
use phase::cli::{BaselineArgs, RunArgs, RunTarget, RunTestArgs};
use phase::cmd::Ctx;
use phase::cmd::run::{
    RunUsage, SharedWith, WaveVerifier, attach_shared_failure_hint, changed_list_env,
    last_run_needs, output_tail, run as run_cmd, run_as_owner_with_verifier, run_warnings,
    run_with_verifier, running_beside_line, shared_failure_note, wait_line,
};
use phase::error::{EXIT_REFUSED, EXIT_USAGE, PhaseError};
use phase::gates::TodoInspector;
use phase::git::Repo;
use phase::integrity;
use phase::queue::{Entry, Queue, Request, Target, WaitReason, WaitStatus};
use phase::select::mark::root_key;
use phase::select::rule::TEST_CMD_LINE;
use phase::state::{
    Baseline, DispatchRecord, JournalEntry, PhaseKind, RunRecord, Stamp, StampOutcome, StateStore,
    TestRule,
};
use phase::steps::{StepResult, StepStatus};
use phase::todo_cli::{PendingCheck, TaskInfo, VerifyFailure, VerifyWaveOutcome};
use serde_json::json;
use tempfile::TempDir;

type WaveOutcomeFn = Box<dyn Fn(&str) -> Result<VerifyWaveOutcome, PhaseError>>;

/// The `only` one check step received: `None` for every task, `Some(ids)` for
/// the listed tasks (DEC-038).
type Scope = Option<Vec<String>>;

struct FakeWave {
    outcome: WaveOutcomeFn,
    /// What `retry_given_back` returns; `Off` by default, so nothing is retried.
    retry: VerifyWaveOutcome,
    /// Per-call `retry_given_back` outcomes; once empty, falls back to `retry`.
    retry_outcomes: RefCell<VecDeque<VerifyWaveOutcome>>,
    /// Optional delay inside `verify_wave` and `retry_given_back` for timing tests.
    wave_delay: Option<Duration>,
    retry_delay: Option<Duration>,
    /// The `only` of each `verify_wave` call, in call order.
    wave_only: RefCell<Vec<Scope>>,
    /// The `only` of each `retry_given_back` call, in call order.
    retry_only: RefCell<Vec<Scope>>,
    /// The tasks todo knows: the done ones with a pending check (T-161).
    tasks: Vec<TaskInfo>,
    /// The IDs and the note of each `mark_verified` call (DEC-071).
    marked: RefCell<Vec<(Vec<String>, String)>>,
    /// Makes `mark_verified` fail.
    refuse_mark: bool,
    /// A file that gets the line `retry` when `retry_given_back` runs.
    retry_log: Option<PathBuf>,
}

impl FakeWave {
    fn new(outcome: impl Fn(&str) -> Result<VerifyWaveOutcome, PhaseError> + 'static) -> Self {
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
    fn with_pending_tasks(mut self, tasks: Vec<TaskInfo>) -> Self {
        self.tasks = tasks;
        self
    }

    fn passing(checked: usize, passed: &[&str]) -> Self {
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
    fn with_retry(mut self, outcome: VerifyWaveOutcome) -> Self {
        self.retry = outcome;
        self
    }

    /// Makes successive `retry_given_back` calls return `outcomes` in order.
    fn with_retry_outcomes(self, outcomes: Vec<VerifyWaveOutcome>) -> Self {
        *self.retry_outcomes.borrow_mut() = VecDeque::from(outcomes);
        self
    }

    /// Sleeps for `delay` inside `verify_wave`.
    fn with_wave_delay(mut self, delay: Duration) -> Self {
        self.wave_delay = Some(delay);
        self
    }

    /// Sleeps for `delay` inside `retry_given_back`.
    fn with_retry_delay(mut self, delay: Duration) -> Self {
        self.retry_delay = Some(delay);
        self
    }

    fn call_count(&self) -> usize {
        self.wave_only.borrow().len()
    }

    /// The `only` of each `verify_wave` call, in call order.
    fn wave_only_args(&self) -> Vec<Scope> {
        self.wave_only.borrow().clone()
    }

    /// The `only` of each `retry_given_back` call, in call order.
    fn retry_only_args(&self) -> Vec<Scope> {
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

struct TestRepo {
    _tmp: TempDir,
    repo: Repo,
    store: StateStore,
}

impl TestRepo {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        git(root, &["init", "-b", "main"]);
        git(root, &["config", "user.name", "Test User"]);
        git(root, &["config", "user.email", "test@example.com"]);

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

    fn write_accepted_config(&self, test_cmd: &str, build_cmd: &str, live_check_cmd: &str) {
        let toml = format!(
            "test_cmd = \"{test_cmd}\"\nbuild_cmd = \"{build_cmd}\"\nlive_check_cmd = \"{live_check_cmd}\"\n"
        );
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }

    fn set_state(&self, mutate: impl FnOnce(&mut phase::state::CycleState)) {
        let entry = JournalEntry::new("test", "setup", json!({}));
        self.store
            .mutate_locked_with_journal(entry, |state| {
                mutate(state);
                Ok(())
            })
            .unwrap();
    }

    fn ctx(&self) -> Ctx {
        Ctx {
            json: true,
            dir: self.repo.root().to_path_buf(),
            quiet: true,
        }
    }

    /// Puts the cycle in TEST with one task open at start, so the retry and the
    /// wave have a task of this cycle to check (DEC-038).
    fn enter_test_with_cycle_task(&self) {
        self.set_state(|s| {
            s.phase = PhaseKind::Test;
            s.open_at_start = vec!["T-001".to_owned()];
        });
    }

    fn commit_file(&self, rel: &str, content: &str, msg: &str) -> String {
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

fn git(dir: &Path, args: &[&str]) {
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

fn pass_stamp(sha: &str, command: &str) -> Stamp {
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
fn marker_cmd() -> &'static str {
    if cfg!(windows) {
        "type nul > marker.txt"
    } else {
        "touch marker.txt"
    }
}

/// A `test_cmd` that appends a line to `app.txt`, the tracked file the fixture
/// commits, so the command changes a tracked file (DEC-033).
fn append_cmd() -> &'static str {
    if cfg!(windows) {
        "echo x>> app.txt"
    } else {
        "echo x >> app.txt"
    }
}

#[test]
fn run_refuses_without_accepted_config() {
    let env = TestRepo::new();
    env.enter_test_with_cycle_task();

    let err = run_cmd(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.fixes().iter().any(|f| f.contains("phase start")));
}

#[test]
fn run_test_stamps_head_on_success() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let head = env.repo.head_sha().unwrap();
    let wave = FakeWave::new(|agent| {
        assert_eq!(agent, "phase");
        Ok(VerifyWaveOutcome::Ran {
            checked: 2,
            passed: vec!["T-001".to_owned(), "T-002".to_owned()],
            failed: Vec::new(),
            given_back: Vec::new(),
        })
    });

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    assert_eq!(wave.call_count(), 1);
    assert!(
        env.repo.root().join("marker.txt").is_file(),
        "a passing wave must let test_cmd run"
    );
    assert_eq!(report.command, "run test");
    assert!(report.next.iter().any(|n| n == "phase advance"));
    assert_eq!(
        report.data["deferred_checks"],
        json!({
            "checked": 2,
            "passed": ["T-001", "T-002"],
            "retried": [],
            "given_back": [],
            "without_check": 0,
            "covered": [],
        })
    );
    assert!(
        report
            .human
            .contains("given-back retry: none\ndeferred checks: 2 run, 2 passed, 0 given back (0 scope tasks with no pending check)"),
        "{}",
        report.human
    );
    let checks_line = report
        .human
        .find("deferred checks: 2 run, 2 passed, 0 given back");
    let tests_line = report.human.find("Tests passed (exit 0)");
    assert!(
        matches!((checks_line, tests_line), (Some(c), Some(t)) if c < t),
        "the deferred-check line comes before the test line: {}",
        report.human
    );

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.test_stamp.expect("test_stamp should be recorded");
    assert_eq!(stamp.sha, head);
    assert_eq!(stamp.outcome, StampOutcome::Pass);
    assert_eq!(stamp.exit_code, 0);
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_test_uses_singular_noun_for_one_deferred_check() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(1, &["T-001"]);

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    assert_eq!(wave.call_count(), 1);
    assert!(
        report.human.contains(
            "deferred checks: 1 run, 1 passed, 0 given back (0 scope tasks with no pending check)"
        ),
        "{}",
        report.human
    );
}

#[test]
fn run_test_leaves_test_open_on_failure() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 1", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    let err = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(!err.fixes().is_empty());
    assert_eq!(
        wave.call_count(),
        1,
        "the deferred wave runs even when test_cmd fails"
    );

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Test);
    assert!(state.test_stamp.is_none());
}

/// Two failed task checks, as `todo verify --wave` reports them.
fn two_failing_checks_wave() -> FakeWave {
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

#[test]
fn run_test_runs_test_cmd_and_fails_without_stamp_when_deferred_checks_fail() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = two_failing_checks_wave();

    let err = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();
    assert_eq!(wave.call_count(), 1);
    assert!(
        env.repo.root().join("marker.txt").is_file(),
        "failed task checks must not stop test_cmd from running (GitHub #19)"
    );
    assert_eq!(err.code(), "command_failed");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    let message = err.to_string();
    assert!(
        message.starts_with(
            "deferred task checks failed: T-002 (exit 1, test foo failed, log: .todo/logs/T-002.log), T-003 (exit 2, assertion failed); test command passed (exit 0)"
        ),
        "{message}"
    );
    assert!(message.ends_with("TEST remains open"), "{message}");
    assert_eq!(
        err.hint(),
        Some(
            "fix each failed check or its code (a wrong verify line: todo set <id> --verify \"<command>\"), then run `phase run test` again; it retries the tasks a failed check gave back"
        )
    );
    assert_eq!(
        err.fixes(),
        &[
            "todo show T-002 T-003".to_owned(),
            "phase run test".to_owned(),
        ]
    );

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Test);
    assert!(state.test_stamp.is_none(), "a failed check stamps nothing");
    let record = state.runs.test.expect("the failed run is recorded");
    assert_eq!(record.outcome, StampOutcome::Fail);
    assert_eq!(record.exit_code, 0, "test_cmd itself exited 0");
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_test_reports_failed_task_checks_and_failed_test_cmd_in_one_run() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 1", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = two_failing_checks_wave();

    let err = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();
    assert_eq!(wave.call_count(), 1);
    assert_eq!(err.code(), "command_failed");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    let message = err.to_string();
    assert!(
        message.starts_with(
            "deferred task checks failed for T-002, T-003 and test command failed with exit code 1"
        ),
        "{message}"
    );
    assert!(message.ends_with("TEST remains open"), "{message}");
    let hint = err.hint().expect("a hint names each failed check");
    assert!(
        hint.contains("T-002 (exit 1, test foo failed, log: .todo/logs/T-002.log)")
            && hint.contains("T-003 (exit 2, assertion failed)"),
        "{hint}"
    );
    assert_eq!(
        err.fixes(),
        &[
            "todo show T-002 T-003".to_owned(),
            "phase run test".to_owned(),
        ]
    );

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Test);
    assert!(state.test_stamp.is_none());
    let record = state.runs.test.expect("the failed run is recorded");
    assert_eq!(record.outcome, StampOutcome::Fail);
    assert_eq!(record.exit_code, 1);
}

#[test]
fn run_test_journals_the_failed_task_checks_next_to_the_test_result() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 1", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = two_failing_checks_wave();

    run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();

    let journal = fs::read_to_string(env.store.journal_path()).unwrap();
    let entry = journal
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .rfind(|entry| entry["action"] == "run_test")
        .expect("the run is journaled");
    let details = &entry["details"];
    assert_eq!(details["exit_code"], json!(1));
    assert_eq!(details["outcome"], json!("fail"));
    let failed = details["deferred_checks"]["failed"]
        .as_array()
        .expect("the journal keeps the failed task checks");
    let tasks: Vec<&str> = failed
        .iter()
        .filter_map(|item| item["task"].as_str())
        .collect();
    assert_eq!(tasks, ["T-002", "T-003"]);
}

#[test]
fn run_test_refuses_without_stamp_when_tasks_are_already_claimed() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::new(|_| {
        Err(PhaseError::gate_refused("tasks still claimed: T-012")
            .with_hint("finish or release the claimed tasks, then run `phase run test` again")
            .with_fix("todo list"))
    });

    let err = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();
    assert_eq!(wave.call_count(), 1);
    assert_eq!(err.code(), "gate_refused");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.to_string().contains("T-012"), "{err}");
    assert_eq!(err.fixes(), &["todo list".to_owned()]);
    assert!(
        env.repo.root().join("marker.txt").is_file(),
        "test_cmd runs before the wave"
    );

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Test);
    assert!(state.test_stamp.is_none());
    let record = state.runs.test.expect("the finished test run is recorded");
    assert_eq!(record.outcome, StampOutcome::Fail);
    assert_eq!(record.exit_code, 0);
}

#[test]
fn run_test_stamps_when_deferred_checks_are_off() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let head = env.repo.head_sha().unwrap();
    let wave = FakeWave::new(|_| Ok(VerifyWaveOutcome::Off));

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    assert_eq!(wave.call_count(), 1);
    assert!(
        env.repo.root().join("marker.txt").is_file(),
        "with checks off, test_cmd still runs"
    );
    assert_eq!(report.data["deferred_checks"], json!("off"));
    assert!(
        report
            .human
            .contains("deferred task checks are off in todo.toml"),
        "{}",
        report.human
    );

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.test_stamp.expect("test_stamp should be recorded");
    assert_eq!(stamp.sha, head);
    assert_eq!(stamp.outcome, StampOutcome::Pass);
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_test_retries_given_back_tasks_before_the_deferred_checks() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(1, &["T-001"]).with_retry(VerifyWaveOutcome::Ran {
        checked: 1,
        passed: vec!["T-004".to_owned()],
        failed: Vec::new(),
        given_back: Vec::new(),
    });

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    assert_eq!(wave.call_count(), 1);
    assert!(
        env.repo.root().join("marker.txt").is_file(),
        "a passing retry and wave must let test_cmd run"
    );
    assert_eq!(
        report.data["deferred_checks"],
        json!({
            "checked": 1,
            "passed": ["T-001"],
            "retried": ["T-004"],
            "given_back": [],
            "without_check": 0,
            "covered": [],
        })
    );
    assert!(
        report
            .human
            .contains("given-back retry: 1 retried, 1 passed"),
        "{}",
        report.human
    );
    let retried_at = report.human.find("given-back retry: 1 retried, 1 passed");
    let checks_at = report
        .human
        .find("deferred checks: 1 run, 1 passed, 0 given back");
    assert!(
        matches!((retried_at, checks_at), (Some(r), Some(c)) if r < c),
        "the retry line comes before the deferred-check line: {}",
        report.human
    );

    let state = env.store.read_unlocked().unwrap();
    assert!(state.test_stamp.is_some(), "test_stamp should be recorded");
}

#[test]
fn run_test_fails_after_test_cmd_when_a_given_back_task_still_fails() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]).with_retry(VerifyWaveOutcome::Ran {
        checked: 1,
        passed: Vec::new(),
        failed: vec![VerifyFailure {
            task: "T-004".to_owned(),
            exit_code: Some(1),
            last_line: "still broken".to_owned(),
            timed_out: false,
            log: None,
        }],
        given_back: vec!["T-004".to_owned()],
    });

    let err = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();
    assert_eq!(
        wave.call_count(),
        1,
        "a failed retry no longer stops the deferred wave (GitHub #19)"
    );
    assert!(
        env.repo.root().join("marker.txt").is_file(),
        "a failed retry must not stop test_cmd from running"
    );
    assert_eq!(err.code(), "command_failed");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(
        err.to_string().starts_with(
            "deferred task checks failed: T-004 (exit 1, still broken); test command passed (exit 0)"
        ),
        "{err}"
    );
    assert_eq!(
        err.fixes(),
        &["todo show T-004".to_owned(), "phase run test".to_owned()]
    );

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Test);
    assert!(state.test_stamp.is_none());
}

#[test]
fn run_test_retries_nothing_when_no_task_was_given_back_or_checks_are_off() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();

    // The default retry outcome is Off: nothing was given back.
    let wave = FakeWave::passing(1, &["T-001"]);
    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    assert_eq!(wave.call_count(), 1);
    assert_eq!(
        report.data["deferred_checks"],
        json!({
            "checked": 1,
            "passed": ["T-001"],
            "retried": [],
            "given_back": [],
            "without_check": 0,
            "covered": [],
        })
    );
    assert!(
        report.human.contains("given-back retry: none"),
        "{}",
        report.human
    );

    // Retry outcome Off: verification is disabled, so nothing is retried.
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::new(|_| Ok(VerifyWaveOutcome::Off)).with_retry(VerifyWaveOutcome::Off);
    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    assert_eq!(report.data["deferred_checks"], json!("off"));
    assert!(!report.human.contains("Retried"), "{}", report.human);
}

#[test]
fn run_test_reports_scope_tasks_without_a_check_and_given_back() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.open_at_start = vec!["T-001".to_owned(), "T-002".to_owned(), "T-003".to_owned()];
    });
    let wave = FakeWave::new(|_| {
        Ok(VerifyWaveOutcome::Ran {
            checked: 2,
            passed: vec!["T-001".to_owned()],
            failed: Vec::new(),
            given_back: vec!["T-002".to_owned()],
        })
    })
    .with_pending_tasks(vec![done_in("T-001", "M1"), done_in("T-002", "M1")]);

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    assert_eq!(
        report.data["deferred_checks"],
        json!({
            "checked": 2,
            "passed": ["T-001"],
            "retried": [],
            "given_back": ["T-002"],
            "without_check": 1,
            "covered": [],
        })
    );
    assert!(
        report.human.contains(
            "given-back retry: none\ndeferred checks: 2 run, 1 passed, 1 given back (1 scope task with no pending check)"
        ),
        "{}",
        report.human
    );
}

#[test]
fn run_test_omits_without_check_parenthesis_when_scope_is_all() {
    let env = TestRepo::new();
    let toml = format!(
        "test_cmd = \"{}\"\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\ndeferred_checks = \"all\"\n",
        marker_cmd()
    );
    accepted::write_accepted_bytes(&env.repo, toml.as_bytes()).unwrap();
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(2, &["T-001", "T-002"]);

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    assert_eq!(
        report.data["deferred_checks"],
        json!({
            "checked": 2,
            "passed": ["T-001", "T-002"],
            "retried": [],
            "given_back": [],
            "without_check": null,
            "covered": [],
        })
    );
    assert!(
        report
            .human
            .contains("deferred checks: 2 run, 2 passed, 0 given back\n"),
        "{}",
        report.human
    );
    assert!(
        !report.human.contains("with no pending check"),
        "{}",
        report.human
    );
}

/// A dispatch record for `task_id`; only the task ID matters to these tests.
fn dispatch(task_id: &str) -> DispatchRecord {
    DispatchRecord {
        task_id: task_id.to_owned(),
        level: 1,
        runner: "claude".to_owned(),
        model: "claude-haiku-5-5".to_owned(),
        effort: "xhigh".to_owned(),
        agent_name: format!("phase-{task_id}-claude"),
        at: "2026-01-01T00:00:00Z".to_owned(),
        fallback_reason: None,
        worktree_path: None,
        branch: None,
    }
}

#[test]
fn run_test_checks_only_the_cycle_tasks_by_default() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.open_at_start = vec!["T-001".to_owned(), "t-002".to_owned()];
        s.dispatches = vec![dispatch("T-002"), dispatch("T-003")];
    });
    let wave = FakeWave::passing(0, &[]);

    run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();

    // The open tasks, then the dispatched ones, de-duplicated ignoring case.
    let cycle = Some(vec![
        "T-001".to_owned(),
        "t-002".to_owned(),
        "T-003".to_owned(),
    ]);
    assert_eq!(wave.retry_only_args(), vec![cycle.clone()]);
    assert_eq!(wave.wave_only_args(), vec![cycle]);
    assert!(
        env.repo.root().join("marker.txt").is_file(),
        "test_cmd still runs after the cycle's checks"
    );
}

/// A done task of `milestone` with a pending check.
fn done_in(id: &str, milestone: &str) -> TaskInfo {
    TaskInfo {
        id: id.to_owned(),
        title: format!("Task {id}"),
        status: "done".to_owned(),
        milestone: Some(milestone.to_owned()),
        ancestors: vec![milestone.to_owned()],
        ..TaskInfo::default()
    }
}

/// Puts the cycle in TEST with `--only M1`, T-001 open at start and the highest
/// task ID at start `start_max`.
fn enter_test_scoped_to_m1(env: &TestRepo, start_max: Option<u32>) {
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.scope_only = vec!["M1".to_owned()];
        s.open_at_start = vec!["T-001".to_owned()];
        s.start_max_task_id = start_max;
    });
}

fn run_test_with(env: &TestRepo, wave: &FakeWave) {
    run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        wave,
    )
    .unwrap();
}

#[test]
fn run_test_checks_a_task_created_in_scope_during_the_cycle() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    enter_test_scoped_to_m1(&env, Some(1));
    // T-002 was created after `phase start` and finished without a dispatch.
    let wave = FakeWave::passing(0, &[]).with_pending_tasks(vec![done_in("T-002", "M1")]);

    run_test_with(&env, &wave);

    let cycle = Some(vec!["T-001".to_owned(), "T-002".to_owned()]);
    assert_eq!(wave.retry_only_args(), vec![cycle.clone()]);
    assert_eq!(wave.wave_only_args(), vec![cycle]);
}

#[test]
fn run_test_skips_a_task_created_outside_the_scope() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    enter_test_scoped_to_m1(&env, Some(1));
    let wave = FakeWave::passing(0, &[]).with_pending_tasks(vec![done_in("T-002", "M2")]);

    run_test_with(&env, &wave);

    let cycle = Some(vec!["T-001".to_owned()]);
    assert_eq!(wave.retry_only_args(), vec![cycle.clone()]);
    assert_eq!(wave.wave_only_args(), vec![cycle]);
}

#[test]
fn run_test_skips_a_task_that_existed_before_the_cycle() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    enter_test_scoped_to_m1(&env, Some(5));
    // T-002 is numbered below the start maximum: finished before the cycle.
    let wave = FakeWave::passing(0, &[]).with_pending_tasks(vec![done_in("T-002", "M1")]);

    run_test_with(&env, &wave);

    assert_eq!(wave.wave_only_args(), vec![Some(vec!["T-001".to_owned()])]);
}

#[test]
fn run_test_without_start_max_task_id_checks_the_tasks_of_the_cycle_as_before() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    enter_test_scoped_to_m1(&env, None);
    let wave = FakeWave::passing(0, &[]).with_pending_tasks(vec![done_in("T-002", "M1")]);

    run_test_with(&env, &wave);

    let cycle = Some(vec!["T-001".to_owned()]);
    assert_eq!(wave.retry_only_args(), vec![cycle.clone()]);
    assert_eq!(wave.wave_only_args(), vec![cycle]);
}

#[test]
fn run_test_checks_every_task_when_deferred_checks_is_all() {
    let env = TestRepo::new();
    env.write_accepted_toml(&format!(
        "test_cmd = \"{}\"\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\ndeferred_checks = \"all\"\n",
        marker_cmd()
    ));
    // No task of this cycle: with "all" the wave still runs over every task.
    env.set_state(|s| s.phase = PhaseKind::Test);
    let wave = FakeWave::passing(0, &[]);

    run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();

    assert_eq!(wave.retry_only_args(), vec![None]);
    assert_eq!(wave.wave_only_args(), vec![None]);
    assert!(env.repo.root().join("marker.txt").is_file());
}

#[test]
fn run_test_skips_both_todo_steps_without_cycle_tasks() {
    let env = TestRepo::new();
    env.write_accepted_config(marker_cmd(), "exit 0", "exit 0");
    env.set_state(|s| s.phase = PhaseKind::Test);
    let wave = FakeWave::passing(0, &[]);

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();

    assert_eq!(wave.call_count(), 0, "no cycle task, no deferred wave");
    assert!(wave.retry_only_args().is_empty(), "no cycle task, no retry");
    assert!(
        env.repo.root().join("marker.txt").is_file(),
        "test_cmd still runs without cycle tasks"
    );
    assert!(
        report.human.contains("No cycle tasks to check."),
        "{}",
        report.human
    );
    assert_eq!(
        report.data["deferred_checks"],
        json!({ "checked": 0, "passed": [], "retried": [], "given_back": [], "without_check": 0, "covered": [] })
    );
    let state = env.store.read_unlocked().unwrap();
    assert!(state.test_stamp.is_some(), "test_stamp should be recorded");
}

#[test]
fn run_test_reports_the_tracked_file_its_command_changed() {
    let env = TestRepo::new();
    env.write_accepted_config(append_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    assert_eq!(report.data["changed_by_command"], json!(["app.txt"]));
    assert!(
        report.human.contains(
            "The command changed or created files: app.txt. The stamp is stale until they are restored or committed."
        ),
        "{}",
        report.human
    );
    assert_eq!(report.next[0], "git restore app.txt", "{:?}", report.next);
    assert!(report.next.iter().any(|n| n == "phase advance"));

    let state = env.store.read_unlocked().unwrap();
    assert!(
        state.test_stamp.is_some(),
        "the stamp is still recorded when the command changed files"
    );
}

#[test]
fn run_test_reports_no_changed_files_when_its_command_changes_nothing() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    assert!(
        report.data.get("changed_by_command").is_none(),
        "{}",
        report.data
    );
    assert!(
        !report.human.contains("The command changed"),
        "{}",
        report.human
    );
    assert!(report.next.iter().all(|n| !n.starts_with("git restore")));
}

#[test]
fn run_test_does_not_report_a_clean_ignored_file() {
    let env = TestRepo::new();
    env.write_accepted_toml(&format!(
        "test_cmd = \"{}\"\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\nclean_ignore = [\"app.txt\"]\n",
        append_cmd()
    ));
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    assert!(
        report.data.get("changed_by_command").is_none(),
        "{}",
        report.data
    );
    assert!(
        !report.human.contains("The command changed"),
        "{}",
        report.human
    );
}

#[test]
fn run_test_refuses_in_wrong_phase() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");

    // DONE and OFF make a plain run, see plain_run_tests.
    for phase in [PhaseKind::Code, PhaseKind::Build, PhaseKind::LiveTest] {
        env.set_state(|s| s.phase = phase);
        let err = run_cmd(
            &RunArgs {
                target: RunTarget::Test(RunTestArgs::default()),
                no_wait: false,
            },
            &env.ctx(),
        )
        .unwrap_err();
        assert_eq!(err.exit_code(), EXIT_REFUSED);
        assert!(
            !err.fixes().is_empty(),
            "wrong phase {phase} should include a fix command"
        );
    }
}

#[test]
fn run_build_stamps_head_when_test_stamp_is_fresh() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    let head = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let report = run_cmd(
        &RunArgs {
            target: RunTarget::Build,
            no_wait: false,
        },
        &env.ctx(),
    )
    .unwrap();
    assert_eq!(report.command, "run build");

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.build_stamp.expect("build_stamp should be recorded");
    assert_eq!(stamp.sha, head);
    assert_eq!(stamp.outcome, StampOutcome::Pass);
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn todo_commit_does_not_make_test_stamp_stale_for_build() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    let test_head = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&test_head, "exit 0"));
    });

    let todo_head = env.commit_file("TODO.md", "- [x] T-018\n", "update TODO.md");
    assert_ne!(test_head, todo_head);

    let report = run_cmd(
        &RunArgs {
            target: RunTarget::Build,
            no_wait: false,
        },
        &env.ctx(),
    )
    .unwrap();
    assert_eq!(report.command, "run build");

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.build_stamp.expect("build_stamp should be recorded");
    assert_eq!(stamp.sha, todo_head);
    assert_eq!(stamp.outcome, StampOutcome::Pass);
}

#[test]
fn run_build_refuses_when_test_stamp_is_stale() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    let test_head = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&test_head, "exit 0"));
    });

    env.commit_file("app.txt", "changed\n", "edit code after test");

    let err = run_cmd(
        &RunArgs {
            target: RunTarget::Build,
            no_wait: false,
        },
        &env.ctx(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(!err.fixes().is_empty());
}

#[test]
fn run_build_failure_bounces_to_code_and_clears_stamps() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 1", "exit 0");
    let head = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, "exit 0"));
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let err = run_cmd(
        &RunArgs {
            target: RunTarget::Build,
            no_wait: false,
        },
        &env.ctx(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Code);
    assert!(state.test_stamp.is_none());
    assert!(state.build_stamp.is_none());
    assert!(state.live_stamp.is_none());
    assert!(integrity::verify(&env.store).is_ok());

    let journal = env.store.read_journal().unwrap();
    assert_eq!(journal.last().unwrap().action, "build_bounce");
}

#[test]
fn run_build_refuses_in_wrong_phase() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();

    let err = run_cmd(
        &RunArgs {
            target: RunTarget::Build,
            no_wait: false,
        },
        &env.ctx(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(!err.fixes().is_empty());
}

#[test]
fn run_live_check_records_pass_and_fail_outcomes() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();

    // Passing live-check
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let pass_report = run_cmd(
        &RunArgs {
            target: RunTarget::LiveCheck,
            no_wait: false,
        },
        &env.ctx(),
    )
    .unwrap();
    assert_eq!(pass_report.command, "run live-check");
    assert!(pass_report.next.iter().any(|n| n == "phase advance"));
    let state = env.store.read_unlocked().unwrap();
    let stamp = state.live_stamp.expect("live_stamp should be recorded");
    assert_eq!(stamp.sha, head);
    assert_eq!(stamp.outcome, StampOutcome::Pass);
    assert_eq!(stamp.exit_code, 0);

    // Failing live-check still records Fail stamp and tells agent to file bugs via todo add
    env.write_accepted_config("exit 0", "exit 0", "exit 2");
    let fail_report = run_cmd(
        &RunArgs {
            target: RunTarget::LiveCheck,
            no_wait: false,
        },
        &env.ctx(),
    )
    .unwrap();
    assert_eq!(fail_report.command, "run live-check");
    assert!(
        fail_report.next.iter().any(|n| n.starts_with("todo add")),
        "failed live-check should guide agent to file failures with todo add"
    );
    let state = env.store.read_unlocked().unwrap();
    let stamp = state.live_stamp.expect("live_stamp should be recorded");
    assert_eq!(stamp.sha, head);
    assert_eq!(stamp.outcome, StampOutcome::Fail);
    assert_eq!(stamp.exit_code, 2);
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_live_check_refuses_when_build_stamp_is_stale_or_wrong_phase() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    let build_head = env.repo.head_sha().unwrap();

    // Wrong phase
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.build_stamp = Some(pass_stamp(&build_head, "exit 0"));
    });
    let err = run_cmd(
        &RunArgs {
            target: RunTarget::LiveCheck,
            no_wait: false,
        },
        &env.ctx(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(!err.fixes().is_empty());

    // Stale build stamp in LIVE_TEST
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&build_head, "exit 0"));
    });
    env.commit_file("app.txt", "dirty after build\n", "edit after build");
    let err = run_cmd(
        &RunArgs {
            target: RunTarget::LiveCheck,
            no_wait: false,
        },
        &env.ctx(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(!err.fixes().is_empty());
}

fn live_check_run() -> RunArgs {
    RunArgs {
        target: RunTarget::LiveCheck,
        no_wait: false,
    }
}

#[test]
fn run_live_check_refuses_a_command_that_cannot_be_found_and_records_no_stamp() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config("exit 0", "exit 0", "phase-no-such-program-xyz");
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let err = run_cmd(&live_check_run(), &env.ctx()).unwrap_err();
    assert_eq!(err.code(), "config_error");
    assert_eq!(err.exit_code(), EXIT_USAGE);
    assert!(err.to_string().contains("live_check_cmd"), "{err}");
    assert!(
        err.to_string().contains("phase-no-such-program-xyz"),
        "{err}"
    );
    assert!(err.fixes().iter().any(|f| f == "phase status"));

    let state = env.store.read_unlocked().unwrap();
    assert!(state.live_stamp.is_none(), "no live stamp may be recorded");
    let journal = env.store.read_journal().unwrap();
    assert!(
        journal.iter().all(|entry| entry.action != "run_live_check"),
        "no live-check journal entry may be written"
    );
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_live_check_exit_2_records_fail_and_points_at_the_command_first() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config("exit 0", "exit 0", "exit 2");
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let report = run_cmd(&live_check_run(), &env.ctx()).unwrap();
    assert_eq!(report.next[0], "exit 2");
    assert!(report.next.iter().any(|n| n.starts_with("todo add")));
    assert!(
        report.human.lines().any(|line| line
            == "Exit 2 is usually a usage error, not a failed check: run `exit 2` on its own and check live_check_cmd before filing tasks."),
        "{}",
        report.human
    );

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.live_stamp.expect("live_stamp should be recorded");
    assert_eq!(stamp.outcome, StampOutcome::Fail);
    assert_eq!(stamp.exit_code, 2);
}

#[test]
fn run_live_check_exit_1_has_no_usage_error_line() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config("exit 0", "exit 0", "exit 1");
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let report = run_cmd(&live_check_run(), &env.ctx()).unwrap();
    assert!(!report.human.contains("usage error"), "{}", report.human);
    assert!(
        !report.next.iter().any(|n| n == "exit 1"),
        "{:?}",
        report.next
    );

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.live_stamp.expect("live_stamp should be recorded");
    assert_eq!(stamp.outcome, StampOutcome::Fail);
    assert_eq!(stamp.exit_code, 1);
}

#[test]
fn run_live_check_silent_failure_warns_and_suggests_running_by_hand() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config("exit 0", "exit 0", "exit 1");
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let report = run_cmd(&live_check_run(), &env.ctx()).unwrap();
    let expected_warning = "warning: live_check_cmd failed without printing anything; run `exit 1` by hand in the repository to see why it exited with code 1";
    assert!(
        report.human.lines().any(|line| line == expected_warning),
        "{}",
        report.human
    );
    assert_eq!(report.data["warnings"], json!([expected_warning]));

    // Exit 2 keeps its usage-error line alongside the silent-failure warning.
    env.write_accepted_config("exit 0", "exit 0", "exit 2");
    let exit_2_report = run_cmd(&live_check_run(), &env.ctx()).unwrap();
    let expected_exit_2_warning = "warning: live_check_cmd failed without printing anything; run `exit 2` by hand in the repository to see why it exited with code 2";
    assert!(
        exit_2_report.human.lines().any(|line| line
            == "Exit 2 is usually a usage error, not a failed check: run `exit 2` on its own and check live_check_cmd before filing tasks."),
        "{}",
        exit_2_report.human
    );
    assert!(
        exit_2_report
            .human
            .lines()
            .any(|line| line == expected_exit_2_warning),
        "{}",
        exit_2_report.human
    );
    assert_eq!(
        exit_2_report.data["warnings"],
        json!([expected_exit_2_warning])
    );
}

#[test]
fn run_live_check_failure_with_output_has_no_silent_failure_warning() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config("exit 0", "exit 0", "echo check failed&& exit 1");
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let report = run_cmd(&live_check_run(), &env.ctx()).unwrap();
    assert!(
        !report.human.contains("without printing anything"),
        "{}",
        report.human
    );
    assert_eq!(report.data["warnings"], json!([]));
}

#[test]
fn run_live_check_keeps_background_processes_alive() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    let live_cmd = if cfg!(windows) {
        "start \"\" /b cmd /c \"ping -n 5 127.0.0.1 >nul && echo alive> marker.txt\" && echo started"
    } else {
        "(sleep 4; echo alive > marker.txt) & echo started"
    };
    env.write_accepted_toml(&format!(
        "test_cmd = 'exit 0'\nbuild_cmd = 'exit 0'\nlive_check_cmd = '{live_cmd}'\n"
    ));
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let started = Instant::now();
    let report = run_cmd(&live_check_run(), &env.ctx()).unwrap();
    let elapsed = started.elapsed();
    assert_eq!(report.command, "run live-check");
    assert!(
        elapsed < Duration::from_secs(10),
        "live-check took {elapsed:?}; pipe readers did not time out"
    );

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.live_stamp.expect("live_stamp should be recorded");
    assert_eq!(stamp.outcome, StampOutcome::Pass);

    let marker = env.repo.root().join("marker.txt");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !marker.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(100));
    }
    assert!(
        marker.is_file(),
        "background process started by live_check_cmd did not survive"
    );
    assert_eq!(fs::read_to_string(&marker).unwrap().trim(), "alive");
}

// ------------------------------------------------------------ run clean (DEC-024)

impl TestRepo {
    fn write_accepted_toml(&self, toml: &str) {
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }
}

fn run_clean() -> RunArgs {
    RunArgs {
        target: RunTarget::Clean,
        no_wait: false,
    }
}

#[test]
fn run_clean_is_refused_before_done() {
    let env = TestRepo::new();
    env.write_accepted_toml(
        "live_check_cmd = \"exit 0\"\nclean_cmd = \"echo cleaned > clean_marker.txt\"\n",
    );
    for phase in [
        PhaseKind::Code,
        PhaseKind::Test,
        PhaseKind::Build,
        PhaseKind::LiveTest,
    ] {
        env.set_state(|s| s.phase = phase);
        let err = run_cmd(&run_clean(), &env.ctx()).unwrap_err();
        assert_eq!(err.exit_code(), EXIT_REFUSED, "phase {phase}");
        assert_eq!(err.code(), "gate_refused", "phase {phase}");
        assert!(err.fixes().iter().any(|f| f == "phase status"));
        assert!(err.to_string().contains("DONE"), "{err}");
        assert!(
            !env.repo.root().join("clean_marker.txt").exists(),
            "the clean command must not run in {phase}"
        );
    }
}

#[test]
fn run_clean_runs_the_command_in_done_without_a_stamp() {
    let env = TestRepo::new();
    env.write_accepted_toml(
        "live_check_cmd = \"exit 0\"\nclean_cmd = \"echo cleaned > clean_marker.txt\"\n",
    );
    env.set_state(|s| s.phase = PhaseKind::Done);
    let before = env.store.read_unlocked().unwrap();
    let journal_before = env.store.read_journal().unwrap().len();

    let report = run_cmd(&run_clean(), &env.ctx()).unwrap();
    assert_eq!(report.command, "run clean");
    assert_eq!(report.data["ran"], true);
    assert!(env.repo.root().join("clean_marker.txt").is_file());

    let after = env.store.read_unlocked().unwrap();
    assert_eq!(after.phase, PhaseKind::Done);
    assert_eq!(after.test_stamp, before.test_stamp);
    assert_eq!(after.build_stamp, before.build_stamp);
    assert_eq!(after.live_stamp, before.live_stamp);

    let journal = env.store.read_journal().unwrap();
    assert_eq!(journal.len(), journal_before + 1);
    assert_eq!(journal[journal.len() - 1].action, "run_clean");
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_clean_runs_in_off() {
    let env = TestRepo::new();
    env.write_accepted_toml(
        "live_check_cmd = \"exit 0\"\nclean_cmd = \"echo cleaned > clean_marker.txt\"\n",
    );
    env.set_state(|s| s.phase = PhaseKind::Off);
    run_cmd(&run_clean(), &env.ctx()).unwrap();
    assert!(env.repo.root().join("clean_marker.txt").is_file());
}

#[test]
fn run_clean_reports_a_failing_command() {
    let env = TestRepo::new();
    env.write_accepted_toml("live_check_cmd = \"exit 0\"\nclean_cmd = \"exit 3\"\n");
    env.set_state(|s| s.phase = PhaseKind::Done);
    let err = run_cmd(&run_clean(), &env.ctx()).unwrap_err();
    assert_eq!(err.code(), "command_failed");
    assert!(err.to_string().contains('3'), "{err}");
}

#[test]
fn run_clean_with_nothing_configured_is_ok_and_names_the_key() {
    let env = TestRepo::new();
    env.write_accepted_toml("live_check_cmd = \"exit 0\"\n");
    env.set_state(|s| s.phase = PhaseKind::Done);
    let journal_before = env.store.read_journal().unwrap().len();

    let report = run_cmd(&run_clean(), &env.ctx()).unwrap();
    assert_eq!(report.command, "run clean");
    assert_eq!(report.data["ran"], false);
    assert!(report.next.iter().any(|n| n.contains("clean_cmd")));
    assert_eq!(env.store.read_journal().unwrap().len(), journal_before);
}

#[test]
fn run_clean_with_presets_that_have_no_default_runs_nothing() {
    let env = TestRepo::new();
    env.write_accepted_toml("presets = [\"python\", \"node\"]\nlive_check_cmd = \"exit 0\"\n");
    env.set_state(|s| s.phase = PhaseKind::Done);
    let report = run_cmd(&run_clean(), &env.ctx()).unwrap();
    assert_eq!(report.data["ran"], false);
}

// ------------------------------------------------------------ run records & steps (T-166)

/// A `test_cmd` that prints two PHASE-STEP lines (one ok, one failed) and exits 1.
fn failing_steps_cmd() -> &'static str {
    if cfg!(windows) {
        "echo PHASE-STEP unit ok 1.5& echo PHASE-STEP lint failed 0.25& echo PHASE-STEP e2e failed 2& exit 1"
    } else {
        "printf 'PHASE-STEP unit ok 1.5\\nPHASE-STEP lint failed 0.25\\nPHASE-STEP e2e failed 2\\n' && exit 1"
    }
}

/// A `test_cmd` that prints ok and skipped PHASE-STEP lines and exits 0.
fn passing_steps_cmd() -> &'static str {
    if cfg!(windows) {
        "echo PHASE-STEP unit ok 1.25& echo PHASE-STEP e2e skipped 0& exit 0"
    } else {
        "printf 'PHASE-STEP unit ok 1.25\\nPHASE-STEP e2e skipped 0\\n' && exit 0"
    }
}

/// A `test_cmd` that writes `PHASE_CHANGED_SINCE` and `PHASE_RERUN_STEPS` to
/// `env.txt` and exits 0.
fn dump_env_cmd() -> &'static str {
    if cfg!(windows) {
        "(if defined PHASE_CHANGED_SINCE (echo since=%PHASE_CHANGED_SINCE%) else (echo since=UNSET))> env.txt & (if defined PHASE_RERUN_STEPS (echo rerun=[%PHASE_RERUN_STEPS%]) else (echo rerun=[]))>> env.txt"
    } else {
        "printf 'since=%s\\nrerun=[%s]\\n' \"${PHASE_CHANGED_SINCE-UNSET}\" \"$PHASE_RERUN_STEPS\" > env.txt"
    }
}

#[test]
fn run_test_records_and_journals_failed_run_with_steps() {
    let env = TestRepo::new();
    env.write_accepted_config(failing_steps_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let head = env.repo.head_sha().unwrap();
    let wave = FakeWave::passing(0, &[]);

    let err = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Test);
    assert!(state.test_stamp.is_none());

    let expected_steps = vec![
        StepResult {
            name: "unit".to_owned(),
            status: StepStatus::Ok,
            seconds: 1.5,
        },
        StepResult {
            name: "lint".to_owned(),
            status: StepStatus::Failed,
            seconds: 0.25,
        },
        StepResult {
            name: "e2e".to_owned(),
            status: StepStatus::Failed,
            seconds: 2.0,
        },
    ];
    let record = state
        .runs
        .test
        .expect("failed test run should be recorded in state.runs.test");
    assert_eq!(record.sha, head);
    assert_eq!(record.exit_code, 1);
    assert_eq!(record.outcome, StampOutcome::Fail);
    assert_eq!(record.steps, expected_steps);

    let journal = env.store.read_journal().unwrap();
    let last = journal.last().expect("journal entry should be written");
    assert_eq!(last.action, "run_test");
    assert_eq!(last.details["outcome"], json!("fail"));
    assert_eq!(last.details["exit_code"], json!(1));
    assert!(last.details["duration_ms"].is_u64());
    assert_eq!(last.details["waited_ms"], 0);
    assert_eq!(last.details["steps"], json!(expected_steps));
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_test_reports_steps_in_data_and_human_output() {
    let env = TestRepo::new();
    env.write_accepted_config(passing_steps_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();

    let expected_steps = vec![
        StepResult {
            name: "unit".to_owned(),
            status: StepStatus::Ok,
            seconds: 1.25,
        },
        StepResult {
            name: "e2e".to_owned(),
            status: StepStatus::Skipped,
            seconds: 0.0,
        },
    ];
    assert_eq!(report.data["steps"], json!(expected_steps));
    assert!(
        report
            .human
            .lines()
            .any(|line| line == "Steps: 1 ok, 0 failed, 1 skipped"),
        "{}",
        report.human
    );

    let state = env.store.read_unlocked().unwrap();
    let record = state.runs.test.expect("test run should be recorded");
    assert_eq!(record.outcome, StampOutcome::Pass);
    assert_eq!(record.steps, expected_steps);
}

#[test]
fn run_test_passes_rerun_steps_and_changed_since_to_second_run() {
    let env = TestRepo::new();
    env.enter_test_with_cycle_task();
    let first_sha = env.repo.head_sha().unwrap();
    let wave = FakeWave::passing(0, &[]);

    // First run: no prior test run, so PHASE_CHANGED_SINCE is unset and
    // PHASE_RERUN_STEPS is empty.
    env.write_accepted_config(dump_env_cmd(), "exit 0", "exit 0");
    run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    let first_env: Vec<String> = fs::read_to_string(env.repo.root().join("env.txt"))
        .unwrap()
        .lines()
        .map(|l| l.trim().to_owned())
        .collect();
    assert_eq!(first_env, vec!["since=UNSET", "rerun=[]"]);

    // Run a failing test with failed steps at a new commit.
    let fail_sha = env.commit_file("app.txt", "second\n", "second commit");
    env.write_accepted_config(failing_steps_cmd(), "exit 0", "exit 0");
    let _ = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();

    // Next run sees PHASE_CHANGED_SINCE = fail_sha and PHASE_RERUN_STEPS = lint,e2e.
    env.write_accepted_config(dump_env_cmd(), "exit 0", "exit 0");
    run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    let second_env: Vec<String> = fs::read_to_string(env.repo.root().join("env.txt"))
        .unwrap()
        .lines()
        .map(|l| l.trim().to_owned())
        .collect();
    assert_eq!(
        second_env,
        vec![format!("since={fail_sha}"), "rerun=[lint,e2e]".to_owned()]
    );

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.runs.test.as_ref().unwrap().sha, fail_sha);
    assert_eq!(
        state.runs.previous_test.as_ref().unwrap().outcome,
        StampOutcome::Fail
    );
    assert_ne!(first_sha, fail_sha);
}

#[test]
fn run_build_and_live_check_record_run_records() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();

    // Failed build records RunRecord before bouncing to CODE.
    env.write_accepted_config("exit 0", "exit 1", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, "exit 0"));
    });
    let _ = run_cmd(
        &RunArgs {
            target: RunTarget::Build,
            no_wait: false,
        },
        &env.ctx(),
    )
    .unwrap_err();
    let state = env.store.read_unlocked().unwrap();
    let build_fail = state
        .runs
        .build
        .expect("failed build should record a RunRecord");
    assert_eq!(build_fail.sha, head);
    assert_eq!(build_fail.outcome, StampOutcome::Fail);
    assert_eq!(build_fail.exit_code, 1);
    assert!(build_fail.steps.is_empty());

    // Passing build records RunRecord.
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, "exit 0"));
    });
    run_cmd(
        &RunArgs {
            target: RunTarget::Build,
            no_wait: false,
        },
        &env.ctx(),
    )
    .unwrap();
    let state = env.store.read_unlocked().unwrap();
    let build_pass = state
        .runs
        .build
        .expect("passing build should record a RunRecord");
    assert_eq!(build_pass.sha, head);
    assert_eq!(build_pass.outcome, StampOutcome::Pass);
    assert_eq!(build_pass.exit_code, 0);

    // Live-check records RunRecord.
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });
    run_cmd(&live_check_run(), &env.ctx()).unwrap();
    let state = env.store.read_unlocked().unwrap();
    let live_pass = state
        .runs
        .live_check
        .expect("live-check should record a RunRecord");
    assert_eq!(live_pass.sha, head);
    assert_eq!(live_pass.outcome, StampOutcome::Pass);
    assert_eq!(live_pass.exit_code, 0);
    assert!(live_pass.steps.is_empty());
}

// ------------------------------------------------------------ run warnings (T-167)

/// The hint that ends every rerun warning.
const RERUN_HINT: &str = "test_cmd can skip them with PHASE_RERUN_STEPS and PHASE_CHANGED_SINCE.";

/// A test run record with the given outcome, duration and steps.
fn test_run(outcome: StampOutcome, duration_ms: u64, steps: Vec<StepResult>) -> RunRecord {
    RunRecord {
        sha: "a".repeat(40),
        at: "2026-01-01T00:00:00Z".to_owned(),
        duration_ms,
        exit_code: if outcome == StampOutcome::Pass { 0 } else { 1 },
        outcome,
        steps,
        selection: None,
    }
}

fn step(name: &str, status: StepStatus, seconds: f64) -> StepResult {
    StepResult {
        name: name.to_owned(),
        status,
        seconds,
    }
}

#[test]
fn rerun_warns_about_the_steps_that_passed_in_the_failed_run_before() {
    let previous = test_run(
        StampOutcome::Fail,
        100_000,
        vec![
            step("unit", StepStatus::Ok, 40.0),
            step("lint", StepStatus::Ok, 20.0),
            step("e2e", StepStatus::Failed, 30.0),
        ],
    );
    // unit and lint passed before and repeat now (unit ok, lint failed); e2e
    // failed before, so it does not count.
    let steps = vec![
        step("unit", StepStatus::Ok, 60.0),
        step("lint", StepStatus::Failed, 30.0),
        step("e2e", StepStatus::Ok, 5.0),
    ];

    let warnings = run_warnings(Some(&previous), &steps, 95_000, None);
    assert_eq!(
        warnings,
        vec![format!(
            "warning: this rerun repeated 2 steps that passed before (1.50 min): unit, lint. {RERUN_HINT}"
        )]
    );
}

#[test]
fn rerun_does_not_count_skipped_steps() {
    let previous = test_run(
        StampOutcome::Fail,
        10_000,
        vec![
            step("unit", StepStatus::Ok, 1.0),
            step("e2e", StepStatus::Ok, 1.0),
        ],
    );
    let steps = vec![
        step("unit", StepStatus::Skipped, 0.0),
        step("e2e", StepStatus::Ok, 10.0),
    ];

    let warnings = run_warnings(Some(&previous), &steps, 10_000, None);
    assert_eq!(
        warnings,
        vec![format!(
            "warning: this rerun repeated 1 step that passed before (0.17 min): e2e. {RERUN_HINT}"
        )]
    );
}

#[test]
fn rerun_names_at_most_ten_steps_and_counts_the_rest() {
    let names: Vec<String> = (1..=12).map(|i| format!("s{i:02}")).collect();
    let previous = test_run(
        StampOutcome::Fail,
        1_000,
        names
            .iter()
            .map(|name| step(name, StepStatus::Ok, 1.0))
            .collect(),
    );
    let steps: Vec<StepResult> = names
        .iter()
        .map(|name| step(name, StepStatus::Ok, 1.0))
        .collect();

    let warnings = run_warnings(Some(&previous), &steps, 12_000, None);
    assert_eq!(
        warnings,
        vec![format!(
            "warning: this rerun repeated 12 steps that passed before (0.20 min): s01, s02, s03, s04, s05, s06, s07, s08, s09, s10 and 2 more. {RERUN_HINT}"
        )]
    );
}

#[test]
fn rerun_warns_nothing_when_the_run_before_passed_or_does_not_exist() {
    let previous = test_run(
        StampOutcome::Pass,
        1_000,
        vec![step("unit", StepStatus::Ok, 1.0)],
    );
    let steps = vec![step("unit", StepStatus::Ok, 1.0)];

    assert!(run_warnings(Some(&previous), &steps, 1_000, None).is_empty());
    assert!(run_warnings(None, &steps, 1_000, None).is_empty());
}

#[test]
fn rerun_does_not_count_steps_that_did_not_pass_before() {
    let previous = test_run(
        StampOutcome::Fail,
        1_000,
        vec![step("unit", StepStatus::Failed, 1.0)],
    );
    // unit failed before, and a new step has no earlier result.
    let steps = vec![
        step("unit", StepStatus::Ok, 1.0),
        step("e2e", StepStatus::Ok, 1.0),
    ];

    assert!(run_warnings(Some(&previous), &steps, 1_000, None).is_empty());
}

#[test]
fn slower_run_warns_when_it_is_over_a_fifth_and_a_minute_longer() {
    let previous = test_run(StampOutcome::Pass, 120_000, Vec::new());

    let warnings = run_warnings(Some(&previous), &[], 180_000, None);
    assert_eq!(
        warnings,
        vec!["warning: this run took 3.00 min, the run before took 2.00 min".to_owned()]
    );
}

#[test]
fn slower_run_warns_nothing_at_exactly_a_fifth_longer() {
    let previous = test_run(StampOutcome::Pass, 300_000, Vec::new());

    // Exactly 20% and a minute longer: not more than 20%.
    assert!(run_warnings(Some(&previous), &[], 360_000, None).is_empty());
}

#[test]
fn slower_run_warns_nothing_under_a_minute_longer() {
    let previous = test_run(StampOutcome::Pass, 10_000, Vec::new());

    // Four times as long, but only 30 seconds longer.
    assert!(run_warnings(Some(&previous), &[], 40_000, None).is_empty());
}

#[test]
fn run_warns_when_it_takes_longer_than_max_test_minutes() {
    assert_eq!(
        run_warnings(None, &[], 120_000, Some(1.5)),
        vec!["warning: this run took 2.00 min, more than max_test_minutes (1.5)".to_owned()]
    );
    assert!(
        run_warnings(None, &[], 90_000, Some(1.5)).is_empty(),
        "exactly the limit is not over it"
    );
    assert!(
        run_warnings(None, &[], 999_999_999, None).is_empty(),
        "without max_test_minutes there is no warning"
    );
}

/// A `test_cmd` that takes about a second, so a tiny `max_test_minutes` is exceeded.
fn slow_cmd() -> &'static str {
    if cfg!(windows) {
        "ping -n 2 127.0.0.1 > nul"
    } else {
        "sleep 1"
    }
}

/// A `test_cmd` that reports unit ok (90 s), lint ok and e2e failed, and exits 1.
fn rerun_fail_cmd() -> &'static str {
    if cfg!(windows) {
        "echo PHASE-STEP unit ok 90& echo PHASE-STEP lint ok 1& echo PHASE-STEP e2e failed 1& exit 1"
    } else {
        "printf 'PHASE-STEP unit ok 90\\nPHASE-STEP lint ok 1\\nPHASE-STEP e2e failed 1\\n' && exit 1"
    }
}

#[test]
fn run_test_warns_about_a_rerun_that_repeats_steps_that_passed_before() {
    let env = TestRepo::new();
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    // The first failed run has no run before it, so nothing is repeated.
    env.write_accepted_config(failing_steps_cmd(), "exit 0", "exit 0");
    run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();
    let journal = env.store.read_journal().unwrap();
    let first = journal
        .iter()
        .find(|entry| entry.action == "run_test")
        .expect("first run_test entry");
    assert_eq!(first.details["warnings"], json!([]));

    // The second run fails again: unit passed before and repeats, so it is warned.
    env.write_accepted_config(rerun_fail_cmd(), "exit 0", "exit 0");
    run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();
    let journal = env.store.read_journal().unwrap();
    let second = journal.last().expect("journal entry");
    assert_eq!(second.action, "run_test");
    assert_eq!(
        second.details["warnings"],
        json!([format!(
            "warning: this rerun repeated 1 step that passed before (1.50 min): unit. {RERUN_HINT}"
        )])
    );

    // A passing rerun repeats unit (1.25 s); e2e is skipped and does not count.
    env.write_accepted_config(passing_steps_cmd(), "exit 0", "exit 0");
    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    let expected = format!(
        "warning: this rerun repeated 1 step that passed before (0.02 min): unit. {RERUN_HINT}"
    );
    assert_eq!(report.data["warnings"], json!([expected]));
    assert!(
        report.human.lines().any(|line| line == expected),
        "{}",
        report.human
    );
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_test_quiet_still_records_the_steps_the_command_printed() {
    // `quiet: true` only stops the echo of the command's output; the output is
    // still captured and parsed, so the PHASE-STEP lines reach the report.
    let env = TestRepo::new();
    env.write_accepted_config(passing_steps_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);
    let ctx = env.ctx();
    assert!(ctx.quiet);

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &ctx,
        &wave,
    )
    .unwrap();

    let expected_steps = vec![
        StepResult {
            name: "unit".to_owned(),
            status: StepStatus::Ok,
            seconds: 1.25,
        },
        StepResult {
            name: "e2e".to_owned(),
            status: StepStatus::Skipped,
            seconds: 0.0,
        },
    ];
    assert_eq!(report.data["steps"], json!(expected_steps));
}

#[test]
fn run_test_warns_nothing_after_a_passed_run() {
    let env = TestRepo::new();
    env.write_accepted_config(passing_steps_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    for _ in 0..2 {
        let report = run_with_verifier(
            &RunArgs {
                target: RunTarget::Test(RunTestArgs::default()),
                no_wait: false,
            },
            &env.ctx(),
            &wave,
        )
        .unwrap();
        assert_eq!(report.data["warnings"], json!([]), "{}", report.data);
        assert!(
            !report
                .human
                .lines()
                .any(|line| line.starts_with("warning:")),
            "{}",
            report.human
        );
    }
}

#[test]
fn run_test_warns_when_the_run_is_longer_than_max_test_minutes() {
    let env = TestRepo::new();
    env.write_accepted_toml(&format!(
        "test_cmd = \"{}\"\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\nmax_test_minutes = 0.001\n",
        slow_cmd()
    ));
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    let warnings = report.data["warnings"]
        .as_array()
        .expect("warnings is an array");
    assert_eq!(warnings.len(), 1, "{}", report.data);
    let text = warnings[0].as_str().expect("warning is a string");
    assert!(
        text.starts_with("warning: this run took ")
            && text.ends_with(" min, more than max_test_minutes (0.001)"),
        "{text}"
    );
    assert!(
        report.human.lines().any(|line| line == text),
        "{}",
        report.human
    );
}

// ------------------------------------------------------------ changed files (T-168)

impl TestRepo {
    /// Commits every path in `files`, each written with one line of text, in one commit.
    fn commit_files(&self, files: &[String], msg: &str) {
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

/// `count` paths of 62 characters each, all in `gen/`, in sorted order.
fn gen_paths(count: usize) -> Vec<String> {
    (0..count).map(|i| format!("gen/{i:0>54}.txt")).collect()
}

/// Puts the cycle in TEST with T-001 open at start and `start` as the start commit.
fn enter_test_started_at(env: &TestRepo, start: &str) {
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.open_at_start = vec!["T-001".to_owned()];
        s.start_sha = Some(start.to_owned());
    });
}

/// Runs `phase run test` with `wave` and returns its report.
fn run_test_report(env: &TestRepo, wave: &FakeWave) -> phase::cmd::Report {
    run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        wave,
    )
    .unwrap()
}

/// The lines of the file `name` in the repository root, trimmed.
fn read_lines(env: &TestRepo, name: &str) -> Vec<String> {
    fs::read_to_string(env.repo.root().join(name))
        .unwrap_or_default()
        .lines()
        .map(|line| line.trim().to_owned())
        .collect()
}

/// A `test_cmd` that writes the changed-file variables to `flags.txt`, one
/// `NAME=value` line each (`UNSET` when not set). With `copy_lists`, it also copies
/// the two list files to `files.txt` and `since.txt`. It uses no double quotes, so
/// it can sit in the TOML of `phase.toml`.
fn changed_files_probe(copy_lists: bool) -> String {
    let mut cmd = if cfg!(windows) {
        String::from(
            "(if defined PHASE_CHANGED_FILES (echo FILES=%PHASE_CHANGED_FILES%) else (echo FILES=UNSET))> flags.txt \
             & (if defined PHASE_CHANGED_SINCE_LAST_RUN (echo SINCE=%PHASE_CHANGED_SINCE_LAST_RUN%) else (echo SINCE=UNSET))>> flags.txt \
             & (if defined PHASE_CHANGED_FILES_TRUNCATED (echo FILES_TRUNCATED=%PHASE_CHANGED_FILES_TRUNCATED%) else (echo FILES_TRUNCATED=UNSET))>> flags.txt \
             & (if defined PHASE_CHANGED_SINCE_LAST_RUN_TRUNCATED (echo SINCE_TRUNCATED=%PHASE_CHANGED_SINCE_LAST_RUN_TRUNCATED%) else (echo SINCE_TRUNCATED=UNSET))>> flags.txt",
        )
    } else {
        String::from(
            "echo FILES=${PHASE_CHANGED_FILES-UNSET} > flags.txt; \
             echo SINCE=${PHASE_CHANGED_SINCE_LAST_RUN-UNSET} >> flags.txt; \
             echo FILES_TRUNCATED=${PHASE_CHANGED_FILES_TRUNCATED-UNSET} >> flags.txt; \
             echo SINCE_TRUNCATED=${PHASE_CHANGED_SINCE_LAST_RUN_TRUNCATED-UNSET} >> flags.txt",
        )
    };
    if copy_lists {
        if cfg!(windows) {
            cmd.push_str(
                " & type %PHASE_CHANGED_FILES_PATH% > files.txt & type %PHASE_CHANGED_SINCE_LAST_RUN_PATH% > since.txt",
            );
        } else {
            cmd.push_str(
                "; cat $PHASE_CHANGED_FILES_PATH > files.txt; cat $PHASE_CHANGED_SINCE_LAST_RUN_PATH > since.txt",
            );
        }
    }
    cmd
}

#[test]
fn run_test_gives_test_cmd_the_changed_files_of_the_cycle() {
    let env = TestRepo::new();
    env.write_accepted_config(&changed_files_probe(true), "exit 0", "exit 0");
    let start = env.repo.head_sha().unwrap();
    env.commit_file("src/a.txt", "a\n", "add a");
    env.commit_file("src/b.txt", "b\n", "add b");
    enter_test_started_at(&env, &start);
    let wave = FakeWave::passing(0, &[]);

    let report = run_test_report(&env, &wave);

    assert_eq!(
        read_lines(&env, "flags.txt"),
        vec![
            "FILES=src/a.txt src/b.txt",
            "SINCE=src/a.txt src/b.txt",
            "FILES_TRUNCATED=UNSET",
            "SINCE_TRUNCATED=UNSET",
        ]
    );
    assert_eq!(
        read_lines(&env, "files.txt"),
        vec!["src/a.txt", "src/b.txt"]
    );
    // No test run came before, so the files changed since the last run are the cycle's.
    assert_eq!(
        read_lines(&env, "since.txt"),
        vec!["src/a.txt", "src/b.txt"]
    );
    assert_eq!(report.data["changed_files"], json!(2));
}

#[test]
fn run_test_gives_test_cmd_the_files_changed_since_the_last_run() {
    let env = TestRepo::new();
    env.write_accepted_config(&changed_files_probe(true), "exit 0", "exit 0");
    let start = env.repo.head_sha().unwrap();
    env.commit_file("src/a.txt", "a\n", "add a");
    enter_test_started_at(&env, &start);
    let wave = FakeWave::passing(0, &[]);

    run_test_report(&env, &wave);
    assert_eq!(read_lines(&env, "since.txt"), vec!["src/a.txt"]);

    env.commit_file("src/b.txt", "b\n", "add b");
    let report = run_test_report(&env, &wave);

    assert_eq!(
        read_lines(&env, "files.txt"),
        vec!["src/a.txt", "src/b.txt"]
    );
    assert_eq!(read_lines(&env, "since.txt"), vec!["src/b.txt"]);
    assert_eq!(read_lines(&env, "flags.txt")[1], "SINCE=src/b.txt");
    assert_eq!(report.data["changed_files"], json!(2));
}

#[test]
fn run_test_flags_a_list_too_long_for_its_variable_and_still_lists_every_file() {
    let env = TestRepo::new();
    env.write_accepted_config(&changed_files_probe(true), "exit 0", "exit 0");
    let start = env.repo.head_sha().unwrap();
    let names = gen_paths(128);
    env.commit_files(&names, "add 128 files");
    enter_test_started_at(&env, &start);
    let wave = FakeWave::passing(0, &[]);

    let report = run_test_report(&env, &wave);

    // With no earlier run, both lists are the cycle's: 128 paths, over 8000 characters.
    let flags = read_lines(&env, "flags.txt");
    assert!(flags.contains(&"FILES_TRUNCATED=1".to_owned()), "{flags:?}");
    assert!(flags.contains(&"SINCE_TRUNCATED=1".to_owned()), "{flags:?}");
    assert_eq!(read_lines(&env, "files.txt"), names);
    assert_eq!(read_lines(&env, "since.txt"), names);
    assert_eq!(report.data["changed_files"], json!(128));
}

#[test]
fn run_test_sets_no_changed_file_variable_without_a_start_commit() {
    let env = TestRepo::new();
    env.write_accepted_config(&changed_files_probe(false), "exit 0", "exit 0");
    env.commit_file("src/a.txt", "a\n", "add a");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    let report = run_test_report(&env, &wave);

    assert_eq!(
        read_lines(&env, "flags.txt"),
        vec![
            "FILES=UNSET",
            "SINCE=UNSET",
            "FILES_TRUNCATED=UNSET",
            "SINCE_TRUNCATED=UNSET",
        ]
    );
    let run_dir = env.store.phase_dir().join("run");
    assert!(!run_dir.join("changed-files.txt").exists());
    assert!(!run_dir.join("changed-since-last-run.txt").exists());
    assert!(
        report.data.get("changed_files").is_none(),
        "{}",
        report.data
    );
}

#[test]
fn run_test_leaves_clean_ignored_paths_out_of_the_changed_files() {
    let env = TestRepo::new();
    env.write_accepted_toml(&format!(
        "test_cmd = \"{}\"\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\nclean_ignore = [\"TODO.md\"]\n",
        changed_files_probe(true)
    ));
    let start = env.repo.head_sha().unwrap();
    env.commit_file("src/a.txt", "a\n", "add a");
    env.commit_file("TODO.md", "- [ ] T-001\n", "update TODO.md");
    enter_test_started_at(&env, &start);
    let wave = FakeWave::passing(0, &[]);

    let report = run_test_report(&env, &wave);

    assert_eq!(read_lines(&env, "files.txt"), vec!["src/a.txt"]);
    assert_eq!(report.data["changed_files"], json!(1));
}

#[test]
fn changed_list_env_keeps_a_list_of_exactly_8000_characters_and_drops_a_longer_one() {
    // Each path is 62 characters, so 127 of them joined by single spaces are exactly 8000.
    let at_limit = gen_paths(127);
    assert!(at_limit.iter().all(|path| path.len() == 62));
    let (text, truncated) = changed_list_env(&at_limit);
    assert_eq!(text.chars().count(), 8000);
    assert_eq!(text, at_limit.join(" "));
    assert!(!truncated);

    let (text, truncated) = changed_list_env(&gen_paths(128));
    assert_eq!(text, "");
    assert!(truncated);
}

// ------------------------------------------------------------ baseline failures (T-174)

fn make_baseline(sha: &str, failed_steps: &[&str], accepted_at: Option<&str>) -> Baseline {
    Baseline {
        sha: sha.to_owned(),
        at: "2026-01-01T00:00:00Z".to_owned(),
        failed_steps: failed_steps.iter().map(|s| (*s).to_owned()).collect(),
        step_count: 3,
        duration_ms: 100,
        accepted_at: accepted_at.map(str::to_owned),
    }
}

#[test]
fn run_test_passes_when_only_accepted_baseline_steps_fail() {
    let env = TestRepo::new();
    env.write_accepted_config(failing_steps_cmd(), "exit 0", "exit 0");
    let sha = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.open_at_start = vec!["T-001".to_owned()];
        s.baseline = Some(make_baseline(
            &sha,
            &["lint", "e2e"],
            Some("2026-01-01T00:05:00Z"),
        ));
    });
    let wave = FakeWave::passing(0, &[]);

    let report = run_test_report(&env, &wave);

    assert_eq!(report.data["outcome"], json!("pass"));
    assert_eq!(report.data["exit_code"], json!(1));
    assert_eq!(report.data["baseline_failures"], json!(["lint", "e2e"]));
    assert!(
        report.human.lines().any(|line| {
            line == "Tests passed except 2 steps already failing before this cycle: lint, e2e"
        }),
        "{}",
        report.human
    );

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.test_stamp.expect("test stamp should be recorded");
    assert_eq!(stamp.outcome, StampOutcome::Pass);
    assert_eq!(stamp.exit_code, 1);
    let record = state.runs.test.expect("test run should be recorded");
    assert_eq!(record.outcome, StampOutcome::Pass);
    assert_eq!(record.exit_code, 1);

    let journal = env.store.read_journal().unwrap();
    let entry = journal.last().expect("journal entry");
    assert_eq!(entry.action, "run_test");
    assert_eq!(entry.details["outcome"], json!("pass"));
    assert_eq!(entry.details["exit_code"], json!(1));
    assert_eq!(entry.details["baseline_failures"], json!(["lint", "e2e"]));
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_test_fails_and_names_new_failure_outside_accepted_baseline() {
    let env = TestRepo::new();
    env.write_accepted_config(failing_steps_cmd(), "exit 0", "exit 0");
    let sha = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.open_at_start = vec!["T-001".to_owned()];
        // Only lint is in the accepted baseline; e2e is a new failure.
        s.baseline = Some(make_baseline(&sha, &["lint"], Some("2026-01-01T00:05:00Z")));
    });
    let wave = FakeWave::passing(0, &[]);

    let err = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    let msg = err.to_string();
    assert!(
        msg.contains("new failures: e2e"),
        "expected new failure name in: {msg}"
    );
    assert!(
        !msg.contains("lint"),
        "baseline failure should not be listed as new: {msg}"
    );
    let state = env.store.read_unlocked().unwrap();
    assert!(state.test_stamp.is_none());
    assert_eq!(state.runs.test.unwrap().outcome, StampOutcome::Fail);
}

#[test]
fn run_test_fails_when_baseline_is_proposed_but_not_accepted() {
    let env = TestRepo::new();
    env.write_accepted_config(failing_steps_cmd(), "exit 0", "exit 0");
    let sha = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.open_at_start = vec!["T-001".to_owned()];
        s.baseline = Some(make_baseline(&sha, &["lint", "e2e"], None));
    });
    let wave = FakeWave::passing(0, &[]);

    let err = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    let msg = err.to_string();
    assert!(
        msg.contains("phase baseline accept"),
        "expected owner accept instruction in: {msg}"
    );
    let state = env.store.read_unlocked().unwrap();
    assert!(state.test_stamp.is_none());
    assert_eq!(state.runs.test.unwrap().outcome, StampOutcome::Fail);
}

#[test]
fn run_test_fails_on_nonzero_exit_without_step_lines_even_with_accepted_baseline() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 1", "exit 0", "exit 0");
    let sha = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.open_at_start = vec!["T-001".to_owned()];
        s.baseline = Some(make_baseline(
            &sha,
            &["lint", "e2e"],
            Some("2026-01-01T00:05:00Z"),
        ));
    });
    let wave = FakeWave::passing(0, &[]);

    let err = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    let state = env.store.read_unlocked().unwrap();
    assert!(state.test_stamp.is_none());
    assert_eq!(state.runs.test.unwrap().outcome, StampOutcome::Fail);
}

// ------------------------------------------------------------ test stages (DEC-064)

impl TestRepo {
    /// Writes an accepted config with `test_cmd` and one `[[test_stages]]`
    /// table per `(name, cmd)`, in order. The commands are TOML literal strings.
    fn write_accepted_config_with_stages(&self, test_cmd: &str, stages: &[(&str, &str)]) {
        let mut toml = format!(
            "test_cmd = '{test_cmd}'\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\n"
        );
        for (name, cmd) in stages {
            toml.push_str(&format!(
                "\n[[test_stages]]\nname = \"{name}\"\ncmd = '{cmd}'\n"
            ));
        }
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }

    /// The trimmed, non-empty lines of a file in the repo root, or none when it is missing.
    fn file_lines(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.repo.root().join(name))
            .unwrap_or_default()
            .lines()
            .map(|line| line.trim().to_owned())
            .filter(|line| !line.is_empty())
            .collect()
    }
}

/// A stage command that appends its `PHASE_STAGE` to `order.txt`.
fn append_stage_name_cmd() -> &'static str {
    if cfg!(windows) {
        "echo %PHASE_STAGE%>> order.txt"
    } else {
        "echo \"$PHASE_STAGE\" >> order.txt"
    }
}

/// A `test_cmd` that appends `test` to `order.txt`, or `test-with-stage` when
/// it wrongly sees a `PHASE_STAGE`.
fn append_test_cmd() -> &'static str {
    if cfg!(windows) {
        "(if defined PHASE_STAGE (echo test-with-stage) else (echo test))>> order.txt"
    } else {
        "echo \"test${PHASE_STAGE:+-with-stage}\" >> order.txt"
    }
}

/// A stage command that prints one failed PHASE-STEP line and exits 3.
fn failing_stage_cmd() -> &'static str {
    if cfg!(windows) {
        "echo PHASE-STEP fmt failed 0.5& exit 3"
    } else {
        "echo PHASE-STEP fmt failed 0.5; exit 3"
    }
}

/// A stage command that prints one passing PHASE-STEP line.
fn passing_stage_step_cmd() -> &'static str {
    "echo PHASE-STEP fmt ok 0.5"
}

/// A stage command that creates `<file>`.
fn touch_cmd(file: &str) -> String {
    if cfg!(windows) {
        format!("type nul > {file}")
    } else {
        format!("touch {file}")
    }
}

/// Appends `line` to the file `path`.
fn append_line(path: &Path, line: &str) {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    std::io::Write::write_all(&mut file, format!("{line}\n").as_bytes()).unwrap();
}

/// A passing wave that appends `retry` and `deferred` to `order.txt` in `root`
/// when its steps run.
fn ordering_wave(root: &Path) -> FakeWave {
    let order = root.join("order.txt");
    let retry_log = Some(order.clone());
    let wave = FakeWave::new(move |_| {
        append_line(&order, "deferred");
        Ok(VerifyWaveOutcome::Ran {
            checked: 1,
            passed: vec!["T-001".to_owned()],
            failed: Vec::new(),
            given_back: Vec::new(),
        })
    });
    FakeWave { retry_log, ..wave }
}

fn run_test_args() -> RunArgs {
    RunArgs {
        target: RunTarget::Test(RunTestArgs::default()),
        no_wait: false,
    }
}

#[test]
fn run_test_runs_the_stages_in_order_then_test_cmd_then_the_deferred_checks() {
    let env = TestRepo::new();
    env.write_accepted_config_with_stages(
        append_test_cmd(),
        &[
            ("quick", append_stage_name_cmd()),
            ("full", append_stage_name_cmd()),
        ],
    );
    env.enter_test_with_cycle_task();
    let wave = ordering_wave(env.repo.root());

    let report = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap();

    // Each stage sees its own PHASE_STAGE; test_cmd sees none.
    assert_eq!(
        env.file_lines("order.txt"),
        ["quick", "full", "test", "retry", "deferred"]
    );
    assert_eq!(wave.call_count(), 1);
    assert_eq!(wave.retry_only_args().len(), 1, "the retry still runs");

    let stages = report.data["stages"].as_array().expect("stages array");
    assert_eq!(stages.len(), 2);
    for (stage, name) in stages.iter().zip(["quick", "full"]) {
        assert_eq!(stage["name"], json!(name));
        assert_eq!(stage["cmd"], json!(append_stage_name_cmd()));
        assert_eq!(stage["passed"], json!(true));
        assert_eq!(stage["exit_code"], json!(0));
        assert!(
            stage["seconds"].as_f64().is_some_and(|s| s >= 0.0),
            "{stage}"
        );
    }

    let quick = report.human.find("stage quick: passed in ");
    let full = report.human.find("stage full: passed in ");
    let checks = report.human.find("deferred checks: 1 run");
    let tests = report.human.find("Tests passed (exit 0)");
    assert!(
        matches!((quick, full, checks, tests), (Some(q), Some(f), Some(c), Some(t)) if q < f && f < c && c < t),
        "{}",
        report.human
    );

    let state = env.store.read_unlocked().unwrap();
    assert!(
        state.test_stamp.is_some(),
        "passing stages and tests stamp HEAD"
    );
    let journal = env.store.read_journal().unwrap();
    let last = journal.last().unwrap();
    assert_eq!(last.action, "run_test");
    assert_eq!(last.details["stages"].as_array().map(Vec::len), Some(2));
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn a_failing_first_stage_skips_the_next_stage_the_task_checks_and_test_cmd() {
    let env = TestRepo::new();
    let full_cmd = touch_cmd("full-ran.txt");
    env.write_accepted_config_with_stages(
        marker_cmd(),
        &[("quick", failing_stage_cmd()), ("full", &full_cmd)],
    );
    env.enter_test_with_cycle_task();
    let head = env.repo.head_sha().unwrap();
    let wave = FakeWave::passing(1, &["T-001"]);

    let err = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    assert_eq!(err.code(), "command_failed");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    let message = err.to_string();
    assert!(
        message.contains("test stage `quick` failed with exit code 3"),
        "{message}"
    );
    assert!(
        message.contains("the deferred checks and test_cmd did not run"),
        "{message}"
    );
    assert!(err.fixes().iter().any(|fix| fix == "phase run test"));

    assert!(
        !env.repo.root().join("full-ran.txt").exists(),
        "the second stage must not run"
    );
    assert!(
        !env.repo.root().join("marker.txt").exists(),
        "test_cmd must not run"
    );
    assert_eq!(wave.call_count(), 0, "the deferred wave must not run");
    assert!(
        wave.retry_only_args().is_empty(),
        "the given-back retry must not run"
    );

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Test);
    assert!(state.test_stamp.is_none(), "a failed stage stamps nothing");
    let record = state.runs.test.expect("the failed run is recorded");
    assert_eq!(record.sha, head);
    assert_eq!(record.outcome, StampOutcome::Fail);
    assert_eq!(record.exit_code, 3);
    assert_eq!(
        record.steps,
        vec![StepResult {
            name: "fmt".to_owned(),
            status: StepStatus::Failed,
            seconds: 0.5,
        }],
        "PHASE-STEP lines of a stage are steps of the run"
    );

    let journal = env.store.read_journal().unwrap();
    let last = journal.last().unwrap();
    assert_eq!(last.action, "run_test");
    assert_eq!(last.details["outcome"], json!("fail"));
    assert_eq!(last.details["failed_stage"], json!("quick"));
    assert_eq!(last.details["exit_code"], json!(3));
    let stages = last.details["stages"].as_array().expect("stages array");
    assert_eq!(stages.len(), 1, "only the stage that ran is listed");
    assert_eq!(stages[0]["passed"], json!(false));
    assert_eq!(stages[0]["exit_code"], json!(3));
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn a_rerun_after_a_failed_stage_gets_its_failed_steps() {
    let env = TestRepo::new();
    env.write_accepted_config_with_stages(marker_cmd(), &[("quick", failing_stage_cmd())]);
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);
    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    env.write_accepted_config(dump_env_cmd(), "exit 0", "exit 0");
    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap();
    let lines = env.file_lines("env.txt");
    assert!(lines.iter().any(|line| line == "rerun=[fmt]"), "{lines:?}");
}

#[test]
fn stage_and_test_cmd_steps_are_the_steps_of_one_run() {
    let env = TestRepo::new();
    env.write_accepted_config_with_stages(
        passing_steps_cmd(),
        &[("quick", passing_stage_step_cmd())],
    );
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    let report = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap();

    let expected = vec![
        StepResult {
            name: "fmt".to_owned(),
            status: StepStatus::Ok,
            seconds: 0.5,
        },
        StepResult {
            name: "unit".to_owned(),
            status: StepStatus::Ok,
            seconds: 1.25,
        },
        StepResult {
            name: "e2e".to_owned(),
            status: StepStatus::Skipped,
            seconds: 0.0,
        },
    ];
    assert_eq!(report.data["steps"], json!(expected));
    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.runs.test.unwrap().steps, expected);
}

#[test]
fn a_failing_test_cmd_after_passing_stages_fails_as_before() {
    let env = TestRepo::new();
    env.write_accepted_config_with_stages("exit 1", &[("quick", "exit 0")]);
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    let err = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();
    assert!(
        err.to_string()
            .starts_with("test command failed with exit code 1"),
        "{err}"
    );
    assert_eq!(wave.call_count(), 1);
    let state = env.store.read_unlocked().unwrap();
    assert!(state.test_stamp.is_none());
    assert_eq!(state.runs.test.unwrap().exit_code, 1);
}

#[test]
fn without_stages_the_report_has_an_empty_stages_list_and_no_stage_lines() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(1, &["T-001"]);

    let report = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap();
    assert_eq!(report.data["stages"], json!([]));
    assert!(
        report.human.starts_with("given-back retry: none\n"),
        "{}",
        report.human
    );
    assert!(!report.human.contains("stage "), "{}", report.human);
}

// ------------------------------------------------ covered task checks (DEC-071)

/// A command that reports `ids` as covered and then runs `then`.
fn covering_cmd(ids: &[&str], then: &str) -> String {
    let (path, separator) = if cfg!(windows) {
        ("%PHASE_COVERED_CHECKS_PATH%", "& ")
    } else {
        ("$PHASE_COVERED_CHECKS_PATH", "; ")
    };
    let mut parts: Vec<String> = ids
        .iter()
        .map(|id| format!("echo {id} >> {path}"))
        .collect();
    parts.push(then.to_owned());
    parts.join(separator)
}

/// Puts the cycle in TEST with T-001, T-002 and T-003 in scope and returns a
/// passing verifier that knows them, and T-009 from before the cycle, as pending.
fn enter_test_with_pending_checks(env: &TestRepo) -> FakeWave {
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.open_at_start = vec!["T-001".to_owned(), "T-002".to_owned(), "T-003".to_owned()];
    });
    FakeWave::passing(0, &[]).with_pending_tasks(
        ["T-001", "T-002", "T-003", "T-009"]
            .map(|id| done_in(id, "M1"))
            .to_vec(),
    )
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|id| (*id).to_owned()).collect()
}

/// The `run_test` details of the newest journal entry.
fn last_run_details(env: &TestRepo) -> serde_json::Value {
    let journal = env.store.read_journal().unwrap();
    let last = journal.last().unwrap();
    assert_eq!(last.action, "run_test");
    last.details.clone()
}

#[test]
fn covered_checks_are_marked_after_a_pass_and_do_not_run() {
    let env = TestRepo::new();
    let cmd = covering_cmd(&["t-001", "T-003", "T-001"], "exit 0");
    env.write_accepted_config(&cmd, "exit 0", "exit 0");
    let wave = enter_test_with_pending_checks(&env);
    let head = env.repo.head_sha().unwrap();

    let report = run_test_report(&env, &wave);

    let marked = wave.marked.borrow();
    assert_eq!(marked.len(), 1);
    assert_eq!(marked[0].0, ids(&["T-001", "T-003"]));
    assert!(marked[0].1.contains("test_cmd"), "{}", marked[0].1);
    assert!(marked[0].1.contains(&head), "{}", marked[0].1);
    assert_eq!(wave.wave_only_args(), vec![Some(ids(&["T-002"]))]);
    let covered = json!(["T-001", "T-003"]);
    assert_eq!(report.data["deferred_checks"]["covered"], covered);
    assert_eq!(
        last_run_details(&env)["deferred_checks"]["covered"],
        covered
    );
    assert_eq!(report.data["warnings"], json!([]));
    assert!(
        report
            .human
            .contains("task checks: 2 covered by test_cmd, 1 to run"),
        "{}",
        report.human
    );
    assert!(env.store.read_unlocked().unwrap().test_stamp.is_some());
}

#[test]
fn no_wave_runs_when_test_cmd_covered_every_check() {
    let env = TestRepo::new();
    let cmd = covering_cmd(&["T-001", "T-002", "T-003"], "exit 0");
    env.write_accepted_config(&cmd, "exit 0", "exit 0");
    let wave = enter_test_with_pending_checks(&env);

    let report = run_test_report(&env, &wave);

    assert_eq!(wave.call_count(), 0);
    assert_eq!(wave.retry_only_args().len(), 1, "the retry still runs");
    assert_eq!(report.data["outcome"], json!("pass"));
}

#[test]
fn a_failed_test_cmd_marks_nothing_and_leaves_its_reported_checks_pending() {
    let env = TestRepo::new();
    let cmd = covering_cmd(&["T-001"], "exit 1");
    env.write_accepted_config(&cmd, "exit 0", "exit 0");
    let wave = enter_test_with_pending_checks(&env);

    let err = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    assert!(wave.marked.borrow().is_empty());
    assert_eq!(wave.wave_only_args(), vec![Some(ids(&["T-002", "T-003"]))]);
    assert!(
        err.to_string().ends_with("stay pending: T-001"),
        "the output names the checks that did not run: {err}"
    );
    assert_eq!(
        last_run_details(&env)["deferred_checks"]["covered"],
        json!([])
    );
}

#[test]
fn a_failed_test_cmd_leaves_its_reported_checks_out_of_a_wave_over_every_task() {
    let env = TestRepo::new();
    env.write_accepted_toml(&format!(
        "test_cmd = '{}'\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\ndeferred_checks = \"all\"\n",
        covering_cmd(&["T-001", "T-009"], "exit 1")
    ));
    let wave = enter_test_with_pending_checks(&env);

    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    assert!(wave.marked.borrow().is_empty());
    assert_eq!(wave.retry_only_args(), vec![None]);
    assert_eq!(wave.wave_only_args(), vec![Some(ids(&["T-002", "T-003"]))]);
}

#[test]
fn an_excused_failure_marks_nothing_and_runs_every_check() {
    let env = TestRepo::new();
    let cmd = covering_cmd(&["T-001"], failing_steps_cmd());
    env.write_accepted_config(&cmd, "exit 0", "exit 0");
    let wave = enter_test_with_pending_checks(&env);
    let sha = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.baseline = Some(make_baseline(
            &sha,
            &["lint", "e2e"],
            Some("2026-01-01T00:05:00Z"),
        ));
    });

    let report = run_test_report(&env, &wave);

    assert_eq!(report.data["outcome"], json!("pass"));
    assert!(wave.marked.borrow().is_empty());
    assert_eq!(
        wave.wave_only_args(),
        vec![Some(ids(&["T-001", "T-002", "T-003"]))]
    );
    assert_eq!(report.data["deferred_checks"]["covered"], json!([]));
}

#[test]
fn a_changed_head_marks_nothing_and_runs_every_check() {
    let env = TestRepo::new();
    let cmd = covering_cmd(&["T-001"], "git commit -q --allow-empty -m moved");
    env.write_accepted_config(&cmd, "exit 0", "exit 0");
    let wave = enter_test_with_pending_checks(&env);
    let before = env.repo.head_sha().unwrap();

    let report = run_test_report(&env, &wave);

    assert_ne!(env.repo.head_sha().unwrap(), before, "test_cmd moved HEAD");
    assert!(wave.marked.borrow().is_empty());
    assert_eq!(
        wave.wave_only_args(),
        vec![Some(ids(&["T-001", "T-002", "T-003"]))]
    );
    assert!(report.human.contains("HEAD changed"), "{}", report.human);
}

#[test]
fn unknown_reported_ids_are_ignored_with_one_warning() {
    let env = TestRepo::new();
    // T-009 has a pending check but is not in the scope of this cycle.
    let cmd = covering_cmd(&["T-777", "T-002", "T-009"], "exit 0");
    env.write_accepted_config(&cmd, "exit 0", "exit 0");
    let wave = enter_test_with_pending_checks(&env);

    let report = run_test_report(&env, &wave);

    assert_eq!(wave.marked.borrow()[0].0, ids(&["T-002"]));
    let warnings = report.data["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let warning = warnings[0].as_str().unwrap();
    assert!(warning.ends_with("ignored: T-777, T-009"), "{warning}");
    assert!(report.human.contains(warning), "{}", report.human);
}

#[test]
fn a_report_of_an_earlier_run_does_not_count() {
    let env = TestRepo::new();
    let cmd = covering_cmd(&["T-001"], "exit 1");
    env.write_accepted_config(&cmd, "exit 0", "exit 0");
    let wave = enter_test_with_pending_checks(&env);
    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    let report = run_test_report(&env, &wave);

    assert!(wave.marked.borrow().is_empty());
    assert_eq!(
        wave.wave_only_args().last(),
        Some(&Some(ids(&["T-001", "T-002", "T-003"])))
    );
    assert_eq!(report.data["deferred_checks"]["covered"], json!([]));
    assert!(
        !report.human.contains("covered by test_cmd"),
        "{}",
        report.human
    );
}

#[test]
fn covered_checks_run_when_todo_cannot_mark_them() {
    let env = TestRepo::new();
    let cmd = covering_cmd(&["T-001"], "exit 0");
    env.write_accepted_config(&cmd, "exit 0", "exit 0");
    let mut wave = enter_test_with_pending_checks(&env);
    wave.refuse_mark = true;

    let report = run_test_report(&env, &wave);

    assert_eq!(
        wave.wave_only_args(),
        vec![Some(ids(&["T-001", "T-002", "T-003"]))]
    );
    assert_eq!(report.data["deferred_checks"]["covered"], json!([]));
    assert!(
        report.human.contains("TODO.md is locked"),
        "{}",
        report.human
    );
}

#[test]
fn stages_and_test_cmd_get_the_pending_checks_of_the_cycle() {
    let env = TestRepo::new();
    let copy = |file: &str| {
        if cfg!(windows) {
            format!("type %PHASE_TASK_CHECKS_PATH% > {file}")
        } else {
            format!("cat $PHASE_TASK_CHECKS_PATH > {file}")
        }
    };
    let stage = covering_cmd(&["T-002"], &copy("stage.txt"));
    env.write_accepted_config_with_stages(&copy("test.txt"), &[("quick", &stage)]);
    let wave = enter_test_with_pending_checks(&env);

    run_test_report(&env, &wave);

    for file in ["stage.txt", "test.txt"] {
        let checks: Vec<serde_json::Value> = env
            .file_lines(file)
            .iter()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            checks,
            ["T-001", "T-002", "T-003"]
                .map(|id| json!({ "task": id, "verify": format!("check \"{id}\"") })),
            "{file}"
        );
    }
    assert_eq!(
        wave.marked.borrow()[0].0,
        ids(&["T-002"]),
        "a stage may report too"
    );
}

const QUIET_LIVE_PROBE_ENV: &str = "PHASE_RUN_QUIET_LIVE_PROBE";

/// Runs only in the child process so `PHASE_QUEUE_DIR` is isolated from other tests.
#[test]
fn quiet_live_check_probe_child() {
    if std::env::var_os(QUIET_LIVE_PROBE_ENV).is_none() {
        return;
    }
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.cycle_id = Some("c-quiet".to_owned());
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let report = run_cmd(
        &RunArgs {
            target: RunTarget::LiveCheck,
            no_wait: true,
        },
        &env.ctx(),
    )
    .unwrap();
    assert_eq!(report.data["waited_ms"], 0);
    let queue_dir = std::path::PathBuf::from(std::env::var_os("PHASE_QUEUE_DIR").unwrap());
    if let Some(claim) = Queue::at(&queue_dir).snapshot().live.claim {
        assert_ne!(claim.repo_root, env.repo.root());
    }
}

#[test]
fn quiet_live_check_does_not_queue_and_claims_nothing() {
    let exe = std::env::current_exe().unwrap();
    let run_probe = |queue_dir: &Path| {
        let output = Command::new(&exe)
            .args([
                "--exact",
                "quiet_live_check_probe_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(QUIET_LIVE_PROBE_ENV, "1")
            .env("PHASE_QUEUE_DIR", queue_dir)
            .env_remove("PHASE_QUEUE_TOKEN")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "quiet live-check probe failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };

    // Free queue: quiet live-check writes no screen claim.
    let free_queue = TempDir::new().unwrap();
    run_probe(free_queue.path());
    assert_eq!(Queue::at(free_queue.path()).snapshot().live.claim, None);

    // Busy queue: another project holds the screen; quiet live-check does not queue.
    let busy_queue = TempDir::new().unwrap();
    let holder = TestRepo::new();
    holder.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.cycle_id = Some("c-holder".to_owned());
    });
    let queue = Queue::at(busy_queue.path());
    let guard = queue
        .acquire(
            &Request {
                target: Target::LiveTest,
                repo_root: holder.repo.root().to_path_buf(),
                expected_ms: None,
                alone: false,
                expected_peak_bytes: None,
            },
            false,
            |_| {},
        )
        .unwrap();
    assert!(
        guard
            .claim_screen(holder.repo.common_dir(), "c-holder")
            .unwrap()
    );
    drop(guard);

    run_probe(busy_queue.path());
    assert_eq!(
        queue.snapshot().live.claim.unwrap().repo_root,
        holder.repo.root()
    );
}

// ------------------------------------ task-check timing & timeout retry (T-281)

#[test]
fn task_checks_time_is_printed_and_recorded_apart_from_test_cmd() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(2, &["T-001", "T-002"])
        .with_retry(VerifyWaveOutcome::Ran {
            checked: 1,
            passed: vec!["T-003".to_owned()],
            failed: Vec::new(),
            given_back: Vec::new(),
        })
        .with_retry_delay(Duration::from_millis(25))
        .with_wave_delay(Duration::from_millis(25));

    let report = run_test_report(&env, &wave);

    assert!(
        report
            .human
            .lines()
            .any(|line| line.starts_with("task checks: 3 run in ") && line.ends_with(" s")),
        "{}",
        report.human
    );
    let checks_ms = report.data["checks_ms"]
        .as_u64()
        .expect("checks_ms in JSON report");
    assert!(
        checks_ms >= 40,
        "checks_ms should cover both retry and wave: {checks_ms}"
    );
    let details = last_run_details(&env);
    assert_eq!(details["checks_ms"], json!(checks_ms));
    assert_eq!(details["duration_ms"], report.data["duration_ms"]);
}

#[test]
fn timed_out_wave_check_is_retried_once_and_passes() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::new(|_| {
        Ok(VerifyWaveOutcome::Ran {
            checked: 2,
            passed: vec!["T-001".to_owned()],
            failed: vec![VerifyFailure {
                task: "T-002".to_owned(),
                exit_code: None,
                last_line: "timed out after 60s".to_owned(),
                timed_out: true,
                log: Some(".todo/logs/T-002.log".to_owned()),
            }],
            given_back: vec!["T-002".to_owned()],
        })
    })
    .with_retry_outcomes(vec![
        VerifyWaveOutcome::Off,
        VerifyWaveOutcome::Ran {
            checked: 1,
            passed: vec!["T-002".to_owned()],
            failed: Vec::new(),
            given_back: Vec::new(),
        },
    ]);

    let report = run_test_report(&env, &wave);

    assert_eq!(
        wave.retry_only_args(),
        vec![Some(ids(&["T-001"])), Some(ids(&["T-002"]))],
        "the timed-out task gets one second try right after the wave"
    );
    assert_eq!(
        report.data["deferred_checks"]["passed"],
        json!(["T-001", "T-002"])
    );
    assert_eq!(report.data["deferred_checks"]["given_back"], json!([]));
    assert!(report.data["deferred_checks"].get("failed").is_none());
    assert!(
        report
            .human
            .contains("deferred checks: 2 run, 2 passed, 0 given back"),
        "{}",
        report.human
    );
    assert!(env.store.read_unlocked().unwrap().test_stamp.is_some());
}

#[test]
fn timed_out_wave_check_that_times_out_again_reports_timed_out_twice_and_setting() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let timeout_failure = VerifyFailure {
        task: "T-002".to_owned(),
        exit_code: None,
        last_line: "timed out after 60s".to_owned(),
        timed_out: true,
        log: Some(".todo/logs/T-002.log".to_owned()),
    };
    let wave_failure = timeout_failure.clone();
    let wave = FakeWave::new(move |_| {
        Ok(VerifyWaveOutcome::Ran {
            checked: 1,
            passed: Vec::new(),
            failed: vec![wave_failure.clone()],
            given_back: vec!["T-002".to_owned()],
        })
    })
    .with_retry_outcomes(vec![
        VerifyWaveOutcome::Off,
        VerifyWaveOutcome::Ran {
            checked: 1,
            passed: Vec::new(),
            failed: vec![timeout_failure],
            given_back: vec!["T-002".to_owned()],
        },
    ]);

    let err = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    assert_eq!(
        wave.retry_only_args(),
        vec![Some(ids(&["T-001"])), Some(ids(&["T-002"]))]
    );
    let message = err.to_string();
    assert!(
        message.contains("T-002 (timed out twice, timed out after 60s, log: .todo/logs/T-002.log)"),
        "{message}"
    );
    let hint = err.hint().expect("timeout failure must carry a hint");
    assert!(hint.contains("verify_timeout_seconds"), "{hint}");
    assert!(env.store.read_unlocked().unwrap().test_stamp.is_none());
    assert!(last_run_details(&env)["checks_ms"].as_u64().is_some());
}

#[test]
fn timed_out_wave_check_that_fails_on_second_try_reports_timed_out_and_then_failed() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::new(|_| {
        Ok(VerifyWaveOutcome::Ran {
            checked: 1,
            passed: Vec::new(),
            failed: vec![VerifyFailure {
                task: "T-002".to_owned(),
                exit_code: None,
                last_line: "timed out after 60s".to_owned(),
                timed_out: true,
                log: None,
            }],
            given_back: vec!["T-002".to_owned()],
        })
    })
    .with_retry_outcomes(vec![
        VerifyWaveOutcome::Off,
        VerifyWaveOutcome::Ran {
            checked: 1,
            passed: Vec::new(),
            failed: vec![VerifyFailure {
                task: "T-002".to_owned(),
                exit_code: Some(1),
                last_line: "assertion failed".to_owned(),
                timed_out: false,
                log: None,
            }],
            given_back: vec!["T-002".to_owned()],
        },
    ]);

    let err = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    let message = err.to_string();
    assert!(
        message.contains("T-002 (timed out and then failed, exit 1, assertion failed)"),
        "{message}"
    );
    let hint = err.hint().expect("timeout failure must carry a hint");
    assert!(hint.contains("verify_timeout_seconds"), "{hint}");
}

#[test]
fn plain_wave_failure_is_not_retried_and_mixed_wave_retries_only_timed_out() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();

    // Plain failure only: no second retry_given_back call after the wave.
    let plain_wave = two_failing_checks_wave();
    let err = run_with_verifier(&run_test_args(), &env.ctx(), &plain_wave).unwrap_err();
    assert_eq!(
        plain_wave.retry_only_args().len(),
        1,
        "a plain failure must not be retried after the wave"
    );
    assert!(
        !err.hint().unwrap_or("").contains("verify_timeout_seconds"),
        "{:?}",
        err.hint()
    );

    // Mixed wave: only T-002 timed out, so only T-002 is retried; T-003 stays failed.
    let mixed_wave = FakeWave::new(|_| {
        Ok(VerifyWaveOutcome::Ran {
            checked: 2,
            passed: Vec::new(),
            failed: vec![
                VerifyFailure {
                    task: "T-002".to_owned(),
                    exit_code: None,
                    last_line: "timed out".to_owned(),
                    timed_out: true,
                    log: None,
                },
                VerifyFailure {
                    task: "T-003".to_owned(),
                    exit_code: Some(1),
                    last_line: "plain failure".to_owned(),
                    timed_out: false,
                    log: None,
                },
            ],
            given_back: vec!["T-002".to_owned(), "T-003".to_owned()],
        })
    })
    .with_retry_outcomes(vec![
        VerifyWaveOutcome::Off,
        VerifyWaveOutcome::Ran {
            checked: 1,
            passed: vec!["T-002".to_owned()],
            failed: Vec::new(),
            given_back: Vec::new(),
        },
    ]);

    let err = run_with_verifier(&run_test_args(), &env.ctx(), &mixed_wave).unwrap_err();
    assert_eq!(
        mixed_wave.retry_only_args(),
        vec![Some(ids(&["T-001"])), Some(ids(&["T-002"]))],
        "only the timed-out task is retried, not the plain failure"
    );
    let message = err.to_string();
    assert!(
        message.contains("T-003 (exit 1, plain failure)"),
        "{message}"
    );
    assert!(!message.contains("T-002"), "{message}");
}

// ------------------------------------ failed-run output_tail in journal (T-290)

fn write_toml_config(env: &TestRepo, test_cmd: &str, build_cmd: &str, live_check_cmd: &str) {
    let toml = format!(
        "test_cmd = {}\nbuild_cmd = {}\nlive_check_cmd = {}\n",
        serde_json::to_string(test_cmd).unwrap(),
        serde_json::to_string(build_cmd).unwrap(),
        serde_json::to_string(live_check_cmd).unwrap(),
    );
    accepted::write_accepted_bytes(&env.repo, toml.as_bytes()).unwrap();
}

fn print_file_cmd(path: &Path, exit_code: i32) -> String {
    if cfg!(windows) {
        format!("type \"{}\" & exit /b {exit_code}", path.display())
    } else {
        format!("cat '{}' ; exit {exit_code}", path.display())
    }
}

fn print_stdout_stderr_cmd(out_path: &Path, err_path: &Path, exit_code: i32) -> String {
    if cfg!(windows) {
        format!(
            "type \"{}\" & type \"{}\" 1>&2 & exit /b {exit_code}",
            out_path.display(),
            err_path.display()
        )
    } else {
        format!(
            "cat '{}' ; cat '{}' >&2 ; exit {exit_code}",
            out_path.display(),
            err_path.display()
        )
    }
}

fn last_journal_entry(env: &TestRepo, action: &str) -> serde_json::Value {
    let journal = fs::read_to_string(env.store.journal_path()).unwrap();
    journal
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .rfind(|entry| entry["action"] == action)
        .unwrap_or_else(|| panic!("no journal entry with action `{action}`"))
}

#[test]
fn failed_test_cmd_records_output_tail_and_passes_integrity_check() {
    let env = TestRepo::new();
    let fixtures = TempDir::new().unwrap();
    let out_file = fixtures.path().join("out.txt");
    let err_file = fixtures.path().join("err.txt");
    fs::write(&out_file, "running 3 tests\ntest alpha ... FAILED\n").unwrap();
    fs::write(&err_file, "thread 'alpha' panicked at src/lib.rs:42\n").unwrap();

    let cmd = print_stdout_stderr_cmd(&out_file, &err_file, 101);
    write_toml_config(&env, &cmd, "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    let entry = last_journal_entry(&env, "run_test");
    let tail = entry["details"]["output_tail"]
        .as_str()
        .expect("failed test_cmd must record output_tail");
    assert!(tail.contains("stdout:\n"), "{tail}");
    assert!(tail.contains("test alpha ... FAILED"), "{tail}");
    assert!(tail.contains("\nstderr:\n"), "{tail}");
    assert!(
        tail.contains("thread 'alpha' panicked at src/lib.rs:42"),
        "{tail}"
    );
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn failed_test_stage_records_output_tail_and_passes_integrity_check() {
    let env = TestRepo::new();
    let fixtures = TempDir::new().unwrap();
    let err_file = fixtures.path().join("stage_err.txt");
    fs::write(&err_file, "error[E0308]: mismatched types\n").unwrap();

    let stage_cmd = print_file_cmd(&err_file, 1);
    let toml = format!(
        "test_cmd = \"exit 0\"\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\n\n[[test_stages]]\nname = \"lint\"\ncmd = {}\n",
        serde_json::to_string(&stage_cmd).unwrap(),
    );
    accepted::write_accepted_bytes(&env.repo, toml.as_bytes()).unwrap();
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    let entry = last_journal_entry(&env, "run_test");
    assert_eq!(entry["details"]["failed_stage"], json!("lint"));
    let tail = entry["details"]["output_tail"]
        .as_str()
        .expect("failed test stage must record output_tail");
    assert_eq!(tail, "error[E0308]: mismatched types");
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn failed_build_records_output_tail_and_passes_integrity_check() {
    let env = TestRepo::new();
    let fixtures = TempDir::new().unwrap();
    let out_file = fixtures.path().join("build_err.txt");
    fs::write(&out_file, "linking failed: undefined symbol foo\n").unwrap();

    let head = env.repo.head_sha().unwrap();
    let cmd = print_file_cmd(&out_file, 1);
    write_toml_config(&env, "exit 0", &cmd, "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    run_cmd(
        &RunArgs {
            target: RunTarget::Build,
            no_wait: false,
        },
        &env.ctx(),
    )
    .unwrap_err();

    let entry = last_journal_entry(&env, "build_bounce");
    let tail = entry["details"]["output_tail"]
        .as_str()
        .expect("failed build must record output_tail");
    assert_eq!(tail, "linking failed: undefined symbol foo");
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn failed_live_check_records_output_tail_in_journal_and_json_report() {
    let env = TestRepo::new();
    let fixtures = TempDir::new().unwrap();
    let out_file = fixtures.path().join("live_err.txt");
    fs::write(&out_file, "GET /health -> 503 Service Unavailable\n").unwrap();

    let head = env.repo.head_sha().unwrap();
    let cmd = print_file_cmd(&out_file, 1);
    write_toml_config(&env, "exit 0", "exit 0", &cmd);
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let report = run_cmd(&live_check_run(), &env.ctx()).unwrap();
    assert_eq!(
        report.data["output_tail"],
        json!("GET /health -> 503 Service Unavailable")
    );

    let entry = last_journal_entry(&env, "run_live_check");
    assert_eq!(
        entry["details"]["output_tail"],
        json!("GET /health -> 503 Service Unavailable")
    );
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn passed_runs_do_not_record_output_tail() {
    let env = TestRepo::new();
    let fixtures = TempDir::new().unwrap();
    let out_file = fixtures.path().join("ok.txt");
    fs::write(&out_file, "everything looks good\n").unwrap();

    let ok_cmd = print_file_cmd(&out_file, 0);
    write_toml_config(&env, &ok_cmd, &ok_cmd, &ok_cmd);

    // Passed test run.
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);
    run_test_report(&env, &wave);
    assert!(
        last_journal_entry(&env, "run_test")["details"]
            .get("output_tail")
            .is_none()
    );

    // Passed build run.
    let head = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, &ok_cmd));
    });
    run_cmd(
        &RunArgs {
            target: RunTarget::Build,
            no_wait: false,
        },
        &env.ctx(),
    )
    .unwrap();
    assert!(
        last_journal_entry(&env, "run_build")["details"]
            .get("output_tail")
            .is_none()
    );

    // Passed live check run.
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, &ok_cmd));
    });
    let report = run_cmd(&live_check_run(), &env.ctx()).unwrap();
    assert!(report.data.get("output_tail").is_none());
    assert!(
        last_journal_entry(&env, "run_live_check")["details"]
            .get("output_tail")
            .is_none()
    );
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn output_tail_cuts_long_output_at_front_by_lines_and_characters() {
    // More than 30 non-empty lines with blank lines mixed in.
    let mut many_lines = String::new();
    for i in 1..=45 {
        many_lines.push_str(&format!("line-{i:02}\n\n"));
    }
    let tail = output_tail(&many_lines, "").unwrap();
    let lines: Vec<&str> = tail.lines().collect();
    assert_eq!(lines.len(), 30);
    assert_eq!(lines.first(), Some(&"line-16"));
    assert_eq!(lines.last(), Some(&"line-45"));

    // More than 3000 characters: cut at the front, keeping the end.
    let long_line = format!("{}TAIL-END", "x".repeat(4000));
    let tail = output_tail(&long_line, "").unwrap();
    assert_eq!(tail.chars().count(), 3000);
    assert!(tail.ends_with("TAIL-END"));

    // Both stdout and stderr captured apart: keeps the end of each within both limits.
    let big_out = (1..=40)
        .map(|i| format!("out-{i:02}-{}", "a".repeat(200)))
        .collect::<Vec<_>>()
        .join("\n");
    let big_err = (1..=40)
        .map(|i| format!("err-{i:02}-{}", "b".repeat(200)))
        .collect::<Vec<_>>()
        .join("\n");
    let both = output_tail(&big_out, &big_err).unwrap();
    assert!(both.lines().count() <= 30, "{}", both.lines().count());
    assert!(both.chars().count() <= 3000, "{}", both.chars().count());
    assert!(both.contains("stdout:\n"), "{both}");
    assert!(both.contains("\nstderr:\n"), "{both}");
    assert!(both.contains("out-40-"), "{both}");
    assert!(both.contains("err-40-"), "{both}");
}

#[test]
fn output_tail_strips_ansi_colour_codes() {
    let env = TestRepo::new();
    let fixtures = TempDir::new().unwrap();
    let color_file = fixtures.path().join("color.txt");
    fs::write(
        &color_file,
        "\x1b[31merror\x1b[0m: \x1b[1;33massertion failed\x1b[0m\n\x1b[32m   \x1b[0m\n\x1b]8;;https://example.com\x1b\\details\x1b]8;;\x1b\\\n",
    )
    .unwrap();

    let cmd = print_file_cmd(&color_file, 1);
    write_toml_config(&env, &cmd, "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    let entry = last_journal_entry(&env, "run_test");
    let tail = entry["details"]["output_tail"]
        .as_str()
        .expect("failed run must record output_tail");
    assert_eq!(tail, "error: assertion failed\ndetails");
    assert!(!tail.contains('\x1b'));
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn output_tail_handles_non_utf8_bytes_and_passes_integrity_check() {
    let env = TestRepo::new();
    let fixtures = TempDir::new().unwrap();
    let raw_file = fixtures.path().join("non_utf8.bin");
    fs::write(&raw_file, b"before \xff\xfe after\n").unwrap();

    let cmd = print_file_cmd(&raw_file, 1);
    write_toml_config(&env, &cmd, "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    let entry = last_journal_entry(&env, "run_test");
    let tail = entry["details"]["output_tail"]
        .as_str()
        .expect("failed run with non-UTF-8 output must still record output_tail");
    assert!(tail.contains("before "), "{tail}");
    assert!(tail.contains(" after"), "{tail}");
    assert!(integrity::verify(&env.store).is_ok());
}

// ------------------------------------------------------------ CPU time and peak memory (T-294)

/// Asserts that `value` has both usage values on Windows, where a Job Object
/// measures the run, and neither of them elsewhere.
fn assert_usage(value: &serde_json::Value) {
    if cfg!(windows) {
        assert!(value["cpu_ms"].is_u64(), "{value}");
        assert!(
            value["peak_memory_bytes"].as_u64().is_some_and(|b| b > 0),
            "{value}"
        );
    } else {
        assert_no_usage(value);
    }
}

/// Asserts that `value` leaves both usage values out, not even as null.
fn assert_no_usage(value: &serde_json::Value) {
    assert!(value.get("cpu_ms").is_none(), "{value}");
    assert!(value.get("peak_memory_bytes").is_none(), "{value}");
}

fn usage(cpu_ms: Option<u64>, peak_memory_bytes: Option<u64>) -> RunUsage {
    RunUsage {
        cpu_ms,
        peak_memory_bytes,
    }
}

#[test]
fn usage_adds_cpu_times_and_keeps_the_largest_peak() {
    let total = usage(Some(100), Some(7)).and(usage(Some(20), Some(9)));
    assert_eq!(total, usage(Some(120), Some(9)));
    assert_eq!(total.and(usage(Some(1), None)), usage(Some(121), None));
    assert_eq!(total.and(RunUsage::UNKNOWN), RunUsage::UNKNOWN);
}

#[test]
fn run_test_records_its_usage_when_no_task_check_ran() {
    let env = TestRepo::new();
    env.write_accepted_config_with_stages("echo test", &[("quick", "echo stage")]);
    env.enter_test_with_cycle_task();

    let report =
        run_with_verifier(&run_test_args(), &env.ctx(), &FakeWave::passing(0, &[])).unwrap();

    assert_usage(&report.data);
    let details = last_run_details(&env);
    assert_usage(&details);
    assert_eq!(details.get("cpu_ms"), report.data.get("cpu_ms"));
    assert_eq!(
        details.get("peak_memory_bytes"),
        report.data.get("peak_memory_bytes")
    );
}

#[test]
fn run_test_leaves_the_usage_out_when_todo_ran_a_check() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(1, &["T-001"]);
    let report = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap();
    assert_no_usage(&report.data);
    assert_no_usage(&last_run_details(&env));

    // A retried check counts too, even when the wave itself ran none.
    let wave = FakeWave::passing(0, &[]).with_retry(VerifyWaveOutcome::Ran {
        checked: 1,
        passed: vec!["T-001".to_owned()],
        failed: Vec::new(),
        given_back: Vec::new(),
    });
    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap();
    assert_no_usage(&last_run_details(&env));

    // When todo fails, nobody knows which checks ran.
    let wave = FakeWave::new(|_| Err(PhaseError::command_failed("todo broke")));
    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();
    assert_no_usage(&last_run_details(&env));
}

#[test]
fn a_failed_run_test_and_a_failed_stage_record_their_usage() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 1", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);
    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();
    assert_usage(&last_run_details(&env));

    env.write_accepted_config_with_stages("exit 0", &[("quick", "exit 3")]);
    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();
    let details = last_run_details(&env);
    assert_eq!(details["failed_stage"], json!("quick"));
    assert_usage(&details);
}

#[test]
fn run_build_records_its_usage_when_it_passes_and_when_it_fails() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, "exit 0"));
    });
    let args = RunArgs {
        target: RunTarget::Build,
        no_wait: false,
    };
    let report = run_cmd(&args, &env.ctx()).unwrap();
    assert_usage(&report.data);
    assert_usage(&last_journal_entry(&env, "run_build")["details"]);

    env.write_accepted_config("exit 0", "exit 1", "exit 0");
    run_cmd(&args, &env.ctx()).unwrap_err();
    assert_usage(&last_journal_entry(&env, "build_bounce")["details"]);
}

#[test]
fn baseline_records_its_usage() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config(passing_steps_cmd(), "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::Code;
        s.start_sha = Some(head);
    });
    let args = BaselineArgs {
        action: None,
        no_wait: false,
    };
    let report = phase::cmd::baseline::run(&args, &env.ctx()).unwrap();
    assert_usage(&report.data);
    assert_usage(&last_journal_entry(&env, "baseline_record")["details"]);
}

#[test]
fn a_journal_without_usage_values_still_reads() {
    let env = TestRepo::new();
    let old = json!({ "sha": "abc", "exit_code": 0, "outcome": "pass", "duration_ms": 5 });
    let entry = JournalEntry::new("orchestrator", "run_test", old.clone());
    env.store
        .mutate_locked_with_journal(entry, |_| Ok(()))
        .unwrap();

    let journal = env.store.read_journal().unwrap();
    assert_eq!(journal.last().unwrap().details, old);
    phase::history::history(&journal, chrono::Utc::now());
    assert!(integrity::verify(&env.store).is_ok());
}

// ------------------------------------------------------------ shared runs and needs (T-297)

#[test]
fn last_run_needs_reads_duration_and_peak_memory_from_last_passed_run() {
    let env = TestRepo::new();
    assert_eq!(last_run_needs(&env.store, Target::Test), (None, None));
    assert_eq!(last_run_needs(&env.store, Target::Build), (None, None));
    assert_eq!(
        last_run_needs(&env.store, Target::TestChanged),
        (None, None)
    );
    assert_eq!(last_run_needs(&env.store, Target::LiveTest), (None, None));

    // Seed a passed test run with stages, checks and peak memory, followed by a
    // failed test run and a passed build run.
    for (action, details) in [
        (
            "run_test",
            json!({
                "outcome": "pass",
                "duration_ms": 2000,
                "checks_ms": 500,
                "stages": [{ "name": "fmt", "seconds": 1.5 }],
                "peak_memory_bytes": 512_000_000u64,
            }),
        ),
        (
            "run_test",
            json!({
                "outcome": "fail",
                "duration_ms": 100,
                "peak_memory_bytes": 50_000_000u64,
            }),
        ),
        (
            "run_build",
            json!({
                "outcome": "pass",
                "duration_ms": 9000,
                "peak_memory_bytes": 900_000_000u64,
            }),
        ),
        (
            "baseline_record",
            json!({
                "duration_ms": 3000,
                "peak_memory_bytes": 300_000_000u64,
            }),
        ),
    ] {
        let entry = JournalEntry::new("orchestrator", action, details);
        env.store
            .mutate_locked_with_journal(entry, |_| Ok(()))
            .unwrap();
    }

    assert_eq!(
        last_run_needs(&env.store, Target::Test),
        (Some(4000), Some(512_000_000))
    );
    assert_eq!(
        last_run_needs(&env.store, Target::Build),
        (Some(9000), Some(900_000_000))
    );
    assert_eq!(
        last_run_needs(&env.store, Target::Baseline),
        (Some(3000), Some(300_000_000))
    );

    // An older passed entry without peak_memory_bytes leaves expected_peak_bytes None.
    let older = JournalEntry::new(
        "orchestrator",
        "run_test",
        json!({ "outcome": "pass", "duration_ms": 1234 }),
    );
    env.store
        .mutate_locked_with_journal(older, |_| Ok(()))
        .unwrap();
    assert_eq!(last_run_needs(&env.store, Target::Test), (Some(1234), None));

    // A plain run counts for its own target, unless it failed.
    for (outcome, duration_ms) in [("pass", 700), ("fail", 5)] {
        let entry = JournalEntry::new(
            "orchestrator",
            "plain_run",
            json!({ "target": "test", "outcome": outcome, "duration_ms": duration_ms }),
        );
        env.store
            .mutate_locked_with_journal(entry, |_| Ok(()))
            .unwrap();
    }
    assert_eq!(last_run_needs(&env.store, Target::Test), (Some(700), None));
    assert_eq!(
        last_run_needs(&env.store, Target::Build),
        (Some(9000), Some(900_000_000))
    );
}

#[test]
fn wait_line_appends_wait_reason_when_present() {
    let now = chrono::Utc::now();
    let holder = Entry {
        pid: 1,
        repo_root: PathBuf::from("C:/repos/Zephium"),
        project: "Zephium".to_owned(),
        target: Target::Build,
        since: (now - chrono::Duration::seconds(120)).to_rfc3339(),
        expected_ms: None,
        alone: false,
        expected_peak_bytes: None,
    };
    let mut status = WaitStatus {
        lane: Target::Test.lane(),
        ahead: 1,
        holder: Some(holder),
        reason: None,
        waited_ms: 0,
    };
    assert_eq!(
        wait_line(&status, now),
        "Waiting for Zephium (build, running 2 min); 1 ahead of you."
    );
    for reason in [
        WaitReason::NoFreeSeat,
        WaitReason::Alone,
        WaitReason::SameRepository,
        WaitReason::LowMemory,
        WaitReason::Measuring,
        WaitReason::BusyCpu,
        WaitReason::Unknown,
    ] {
        status.reason = Some(reason);
        assert_eq!(
            wait_line(&status, now),
            format!(
                "Waiting for Zephium (build, running 2 min); 1 ahead of you. Waiting because {}.",
                reason.as_str()
            )
        );
    }
}

#[test]
fn running_beside_line_and_shared_failure_hint_format_neighbours() {
    assert_eq!(running_beside_line(&[]), None);
    assert_eq!(shared_failure_note(&[]), None);

    let one = vec![SharedWith {
        project: "Zephium".to_owned(),
        target: Target::Build,
    }];
    assert_eq!(
        running_beside_line(&one).as_deref(),
        Some("Running beside Zephium (build).")
    );
    assert_eq!(
        shared_failure_note(&one).as_deref(),
        Some(
            "Zephium (build) ran beside this test. If the failure looks like a timeout, repeat it with: phase run test --alone."
        )
    );

    // Duplicates are collapsed while preserving order of first appearance.
    let several = vec![
        SharedWith {
            project: "Zephium".to_owned(),
            target: Target::Build,
        },
        SharedWith {
            project: "MusicDownloader".to_owned(),
            target: Target::Test,
        },
        SharedWith {
            project: "Zephium".to_owned(),
            target: Target::Build,
        },
    ];
    assert_eq!(
        running_beside_line(&several).as_deref(),
        Some("Running beside Zephium (build), MusicDownloader (test).")
    );
    assert_eq!(
        shared_failure_note(&several).as_deref(),
        Some(
            "Zephium (build), MusicDownloader (test) ran beside this test. If the failure looks like a timeout, repeat it with: phase run test --alone."
        )
    );

    // Empty shared_with leaves an error untouched.
    let untouched = attach_shared_failure_hint(
        PhaseError::command_failed("failed")
            .with_hint("fix the tests")
            .with_fix("phase run test"),
        &[],
    );
    assert_eq!(untouched.hint(), Some("fix the tests"));
    assert_eq!(untouched.fixes(), ["phase run test"]);

    // Non-empty shared_with appends the note to hint and adds --alone to fixes.
    let shared = attach_shared_failure_hint(
        PhaseError::command_failed("failed")
            .with_hint("fix the tests")
            .with_fix("phase run test"),
        &one,
    );
    assert_eq!(
        shared.hint(),
        Some(
            "fix the tests. Zephium (build) ran beside this test. If the failure looks like a timeout, repeat it with: phase run test --alone."
        )
    );
    assert_eq!(shared.fixes(), ["phase run test", "phase run test --alone"]);
}

#[test]
fn unshared_run_test_and_run_build_record_empty_shared_with() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.enter_test_with_cycle_task();

    let test_report =
        run_with_verifier(&run_test_args(), &env.ctx(), &FakeWave::passing(0, &[])).unwrap();
    assert_eq!(test_report.data["shared_with"], json!([]));
    assert_eq!(last_run_details(&env)["shared_with"], json!([]));

    // Failed test run records empty shared_with and adds no --alone hint.
    env.write_accepted_config("exit 1", "exit 0", "exit 0");
    let test_err =
        run_with_verifier(&run_test_args(), &env.ctx(), &FakeWave::passing(0, &[])).unwrap_err();
    assert_eq!(last_run_details(&env)["shared_with"], json!([]));
    assert!(!test_err.hint().unwrap_or_default().contains("ran beside"));
    assert!(!test_err.fixes().iter().any(|f| f.contains("--alone")));

    // Stage failure records empty shared_with and adds no --alone hint.
    env.write_accepted_config_with_stages("exit 0", &[("lint", "exit 2")]);
    let stage_err =
        run_with_verifier(&run_test_args(), &env.ctx(), &FakeWave::passing(0, &[])).unwrap_err();
    assert_eq!(last_run_details(&env)["shared_with"], json!([]));
    assert!(!stage_err.hint().unwrap_or_default().contains("ran beside"));
    assert!(!stage_err.fixes().iter().any(|f| f.contains("--alone")));

    // Passed and failed builds record empty shared_with.
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, "exit 0"));
    });
    let build_args = RunArgs {
        target: RunTarget::Build,
        no_wait: false,
    };
    let build_report = run_cmd(&build_args, &env.ctx()).unwrap();
    assert_eq!(build_report.data["shared_with"], json!([]));
    assert_eq!(
        last_journal_entry(&env, "run_build")["details"]["shared_with"],
        json!([])
    );

    env.write_accepted_config("exit 0", "exit 1", "exit 0");
    run_cmd(&build_args, &env.ctx()).unwrap_err();
    assert_eq!(
        last_journal_entry(&env, "build_bounce")["details"]["shared_with"],
        json!([])
    );
}

// ------------------------------------------------ the picked tests (DEC-079)

/// A command that appends the file `name` of the repository's `.git` folder to
/// the selection file, as a `phase test-changed` in it would do.
fn mark_cmd(name: &str) -> String {
    if cfg!(windows) {
        format!("type .git\\{name} >> \"%PHASE_TEST_SELECTION_PATH%\"")
    } else {
        format!("cat .git/{name} >> \"$PHASE_TEST_SELECTION_PATH\"")
    }
}

/// The line of a traced `phase test-changed` in `root` that found `units` units
/// of `stack` and picked `picked`.
fn mark_line(root: &Path, stack: &str, units: usize, picked: &[&str]) -> String {
    let line = json!({
        "root": root_key(root),
        "all": false,
        "audit": false,
        "traced": true,
        "stacks": { stack: {
            "units": units,
            "picked": picked.len(),
            "skipped": units - picked.len(),
            "picked_ids": picked,
        }},
    });
    format!("{line}\n")
}

impl TestRepo {
    fn write_marks(&self, name: &str, lines: &[String]) {
        fs::write(self.repo.root().join(".git").join(name), lines.concat()).unwrap();
    }

    fn accept_test_cmd(&self, test_cmd: &str, rest: &str) {
        let toml = format!("test_cmd = {test_cmd:?}\nlive_check_cmd = \"exit 0\"\n{rest}");
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }

    /// No file of a finished run stays behind.
    fn assert_no_selection_file(&self) {
        let run_dir = self.store.phase_dir().join("run");
        let left: Vec<_> = fs::read_dir(run_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("test-selection"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }
}

#[test]
fn two_calls_for_two_stacks_are_joined_and_other_lines_do_not_count() {
    let env = TestRepo::new();
    let other = TempDir::new().unwrap();
    let root = env.repo.root();
    env.write_marks("first", &[mark_line(root, "rust", 100, &["r1", "r2"])]);
    env.write_marks(
        "second",
        &[
            mark_line(other.path(), "dart", 50, &["d1"]),
            "{\"root\": broken\n".to_owned(),
            mark_line(root, "python", 61, &["p1"]),
        ],
    );
    let separator = if cfg!(windows) { "& " } else { "; " };
    let cmd = [mark_cmd("first"), mark_cmd("second")].join(separator);
    env.accept_test_cmd(&cmd, "");
    env.enter_test_with_cycle_task();

    let report = run_test_report(&env, &FakeWave::passing(0, &[]));

    let expected = json!({
        "all": false,
        "audit": false,
        "traced": true,
        "stacks": {
            "python": { "units": 61, "picked": 1, "skipped": 60 },
            "rust": { "units": 100, "picked": 2, "skipped": 98 },
        },
    });
    assert_eq!(report.data["selection"], expected);
    assert_eq!(last_run_details(&env)["selection"], expected);
    let record = env.store.read_unlocked().unwrap().runs.test.unwrap();
    assert_eq!(json!(record.selection), expected);
    assert!(
        report
            .human
            .lines()
            .any(|line| line == "tests: 3 of 161 picked, 158 skipped"),
        "{}",
        report.human
    );
    integrity::verify(&env.store).unwrap();
    env.assert_no_selection_file();
}

#[test]
fn a_run_without_test_changed_has_no_selection() {
    let env = TestRepo::new();
    env.accept_test_cmd("exit 0", "");
    env.enter_test_with_cycle_task();

    let report = run_test_report(&env, &FakeWave::passing(0, &[]));

    assert!(report.data.get("selection").is_none(), "{}", report.data);
    assert!(!report.human.contains("tests: "), "{}", report.human);
    assert!(last_run_details(&env).get("selection").is_none());
    let raw = fs::read_to_string(env.store.state_path()).unwrap();
    assert!(!raw.contains("selection"), "{raw}");
    env.assert_no_selection_file();
}

#[test]
fn the_second_run_adds_to_the_selection_without_counting_a_unit_twice() {
    let env = TestRepo::new();
    let root = env.repo.root();
    env.write_marks("first", &[mark_line(root, "rust", 10, &["r1", "r2"])]);
    env.write_marks("again", &[mark_line(root, "rust", 10, &["r2", "r3"])]);
    let (first, again) = (mark_cmd("first"), mark_cmd("again"));
    let cmd = if cfg!(windows) {
        format!(
            "if defined PHASE_RETRY_ALONE ({again}& echo PHASE-STEP r2 ok 1) else ({first}& echo PHASE-STEP r2 failed 1& exit 1)"
        )
    } else {
        format!(
            "if [ -n \"$PHASE_RETRY_ALONE\" ]; then {again}; echo PHASE-STEP r2 ok 1; else {first}; echo PHASE-STEP r2 failed 1; exit 1; fi"
        )
    };
    env.accept_test_cmd(&cmd, "retry_failed_alone = true\n");
    env.enter_test_with_cycle_task();

    let report = run_test_report(&env, &FakeWave::passing(0, &[]));

    assert_eq!(report.data["passed_only_alone"], json!(["r2"]));
    assert_eq!(
        report.data["selection"]["stacks"],
        json!({ "rust": { "units": 10, "picked": 3, "skipped": 7 } })
    );
}

#[test]
fn a_failed_run_and_a_failed_stage_keep_the_selection() {
    let env = TestRepo::new();
    env.write_marks(
        "first",
        &[mark_line(env.repo.root(), "js", 4, &["j1", "j2"])],
    );
    env.enter_test_with_cycle_task();
    let failing = format!("{}&& exit 3", mark_cmd("first"));
    let stage = format!("[[test_stages]]\nname = \"quick\"\ncmd = {failing:?}\n");
    for (test_cmd, rest) in [(failing.as_str(), ""), ("exit 0", stage.as_str())] {
        env.accept_test_cmd(test_cmd, rest);
        run_with_verifier(&run_test_args(), &env.ctx(), &FakeWave::passing(0, &[])).unwrap_err();
        let counts = json!({ "js": { "units": 4, "picked": 2, "skipped": 2 } });
        assert_eq!(last_run_details(&env)["selection"]["stacks"], counts);
        let record = env.store.read_unlocked().unwrap().runs.test.unwrap();
        assert_eq!(json!(record.selection.unwrap().stacks), counts);
        env.assert_no_selection_file();
    }
}

#[test]
fn a_run_without_a_selection_names_the_failed_task_checks_too() {
    let env = TestRepo::new();
    env.commit_file("package.json", "{\"name\":\"demo\"}\n", "a JS project");
    env.commit_file("a.test.js", "export {};\n", "a test");
    // The script names `phase test-changed`, but the call never runs.
    let (script, text, cmd) = if cfg!(windows) {
        (
            "check.cmd",
            "@if defined PHASE_TEST_NEVER phase test-changed\r\n@exit /b 0\r\n",
            ".\\check.cmd",
        )
    } else {
        (
            "check.sh",
            "if [ -n \"$PHASE_TEST_NEVER\" ]; then phase test-changed; fi\nexit 0\n",
            "sh ./check.sh",
        )
    };
    env.commit_file(script, text, "a check script");
    env.accept_test_cmd(cmd, "");
    env.enter_test_with_cycle_task();
    env.set_state(|s| s.test_rule = Some(TestRule::default()));

    let err =
        run_with_verifier(&run_test_args(), &env.ctx(), &two_failing_checks_wave()).unwrap_err();

    let message = err.to_string();
    assert!(
        message.starts_with("deferred task checks failed: "),
        "{message}"
    );
    assert!(
        message.contains("the tests passed, but `phase test-changed` did not run for js"),
        "{message}"
    );
    assert!(message.ends_with("TEST remains open"), "{message}");
    let fixes = err.fixes();
    assert!(fixes.iter().any(|fix| fix.starts_with("todo show ")));
    assert!(fixes.iter().any(|fix| fix == TEST_CMD_LINE), "{fixes:?}");
    let reruns = fixes.iter().filter(|fix| *fix == "phase run test").count();
    assert_eq!(reruns, 1, "{fixes:?}");
    let state = env.store.read_unlocked().unwrap();
    assert!(state.test_stamp.is_none());
    assert_eq!(state.runs.test.unwrap().outcome, StampOutcome::Fail);
}

// ----------------------------------------- phase run test --all (T-336, DEC-079)

fn run_test_all_args(alone: bool) -> RunArgs {
    RunArgs {
        target: RunTarget::Test(RunTestArgs { alone, all: true }),
        no_wait: false,
    }
}

fn whole_mark_line(root: &Path, stack: &str, flag: &str, units: usize, picked: &[&str]) -> String {
    let line = json!({
        "root": root_key(root),
        "all": flag == "--all",
        "audit": flag == "--audit",
        "traced": true,
        "stacks": { stack: {
            "units": units,
            "picked": picked.len(),
            "skipped": units - picked.len(),
            "picked_ids": picked,
        }},
    });
    format!("{line}\n")
}

/// Commits a check script that visibly mentions `phase test-changed` (on an
/// unused branch), records `PHASE_TEST_ALL` to `.git/saw_all`, and forwards
/// `.git/marks` to `PHASE_TEST_SELECTION_PATH`. Returns the command to put in
/// `test_cmd`.
fn commit_mark_script(env: &TestRepo) -> &'static str {
    let (script, text, cmd) = if cfg!(windows) {
        (
            "check.cmd",
            "@echo off\r\nif defined PHASE_TEST_NEVER phase test-changed\r\necho [%PHASE_TEST_ALL%]> .git\\saw_all\r\nif exist .git\\marks type .git\\marks >> \"%PHASE_TEST_SELECTION_PATH%\"\r\nexit /b 0\r\n",
            ".\\check.cmd",
        )
    } else {
        (
            "check.sh",
            "if [ -n \"$PHASE_TEST_NEVER\" ]; then phase test-changed; fi\nprintf '[%s]\n' \"$PHASE_TEST_ALL\" > .git/saw_all\nif [ -f .git/marks ]; then cat .git/marks >> \"$PHASE_TEST_SELECTION_PATH\"; fi\nexit 0\n",
            "sh ./check.sh",
        )
    };
    env.commit_file(script, text, "mark script");
    cmd
}

#[test]
fn run_test_all_by_owner_is_exempt_from_whole_check_and_stamps_head() {
    let env = TestRepo::new();
    env.commit_file("web/package.json", "{\"name\":\"demo\"}\n", "js project");
    env.commit_file("web/a.test.js", "export {};\n", "js test");
    env.commit_file(
        "api/pyproject.toml",
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        "python project",
    );
    env.commit_file(
        "api/tests/test_a.py",
        "def test_a():\n    assert True\n",
        "python test",
    );
    let cmd = commit_mark_script(&env);
    env.accept_test_cmd(cmd, "");
    env.enter_test_with_cycle_task();
    env.set_state(|s| s.test_rule = Some(TestRule::default()));

    let root = env.repo.root();
    env.write_marks(
        "marks",
        &[
            whole_mark_line(root, "js", "--all", 2, &["j1", "j2"]),
            whole_mark_line(root, "python", "--all", 3, &["p1", "p2", "p3"]),
        ],
    );

    // Owner's `phase run test --all --alone` passes, sets PHASE_TEST_ALL=1,
    // records `all: true` in report and journal (actor "owner"), and stamps HEAD.
    let report = run_as_owner_with_verifier(
        &run_test_all_args(true),
        &env.ctx(),
        &FakeWave::passing(0, &[]),
    )
    .unwrap();

    assert_eq!(report.data["all"], true);
    assert_eq!(report.data["selection"]["all"], true);
    assert!(
        report
            .human
            .contains("tests: 5 of 5 picked, 0 skipped (all tests)"),
        "{}",
        report.human
    );
    let saw_all = fs::read_to_string(root.join(".git/saw_all")).unwrap();
    assert_eq!(saw_all.trim(), "[1]");

    let entry = last_journal_entry(&env, "run_test");
    assert_eq!(entry["agent"], "owner");
    assert_eq!(entry["details"]["all"], true);
    assert_eq!(entry["details"]["selection"]["all"], true);

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.test_stamp.expect("owner --all run must stamp HEAD");
    assert_eq!(stamp.outcome, StampOutcome::Pass);
    assert_eq!(stamp.sha, env.repo.head_sha().unwrap());
    assert!(state.runs.test.unwrap().selection.unwrap().all);
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn test_cmd_with_all_or_audit_still_gets_no_stamp_even_with_run_test_all() {
    for flag in ["--all", "--audit"] {
        // Direct `test_cmd = "phase test-changed --all|--audit"` is refused
        // before running, even when the owner asks for `--all`.
        let env = TestRepo::new();
        env.commit_file("package.json", "{\"name\":\"demo\"}\n", "js project");
        env.commit_file("a.test.js", "export {};\n", "js test");
        let whole_cmd = format!("phase test-changed {flag}");
        env.accept_test_cmd(&whole_cmd, "");
        env.enter_test_with_cycle_task();
        env.set_state(|s| s.test_rule = Some(TestRule::default()));

        let err = run_as_owner_with_verifier(
            &run_test_all_args(false),
            &env.ctx(),
            &FakeWave::passing(0, &[]),
        )
        .unwrap_err();
        assert_eq!(err.code(), "gate_refused");
        assert!(err.to_string().contains(&whole_cmd), "{err}");
        assert!(env.store.read_unlocked().unwrap().test_stamp.is_none());

        // A script that runs `--all` or `--audit` during a normal `phase run test`
        // (without `--all`) still gets no stamp.
        let env = TestRepo::new();
        env.commit_file("package.json", "{\"name\":\"demo\"}\n", "js project");
        env.commit_file("a.test.js", "export {};\n", "js test");
        let cmd = commit_mark_script(&env);
        env.accept_test_cmd(cmd, "");
        env.enter_test_with_cycle_task();
        env.set_state(|s| s.test_rule = Some(TestRule::default()));
        env.write_marks(
            "marks",
            &[whole_mark_line(env.repo.root(), "js", flag, 1, &["j1"])],
        );

        let err = run_with_verifier(&run_test_args(), &env.ctx(), &FakeWave::passing(0, &[]))
            .unwrap_err();
        assert!(
            err.to_string().contains(
                "every test of js ran, because `phase test-changed` ran only with --all or --audit"
            ),
            "{flag}: {err}"
        );
        assert!(env.store.read_unlocked().unwrap().test_stamp.is_none());
    }

    // Even under `phase run test --all`, a script that ran only `--audit`
    // (never `--all`) still gets no stamp.
    let env = TestRepo::new();
    env.commit_file("package.json", "{\"name\":\"demo\"}\n", "js project");
    env.commit_file("a.test.js", "export {};\n", "js test");
    let cmd = commit_mark_script(&env);
    env.accept_test_cmd(cmd, "");
    env.enter_test_with_cycle_task();
    env.set_state(|s| s.test_rule = Some(TestRule::default()));
    env.write_marks(
        "marks",
        &[whole_mark_line(
            env.repo.root(),
            "js",
            "--audit",
            1,
            &["j1"],
        )],
    );

    let err = run_as_owner_with_verifier(
        &run_test_all_args(false),
        &env.ctx(),
        &FakeWave::passing(0, &[]),
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("ran only with --all or --audit"),
        "{err}"
    );
    assert!(env.store.read_unlocked().unwrap().test_stamp.is_none());
}

#[test]
fn run_test_all_still_reports_a_missing_stack_and_writes_no_stamp() {
    let env = TestRepo::new();
    env.commit_file("web/package.json", "{\"name\":\"demo\"}\n", "js project");
    env.commit_file("web/a.test.js", "export {};\n", "js test");
    env.commit_file(
        "api/pyproject.toml",
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        "python project",
    );
    env.commit_file(
        "api/tests/test_a.py",
        "def test_a():\n    assert True\n",
        "python test",
    );
    let cmd = commit_mark_script(&env);
    env.accept_test_cmd(cmd, "");
    env.enter_test_with_cycle_task();
    env.set_state(|s| s.test_rule = Some(TestRule::default()));

    // Only `js` ran with `--all`; `python` did not run at all.
    env.write_marks(
        "marks",
        &[whole_mark_line(env.repo.root(), "js", "--all", 1, &["j1"])],
    );

    let err = run_as_owner_with_verifier(
        &run_test_all_args(false),
        &env.ctx(),
        &FakeWave::passing(0, &[]),
    )
    .unwrap_err();
    assert_eq!(err.code(), "command_failed");
    assert!(
        err.to_string()
            .contains("`phase test-changed` did not run for python"),
        "{err}"
    );
    assert!(
        !err.to_string().contains("every test of js ran"),
        "js ran with --all and must be exempt: {err}"
    );
    let state = env.store.read_unlocked().unwrap();
    assert!(state.test_stamp.is_none());
    let entry = last_journal_entry(&env, "run_test");
    assert_eq!(entry["agent"], "owner");
    assert_eq!(entry["details"]["all"], true);
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_test_all_records_all_without_selection_and_on_stage_failure() {
    let env = TestRepo::new();
    env.accept_test_cmd("exit 0", "");
    env.enter_test_with_cycle_task();

    let report = run_as_owner_with_verifier(
        &run_test_all_args(false),
        &env.ctx(),
        &FakeWave::passing(0, &[]),
    )
    .unwrap();
    assert_eq!(report.data["all"], true);
    assert!(
        report.human.contains("All tests ran (--all)."),
        "{}",
        report.human
    );
    let entry = last_journal_entry(&env, "run_test");
    assert_eq!(entry["agent"], "owner");
    assert_eq!(entry["details"]["all"], true);

    // A failing stage during `--all` still records `all: true` under actor "owner".
    env.write_accepted_config_with_stages("exit 0", &[("lint", "exit 2")]);
    run_as_owner_with_verifier(
        &run_test_all_args(false),
        &env.ctx(),
        &FakeWave::passing(0, &[]),
    )
    .unwrap_err();
    let stage_entry = last_journal_entry(&env, "run_test");
    assert_eq!(stage_entry["agent"], "owner");
    assert_eq!(stage_entry["details"]["all"], true);
    assert_eq!(stage_entry["details"]["failed_stage"], "lint");
}
