//! Integration tests for the lifecycle commands (`start`, `advance`, `back`,
//! `set`, `off`, `log`) and `phase status` (T-017; DEC-008, DEC-015, DEC-016,
//! DEC-017, DEC-018, DEC-027).
//!
//! Every test runs against a real temporary git checkout, a fake todo
//! tracker ([`FakeTodo`]) and a fake dossier ([`FakeDossier`]), so no `todo`
//! or `dossier` binary is needed. The owner-only
//! refusals run in a child copy of this test binary whose stdin is a pipe.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use phase::accepted;
use phase::cli::{
    AdvanceArgs, BackArgs, LogArgs, OffArgs, PhaseName, SetArgs, StartArgs, StatusArgs,
};
use phase::cmd::lifecycle::{
    Lifecycle, claim_screen_for_forced_live_test, forced_set_notes, run_in_with_ctx,
    run_in_with_dossier,
};
use phase::cmd::{Ctx, Report, status};
use phase::config::{AgentSpec, CompiledConfig, PhaseConfig, Runner};
use phase::error::{EXIT_REFUSED, EXIT_USAGE, PhaseError};
use phase::gates::{CustomCommands, DossierInspector, TodoInspector, check_advance};
use phase::git::Repo;
use phase::integrity;
use phase::output;
use phase::queue::{Queue, Request, Target};
use phase::state::{
    Adoption, Baseline, CycleOutcome, CycleState, Deferral, DispatchRecord, JournalEntry,
    LandRecord, PhaseKind, RetryRecord, RunRecord, Stamp, StampOutcome, StateStore, TestRule,
};
use phase::steps::{StepResult, StepStatus};
use phase::todo_cli::TaskInfo;
use serde_json::{Value, json};
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// Only Claude workers, so the gates need no Antigravity hook (DEC-067).
const PHASE_TOML: &str = r#"live_check_cmd = "echo ok"
agents.levels.1 = [{ runner = "claude", model = "claude-test" }]
agents.levels.2 = [{ runner = "claude", model = "claude-test" }]
agents.levels.3 = [{ runner = "claude", model = "claude-test" }]
"#;

const CLAUDE_HOOK: &str = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"phase guard"}]}]}}"#;

/// A git checkout on `main` with a committed phase.toml and the Claude guard hook.
struct Fixture {
    _tmp: TempDir,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        write_file(&root, "phase.toml", PHASE_TOML);
        write_file(&root, ".claude/settings.json", CLAUDE_HOOK);
        write_file(&root, "TODO.md", "# tasks\n");
        write_file(&root, "src/lib.rs", "pub fn a() {}\n");
        commit_all(&root, "initial");
        Self { _tmp: tmp, root }
    }

    fn repo(&self) -> Repo {
        Repo::discover(&self.root).unwrap()
    }

    fn store(&self) -> StateStore {
        StateStore::from_repo(&self.repo())
    }

    fn state(&self) -> CycleState {
        self.store().read_unlocked().unwrap()
    }

    fn journal(&self) -> Vec<JournalEntry> {
        self.store().read_journal().unwrap()
    }

    /// Changes the state through the journaled path so integrity still verifies.
    fn edit_state(&self, edit: impl FnOnce(&mut CycleState)) {
        self.store()
            .mutate_locked_with_journal(JournalEntry::new("test", "edit", json!({})), |state| {
                edit(state);
                Ok(())
            })
            .unwrap();
    }

    fn head(&self) -> String {
        git(&self.root, &["rev-parse", "HEAD"])
    }

    fn write(&self, relative: &str, content: &str) {
        write_file(&self.root, relative, content);
    }

    fn commit(&self, message: &str) -> String {
        commit_all(&self.root, message)
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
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

fn write_file(dir: &Path, relative: &str, content: &str) {
    let path = dir.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn commit_all(dir: &Path, message: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
    git(dir, &["rev-parse", "HEAD"])
}

/// A todo tracker whose tasks a test can change mid-cycle.
#[derive(Default)]
struct FakeTodo {
    tasks: RefCell<BTreeMap<String, TaskInfo>>,
    max_id: Cell<u32>,
    /// The IDs `pending_deferred_checks` returns.
    pending: Vec<String>,
}

impl FakeTodo {
    fn with(tasks: &[TaskInfo]) -> Self {
        let todo = Self::default();
        for task in tasks {
            todo.tasks
                .borrow_mut()
                .insert(task.id.to_ascii_uppercase(), task.clone());
        }
        todo
    }

    fn finish(&self, id: &str, done_by: &str) {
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
struct FakeDossier {
    findings: RefCell<BTreeMap<String, Vec<String>>>,
}

impl FakeDossier {
    fn link(&self, task_id: &str, finding_id: &str) {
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
fn run_in<T>(command: &Lifecycle<'_>, repo: &Repo, todo: &T) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
{
    run_in_with_dossier(command, repo, todo, &FakeDossier::default())
}

/// Runs `phase status` with an empty [`FakeDossier`].
fn status_run_in<T>(repo: &Repo, todo: &T) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
{
    status::run_in_with_dossier(repo, todo, &FakeDossier::default(), false)
}

fn task(id: &str, status: &str, level: u8) -> TaskInfo {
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

fn dispatch(task_id: &str, agent_name: &str) -> DispatchRecord {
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
    }
}

fn stamp(sha: &str, outcome: StampOutcome) -> Stamp {
    Stamp {
        sha: sha.to_string(),
        at: "2026-12-15T00:00:00Z".to_string(),
        command: "cargo test".to_string(),
        exit_code: if outcome == StampOutcome::Pass { 0 } else { 1 },
        outcome,
    }
}

fn land(task_id: &str, sha: &str, left_at: Option<&str>) -> LandRecord {
    LandRecord {
        task_id: task_id.to_string(),
        sha: sha.to_string(),
        at: "2026-12-16T00:00:00Z".to_string(),
        left_at: left_at.map(str::to_string),
    }
}

fn ids(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_string()).collect()
}

fn start(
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

fn advance(fx: &Fixture, todo: &FakeTodo) -> Result<Report, PhaseError> {
    run_in(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        todo,
    )
}

fn advance_with(
    fx: &Fixture,
    todo: &FakeTodo,
    dossier: &FakeDossier,
) -> Result<Report, PhaseError> {
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        todo,
        dossier,
    )
}

fn back(fx: &Fixture, reason: Option<&str>) -> Result<Report, PhaseError> {
    let args = BackArgs {
        reason: reason.map(str::to_string),
    };
    run_in(&Lifecycle::Back(&args), &fx.repo(), &FakeTodo::default())
}

fn log(fx: &Fixture, limit: usize) -> Result<Report, PhaseError> {
    run_in(
        &Lifecycle::Log(&LogArgs {
            limit,
            cycles: false,
        }),
        &fx.repo(),
        &FakeTodo::default(),
    )
}

/// The `--json` envelope the binary prints for a successful report.
fn json_envelope(report: &Report) -> Value {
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
fn human_output(report: &Report) -> String {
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

fn assert_refused(err: &PhaseError, code: &str) {
    assert_eq!(err.code(), code, "unexpected error: {err:?}");
}

/// A configuration whose levels allow only Claude workers, so the gates do not
/// ask for the Antigravity hook the built-in list needs (DEC-067).
fn claude_only() -> PhaseConfig {
    let mut raw = PhaseConfig::default();
    for level in ["1", "2", "3"] {
        raw.agents.levels.insert(
            level.to_owned(),
            vec![AgentSpec {
                runner: Runner::Claude,
                model: "claude-test".to_owned(),
                effort: None,
            }],
        );
    }
    raw
}

fn base_config() -> CompiledConfig {
    CompiledConfig::compile(PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        ..claude_only()
    })
    .unwrap()
}

// ---------------------------------------------------------------------------
// start: scope freezing, open_at_start, accepted config
// ---------------------------------------------------------------------------

#[test]
fn start_freezes_scope_and_records_open_at_start() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", 2),
        task("T-002", "claimed", 3),
        task("T-003", "blocked", 1),
        task("T-004", "done", 2),
        task("T-005", "open", 2),
    ]);

    let report = start(&fx, &todo, &[], &["T-005"]).unwrap();

    let state = fx.state();
    assert_eq!(state.phase, PhaseKind::Code);
    assert!(state.cycle_id.is_some());
    assert!(state.started_at.is_some());
    assert!(state.scope_only.is_empty());
    assert_eq!(state.scope_exclude, ids(&["T-005"]));
    assert_eq!(state.open_at_start, ids(&["T-001", "T-002", "T-003"]));

    assert_eq!(report.command, "start");
    assert_eq!(report.data["phase"], "CODE");
    assert_eq!(report.data["scope"]["exclude"], json!(["T-005"]));
    assert_eq!(
        report.data["open_at_start"],
        json!(["T-001", "T-002", "T-003"])
    );

    let journal = fx.journal();
    let last = journal.last().unwrap();
    assert_eq!(last.action, "start");
    assert_eq!(last.agent, "orchestrator");
    assert_eq!(
        last.details["open_at_start"],
        json!(["T-001", "T-002", "T-003"])
    );
    assert!(last.hash.is_some());
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn start_with_only_records_only_matching_open_tasks() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", 2),
        task("T-002", "claimed", 3),
        task("T-003", "done", 1),
    ]);

    start(&fx, &todo, &["t-002", "T-003", "T-002"], &[]).unwrap();

    let state = fx.state();
    assert_eq!(state.scope_only, ids(&["t-002", "T-003"]));
    assert_eq!(state.open_at_start, ids(&["T-002"]));
}

#[test]
fn start_refuses_an_only_id_todo_does_not_know() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);

    let err = start(&fx, &todo, &["T-999"], &[]).unwrap_err();
    assert_refused(&err, "invalid_args");
    assert_eq!(err.exit_code(), EXIT_USAGE);
    assert!(err.to_string().contains("T-999"), "{err}");
    assert_eq!(fx.state().phase, PhaseKind::Off);
    assert!(fx.journal().is_empty());
}

#[test]
fn start_refuses_an_id_in_both_only_and_exclude() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);

    let err = start(&fx, &todo, &["T-001"], &["t-001"]).unwrap_err();
    assert_refused(&err, "invalid_args");
    assert_eq!(fx.state().phase, PhaseKind::Off);
}

#[test]
fn scope_stays_frozen_while_the_cycle_is_active() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2), task("T-002", "open", 2)]);
    start(&fx, &todo, &["T-001"], &[]).unwrap();
    let before = fx.state();
    let journal_len = fx.journal().len();

    for phase in [
        PhaseKind::Code,
        PhaseKind::Test,
        PhaseKind::Build,
        PhaseKind::LiveTest,
    ] {
        fx.edit_state(|state| state.phase = phase);
        let err = start(&fx, &todo, &["T-002"], &[]).unwrap_err();
        assert_refused(&err, "gate_refused");
        assert_eq!(err.exit_code(), EXIT_REFUSED);
        assert!(err.to_string().contains("already active"), "{err}");
        assert_eq!(fx.state().scope_only, before.scope_only);
    }
    // Only the test's own edits were journaled; the refused starts wrote nothing.
    assert_eq!(fx.journal().len(), journal_len + 4);
}

#[test]
fn start_after_done_begins_a_fresh_cycle() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &["T-001"], &[]).unwrap();
    fx.edit_state(|state| {
        state.phase = PhaseKind::Done;
        state.outcome = Some(CycleOutcome::Clean);
        state.test_stamp = Some(stamp(&"a".repeat(40), StampOutcome::Pass));
    });

    start(&fx, &todo, &[], &[]).unwrap();

    let state = fx.state();
    assert_eq!(state.phase, PhaseKind::Code);
    assert!(state.scope_only.is_empty());
    assert!(state.test_stamp.is_none());
    assert!(state.outcome.is_none());
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn start_accepts_phase_toml_the_first_time() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();

    let report = start(&fx, &todo, &[], &[]).unwrap();

    assert_eq!(report.data["config"]["first_accept"], true);
    let accepted_copy = fs::read_to_string(accepted::accepted_path(&fx.repo())).unwrap();
    assert_eq!(accepted_copy, PHASE_TOML);
}

#[test]
fn start_refuses_a_loosening_config_change_until_the_owner_accepts_it() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    fx.edit_state(|state| state.phase = PhaseKind::Done);
    fx.write("phase.toml", "live_check_cmd = \"echo weaker\"\n");
    fx.commit("loosen live check");

    let err = start(&fx, &todo, &[], &[]).unwrap_err();
    assert_refused(&err, "gate_refused");
    assert!(err.fixes().iter().any(|fix| fix == "phase config accept"));
    assert_eq!(fx.state().phase, PhaseKind::Done);
}

// ---------------------------------------------------------------------------
// advance: gates, open_at_start dispatch check, LIVE_TEST and DONE records
// ---------------------------------------------------------------------------

#[test]
fn start_records_the_head_as_start_sha_and_starts_with_no_runs() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    let head = fx.head();

    start(&fx, &todo, &[], &[]).unwrap();

    let state = fx.state();
    assert_eq!(state.start_sha.as_deref(), Some(head.as_str()));
    assert!(state.runs.is_empty());
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn a_fresh_cycle_records_its_own_start_sha_and_drops_the_old_runs() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &["T-001"], &[]).unwrap();
    let first_head = fx.head();
    fx.edit_state(|state| {
        state.phase = PhaseKind::Done;
        state.outcome = Some(CycleOutcome::Clean);
        state.runs.record_test(RunRecord {
            sha: first_head.clone(),
            at: "2026-12-16T09:00:00Z".to_string(),
            duration_ms: 1_500,
            exit_code: 0,
            outcome: StampOutcome::Pass,
            steps: Vec::new(),
            selection: None,
        });
    });
    fx.write("src/lib.rs", "pub fn a() -> u8 {\n    1\n}\n");
    let second_head = fx.commit("second change");

    start(&fx, &todo, &[], &[]).unwrap();

    let state = fx.state();
    assert_ne!(first_head, second_head);
    assert_eq!(state.start_sha.as_deref(), Some(second_head.as_str()));
    assert!(state.runs.is_empty());
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn advance_from_code_to_test_when_every_task_was_dispatched() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    fx.edit_state(|state| {
        state
            .dispatches
            .push(dispatch("T-001", "phase-T-001-claude"))
    });
    todo.finish("T-001", "phase-T-001-claude");

    let report = advance(&fx, &todo).unwrap();

    assert_eq!(report.data["from"], "CODE");
    assert_eq!(report.data["to"], "TEST");
    assert_eq!(fx.state().phase, PhaseKind::Test);
    let last = fx.journal().last().cloned().unwrap();
    assert_eq!(last.action, "advance");
    assert_eq!(last.details["to"], "TEST");
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn dispatch_gate_refuses_an_undispatched_task_finished_in_an_all_tasks_scope() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    assert!(fx.state().scope_only.is_empty());
    assert_eq!(fx.state().open_at_start, ids(&["T-001"]));

    // Finished outside `phase dispatch`; the fake reports no per-cycle
    // completions, so only open_at_start lets the gate see it.
    todo.finish("T-001", "rogue-agent");

    let err = advance(&fx, &todo).unwrap_err();
    assert_refused(&err, "gate_refused");
    let message = err.to_string();
    assert!(message.contains("T-001"), "{message}");
    assert!(
        message.contains("without a phase dispatch record"),
        "{message}"
    );
    assert!(
        err.fixes()
            .iter()
            .any(|fix| fix == "phase adopt T-001 --reason \"<why no worker was needed>\"")
    );
    assert_eq!(fx.state().phase, PhaseKind::Code);
}

#[test]
fn gates_look_up_open_at_start_tasks() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let mut finished = task("T-007", "done", 2);
    finished.done_by = Some("rogue-agent".to_string());
    let todo = FakeTodo::with(&[finished]);

    let without = CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    };
    let blockers = check_advance(
        &without,
        &base_config(),
        &repo,
        &todo,
        &FakeDossier::default(),
    )
    .unwrap();
    assert!(
        !blockers.iter().any(|b| b.reason.contains("T-007")),
        "{blockers:?}"
    );

    let with = CycleState {
        phase: PhaseKind::Code,
        open_at_start: ids(&["T-007"]),
        ..CycleState::default()
    };
    let blockers =
        check_advance(&with, &base_config(), &repo, &todo, &FakeDossier::default()).unwrap();
    let blocker = blockers
        .iter()
        .find(|b| b.reason.contains("T-007"))
        .unwrap_or_else(|| panic!("no T-007 blocker in {blockers:?}"));
    assert!(blocker.reason.contains("without a phase dispatch record"));
    assert_eq!(
        blocker.fix,
        "phase adopt T-007 --reason \"<why no worker was needed>\""
    );
}

#[test]
fn advance_is_refused_without_an_active_cycle() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();

    let err = advance(&fx, &todo).unwrap_err();
    assert_refused(&err, "gate_refused");
    assert_eq!(err.fixes(), ["phase start".to_string()]);

    start(&fx, &todo, &[], &[]).unwrap();
    fx.edit_state(|state| state.phase = PhaseKind::Done);
    let err = advance(&fx, &todo).unwrap_err();
    assert_refused(&err, "gate_refused");
    assert_eq!(err.fixes(), ["phase start".to_string()]);
}

#[test]
fn advance_refuses_without_a_test_stamp() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    fx.edit_state(|state| state.phase = PhaseKind::Test);
    let journal_len = fx.journal().len();

    let err = advance(&fx, &todo).unwrap_err();
    assert_refused(&err, "gate_refused");
    assert!(err.fixes().iter().any(|fix| fix == "phase run test"));
    assert_eq!(fx.state().phase, PhaseKind::Test);
    assert_eq!(fx.journal().len(), journal_len);
}

#[test]
fn entering_live_test_records_the_highest_task_id() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    todo.max_id.set(12);
    start(&fx, &todo, &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| {
        state.phase = PhaseKind::Build;
        state.test_stamp = Some(stamp(&head, StampOutcome::Pass));
        state.build_stamp = Some(stamp(&head, StampOutcome::Pass));
    });

    let report = advance(&fx, &todo).unwrap();

    assert_eq!(report.data["to"], "LIVE_TEST");
    assert_eq!(report.data["live_start_max_task_id"], 12);
    assert_eq!(report.data["waited_ms"], 0);
    assert_eq!(fx.journal().last().unwrap().details["waited_ms"], 0);
    let state = fx.state();
    assert_eq!(state.phase, PhaseKind::LiveTest);
    assert_eq!(state.live_start_max_task_id, Some(12));
}

#[test]
fn entering_done_after_a_passing_live_run_records_clean() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| {
        state.phase = PhaseKind::LiveTest;
        state.live_start_max_task_id = Some(3);
        state.live_stamp = Some(stamp(&head, StampOutcome::Pass));
    });

    let report = advance(&fx, &todo).unwrap();

    assert_eq!(report.data["to"], "DONE");
    assert_eq!(report.data["outcome"], "clean");
    assert_eq!(fx.state().outcome, Some(CycleOutcome::Clean));
}

#[test]
fn entering_done_after_a_failed_live_run_with_a_new_task_records_bugs_filed() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| {
        state.phase = PhaseKind::LiveTest;
        state.live_start_max_task_id = Some(3);
        state.live_stamp = Some(stamp(&head, StampOutcome::Fail));
    });

    // No bug filed yet: refused.
    todo.max_id.set(3);
    let err = advance(&fx, &todo).unwrap_err();
    assert_refused(&err, "gate_refused");

    // The bug is filed in todo and recorded as a linked finding (DEC-027).
    todo.tasks
        .borrow_mut()
        .insert("T-004".to_string(), task("T-004", "open", 2));
    todo.max_id.set(4);
    let dossier = FakeDossier::default();
    dossier.link("T-004", "FND-001");
    let report = advance_with(&fx, &todo, &dossier).unwrap();
    assert_eq!(report.data["outcome"], "bugs_filed");
    let state = fx.state();
    assert_eq!(state.phase, PhaseKind::Done);
    assert_eq!(state.outcome, Some(CycleOutcome::BugsFiled));
}

#[test]
fn entering_done_needs_a_linked_finding_for_every_task_filed_during_live_test() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-003", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| {
        state.phase = PhaseKind::LiveTest;
        state.live_start_max_task_id = Some(3);
        state.live_stamp = Some(stamp(&head, StampOutcome::Fail));
    });
    todo.tasks
        .borrow_mut()
        .insert("T-004".to_string(), task("T-004", "open", 2));
    todo.max_id.set(4);
    let dossier = FakeDossier::default();
    let journal_len = fx.journal().len();

    // T-004 was filed during LIVE_TEST without a finding: refused. T-003 is
    // at the baseline and is not checked.
    let err = advance_with(&fx, &todo, &dossier).unwrap_err();
    assert_refused(&err, "gate_refused");
    let message = err.to_string();
    assert!(
        message.contains(
            "task T-004 (Task T-004) was filed during LIVE_TEST but has no dossier finding (DEC-027)"
        ),
        "{message}"
    );
    assert!(!message.contains("T-003"), "{message}");
    assert!(
        err.fixes().iter().any(|fix| fix
            == "dossier found \"<what was seen>\" --task T-004 --topic <topic> --evidence \"<how it was seen>\""),
        "{:?}",
        err.fixes()
    );
    assert_eq!(fx.state().phase, PhaseKind::LiveTest);
    assert_eq!(fx.journal().len(), journal_len);

    // `phase status` shows the same blocker.
    let status = status::run_in_with_dossier(&fx.repo(), &todo, &dossier, false).unwrap();
    let blockers = status.data["gates"]["blockers"].as_array().unwrap();
    assert!(
        blockers
            .iter()
            .any(|b| b["reason"].as_str().unwrap_or("").contains("task T-004")),
        "{blockers:?}"
    );

    dossier.link("T-004", "FND-002");
    let report = advance_with(&fx, &todo, &dossier).unwrap();
    assert_eq!(report.data["to"], "DONE");
    assert_eq!(report.data["outcome"], "bugs_filed");
}

// ---------------------------------------------------------------------------
// back
// ---------------------------------------------------------------------------

#[test]
fn back_returns_to_code_and_clears_the_stamps() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| {
        state.phase = PhaseKind::Build;
        state.test_stamp = Some(stamp(&head, StampOutcome::Pass));
        state.build_stamp = Some(stamp(&head, StampOutcome::Fail));
        state
            .dispatches
            .push(dispatch("T-001", "phase-T-001-claude"));
    });

    let report = back(&fx, Some("  build broke  ")).unwrap();

    assert_eq!(report.data["from"], "BUILD");
    assert_eq!(report.data["to"], "CODE");
    assert_eq!(report.data["reason"], "build broke");
    assert_eq!(report.data["cleared"], json!(["test", "build"]));
    let state = fx.state();
    assert_eq!(state.phase, PhaseKind::Code);
    assert!(state.test_stamp.is_none());
    assert!(state.build_stamp.is_none());
    assert!(state.live_stamp.is_none());
    assert_eq!(state.dispatches.len(), 1, "dispatch records survive back");
    let last = fx.journal().last().cloned().unwrap();
    assert_eq!(last.action, "back");
    assert_eq!(last.details["reason"], "build broke");
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn back_is_refused_outside_test_build_and_live_test() {
    let fx = Fixture::new();
    let err = back(&fx, None).unwrap_err();
    assert_refused(&err, "gate_refused");

    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();
    let err = back(&fx, Some("nothing to undo")).unwrap_err();
    assert_refused(&err, "gate_refused");

    fx.edit_state(|state| state.phase = PhaseKind::Done);
    let err = back(&fx, None).unwrap_err();
    assert_refused(&err, "gate_refused");
    assert_eq!(err.fixes(), ["phase start".to_string()]);
}

// ---------------------------------------------------------------------------
// log
// ---------------------------------------------------------------------------

#[test]
fn log_shows_the_newest_entries_up_to_the_limit() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    advance(&fx, &todo).unwrap();

    let report = log(&fx, 1).unwrap();
    assert_eq!(report.data["total"], 2);
    assert_eq!(report.data["integrity_ok"], true);
    let entries = report.data["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["action"], "advance");
    assert!(report.human.contains("advance"), "{}", report.human);
    assert!(!report.human.contains("  start  "), "{}", report.human);

    let all = log(&fx, 20).unwrap();
    let actions: Vec<&str> = all.data["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["action"].as_str().unwrap())
        .collect();
    assert_eq!(actions, ["start", "advance"]);
}

#[test]
fn log_of_an_empty_journal_says_so() {
    let fx = Fixture::new();
    let report = log(&fx, 20).unwrap();
    assert_eq!(report.data["total"], 0);
    assert!(report.human.contains("The journal is empty."));
}

// ---------------------------------------------------------------------------
// status: human and --json output
// ---------------------------------------------------------------------------

#[test]
fn status_lists_pending_deferred_checks_and_those_from_before_the_cycle() {
    let fx = Fixture::new();
    let mut todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    todo.pending = vec!["T-001".to_string(), "T-009".to_string()];

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["pending"], json!(["T-001", "T-009"]));
    assert_eq!(checks["mode"], "cycle");
    assert_eq!(checks["cycle_tasks"], json!(["T-001"]));
    assert_eq!(checks["before_cycle"], json!(["T-009"]));
    assert_eq!(
        checks["clear_commands"],
        json!(["todo verify --mark-verified --only T-009 --note \"...\""])
    );
    assert!(report.human.contains(COUNT_LINE_1_OF_2), "{}", report.human);
    assert!(
        !report.human.contains("T-009") && !report.human.contains("--before"),
        "the default report shows counts and no ids: {}",
        report.human
    );
}

const COUNT_LINE_1_OF_2: &str = "Deferred checks pending: 2 (1 from this cycle, run by phase run test; 1 from earlier tasks, not run by phase run test; phase status --deferred lists them)";

/// Runs `phase status --deferred` with an empty [`FakeDossier`].
fn status_listing<T>(repo: &Repo, todo: &T) -> Report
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

#[test]
fn status_deferred_lists_ids_and_clears_only_the_earlier_tasks() {
    let fx = Fixture::new();
    let mut todo = FakeTodo::with(&[task("T-005", "open", 2), task("T-006", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    fx.edit_state(|state| {
        state
            .dispatches
            .push(dispatch("T-009", "phase-T-009-claude"))
    });
    // T-007 and T-008 sit between the cycle tasks T-006 and T-009 by number.
    todo.pending = ["T-001", "T-005", "T-006", "T-007", "T-008", "T-009"]
        .map(String::from)
        .to_vec();

    let report = status_listing(&fx.repo(), &todo);
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["cycle_tasks"], json!(["T-005", "T-006", "T-009"]));
    assert_eq!(checks["before_cycle"], json!(["T-001", "T-007", "T-008"]));
    let commands = vec![String::from(
        "todo verify --mark-verified --only T-001,T-007,T-008 --note \"...\"",
    )];
    assert_eq!(checks["clear_commands"], json!(commands));
    assert!(
        report
            .human
            .contains("  from this cycle (phase run test runs them): T-005, T-006, T-009"),
        "{}",
        report.human
    );
    assert!(
        report
            .human
            .contains("  from earlier tasks (not run by phase run test): T-001, T-007, T-008"),
        "{}",
        report.human
    );
    assert!(
        report.human.contains(&format!("    {}", commands[0])),
        "{}",
        report.human
    );
    assert!(
        !report.human.contains("--before"),
        "no clear command may name --before: {}",
        report.human
    );
}

#[test]
fn status_deferred_lists_only_cycle_tasks_whose_check_is_pending() {
    let fx = Fixture::new();
    let mut todo = FakeTodo::with(&[task("T-001", "open", 2), task("T-003", "blocked", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    // T-001 is finished, so its check is pending; T-003 is blocked and has no check.
    todo.finish("T-001", "phase-T-001-claude");
    todo.pending = vec!["T-001".to_string()];

    let report = status_listing(&fx.repo(), &todo);
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["pending"], json!(["T-001"]));
    assert_eq!(checks["cycle_tasks"], json!(["T-001", "T-003"]));
    assert_eq!(checks["before_cycle"], json!([]));
    assert!(
        report.human.contains(
            "Deferred checks pending: 1 (1 from this cycle, run by phase run test; phase status --deferred lists them)"
        ),
        "{}",
        report.human
    );
    let listed = report
        .human
        .lines()
        .find(|line| line.starts_with("  from this cycle"))
        .unwrap();
    assert_eq!(
        listed, "  from this cycle (phase run test runs them): T-001",
        "{}",
        report.human
    );
}

#[test]
fn status_deferred_splits_many_earlier_ids_into_commands_of_at_most_100() {
    let fx = Fixture::new();
    let mut todo = FakeTodo::with(&[task("T-900", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    let earlier: Vec<String> = (1..=250).map(|n| format!("T-{n:03}")).collect();
    todo.pending = earlier.clone();
    todo.pending.push("T-900".to_string());

    let report = status_listing(&fx.repo(), &todo);
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["before_cycle"], json!(earlier));
    let commands: Vec<&str> = checks["clear_commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|command| command.as_str().unwrap())
        .collect();
    assert_eq!(commands.len(), 3, "{commands:?}");
    let mut named: Vec<String> = Vec::new();
    for (command, expected) in commands.iter().zip([100, 100, 50]) {
        let ids = command
            .strip_prefix("todo verify --mark-verified --only ")
            .and_then(|rest| rest.strip_suffix(" --note \"...\""))
            .unwrap_or_else(|| panic!("unexpected command {command}"));
        let ids: Vec<String> = ids.split(',').map(String::from).collect();
        assert_eq!(ids.len(), expected);
        named.extend(ids);
    }
    assert_eq!(named, earlier);
    for command in &commands {
        assert!(report.human.contains(&format!("    {command}")));
    }
}

#[test]
fn status_default_report_counts_250_earlier_ids_without_listing_them() {
    let fx = Fixture::new();
    let mut todo = FakeTodo::with(&[task("T-900", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    todo.pending = (1..=250).map(|n| format!("T-{n:03}")).collect();
    todo.pending.push("T-900".to_string());

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert!(
        report.human.contains(
            "Deferred checks pending: 251 (1 from this cycle, run by phase run test; 250 from earlier tasks, not run by phase run test; phase status --deferred lists them)"
        ),
        "{}",
        report.human
    );
    assert!(
        !report.human.contains("T-001") && !report.human.contains("--mark-verified"),
        "{}",
        report.human
    );
}

#[test]
fn status_counts_a_task_dispatched_this_cycle_as_from_this_cycle() {
    let fx = Fixture::new();
    let mut todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    fx.edit_state(|state| {
        state
            .dispatches
            .push(dispatch("T-002", "phase-T-002-claude"))
    });
    todo.pending = vec![
        "T-001".to_string(),
        "T-002".to_string(),
        "T-009".to_string(),
    ];

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["cycle_tasks"], json!(["T-001", "T-002"]));
    assert_eq!(checks["before_cycle"], json!(["T-009"]));
    assert!(
        report
            .human
            .contains("Deferred checks pending: 3 (2 from this cycle, run by phase run test; 1 from earlier tasks, not run by phase run test; phase status --deferred lists them)"),
        "{}",
        report.human
    );
}

/// A task of milestone `milestone`, finished without a dispatch.
fn in_milestone(id: &str, status: &str, milestone: &str) -> TaskInfo {
    TaskInfo {
        milestone: Some(milestone.to_string()),
        ancestors: vec![milestone.to_string()],
        ..task(id, status, 2)
    }
}

/// A fake todo with milestones M1 and M2, T-001 open in M1 and the highest ID 1.
fn todo_with_two_milestones() -> FakeTodo {
    let todo = FakeTodo::with(&[
        TaskInfo {
            is_milestone: true,
            ..task("M1", "open", 1)
        },
        TaskInfo {
            is_milestone: true,
            ..task("M2", "open", 1)
        },
        in_milestone("T-001", "open", "M1"),
    ]);
    todo.max_id.set(1);
    todo
}

#[test]
fn start_records_the_highest_task_id() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    todo.max_id.set(12);

    start(&fx, &todo, &[], &[]).unwrap();

    assert_eq!(fx.state().start_max_task_id, Some(12));
}

#[test]
fn status_counts_a_task_created_in_scope_during_the_cycle_as_from_this_cycle() {
    let fx = Fixture::new();
    let mut todo = todo_with_two_milestones();
    start(&fx, &todo, &["M1"], &[]).unwrap();
    // Created after `phase start` and finished without a dispatch.
    todo.tasks
        .borrow_mut()
        .insert("T-002".to_string(), in_milestone("T-002", "done", "M1"));
    todo.pending = vec!["T-002".to_string(), "T-009".to_string()];
    todo.tasks
        .borrow_mut()
        .insert("T-009".to_string(), in_milestone("T-009", "done", "M2"));
    todo.max_id.set(9);

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["cycle_tasks"], json!(["T-001", "T-002"]));
    assert_eq!(checks["before_cycle"], json!(["T-009"]));
    assert!(report.human.contains(COUNT_LINE_1_OF_2), "{}", report.human);
}

#[test]
fn status_leaves_a_task_created_outside_the_scope_out_of_this_cycle() {
    let fx = Fixture::new();
    let mut todo = todo_with_two_milestones();
    start(&fx, &todo, &["M1"], &[]).unwrap();
    todo.tasks
        .borrow_mut()
        .insert("T-002".to_string(), in_milestone("T-002", "done", "M2"));
    todo.pending = vec!["T-002".to_string()];

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["cycle_tasks"], json!(["T-001"]));
    assert_eq!(checks["before_cycle"], json!(["T-002"]));
}

#[test]
fn status_without_start_max_task_id_keeps_the_tasks_of_the_cycle_as_before() {
    let fx = Fixture::new();
    let mut todo = todo_with_two_milestones();
    start(&fx, &todo, &["M1"], &[]).unwrap();
    // A state written before `start_max_task_id` existed.
    fx.edit_state(|state| state.start_max_task_id = None);
    todo.tasks
        .borrow_mut()
        .insert("T-002".to_string(), in_milestone("T-002", "done", "M1"));
    todo.pending = vec!["T-002".to_string()];

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["cycle_tasks"], json!(["T-001"]));
    assert_eq!(checks["before_cycle"], json!(["T-002"]));
}

#[test]
fn status_with_deferred_checks_all_says_phase_run_test_runs_them_all() {
    let fx = Fixture::new();
    fx.write(
        "phase.toml",
        "live_check_cmd = \"echo ok\"\ndeferred_checks = \"all\"\n",
    );
    fx.commit("deferred_checks = all");
    let mut todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    todo.pending = vec!["T-001".to_string(), "T-009".to_string()];

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["mode"], "all");
    assert_eq!(checks["before_cycle"], json!(["T-009"]));
    assert_eq!(checks["clear_commands"], json!([]));
    assert!(
        report
            .human
            .contains("Deferred checks pending: 2 (phase run test runs them all; phase status --deferred lists them)"),
        "{}",
        report.human
    );
    assert!(
        !report.human.contains("not run by phase run test")
            && !report.human.contains("from earlier tasks"),
        "with deferred_checks = all nothing is skipped: {}",
        report.human
    );
}

#[test]
fn status_has_no_deferred_checks_line_when_none_are_pending() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    assert!(envelope["data"]["deferred_checks"].is_null());
    assert!(
        !report.human.contains("Deferred checks pending"),
        "{}",
        report.human
    );
}

#[test]
fn status_reports_tasks_dispatches_deferrals_and_blockers_in_json() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", 2),
        task("T-002", "blocked", 3),
        task("T-003", "open", 1),
    ]);
    start(&fx, &todo, &[], &["T-003"]).unwrap();
    fx.edit_state(|state| {
        state
            .dispatches
            .push(dispatch("T-001", "phase-T-001-claude"));
        state.deferred.push(Deferral {
            task_id: "T-002".to_string(),
            reason: "waits on the owner".to_string(),
            at: "2026-12-15T00:00:00Z".to_string(),
            by: Some("orchestrator".to_string()),
        });
    });

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["command"], "status");
    assert!(envelope["error"].is_null());
    let data = &envelope["data"];
    assert_eq!(data["phase"], "CODE");
    assert_eq!(data["scope"]["exclude"], json!(["T-003"]));
    assert_eq!(data["open_at_start"], json!(["T-001", "T-002"]));

    let tasks = data["tasks"].as_array().unwrap();
    let task_ids: Vec<&str> = tasks.iter().map(|t| t["id"].as_str().unwrap()).collect();
    assert_eq!(task_ids, ["T-001", "T-002"]);
    assert_eq!(tasks[0]["level"], 2);
    assert_eq!(tasks[0]["dispatch"]["agent_name"], "phase-T-001-claude");
    assert_eq!(tasks[0]["deferred"], false);
    assert_eq!(tasks[1]["level"], 3);
    assert!(tasks[1]["dispatch"].is_null());
    assert_eq!(tasks[1]["deferred"], true);

    assert_eq!(data["deferred"][0]["task_id"], "T-002");
    assert_eq!(data["deferred"][0]["reason"], "waits on the owner");

    assert_eq!(data["gates"]["checked"], true);
    assert_eq!(data["gates"]["next_phase"], "TEST");
    assert_eq!(data["gates"]["can_advance"], false);
    let blockers = data["gates"]["blockers"].as_array().unwrap();
    assert!(
        blockers
            .iter()
            .any(|b| b["reason"].as_str().unwrap().contains("T-001")
                && b["fix"].as_str().is_some_and(|fix| !fix.is_empty())),
        "{blockers:?}"
    );
    assert!(
        !blockers
            .iter()
            .any(|b| b["reason"].as_str().unwrap().contains("T-002")),
        "a deferred task must not block: {blockers:?}"
    );
    let next = envelope["next"].as_array().unwrap();
    assert!(!next.is_empty());

    assert_eq!(data["config"]["source"], "accepted");
    assert_eq!(data["config"]["has_loosening"], false);
    assert_eq!(data["integrity"]["ok"], true);
    assert!(data["stamps"]["test"].is_null());
}

#[test]
fn status_human_output_names_phase_tasks_and_deferrals() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2), task("T-002", "blocked", 3)]);
    start(&fx, &todo, &[], &[]).unwrap();
    fx.edit_state(|state| {
        state
            .dispatches
            .push(dispatch("T-001", "phase-T-001-claude"));
        state.deferred.push(Deferral {
            task_id: "T-002".to_string(),
            reason: "waits on the owner".to_string(),
            at: "2026-12-15T00:00:00Z".to_string(),
            by: None,
        });
    });

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let text = human_output(&report);

    assert!(text.starts_with("Phase: CODE"), "{text}");
    assert!(text.contains("Scope: all tasks"), "{text}");
    assert!(text.contains("test: none"), "{text}");
    assert!(text.contains("Gates (CODE -> TEST)"), "{text}");
    assert!(text.contains("fix: "), "{text}");
    assert!(text.contains("T-001 [open] level 2"), "{text}");
    assert!(text.contains("phase-T-001-claude"), "{text}");
    assert!(text.contains("T-002 [blocked] level 3"), "{text}");
    assert!(text.contains("T-002: waits on the owner"), "{text}");
    assert!(
        text.contains("Config: phase.toml matches the accepted copy"),
        "{text}"
    );
    assert!(text.contains("Integrity: ok"), "{text}");
    assert!(text.contains("Next:"), "{text}");
}

#[test]
fn start_freezes_the_models_and_status_lists_them_per_level() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();

    // phase.toml sets levels 1 to 3; level 4 comes from phase (DEC-067).
    let state = fx.state();
    let own = vec![AgentSpec {
        runner: Runner::Claude,
        model: "claude-test".to_owned(),
        effort: None,
    }];
    for level in [1, 2, 3] {
        assert_eq!(state.agent_levels.get(&level), Some(&own));
    }
    assert_eq!(state.agent_levels.get(&4), Some(&phase::levels::builtin(4)));

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let text = human_output(&report);
    assert!(text.contains("Models:"), "{text}");
    assert!(
        text.contains("  level 1: claude claude-test [set in phase.toml]\n"),
        "{text}"
    );
    assert!(
        text.contains("  level 4: claude claude-opus-5-6 (xhigh)\n"),
        "{text}"
    );
    assert!(!text.contains("old default models"), "{text}");
    assert_eq!(
        report.data["config"]["overridden_levels"],
        json!([1, 2, 3]),
        "{}",
        report.data
    );
    assert_eq!(report.data["config"]["ignored_levels"], json!([]));
}

#[test]
fn status_shows_the_frozen_models_and_names_old_defaults_in_phase_toml() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();

    // A newer phase with other built-in models must not change the running cycle.
    fx.edit_state(|state| {
        state.agent_levels.insert(
            4,
            vec![AgentSpec {
                runner: Runner::Claude,
                model: "older-model".to_owned(),
                effort: None,
            }],
        );
    });
    // Level 1 holds the list an older phase init wrote: it counts as not set.
    fx.write(
        "phase.toml",
        &PHASE_TOML.replace(
            r#"agents.levels.1 = [{ runner = "claude", model = "claude-test" }]"#,
            r#"agents.levels.1 = [{ runner = "claude", model = "claude-haiku-5-5", effort = "xhigh" }]"#,
        ),
    );

    let text = human_output(&status_run_in(&fx.repo(), &todo).unwrap());
    assert!(text.contains("  level 4: claude older-model\n"), "{text}");
    assert!(
        text.contains("still lists the old default models of level 1"),
        "{text}"
    );
}

/// Starts a cycle with one blocked and one open task, defers both, and moves
/// the cycle to `phase`.
fn deferred_cycle(fx: &Fixture, todo: &FakeTodo, phase: PhaseKind) {
    start(fx, todo, &[], &[]).unwrap();
    fx.edit_state(|state| {
        state.phase = phase;
        for id in ["T-001", "T-002"] {
            state.deferred.push(Deferral {
                task_id: id.to_string(),
                reason: "needs a hand check".to_string(),
                at: "2026-12-15T00:00:00Z".to_string(),
                by: None,
            });
        }
    });
}

const CLOSE_BLOCKED: &str = "todo done T-001 --from-blocked --no-verify --force --commit HEAD --note \"<what the hand check showed>\" --agent <agent>";
const CLOSE_OPEN: &str = "todo done T-002 --no-verify --force --commit HEAD --note \"<what the hand check showed>\" --agent <agent>";

#[test]
fn live_test_status_names_the_command_that_closes_each_deferred_task() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "blocked", 2), task("T-002", "open", 2)]);
    deferred_cycle(&fx, &todo, PhaseKind::LiveTest);

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    // A blocked task: `--from-blocked`; an open one: none.
    let deferred = envelope["data"]["deferred"].as_array().unwrap();
    assert_eq!(deferred[0]["task_id"], "T-001");
    assert_eq!(deferred[0]["close_command"], CLOSE_BLOCKED);
    assert_eq!(deferred[1]["task_id"], "T-002");
    assert_eq!(deferred[1]["close_command"], CLOSE_OPEN);
    assert!(!CLOSE_OPEN.contains("--from-blocked"));

    let text = human_output(&report);
    assert!(
        text.contains(&format!("  close after the hand check: {CLOSE_BLOCKED}")),
        "{text}"
    );
    assert!(
        text.contains(&format!("  close after the hand check: {CLOSE_OPEN}")),
        "{text}"
    );
    let reason = text.find("T-001: needs a hand check").unwrap();
    assert!(text.find(CLOSE_BLOCKED).unwrap() > reason, "{text}");

    let next: Vec<&str> = envelope["next"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap())
        .collect();
    assert!(next.contains(&CLOSE_BLOCKED), "{next:?}");
    assert!(next.contains(&CLOSE_OPEN), "{next:?}");
}

#[test]
fn live_test_status_names_no_close_command_for_a_finished_deferred_task() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "blocked", 2), task("T-002", "open", 2)]);
    deferred_cycle(&fx, &todo, PhaseKind::LiveTest);
    todo.finish("T-002", "owner");

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    let deferred = envelope["data"]["deferred"].as_array().unwrap();
    assert_eq!(deferred[0]["close_command"], CLOSE_BLOCKED);
    assert!(deferred[1]["close_command"].is_null());
    assert!(
        !report.human.contains("todo done T-002"),
        "{}",
        report.human
    );
}

#[test]
fn status_in_other_phases_shows_no_close_command() {
    for phase in [
        PhaseKind::Code,
        PhaseKind::Test,
        PhaseKind::Build,
        PhaseKind::Done,
    ] {
        let fx = Fixture::new();
        let todo = FakeTodo::with(&[task("T-001", "blocked", 2), task("T-002", "open", 2)]);
        deferred_cycle(&fx, &todo, phase);

        let report = status_run_in(&fx.repo(), &todo).unwrap();
        let envelope = json_envelope(&report);

        let deferred = envelope["data"]["deferred"].as_array().unwrap();
        assert_eq!(deferred.len(), 2, "{phase}");
        assert!(
            deferred.iter().all(|d| d["close_command"].is_null()),
            "{phase}"
        );
        assert!(
            !report.human.contains("close after the hand check"),
            "{phase}"
        );
        assert!(
            !envelope["next"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item.as_str().unwrap().starts_with("todo done")),
            "{phase}"
        );
    }
}

#[test]
fn status_shows_landed_and_left_tasks_in_human_and_json() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", 1),
        task("T-002", "open", 1),
        task("T-003", "open", 1),
    ]);
    start(&fx, &todo, &[], &[]).unwrap();
    let full_sha = "0123456789abcdef0123456789abcdef01234567";
    let other_sha = "fedcba9876543210fedcba9876543210fedcba98";
    fx.edit_state(|state| {
        // T-001 landed and its worktree left; T-002 landed but not left yet.
        state
            .lands
            .push(land("T-001", full_sha, Some("2026-12-16T00:01:00Z")));
        state.lands.push(land("T-002", other_sha, None));
    });
    todo.finish("T-001", "phase-T-001-claude");

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let text = human_output(&report);

    let row_text = |id: &str| {
        text.lines()
            .find(|candidate| candidate.contains(&format!("{id} [")))
            .unwrap_or_else(|| panic!("no row for {id}: {text}"))
            .to_string()
    };
    assert!(
        row_text("T-001").ends_with(" · landed 01234567 · left"),
        "{text}"
    );
    assert!(row_text("T-002").ends_with(" · landed fedcba98"), "{text}");
    assert!(!row_text("T-002").contains(" · left"), "{text}");
    assert!(!row_text("T-003").contains(" · landed"), "{text}");

    let tasks = report.data["tasks"].as_array().unwrap();
    let row = |id: &str| tasks.iter().find(|t| t["id"] == id).unwrap();
    assert_eq!(row("T-001")["landed"], full_sha);
    assert_eq!(row("T-001")["left"], true);
    assert_eq!(row("T-002")["landed"], other_sha);
    assert_eq!(row("T-002")["left"], false);
    assert!(row("T-003")["landed"].is_null());
    assert_eq!(row("T-003")["left"], false);
}

fn step(name: &str, status: StepStatus, seconds: f64) -> StepResult {
    StepResult {
        name: name.to_string(),
        status,
        seconds,
    }
}

fn run(sha: &str, duration_ms: u64, outcome: StampOutcome, steps: Vec<StepResult>) -> RunRecord {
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
fn runs_block(text: &str) -> Vec<String> {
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

#[test]
fn status_shows_the_last_run_of_each_target_with_its_steps() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    let sha = fx.head();
    let short = &sha[..8];
    fx.edit_state(|state| {
        state.runs.record_test(run(
            &sha,
            738_000,
            StampOutcome::Fail,
            vec![
                step("lint", StepStatus::Ok, 0.5),
                step("unit", StepStatus::Failed, 3.0),
                step("docs", StepStatus::Skipped, 0.0),
                step("slow", StepStatus::Ok, 246.0),
            ],
        ));
        state
            .runs
            .record_build(run(&sha, 90_000, StampOutcome::Pass, Vec::new()));
    });

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert_eq!(
        runs_block(&report.human),
        vec![
            format!(
                "  test: failed in 12.3 min at {short} (steps: 2 ok, 1 failed: unit, 1 skipped; slowest: slow 4.1 min)"
            ),
            format!("  build: passed in 1.5 min at {short}"),
        ],
        "{}",
        report.human
    );
    assert_eq!(report.data["runs"]["test"]["duration_ms"], 738_000);
    assert_eq!(report.data["runs"]["test"]["outcome"], "fail");
    assert_eq!(report.data["runs"]["test"]["steps"][1]["name"], "unit");
    assert_eq!(report.data["runs"]["test"]["steps"][1]["status"], "failed");
    assert_eq!(report.data["runs"]["build"]["outcome"], "pass");
    assert!(report.data["runs"]["build"].get("steps").is_none());
}

#[test]
fn status_runs_block_names_the_number_of_steps_that_passed_only_alone() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    let sha = fx.head();
    let short = &sha[..8];
    fx.edit_state(|state| {
        state.runs.record_test(run(
            &sha,
            120_000,
            StampOutcome::Pass,
            vec![
                step("unit", StepStatus::Failed, 3.0),
                step("api", StepStatus::Failed, 5.0),
                step("lint", StepStatus::Ok, 1.0),
            ],
        ));
        state.runs.test_retry = Some(RetryRecord {
            passed_only_alone: vec!["unit".to_string(), "api".to_string()],
            duration_ms: 4_500,
        });
    });

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert_eq!(
        runs_block(&report.human),
        vec![format!(
            "  test: passed in 2.0 min at {short} (steps: 1 ok, 2 failed: unit, api; slowest: api 5.0 s); 2 steps passed only alone (retry alone 4.5 s)"
        )],
        "{}",
        report.human
    );
    assert_eq!(
        report.data["runs"]["test_retry"]["passed_only_alone"],
        json!(["unit", "api"])
    );
    assert_eq!(report.data["runs"]["test_retry"]["duration_ms"], 4_500);

    // Singular phrasing for one step.
    fx.edit_state(|state| {
        state.runs.test_retry = Some(RetryRecord {
            passed_only_alone: vec!["unit".to_string()],
            duration_ms: 1_200,
        });
    });
    let one = status_run_in(&fx.repo(), &todo).unwrap();
    assert!(
        runs_block(&one.human)[0].ends_with("; 1 step passed only alone (retry alone 1.2 s)"),
        "{}",
        one.human
    );

    // No note when the second run had zero steps passing only alone.
    fx.edit_state(|state| {
        state.runs.test_retry = Some(RetryRecord {
            passed_only_alone: Vec::new(),
            duration_ms: 1_000,
        });
    });
    let none = status_run_in(&fx.repo(), &todo).unwrap();
    assert!(
        !runs_block(&none.human)[0].contains("passed only alone"),
        "{}",
        none.human
    );
}

#[test]
fn status_run_lines_without_steps_end_after_the_sha() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    let sha = fx.head();
    let short = &sha[..8];
    fx.edit_state(|state| {
        state
            .runs
            .record_build(run(&sha, 90_000, StampOutcome::Pass, Vec::new()));
        state
            .runs
            .record_live_check(run(&sha, 4_000, StampOutcome::Fail, Vec::new()));
    });

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert_eq!(
        runs_block(&report.human),
        vec![
            format!("  build: passed in 1.5 min at {short}"),
            format!("  live-check: failed in 4.0 s at {short}"),
        ],
        "{}",
        report.human
    );
    assert!(!report.human.contains("(steps:"), "{}", report.human);
    assert!(report.data["runs"]["live_check"].get("steps").is_none());
}

#[test]
fn status_leaves_out_the_runs_block_when_nothing_ran() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert!(!report.human.contains("Runs:"), "{}", report.human);
    assert_eq!(report.data["runs"], json!({}));
}

/// A baseline recorded on `sha` with the given failing steps, accepted or proposed.
fn recorded_baseline(sha: &str, failed: &[&str], accepted: bool) -> Baseline {
    Baseline {
        sha: sha.to_string(),
        at: "2026-12-16T10:00:00Z".to_string(),
        failed_steps: ids(failed),
        step_count: 4,
        duration_ms: 90_000,
        accepted_at: accepted.then(|| "2026-12-16T11:00:00Z".to_string()),
    }
}

#[test]
fn status_shows_a_proposed_baseline_with_its_failing_steps_and_next_commands() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    let sha = fx.head();
    fx.edit_state(|state| {
        state.baseline = Some(recorded_baseline(&sha, &["api", "integration"], false));
    });

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert!(
        report.human.contains(&format!(
            "Baseline at {}: not accepted (owner: phase baseline accept)\n2 failing steps: api, integration",
            &sha[..8]
        )),
        "{}",
        report.human
    );
    assert_eq!(report.data["baseline"]["sha"], sha.as_str());
    assert_eq!(
        report.data["baseline"]["failed_steps"],
        json!(["api", "integration"])
    );
    assert!(report.data["baseline"]["accepted_at"].is_null());
    assert!(
        report.next.iter().any(|cmd| cmd == "phase baseline accept"),
        "{:?}",
        report.next
    );
    for step in ["api", "integration"] {
        let hint = format!("todo add --title \"Fix {step}\" ...");
        assert!(report.next.contains(&hint), "{:?}", report.next);
    }
}

#[test]
fn status_shows_an_accepted_baseline_without_the_accept_command() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    let sha = fx.head();
    fx.edit_state(|state| {
        state.baseline = Some(recorded_baseline(&sha, &["api"], true));
    });

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert!(
        report.human.contains(&format!(
            "Baseline at {}: accepted\n1 failing step: api",
            &sha[..8]
        )),
        "{}",
        report.human
    );
    assert!(!report.human.contains("not accepted"), "{}", report.human);
    assert!(report.data["baseline"]["accepted_at"].is_string());
    assert!(
        !report.next.iter().any(|cmd| cmd == "phase baseline accept"),
        "{:?}",
        report.next
    );
    assert!(
        report
            .next
            .contains(&"todo add --title \"Fix api\" ...".to_string()),
        "{:?}",
        report.next
    );
}

#[test]
fn status_leaves_out_the_baseline_when_none_was_recorded() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert!(!report.human.contains("Baseline at"), "{}", report.human);
    assert!(!report.human.contains("failing step"), "{}", report.human);
    assert!(report.data["baseline"].is_null(), "{:?}", report.data);
    assert!(
        !report
            .next
            .iter()
            .any(|cmd| cmd == "phase baseline accept" || cmd.starts_with("todo add --title")),
        "{:?}",
        report.next
    );
}

#[test]
fn status_names_at_most_ten_failing_steps_and_counts_the_rest() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    let sha = fx.head();
    let names: Vec<String> = (1..=12).map(|n| format!("step{n:02}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    fx.edit_state(|state| {
        state.baseline = Some(recorded_baseline(&sha, &refs, false));
    });

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert!(
        report.human.lines().any(|line| line
            == "12 failing steps: step01, step02, step03, step04, step05, step06, step07, step08, step09, step10, and 2 more"),
        "{}",
        report.human
    );
}

#[test]
fn status_shows_stale_stamps_and_config_differences() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    let old_head = fx.head();
    fx.edit_state(|state| {
        state.phase = PhaseKind::Test;
        state.test_stamp = Some(stamp(&old_head, StampOutcome::Pass));
    });

    let fresh = status::collect_with_dossier(&fx.repo(), &todo, &FakeDossier::default()).unwrap();
    assert!(fresh.stamps.test.as_ref().unwrap().fresh);
    assert!(fresh.gates.can_advance, "{:?}", fresh.gates);

    fx.write("src/lib.rs", "pub fn a() {}\npub fn b() {}\n");
    fx.commit("source change");
    fx.write(
        "phase.toml",
        "live_check_cmd = \"echo changed\"\nblocked_in_code = [\"^make\"]\n",
    );

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let data = &report.data;
    assert_eq!(data["stamps"]["test"]["fresh"], false);
    let stale: Vec<&str> = data["stamps"]["test"]["stale_paths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    assert!(stale.contains(&"src/lib.rs"), "{stale:?}");
    assert_eq!(data["gates"]["can_advance"], false);

    assert_eq!(data["config"]["has_accepted"], true);
    assert_eq!(data["config"]["has_working"], true);
    assert_eq!(data["config"]["has_loosening"], true);
    let kinds: Vec<(&str, &str)> = data["config"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["key"].as_str().unwrap(), c["kind"].as_str().unwrap()))
        .collect();
    assert!(
        kinds.contains(&("live_check_cmd", "loosening")),
        "{kinds:?}"
    );
    assert!(
        kinds.contains(&("blocked_in_code", "stricter")),
        "{kinds:?}"
    );
    assert!(report.human.contains("stale: "), "{}", report.human);
    assert!(
        report.human.contains("phase config accept"),
        "{}",
        report.human
    );
}

#[test]
fn status_counts_stale_files_and_names_a_single_stale_file() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    let stamped_head = fx.head();
    let short = &stamped_head[..8];
    fx.edit_state(|state| {
        state.phase = PhaseKind::Test;
        state.test_stamp = Some(stamp(&stamped_head, StampOutcome::Pass));
    });

    // One changed file is named on the stamp line.
    fx.write("src/lib.rs", "pub fn a() {}\npub fn b() {}\n");
    fx.commit("one file");
    let one = status_run_in(&fx.repo(), &todo).unwrap();
    assert!(
        one.human
            .contains(&format!("  test: pass at {short} (stale: src/lib.rs)")),
        "{}",
        one.human
    );

    // Two or more changed files are counted; the active-cycle report stays full
    // otherwise (Models and Build cache remain).
    fx.write("src/other.rs", "pub fn c() {}\n");
    fx.commit("second file");
    let two = status_run_in(&fx.repo(), &todo).unwrap();
    assert!(
        two.human.contains(&format!(
            "  test: pass at {short} (stale: 2 files changed since)"
        )),
        "{}",
        two.human
    );
    // The gate blocker below still names the files that hold up the cycle.
    let stamps = two.human.split("Gates (").next().unwrap();
    assert!(!stamps.contains("src/other.rs"), "{}", two.human);
    assert!(two.human.contains("Models:"), "{}", two.human);
    assert!(two.human.contains("Build cache:"), "{}", two.human);
    assert!(
        !two.human.contains("phase status --full"),
        "active cycles keep the normal report: {}",
        two.human
    );

    // With --full, stale files are listed; stamps with different lists get their
    // own lines while stamps with the same list share one.
    let second_head = fx.head();
    fx.edit_state(|state| {
        state.build_stamp = Some(stamp(&stamped_head, StampOutcome::Pass));
        state.live_stamp = Some(stamp(&second_head, StampOutcome::Pass));
    });
    fx.write("src/third.rs", "pub fn d() {}\n");
    fx.write("src/fourth.rs", "pub fn e() {}\n");
    fx.commit("more files");

    let full = status::run_in_args(
        &fx.repo(),
        &todo,
        &FakeDossier::default(),
        &StatusArgs {
            full: true,
            ..StatusArgs::default()
        },
    )
    .unwrap();
    assert!(
        full.human.contains(
            "  stale files (test, build): src/fourth.rs, src/lib.rs, src/other.rs, src/third.rs"
        ),
        "{}",
        full.human
    );
    assert!(
        full.human
            .contains("  stale files (live-check): src/fourth.rs, src/third.rs"),
        "{}",
        full.human
    );
}

#[test]
fn status_in_done_with_84_stale_files_is_short_and_full_lists_them_once() {
    let fx = Fixture::new();
    configure(
        &fx,
        &format!("{PHASE_TOML}test_cmd = \"cargo test\"\npresets = [\"rust\"]\n"),
    );
    let todo = FakeTodo::with(&[
        task("T-001", "done", 2),
        task("T-002", "done", 2),
        task("T-003", "blocked", 2),
        task("T-004", "done", 2),
    ]);
    start(&fx, &todo, &[], &[]).unwrap();
    let stamped_head = fx.head();
    let short = &stamped_head[..8];
    fx.edit_state(|state| {
        state.phase = PhaseKind::Done;
        state.outcome = Some(CycleOutcome::Clean);
        state.open_at_start = ids(&["T-001", "T-002", "T-003", "T-004"]);
        state.test_stamp = Some(stamp(&stamped_head, StampOutcome::Pass));
        state.build_stamp = Some(stamp(&stamped_head, StampOutcome::Pass));
        state.live_stamp = Some(stamp(&stamped_head, StampOutcome::Pass));
        state
            .runs
            .record_test(run(&stamped_head, 12_000, StampOutcome::Pass, Vec::new()));
        state.deferred.push(Deferral {
            task_id: "T-003".to_string(),
            reason: "needs hand check".to_string(),
            at: "2026-12-16T00:00:00Z".to_string(),
            by: None,
        });
        state.deferred.push(Deferral {
            task_id: "T-002".to_string(),
            reason: "already closed".to_string(),
            at: "2026-12-16T00:00:00Z".to_string(),
            by: None,
        });
        state.adopted.push(Adoption {
            task_id: "T-004".to_string(),
            title: "Task T-004".to_string(),
            phase: PhaseKind::Code,
            reason: "closed by owner".to_string(),
            at: "2026-12-16T00:00:00Z".to_string(),
        });
    });

    for n in 1..=84 {
        fx.write(
            &format!("src/changed_{n:02}.rs"),
            &format!("pub fn f{n}() {{}}\n"),
        );
    }
    fx.commit("84 changed files");

    let short_report = status_run_in(&fx.repo(), &todo).unwrap();
    let short_text = human_output(&short_report);
    assert!(
        short_text.len() < 2_000,
        "short DONE report was {} chars:\n{short_text}",
        short_text.len()
    );
    assert!(short_text.starts_with("Phase: DONE"), "{short_text}");
    assert!(short_text.contains("Outcome: clean"), "{short_text}");
    assert!(short_text.contains("Scope: all tasks"), "{short_text}");
    assert!(
        short_text.contains(&format!(
            "Stamps: test pass at {short} (stale: 84 files changed since) · build pass at {short} (stale: 84 files changed since) · live-check pass at {short} (stale: 84 files changed since)"
        )),
        "{short_text}"
    );
    assert!(
        short_text.contains("Tasks: 3 finished, 1 unfinished"),
        "{short_text}"
    );
    assert!(
        short_text.contains("  T-003: needs hand check"),
        "{short_text}"
    );
    assert!(
        !short_text.contains("T-002: already closed"),
        "finished deferred task should be omitted in short DONE:\n{short_text}"
    );
    assert!(
        !short_text.contains("T-004: closed by owner"),
        "finished adopted task should be omitted in short DONE:\n{short_text}"
    );
    assert!(
        short_text.contains("warning: the next `phase start` refuses when it finds these tests"),
        "{short_text}"
    );
    assert!(short_text.contains("Integrity: ok"), "{short_text}");
    assert!(
        short_report
            .human
            .lines()
            .last()
            .is_some_and(|line| line.contains("phase status --full")),
        "{}",
        short_report.human
    );
    assert!(
        short_text.contains("Next:\n  - phase start"),
        "{short_text}"
    );
    assert!(!short_text.contains("Runs:"), "{short_text}");
    assert!(!short_text.contains("Models:"), "{short_text}");
    assert!(!short_text.contains("Build cache:"), "{short_text}");
    assert!(!short_text.contains("src/changed_42.rs"), "{short_text}");

    // JSON still carries stale_paths for every stamp.
    let envelope = json_envelope(&short_report);
    for key in ["test", "build", "live"] {
        let paths = envelope["data"]["stamps"][key]["stale_paths"]
            .as_array()
            .unwrap();
        assert_eq!(paths.len(), 84, "{key}");
    }

    // --full prints the full report and lists the 84 files once across all three stamps.
    let full_report = status::run_in_args(
        &fx.repo(),
        &todo,
        &FakeDossier::default(),
        &StatusArgs {
            full: true,
            ..StatusArgs::default()
        },
    )
    .unwrap();
    assert!(
        full_report
            .human
            .contains("  stale files (test, build, live-check): src/changed_01.rs"),
        "{}",
        full_report.human
    );
    assert_eq!(
        full_report.human.matches("src/changed_42.rs").count(),
        1,
        "each stale file must appear only once in --full"
    );
    assert!(full_report.human.contains("Runs:"), "{}", full_report.human);
    assert!(
        full_report.human.contains("Models:"),
        "{}",
        full_report.human
    );
    assert!(
        full_report.human.contains("Build cache:"),
        "{}",
        full_report.human
    );
    assert!(
        !full_report.human.contains("phase status --full"),
        "{}",
        full_report.human
    );
}

#[test]
fn status_in_off_is_short_by_default_and_full_with_flag() {
    let fx = Fixture::new();
    configure(
        &fx,
        &format!("{PHASE_TOML}test_cmd = \"cargo test\"\npresets = [\"rust\"]\n"),
    );

    let short = status_run_in(&fx.repo(), &FakeTodo::default()).unwrap();
    let short_text = human_output(&short);
    assert!(short_text.starts_with("Phase: OFF"), "{short_text}");
    assert!(short_text.contains("Stamps: none"), "{short_text}");
    assert!(
        short_text.contains("warning: the next `phase start` refuses when it finds these tests"),
        "{short_text}"
    );
    assert!(short_text.contains("Integrity: ok"), "{short_text}");
    assert!(
        short
            .human
            .lines()
            .last()
            .is_some_and(|line| line.contains("phase status --full")),
        "{}",
        short.human
    );
    assert!(
        short_text.contains("Next:\n  - phase start"),
        "{short_text}"
    );
    assert!(!short_text.contains("Models:"), "{short_text}");
    assert!(!short_text.contains("Build cache:"), "{short_text}");

    let full = status::run_in_args(
        &fx.repo(),
        &FakeTodo::default(),
        &FakeDossier::default(),
        &StatusArgs {
            full: true,
            ..StatusArgs::default()
        },
    )
    .unwrap();
    assert!(full.human.contains("Models:"), "{}", full.human);
    assert!(full.human.contains("Build cache:"), "{}", full.human);
    assert!(
        !full.human.contains("phase status --full"),
        "{}",
        full.human
    );
}

#[test]
fn status_without_a_cycle_points_to_start() {
    let fx = Fixture::new();
    let report = status_run_in(&fx.repo(), &FakeTodo::default()).unwrap();
    assert_eq!(report.data["phase"], "OFF");
    assert_eq!(report.data["gates"]["checked"], false);
    assert_eq!(report.data["config"]["source"], "working");
    assert_eq!(report.next, ["phase start".to_string()]);
    assert!(report.human.starts_with("Phase: OFF"), "{}", report.human);
}

#[test]
fn status_skips_custom_gate_commands_unless_run_is_chosen() {
    let fx = Fixture::new();
    let cmd = if cfg!(windows) {
        "type nul > marker.txt"
    } else {
        "touch marker.txt"
    };
    fx.write(
        "phase.toml",
        &format!("{PHASE_TOML}unmerged_cmd = \"{cmd}\"\n"),
    );
    fx.commit("configure unmerged_cmd");
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    let marker = fx.root.join("marker.txt");

    // phase status does not run the custom command; it notes that it did not (DEC-032).
    let report = status_run_in(&fx.repo(), &todo).unwrap();
    assert!(!marker.exists(), "phase status must not run unmerged_cmd");
    let notes = report.data["gates"]["notes"].as_array().unwrap();
    assert!(
        notes.iter().any(|note| note
            .as_str()
            .is_some_and(|text| text.starts_with("unmerged_cmd: not run"))),
        "{notes:?}"
    );
    assert!(
        report.human.contains("  note: unmerged_cmd: not run"),
        "{}",
        report.human
    );

    // phase status --gates runs it.
    status::run_in_with_options(
        &fx.repo(),
        &todo,
        &FakeDossier::default(),
        false,
        CustomCommands::Run,
    )
    .unwrap();
    assert!(
        marker.exists(),
        "phase status --gates must run unmerged_cmd"
    );
}

#[test]
fn start_report_prints_human_and_json() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    let report = start(&fx, &todo, &[], &["T-009"]).unwrap();

    let text = human_output(&report);
    assert!(text.contains("Started cycle"), "{text}");
    assert!(text.contains("Scope: all tasks; excluding T-009"), "{text}");
    assert!(text.contains("T-001"), "{text}");

    let envelope = json_envelope(&report);
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["command"], "start");
    assert_eq!(envelope["data"]["phase"], "CODE");
    assert_eq!(envelope["next"], json!(["phase status"]));
}

#[test]
fn start_names_deferred_checks_pending_from_earlier_tasks() {
    let fx = Fixture::new();
    let mut todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    todo.pending = vec!["T-004".to_string()];

    let report = start(&fx, &todo, &[], &[]).unwrap();

    let text = human_output(&report);
    assert!(
        text.contains(
            "Deferred checks pending from tasks finished before this cycle (1): T-004; they are not run by phase run test unless deferred_checks = \"all\" (todo show T-004)"
        ),
        "{text}"
    );

    let envelope = json_envelope(&report);
    assert_eq!(
        envelope["data"]["deferred_checks_pending"],
        json!(["T-004"])
    );
}

#[test]
fn start_has_no_deferred_checks_line_when_none_are_pending() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);

    let report = start(&fx, &todo, &[], &[]).unwrap();

    let text = human_output(&report);
    assert!(!text.contains("Deferred checks pending"), "{text}");

    let envelope = json_envelope(&report);
    assert_eq!(envelope["data"]["deferred_checks_pending"], json!([]));
}

// ---------------------------------------------------------------------------
// test_cmd that runs the whole suite (T-171)
// ---------------------------------------------------------------------------

/// Replaces phase.toml with `body` and commits it on top of the fixture's first commit.
fn configure(fx: &Fixture, body: &str) {
    fx.write("phase.toml", body);
    fx.commit("configure test_cmd");
    // Only the owner accepts a first file with `enforce = false` (DEC-079).
    accepted::write_accepted_bytes(&fx.repo(), body.as_bytes()).unwrap();
}

#[test]
fn start_warns_when_test_cmd_runs_the_whole_suite() {
    let fx = Fixture::new();
    configure(
        &fx,
        "live_check_cmd = \"echo ok\"\ntest_cmd = \"cargo test\"\npresets = [\"rust\"]\n[test_select]\nenforce = false\n",
    );

    let report = start(&fx, &FakeTodo::default(), &[], &[]).unwrap();

    let warnings = report.data["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{}", report.data);
    let text = warnings[0].as_str().unwrap();
    assert!(
        text.starts_with("test_cmd runs the whole suite (`cargo test` has no target flag"),
        "{text}"
    );
    assert!(
        text.ends_with("give it PHASE_CHANGED_FILES to test only the changed code (README)"),
        "{text}"
    );
    assert!(
        human_output(&report).contains("warning: test_cmd runs the whole suite"),
        "{}",
        report.human
    );
}

#[test]
fn start_does_not_warn_for_a_script_test_cmd() {
    let fx = Fixture::new();
    configure(
        &fx,
        "live_check_cmd = \"echo ok\"\ntest_cmd = \"./scripts/test.sh\"\npresets = [\"rust\"]\n[test_select]\nenforce = false\n",
    );

    let report = start(&fx, &FakeTodo::default(), &[], &[]).unwrap();

    assert_eq!(report.data["warnings"], json!([]));
    assert!(!report.human.contains("warning:"), "{}", report.human);
}

#[test]
fn start_does_not_warn_when_test_cmd_uses_the_changed_files() {
    let fx = Fixture::new();
    configure(
        &fx,
        "live_check_cmd = \"echo ok\"\ntest_cmd = 'if [ -n \"$PHASE_CHANGED_FILES\" ]; then cargo test -p phase; else cargo test; fi'\npresets = [\"rust\"]\n[test_select]\nenforce = false\n",
    );

    let report = start(&fx, &FakeTodo::default(), &[], &[]).unwrap();

    assert_eq!(report.data["warnings"], json!([]));
}

#[test]
fn start_does_not_warn_when_test_cmd_uses_phase_changed_since() {
    let fx = Fixture::new();
    configure(
        &fx,
        "live_check_cmd = \"echo ok\"\ntest_cmd = 'if [ -n \"$PHASE_CHANGED_SINCE\" ]; then cargo test -p phase; else cargo test; fi'\npresets = [\"rust\"]\n[test_select]\nenforce = false\n",
    );

    let report = start(&fx, &FakeTodo::default(), &[], &[]).unwrap();

    assert_eq!(report.data["warnings"], json!([]));
}

#[test]
fn start_does_not_warn_with_test_scope_all() {
    let fx = Fixture::new();
    configure(
        &fx,
        "live_check_cmd = \"echo ok\"\ntest_cmd = \"cargo test\"\npresets = [\"rust\"]\ntest_scope = \"all\"\n[test_select]\nenforce = false\n",
    );

    let report = start(&fx, &FakeTodo::default(), &[], &[]).unwrap();

    assert_eq!(report.data["warnings"], json!([]));
}

#[test]
fn status_warns_when_test_cmd_runs_the_whole_suite() {
    let fx = Fixture::new();
    configure(
        &fx,
        "live_check_cmd = \"echo ok\"\ntest_cmd = \"cargo test\"\npresets = [\"rust\"]\n[test_select]\nenforce = false\n",
    );

    let report = status_run_in(&fx.repo(), &FakeTodo::default()).unwrap();

    let warnings = report.data["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{}", report.data);
    assert!(
        human_output(&report).contains("warning: test_cmd runs the whole suite"),
        "{}",
        report.human
    );
}

#[test]
fn the_whole_suite_warning_is_gone_where_the_rule_applies() {
    let fx = Fixture::new();
    // No Cargo.toml, so the repository has no Rust tests and the start is allowed.
    configure(
        &fx,
        &format!("{PHASE_TOML}test_cmd = \"cargo test\"\npresets = [\"rust\"]\n"),
    );
    let todo = FakeTodo::default();

    let report = start(&fx, &todo, &[], &[]).unwrap();
    assert_eq!(report.data["warnings"], json!([]));
    assert_eq!(fx.state().test_rule, Some(TestRule::default()));
    let status = status_run_in(&fx.repo(), &todo).unwrap();
    assert_eq!(status.data["warnings"], json!([]));

    // A cycle that an older phase started keeps its warning.
    fx.edit_state(|state| state.test_rule = None);
    let status = status_run_in(&fx.repo(), &todo).unwrap();
    let warnings = status.data["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{}", status.data);
    assert!(
        warnings[0]
            .as_str()
            .unwrap()
            .starts_with("test_cmd runs the whole suite"),
        "{}",
        status.data
    );
}

// ---------------------------------------------------------------------------
// set and off: owner only
// ---------------------------------------------------------------------------

#[test]
fn set_without_force_or_reason_is_invalid() {
    let fx = Fixture::new();
    let no_force = SetArgs {
        phase: PhaseName::Done,
        force: false,
        reason: Some("ship".to_string()),
    };
    let err = run_in(&Lifecycle::Set(&no_force), &fx.repo(), &FakeTodo::default()).unwrap_err();
    assert_refused(&err, "invalid_args");
    assert!(
        err.fixes()[0].starts_with("phase set done --force"),
        "{err:?}"
    );

    let no_reason = SetArgs {
        phase: PhaseName::Done,
        force: true,
        reason: Some("   ".to_string()),
    };
    let err = run_in(
        &Lifecycle::Set(&no_reason),
        &fx.repo(),
        &FakeTodo::default(),
    )
    .unwrap_err();
    assert_refused(&err, "invalid_args");
    assert_eq!(fx.state().phase, PhaseKind::Off);
}

// `set --force` needs an interactive terminal, so these tests check the notes
// it prints through `forced_set_notes`, the function `set` calls (GitHub #22).

const TEST_NOTE_PREFIX: &str =
    "note: there is no fresh passing test stamp; phase run build refuses without one.";
const TEST_FIX_PREFIX: &str = "to get one: phase set test --force --reason";
const BUILD_NOTE_PREFIX: &str =
    "note: there is no fresh passing build stamp; phase run live-check refuses without one.";
const BUILD_FIX_PREFIX: &str = "to get one: phase set build --force --reason";

#[test]
fn forced_build_without_a_test_stamp_prints_the_note() {
    let fx = Fixture::new();
    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();

    let notes = forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::Build);

    assert_eq!(notes.len(), 2, "{notes:?}");
    assert_eq!(notes[0], TEST_NOTE_PREFIX);
    assert!(notes[1].starts_with(TEST_FIX_PREFIX), "{notes:?}");
    assert!(
        notes[1].contains("phase run test (green), then phase advance"),
        "{notes:?}"
    );
}

#[test]
fn forced_build_with_a_fresh_test_stamp_prints_no_note() {
    let fx = Fixture::new();
    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| state.test_stamp = Some(stamp(&head, StampOutcome::Pass)));

    assert!(forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::Build).is_empty());
}

#[test]
fn forced_build_with_a_stale_or_failed_test_stamp_prints_the_note() {
    let fx = Fixture::new();
    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| state.test_stamp = Some(stamp(&head, StampOutcome::Fail)));
    assert_eq!(
        forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::Build)[0],
        TEST_NOTE_PREFIX
    );

    fx.edit_state(|state| state.test_stamp = Some(stamp(&head, StampOutcome::Pass)));
    fx.write("src/lib.rs", "pub fn b() {}\n");
    fx.commit("change code after the tests passed");
    assert_eq!(
        forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::Build)[0],
        TEST_NOTE_PREFIX
    );
}

#[test]
fn forced_live_test_needs_a_fresh_build_stamp_too() {
    let fx = Fixture::new();
    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| state.test_stamp = Some(stamp(&head, StampOutcome::Pass)));

    let notes = forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::LiveTest);
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert_eq!(notes[0], BUILD_NOTE_PREFIX);
    assert!(notes[1].starts_with(BUILD_FIX_PREFIX), "{notes:?}");

    fx.edit_state(|state| state.build_stamp = Some(stamp(&head, StampOutcome::Pass)));
    assert!(forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::LiveTest).is_empty());
    assert!(forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::Done).is_empty());
}

#[test]
fn forced_done_without_stamps_names_both_runs() {
    let fx = Fixture::new();
    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();

    let notes = forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::Done);

    assert_eq!(notes.len(), 4, "{notes:?}");
    assert_eq!(notes[0], TEST_NOTE_PREFIX);
    assert_eq!(notes[2], BUILD_NOTE_PREFIX);
    assert!(notes[3].starts_with(BUILD_FIX_PREFIX), "{notes:?}");
}

#[test]
fn forced_code_and_test_need_no_stamp_note() {
    let fx = Fixture::new();
    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();

    assert!(forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::Code).is_empty());
    assert!(forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::Test).is_empty());
}

const CHILD_ENV: &str = "PHASE_LIFECYCLE_OWNER_CHILD";
const CHILD_REPO_ENV: &str = "PHASE_LIFECYCLE_OWNER_REPO";

/// Runs only in the child process: tries `set` or `off` and prints the outcome.
#[test]
fn owner_probe_child() {
    let Some(action) = std::env::var_os(CHILD_ENV) else {
        return;
    };
    let repo_dir = PathBuf::from(std::env::var_os(CHILD_REPO_ENV).unwrap());
    let repo = Repo::discover(&repo_dir).unwrap();
    let todo = FakeTodo::default();
    let set_args = SetArgs {
        phase: PhaseName::Done,
        force: true,
        reason: Some("skip the gates".to_string()),
    };
    let result = match action.to_str().unwrap() {
        "set" => run_in(&Lifecycle::Set(&set_args), &repo, &todo),
        "off" => run_in(&Lifecycle::Off(&OffArgs {}), &repo, &todo),
        other => panic!("unknown probe action {other}"),
    };
    match result {
        Ok(_) => println!("OWNER_OUTCOME=ok"),
        Err(error) => {
            println!("OWNER_OUTCOME=err");
            println!("OWNER_CODE={}", error.code());
            println!("OWNER_EXIT={}", error.exit_code());
            println!("OWNER_HINT={}", error.hint().unwrap_or(""));
        }
    }
}

/// Runs the probe for `action` in a child with piped stdin and stderr.
fn probe_owner_action(action: &str, repo: &Path) -> String {
    let exe = std::env::current_exe().unwrap();
    let output = Command::new(exe)
        .args([
            "--exact",
            "owner_probe_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_ENV, action)
        .env(CHILD_REPO_ENV, repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "probe child failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The value of the `key=value` marker the child printed. libtest writes
/// `test owner_probe_child ... ` without a newline, so the first marker can
/// share a line with it; the marker is found anywhere in the line.
fn probe_value<'a>(stdout: &'a str, key: &str) -> Option<&'a str> {
    let marker = format!("{key}=");
    stdout.lines().find_map(|line| {
        line.find(&marker)
            .map(|at| line[at + marker.len()..].trim_end())
    })
}

#[test]
fn set_and_off_refuse_with_owner_required_under_piped_stdin() {
    let fx = Fixture::new();
    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();
    let before = fx.state();
    let journal_len = fx.journal().len();

    let set_out = probe_owner_action("set", &fx.root);
    assert_eq!(
        probe_value(&set_out, "OWNER_OUTCOME"),
        Some("err"),
        "{set_out}"
    );
    assert_eq!(probe_value(&set_out, "OWNER_CODE"), Some("owner_required"));
    assert_eq!(probe_value(&set_out, "OWNER_EXIT"), Some("1"));
    assert_eq!(
        probe_value(&set_out, "OWNER_HINT"),
        Some("phase set done --force --reason \"skip the gates\"")
    );

    let off_out = probe_owner_action("off", &fx.root);
    assert_eq!(
        probe_value(&off_out, "OWNER_OUTCOME"),
        Some("err"),
        "{off_out}"
    );
    assert_eq!(probe_value(&off_out, "OWNER_CODE"), Some("owner_required"));
    assert_eq!(probe_value(&off_out, "OWNER_EXIT"), Some("1"));
    assert_eq!(probe_value(&off_out, "OWNER_HINT"), Some("phase off"));

    assert_eq!(fx.state(), before);
    assert_eq!(fx.journal().len(), journal_len);
}

#[test]
fn forced_live_test_claims_free_screen_and_notes_busy_screen() {
    let queue_dir = TempDir::new().unwrap();
    let queue = Queue::at(queue_dir.path());
    let fx = Fixture::new();
    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();
    let cycle_id = fx.state().cycle_id.unwrap();

    // Free screen: claims it, and once the state is LIVE_TEST the claim counts.
    let claim =
        claim_screen_for_forced_live_test(&queue, &fx.repo(), Some(cycle_id.as_str())).unwrap();
    assert!(claim.claimed());
    assert_eq!(claim.note, None);
    fx.edit_state(|state| state.phase = PhaseKind::LiveTest);
    drop(claim);
    assert_eq!(queue.snapshot().live.claim.unwrap().project, "repo");

    // Busy screen: another project holds the claim; forcing never waits, leaves
    // the holder's claim intact and produces one note naming the holder.
    let other_dir = TempDir::new().unwrap();
    let other_root = other_dir.path().join("Zephium");
    fs::create_dir_all(&other_root).unwrap();
    git(&other_root, &["init", "-q", "-b", "main"]);
    write_file(&other_root, "phase.toml", PHASE_TOML);
    commit_all(&other_root, "initial");
    let other_repo = Repo::discover(&other_root).unwrap();
    let other_store = StateStore::from_repo(&other_repo);
    other_store
        .mutate_locked_with_journal(JournalEntry::new("test", "setup", json!({})), |state| {
            state.phase = PhaseKind::LiveTest;
            state.cycle_id = Some("c-other".to_owned());
            Ok(())
        })
        .unwrap();
    queue.remove_screen_claim().unwrap();
    let guard = queue
        .acquire(
            &Request {
                target: Target::LiveTest,
                repo_root: other_repo.root().to_path_buf(),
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
            .claim_screen(other_repo.common_dir(), "c-other")
            .unwrap()
    );
    drop(guard);

    let busy =
        claim_screen_for_forced_live_test(&queue, &fx.repo(), Some(cycle_id.as_str())).unwrap();
    assert!(!busy.claimed());
    assert_eq!(
        busy.note.as_deref(),
        Some("note: Zephium has the screen; this project did not claim it.")
    );
    assert_eq!(queue.snapshot().live.claim.unwrap().project, "Zephium");
}

const QUIET_ADVANCE_PROBE_ENV: &str = "PHASE_LIFECYCLE_QUIET_ADVANCE_PROBE";

/// Runs only in the child process so `PHASE_QUEUE_DIR` is isolated from other tests.
#[test]
fn quiet_advance_probe_child() {
    let Some(mode) = std::env::var_os(QUIET_ADVANCE_PROBE_ENV) else {
        return;
    };
    let queue_dir = PathBuf::from(std::env::var_os("PHASE_QUEUE_DIR").unwrap());
    let queue = Queue::at(&queue_dir);
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    let dossier = FakeDossier::default();
    start(&fx, &todo, &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| {
        state.phase = PhaseKind::Build;
        state.test_stamp = Some(stamp(&head, StampOutcome::Pass));
        state.build_stamp = Some(stamp(&head, StampOutcome::Pass));
    });

    let args = AdvanceArgs { no_wait: true };
    let report = match mode.to_str().unwrap() {
        "no_ctx" => run_in_with_dossier(&Lifecycle::Advance(&args), &fx.repo(), &todo, &dossier),
        "quiet_ctx" => {
            let ctx = Ctx {
                json: false,
                dir: fx.root.clone(),
                quiet: true,
            };
            run_in_with_ctx(
                &Lifecycle::Advance(&args),
                &fx.repo(),
                &todo,
                &dossier,
                Some(&ctx),
            )
        }
        other => panic!("unknown quiet advance probe mode {other}"),
    }
    .unwrap();
    assert_eq!(report.data["to"], "LIVE_TEST");
    assert_eq!(report.data["waited_ms"], 0);
    assert_eq!(fx.state().phase, PhaseKind::LiveTest);
    // Neither mode may overwrite or create a screen claim.
    if let Some(claim) = queue.snapshot().live.claim {
        assert_ne!(claim.repo_root, fx.repo().root());
    }
}

#[test]
fn in_process_and_quiet_advance_do_not_queue_and_claim_nothing() {
    let exe = std::env::current_exe().unwrap();
    let run_probe = |mode: &str, queue_dir: &Path| {
        let output = Command::new(&exe)
            .args([
                "--exact",
                "quiet_advance_probe_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(QUIET_ADVANCE_PROBE_ENV, mode)
            .env("PHASE_QUEUE_DIR", queue_dir)
            .env_remove("PHASE_QUEUE_TOKEN")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "probe {mode} failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };

    // Empty queue: neither no-Ctx nor quiet-Ctx claims the screen.
    let free_queue = TempDir::new().unwrap();
    for mode in ["no_ctx", "quiet_ctx"] {
        run_probe(mode, free_queue.path());
        assert_eq!(Queue::at(free_queue.path()).snapshot().live.claim, None);
    }

    // Busy queue: another project holds the screen; neither mode waits or fails with --no-wait.
    let busy_queue = TempDir::new().unwrap();
    let holder = Fixture::new();
    start(&holder, &FakeTodo::default(), &[], &[]).unwrap();
    let cycle_id = holder.state().cycle_id.unwrap();
    holder.edit_state(|state| state.phase = PhaseKind::LiveTest);
    let queue = Queue::at(busy_queue.path());
    let guard = queue
        .acquire(
            &Request {
                target: Target::LiveTest,
                repo_root: holder.repo().root().to_path_buf(),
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
            .claim_screen(holder.repo().common_dir(), &cycle_id)
            .unwrap()
    );
    drop(guard);

    for mode in ["no_ctx", "quiet_ctx"] {
        run_probe(mode, busy_queue.path());
        assert_eq!(
            queue.snapshot().live.claim.unwrap().repo_root,
            holder.repo().root()
        );
    }
}
