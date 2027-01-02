//! Shared helpers of the `retry_alone_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use phase::accepted;
use phase::cli::{RunArgs, RunTarget, RunTestArgs};
use phase::cmd::run::{WaveVerifier, run_with_verifier};
use phase::cmd::{Ctx, Report};
use phase::error::{EXIT_REFUSED, PhaseError};
use phase::git::Repo;
use phase::integrity;
use phase::state::{Baseline, CycleState, JournalEntry, PhaseKind, StampOutcome, StateStore};
use phase::todo_cli::{PendingCheck, VerifyFailure, VerifyWaveOutcome};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

#[path = "retry_alone_helpers.rs"]
mod helpers;

/// The variables that must be the same in both runs.
pub const SAME_VARS: [&str; 6] = [
    "PHASE_CHANGED_SINCE",
    "PHASE_CHANGED_FILES",
    "PHASE_CHANGED_FILES_PATH",
    "PHASE_CHANGED_SINCE_LAST_RUN",
    "PHASE_CHANGED_SINCE_LAST_RUN_PATH",
    "PHASE_COVERED_CHECKS_PATH",
];

/// The folder with the plans, seen from the root of the test repository.
pub const PLANS: &str = ".git/retry-test";

pub const RETRY_ON: &str = "retry_failed_alone = true\n";

/// A run in which two of three steps fail.
pub const TWO_FAIL: &str =
    "PHASE-STEP lint ok 0.1\nPHASE-STEP unit failed 0.2\nPHASE-STEP e2e failed 0.3\nexit 1";

/// A run in which both of them pass.
pub const BOTH_PASS: &str = "PHASE-STEP unit ok 0.2\nPHASE-STEP e2e ok 0.3";

pub fn calls_in(plans: &Path) -> usize {
    (1..)
        .take_while(|call| plans.join(format!("{call}.json")).exists())
        .count()
}

pub fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

/// A todo with a pending check for every task in `tasks`.
#[derive(Default)]
pub struct Checks {
    pub tasks: Vec<&'static str>,
    /// Makes every check fail.
    pub fail: bool,
    /// The tasks whose checks ran.
    pub ran: RefCell<Vec<String>>,
    /// The tasks that were marked as verified without a run.
    pub marked: RefCell<Vec<String>>,
}

impl WaveVerifier for Checks {
    fn verify_wave(
        &self,
        _agent: &str,
        only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        let ids = only.unwrap_or_default().to_vec();
        self.ran.borrow_mut().extend(ids.clone());
        let failed: Vec<VerifyFailure> = ids
            .iter()
            .filter(|_| self.fail)
            .map(|id| VerifyFailure {
                task: id.clone(),
                exit_code: Some(1),
                last_line: "the check failed".to_owned(),
                timed_out: false,
                log: None,
            })
            .collect();
        Ok(VerifyWaveOutcome::Ran {
            checked: ids.len(),
            passed: if self.fail { Vec::new() } else { ids },
            failed,
            given_back: Vec::new(),
        })
    }

    fn retry_given_back(
        &self,
        _agent: &str,
        _only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        Ok(VerifyWaveOutcome::Off)
    }

    fn pending_checks(&self) -> Result<Vec<PendingCheck>, PhaseError> {
        let check = |id: &&str| PendingCheck {
            task: (*id).to_owned(),
            verify: "check".to_owned(),
        };
        Ok(self.tasks.iter().map(check).collect())
    }

    fn mark_verified(
        &self,
        _agent: &str,
        ids: &[String],
        _note: &str,
    ) -> Result<Vec<String>, PhaseError> {
        self.marked.borrow_mut().extend(ids.to_vec());
        Ok(ids.to_vec())
    }
}

pub struct Env {
    pub tmp: TempDir,
    pub repo: Repo,
    pub store: StateStore,
}

impl Env {
    /// A cycle in TEST. `keys` go into phase.toml, and call N of `test_cmd`
    /// follows the Nth of `plans`.
    pub fn new(keys: &str, plans: &[&str]) -> Self {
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
        fs::write(root.join("TODO.md"), "# Tasks\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "initial commit"]);

        fs::create_dir(root.join(PLANS)).unwrap();
        for (index, plan) in plans.iter().enumerate() {
            fs::write(root.join(PLANS).join(format!("{}.txt", index + 1)), plan).unwrap();
        }
        let repo = Repo::discover(root).unwrap();
        let exe = std::env::current_exe().unwrap();
        let cmd = format!(
            "\"{}\" --exact {} --ignored --nocapture",
            exe.to_str().unwrap(),
            helpers::helper_name("helper_process")
        );
        let toml = format!(
            "{keys}test_cmd = {cmd:?}\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\n"
        );
        accepted::write_accepted_bytes(&repo, toml.as_bytes()).unwrap();
        let store = StateStore::from_repo(&repo);
        let env = Self { tmp, repo, store };
        env.set_state(|state| {
            state.phase = PhaseKind::Test;
            state.cycle_id = Some("cycle-1".to_owned());
        });
        env
    }

    pub fn write(&self, file: &str, text: &str) {
        fs::write(self.tmp.path().join(file), text).unwrap();
    }

    pub fn set_state(&self, mutate: impl FnOnce(&mut CycleState)) {
        let entry = JournalEntry::new("test", "setup", json!({}));
        self.store
            .mutate_locked_with_journal(entry, |state| {
                mutate(state);
                Ok(())
            })
            .unwrap();
    }

    pub fn set_baseline(&self, failed_steps: &[&str], is_accepted: bool) {
        let at = "2026-12-26T08:00:00Z".to_owned();
        let sha = self.repo.head_sha().unwrap();
        self.set_state(|state| {
            state.baseline = Some(Baseline {
                sha,
                at: at.clone(),
                failed_steps: failed_steps.iter().map(|s| (*s).to_owned()).collect(),
                step_count: 3,
                duration_ms: 10,
                accepted_at: is_accepted.then_some(at),
            });
        });
    }

    pub fn run_with(&self, checks: &Checks) -> Result<Report, PhaseError> {
        let args = RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority: None,
        };
        let ctx = Ctx {
            json: true,
            dir: self.repo.root().to_path_buf(),
            quiet: true,
        };
        run_with_verifier(&args, &ctx, checks)
    }

    pub fn run(&self) -> Result<Report, PhaseError> {
        self.run_with(&Checks::default())
    }

    /// Runs, expects a failure without a stamp and returns its message.
    pub fn fail(&self) -> String {
        let err = self.run().unwrap_err();
        assert_eq!(err.exit_code(), EXIT_REFUSED, "{err}");
        let state = self.state();
        assert!(state.test_stamp.is_none(), "{err}");
        assert_eq!(state.runs.test.unwrap().outcome, StampOutcome::Fail);
        integrity::verify(&self.store).unwrap();
        err.to_string()
    }

    pub fn state(&self) -> CycleState {
        self.store.read_unlocked().unwrap()
    }

    pub fn details(&self) -> Value {
        let journal = self.store.read_journal().unwrap();
        let entry = journal.last().unwrap();
        assert_eq!(entry.action, "run_test");
        entry.details.clone()
    }

    /// How often `test_cmd` ran.
    pub fn calls(&self) -> usize {
        calls_in(&self.tmp.path().join(PLANS))
    }

    /// The variables that call number `call` got.
    pub fn seen(&self, call: usize) -> Value {
        let file = self.tmp.path().join(PLANS).join(format!("{call}.json"));
        serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap()
    }
}
