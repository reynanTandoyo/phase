//! Shared helpers of the `lifecycle_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
pub use new_repo::new_repo;

use phase::accepted;
use phase::cli::{AdvanceArgs, StartArgs};
use phase::cmd::lifecycle::{Lifecycle, run_in_with_dossier};
use phase::cmd::{Report, status};
use phase::error::PhaseError;
use phase::gates::{CustomCommands, DossierInspector, TodoInspector};
use phase::git::Repo;
use phase::output;
use phase::state::{
    Baseline, CycleState, DispatchRecord, JournalEntry, RunRecord, Stamp, StampOutcome, StateStore,
};
use phase::steps::{StepResult, StepStatus};
use phase::todo_cli::TaskInfo;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// Only Claude workers, so the gates need no Antigravity hook (DEC-067).
pub const PHASE_TOML: &str = r#"live_check_cmd = "echo ok"
agents.levels.1 = [{ runner = "claude", model = "claude-test" }]
agents.levels.2 = [{ runner = "claude", model = "claude-test" }]
agents.levels.3 = [{ runner = "claude", model = "claude-test" }]
"#;

pub const CLAUDE_HOOK: &str = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"phase guard"}]}]}}"#;

/// A git checkout on `main` with a committed phase.toml and the Claude guard hook.
pub struct Fixture {
    pub _tmp: TempDir,
    pub root: PathBuf,
}

impl Fixture {
    pub fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        new_repo(&root, &[]);
        write_file(&root, "phase.toml", PHASE_TOML);
        write_file(&root, ".claude/settings.json", CLAUDE_HOOK);
        write_file(&root, "TODO.md", "# tasks\n");
        write_file(&root, "src/lib.rs", "pub fn a() {}\n");
        commit_all(&root, "initial");
        Self { _tmp: tmp, root }
    }

    pub fn repo(&self) -> Repo {
        Repo::discover(&self.root).unwrap()
    }

    pub fn store(&self) -> StateStore {
        StateStore::from_repo(&self.repo())
    }

    pub fn state(&self) -> CycleState {
        self.store().read_unlocked().unwrap()
    }

    pub fn journal(&self) -> Vec<JournalEntry> {
        self.store().read_journal().unwrap()
    }

    /// Changes the state through the journaled path so integrity still verifies.
    pub fn edit_state(&self, edit: impl FnOnce(&mut CycleState)) {
        self.store()
            .mutate_locked_with_journal(JournalEntry::new("test", "edit", json!({})), |state| {
                edit(state);
                Ok(())
            })
            .unwrap();
    }

    pub fn head(&self) -> String {
        git(&self.root, &["rev-parse", "HEAD"])
    }

    pub fn write(&self, relative: &str, content: &str) {
        write_file(&self.root, relative, content);
    }

    pub fn commit(&self, message: &str) -> String {
        commit_all(&self.root, message)
    }
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Phase Test",
            "-c",
            "user.email=phase@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

pub fn write_file(dir: &Path, relative: &str, content: &str) {
    let path = dir.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

pub fn commit_all(dir: &Path, message: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
    git(dir, &["rev-parse", "HEAD"])
}

/// A todo tracker whose tasks a test can change mid-cycle.
#[derive(Default)]
pub struct FakeTodo {
    pub tasks: RefCell<BTreeMap<String, TaskInfo>>,
    pub max_id: Cell<u32>,
    /// The IDs `pending_deferred_checks` returns.
    pub pending: Vec<String>,
}

impl FakeTodo {
    pub fn with(tasks: &[TaskInfo]) -> Self {
        let todo = Self::default();
        for task in tasks {
            todo.tasks
                .borrow_mut()
                .insert(task.id.to_ascii_uppercase(), task.clone());
        }
        todo
    }

    pub fn finish(&self, id: &str, done_by: &str) {
        let mut tasks = self.tasks.borrow_mut();
        let task = tasks.get_mut(&id.to_ascii_uppercase()).unwrap();
        task.status = "done".to_string();
        task.done_by = Some(done_by.to_string());
    }
}

impl TodoInspector for FakeTodo {
    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        self.tasks
            .borrow()
            .get(&id.to_ascii_uppercase())
            .cloned()
            .ok_or_else(|| PhaseError::gate_refused(format!("task {id} not found in todo")))
    }

    fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        Ok(self
            .tasks
            .borrow()
            .values()
            .filter(|task| matches!(task.status.as_str(), "open" | "claimed" | "blocked"))
            .cloned()
            .collect())
    }

    fn max_task_id(&self) -> Result<u32, PhaseError> {
        Ok(self.max_id.get())
    }

    fn pending_deferred_checks(&self) -> Result<Vec<String>, PhaseError> {
        Ok(self.pending.clone())
    }
}

/// A dossier whose findings a test can link mid-cycle.
#[derive(Default)]
pub struct FakeDossier {
    pub findings: RefCell<BTreeMap<String, Vec<String>>>,
}

impl FakeDossier {
    pub fn link(&self, task_id: &str, finding_id: &str) {
        self.findings
            .borrow_mut()
            .entry(task_id.to_ascii_uppercase())
            .or_default()
            .push(finding_id.to_string());
    }
}

impl DossierInspector for FakeDossier {
    fn findings_for_task(&self, id: &str) -> Result<Vec<String>, PhaseError> {
        Ok(self
            .findings
            .borrow()
            .get(&id.to_ascii_uppercase())
            .cloned()
            .unwrap_or_default())
    }
}

/// Runs a lifecycle command with an empty [`FakeDossier`].
pub fn run_in<T>(command: &Lifecycle<'_>, repo: &Repo, todo: &T) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
{
    run_in_with_dossier(command, repo, todo, &FakeDossier::default())
}

/// Runs `phase status` with an empty [`FakeDossier`].
pub fn status_run_in<T>(repo: &Repo, todo: &T) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
{
    status::run_in_with_dossier(repo, todo, &FakeDossier::default(), false)
}

pub fn task(id: &str, status: &str, level: u8) -> TaskInfo {
    TaskInfo {
        id: id.to_string(),
        title: format!("Task {id}"),
        status: status.to_string(),
        owner: None,
        done_by: None,
        difficulty: Some(level),
        milestone: None,
        waiting_on: Vec::new(),
        ..Default::default()
    }
}

pub fn dispatch(task_id: &str, agent_name: &str) -> DispatchRecord {
    DispatchRecord {
        task_id: task_id.to_string(),
        level: 2,
        runner: "claude".to_string(),
        model: "claude-sonnet-5-5".to_string(),
        effort: "high".to_string(),
        agent_name: agent_name.to_string(),
        at: "2026-12-15T00:00:00Z".to_string(),
        fallback_reason: None,
        worktree_path: None,
        branch: None,
        unconfirmed: false,
    }
}

pub fn stamp(sha: &str, outcome: StampOutcome) -> Stamp {
    Stamp {
        sha: sha.to_string(),
        at: "2026-12-15T00:00:00Z".to_string(),
        command: "cargo test".to_string(),
        exit_code: if outcome == StampOutcome::Pass { 0 } else { 1 },
        outcome,
    }
}

pub fn ids(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_string()).collect()
}

pub fn start(
    fx: &Fixture,
    todo: &FakeTodo,
    only: &[&str],
    exclude: &[&str],
) -> Result<Report, PhaseError> {
    let args = StartArgs {
        only: ids(only),
        exclude: ids(exclude),
    };
    run_in(&Lifecycle::Start(&args), &fx.repo(), todo)
}

pub fn advance(fx: &Fixture, todo: &FakeTodo) -> Result<Report, PhaseError> {
    run_in(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        todo,
    )
}

/// The `--json` envelope the binary prints for a successful report.
pub fn json_envelope(report: &Report) -> Value {
    let mut buf: Vec<u8> = Vec::new();
    output::write_ok(
        &mut buf,
        true,
        &report.command,
        report.data.clone(),
        &report.human,
        &report.next,
    )
    .unwrap();
    serde_json::from_slice(&buf).unwrap()
}

/// The human text the binary prints for a successful report.
pub fn human_output(report: &Report) -> String {
    let mut buf: Vec<u8> = Vec::new();
    output::write_ok(
        &mut buf,
        false,
        &report.command,
        report.data.clone(),
        &report.human,
        &report.next,
    )
    .unwrap();
    String::from_utf8(buf).unwrap()
}

pub fn assert_refused(err: &PhaseError, code: &str) {
    assert_eq!(err.code(), code, "unexpected error: {err:?}");
}

pub const COUNT_LINE_1_OF_2: &str = "Deferred checks pending: 2 (1 from this cycle, run by phase run test; 1 from earlier tasks, not run by phase run test; phase status --deferred lists them)";

/// Runs `phase status --deferred` with an empty [`FakeDossier`].
pub fn status_listing<T>(repo: &Repo, todo: &T) -> Report
where
    T: TodoInspector + ?Sized,
{
    status::run_in_listing(
        repo,
        todo,
        &FakeDossier::default(),
        false,
        CustomCommands::Skip,
        true,
    )
    .unwrap()
}

pub fn step(name: &str, status: StepStatus, seconds: f64) -> StepResult {
    StepResult {
        name: name.to_string(),
        status,
        seconds,
    }
}

pub fn run(
    sha: &str,
    duration_ms: u64,
    outcome: StampOutcome,
    steps: Vec<StepResult>,
) -> RunRecord {
    RunRecord {
        sha: sha.to_string(),
        at: "2026-12-16T10:00:00Z".to_string(),
        duration_ms,
        exit_code: if outcome == StampOutcome::Pass { 0 } else { 1 },
        outcome,
        steps,
        selection: None,
    }
}

/// The lines under the `Runs:` header of a human report, without the header.
/// Empty when the report has no `Runs:` block.
pub fn runs_block(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let Some(start) = lines.iter().position(|line| *line == "Runs:") else {
        return Vec::new();
    };
    lines[start + 1..]
        .iter()
        .take_while(|line| line.starts_with("  "))
        .map(|line| (*line).to_string())
        .collect()
}

/// A baseline recorded on `sha` with the given failing steps, accepted or proposed.
pub fn recorded_baseline(sha: &str, failed: &[&str], accepted: bool) -> Baseline {
    Baseline {
        sha: sha.to_string(),
        at: "2026-12-16T10:00:00Z".to_string(),
        failed_steps: ids(failed),
        step_count: 4,
        duration_ms: 90_000,
        accepted_at: accepted.then(|| "2026-12-16T11:00:00Z".to_string()),
    }
}

// ---------------------------------------------------------------------------
// test_cmd that runs the whole suite (T-171)
// ---------------------------------------------------------------------------

/// Replaces phase.toml with `body` and commits it on top of the fixture's first commit.
pub fn configure(fx: &Fixture, body: &str) {
    fx.write("phase.toml", body);
    fx.commit("configure test_cmd");
    // Only the owner accepts a first file with `enforce = false` (DEC-079).
    accepted::write_accepted_bytes(&fx.repo(), body.as_bytes()).unwrap();
}

pub const QUIET_ADVANCE_PROBE_ENV: &str = "PHASE_LIFECYCLE_QUIET_ADVANCE_PROBE";
