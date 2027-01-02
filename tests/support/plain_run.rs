//! Shared helpers of the `plain_run_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use phase::accepted;
use phase::cli::{RunArgs, RunTarget, RunTestArgs};
use phase::cmd::run::{WaveVerifier, run_with_verifier};
use phase::cmd::{Ctx, Report};
use phase::error::PhaseError;
use phase::gates::TodoInspector;
use phase::git::Repo;
use phase::integrity;
use phase::state::{
    CycleOutcome, CycleState, JournalEntry, PhaseKind, RunRecord, Stamp, StampOutcome, StateStore,
};
use phase::todo_cli::{PendingCheck, TaskInfo, VerifyWaveOutcome};
use serde_json::json;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

pub const TEST: RunTarget = RunTarget::Test(RunTestArgs {
    alone: false,
    all: false,
    reason: None,
});

/// A todo without tasks. Its task checks must never run in a plain run.
pub struct NoChecks;

impl WaveVerifier for NoChecks {
    fn verify_wave(
        &self,
        _agent: &str,
        _only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        panic!("a plain run must not run the task checks");
    }

    fn retry_given_back(
        &self,
        _agent: &str,
        _only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        panic!("a plain run must not retry task checks");
    }

    fn pending_checks(&self) -> Result<Vec<PendingCheck>, PhaseError> {
        panic!("a plain run must not read the task checks");
    }
}

impl TodoInspector for NoChecks {
    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        Err(PhaseError::gate_refused(format!("no task {id}")))
    }

    fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        Ok(Vec::new())
    }

    fn max_task_id(&self) -> Result<u32, PhaseError> {
        Ok(0)
    }

    fn pending_deferred_checks(&self) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }
}

pub struct Env {
    pub _tmp: TempDir,
    pub repo: Repo,
    pub store: StateStore,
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

/// A `phase.toml` in which every target runs `cmd`.
pub fn config(cmd: &str) -> String {
    format!("test_cmd = {cmd:?}\nbuild_cmd = {cmd:?}\nlive_check_cmd = {cmd:?}\n")
}

impl Env {
    /// A finished cycle in `phase` whose live check had failed, with `toml` as
    /// both the working and the accepted configuration.
    pub fn new(phase: PhaseKind, toml: &str) -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        new_repo(
            root,
            &[
                ("user.name", "Test User"),
                ("user.email", "test@example.com"),
            ],
        );
        fs::write(root.join("phase.toml"), toml).unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "initial commit"]);
        let repo = Repo::discover(root).unwrap();
        accepted::write_accepted_bytes(&repo, toml.as_bytes()).unwrap();
        let store = StateStore::from_repo(&repo);
        let env = Self {
            _tmp: tmp,
            repo,
            store,
        };
        let sha = env.head();
        let stamp = |outcome| Stamp {
            sha: "a".repeat(40),
            at: "2026-12-26T08:00:00Z".to_owned(),
            command: "old".to_owned(),
            exit_code: 0,
            outcome,
        };
        env.set_state(|state| {
            state.phase = phase;
            state.cycle_id = Some("cycle-1".to_owned());
            state.start_sha = Some(sha.clone());
            state.open_at_start = vec!["T-001".to_owned()];
            state.test_stamp = Some(stamp(StampOutcome::Pass));
            state.live_stamp = Some(stamp(StampOutcome::Fail));
            state.runs.record_test(RunRecord {
                sha,
                at: "2026-12-26T08:00:00Z".to_owned(),
                duration_ms: 10,
                exit_code: 0,
                outcome: StampOutcome::Pass,
                steps: Vec::new(),
                selection: None,
            });
            state.outcome = Some(CycleOutcome::BugsFiled);
        });
        env
    }

    pub fn head(&self) -> String {
        self.repo.head_sha().unwrap()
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

    pub fn state(&self) -> CycleState {
        self.store.read_unlocked().unwrap()
    }

    pub fn run(&self, target: RunTarget) -> Result<Report, PhaseError> {
        let ctx = Ctx {
            json: true,
            dir: self.repo.root().to_path_buf(),
            quiet: true,
        };
        let args = RunArgs {
            target,
            no_wait: false,
            priority: None,
        };
        run_with_verifier(&args, &ctx, &NoChecks)
    }

    pub fn last_entry(&self) -> JournalEntry {
        self.store.read_journal().unwrap().pop().unwrap()
    }

    /// The last run of the target `name` in `after_cycle`.
    pub fn after(&self, name: &str) -> Option<RunRecord> {
        let after = self.state().after_cycle;
        match name {
            "test" => after.test,
            "build" => after.build,
            _ => after.live_check,
        }
    }

    /// Everything but `after_cycle` is as in `before`, and the chain is intact.
    pub fn assert_only_after_cycle_changed(&self, before: &CycleState) {
        let now = self.state();
        let expected = CycleState {
            after_cycle: now.after_cycle.clone(),
            journal_head: now.journal_head.clone(),
            ..before.clone()
        };
        assert_eq!(now, expected);
        integrity::verify(&self.store).unwrap();
    }
}

/// Adds a JS project with one test file.
pub fn add_js_test(env: &Env) {
    let root = env.repo.root();
    fs::write(root.join("package.json"), "{\"name\":\"demo\"}\n").unwrap();
    fs::write(root.join("a.test.js"), "export {};\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "a test"]);
}
