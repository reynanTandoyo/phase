//! Integration tests for `phase adopt` (T-251; DEC-062, GitHub #24).
//!
//! Each test runs [`run_in`] against a temporary state folder and a fake todo
//! tracker ([`FakeTodo`]), so no `todo` binary is needed.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use clap::Parser;
use phase::cli::{AdoptArgs, Cli, Command as CliCommand};
use phase::cmd::adopt::run_in;
use phase::cmd::status;
use phase::config::{AgentSpec, CompiledConfig, PhaseConfig, Runner};
use phase::error::{EXIT_REFUSED, EXIT_USAGE, PhaseError};
use phase::gates::{DossierInspector, GitInspector, TodoInspector, validate_advance};
use phase::git::{Repo, UnmergedWorktree};
use phase::integrity;
use phase::state::{Adoption, CycleState, DispatchRecord, JournalEntry, PhaseKind, StateStore};
use phase::todo_cli::TaskInfo;
use serde_json::json;
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// A todo tracker holding a fixed set of tasks.
#[derive(Default)]
struct FakeTodo {
    tasks: BTreeMap<String, TaskInfo>,
}

impl FakeTodo {
    fn with(tasks: &[TaskInfo]) -> Self {
        let tasks = tasks
            .iter()
            .map(|task| (task.id.to_ascii_uppercase(), task.clone()))
            .collect();
        Self { tasks }
    }
}

impl TodoInspector for FakeTodo {
    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        self.tasks
            .get(&id.to_ascii_uppercase())
            .cloned()
            .ok_or_else(|| PhaseError::gate_refused(format!("task {id} not found in todo")))
    }

    fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        Ok(self
            .tasks
            .values()
            .filter(|task| matches!(task.status.as_str(), "open" | "claimed" | "blocked"))
            .cloned()
            .collect())
    }

    fn max_task_id(&self) -> Result<u32, PhaseError> {
        Ok(0)
    }
}

#[derive(Default)]
struct FakeDossier;

impl DossierInspector for FakeDossier {
    fn findings_for_task(&self, _id: &str) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }
}

struct FakeGit {
    _tmp: TempDir,
    root: PathBuf,
    common_dir: PathBuf,
}

impl FakeGit {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("repo");
        let common_dir = root.join(".git");
        fs::create_dir_all(&common_dir).unwrap();
        let claude_dir = root.join(".claude");
        fs::create_dir_all(&claude_dir).unwrap();
        fs::write(
            claude_dir.join("settings.json"),
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"phase guard"}]}]}}"#,
        )
        .unwrap();
        Self {
            _tmp: tmp,
            root,
            common_dir,
        }
    }

    fn store(&self) -> StateStore {
        StateStore::open(&self.common_dir)
    }
}

impl GitInspector for FakeGit {
    fn root(&self) -> &Path {
        &self.root
    }

    fn common_dir(&self) -> &Path {
        &self.common_dir
    }

    fn current_branch(&self) -> Result<Option<String>, PhaseError> {
        Ok(Some("main".to_owned()))
    }

    fn dirty_paths(&self) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }

    fn stale_paths(
        &self,
        _stamp_sha: &str,
        _clean_ignore: &[String],
    ) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }

    fn unmerged_worktree_branches(
        &self,
        _target: &str,
    ) -> Result<Vec<UnmergedWorktree>, PhaseError> {
        Ok(Vec::new())
    }
}

fn task(id: &str, status: &str) -> TaskInfo {
    TaskInfo {
        id: id.to_owned(),
        title: format!("Task {id}"),
        status: status.to_owned(),
        owner: None,
        done_by: if status == "done" {
            Some("orchestrator".to_owned())
        } else {
            None
        },
        difficulty: Some(2),
        milestone: None,
        waiting_on: Vec::new(),
        ..Default::default()
    }
}

fn dispatch_record(task_id: &str, agent_name: &str) -> DispatchRecord {
    DispatchRecord {
        task_id: task_id.to_owned(),
        level: 2,
        runner: "claude".to_owned(),
        model: "claude-sonnet-5-5".to_owned(),
        effort: "high".to_owned(),
        agent_name: agent_name.to_owned(),
        at: "2026-12-18T00:00:00Z".to_owned(),
        fallback_reason: None,
        worktree_path: None,
        branch: None,
    }
}

fn init_state(store: &StateStore, desired: CycleState) {
    store
        .mutate_locked_with_journal(JournalEntry::new("test", "start", json!({})), |state| {
            *state = desired;
            Ok(())
        })
        .unwrap();
}

/// A fresh state folder whose cycle is in `phase`, with the given scope.
fn cycle(phase: PhaseKind, only: &[&str], exclude: &[&str]) -> (TempDir, StateStore) {
    let tmp = TempDir::new().unwrap();
    let store = StateStore::open(tmp.path());
    init_state(
        &store,
        CycleState {
            phase,
            cycle_id: Some("cycle-test".to_owned()),
            scope_only: only.iter().map(|id| (*id).to_owned()).collect(),
            scope_exclude: exclude.iter().map(|id| (*id).to_owned()).collect(),
            ..CycleState::default()
        },
    );
    (tmp, store)
}

fn args(id: &str, reason: &str) -> AdoptArgs {
    AdoptArgs {
        id: id.to_owned(),
        reason: reason.to_owned(),
    }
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
        live_check_cmd: "echo ok".to_owned(),
        ..claude_only()
    })
    .unwrap()
}

// ---------------------------------------------------------------------------
// Successful adoptions & gate integration
// ---------------------------------------------------------------------------

#[test]
fn adopting_a_hand_closed_in_scope_task_clears_the_gate_blocker() {
    let git = FakeGit::new();
    let store = git.store();
    init_state(
        &store,
        CycleState {
            phase: PhaseKind::Code,
            cycle_id: Some("cycle-test".to_owned()),
            open_at_start: vec!["T-001".to_owned()],
            ..CycleState::default()
        },
    );
    let todo = FakeTodo::with(&[task("T-001", "done")]);

    // Before adopt: CODE -> TEST refuses and points to `phase adopt`.
    let before_state = store.read_unlocked().unwrap();
    let err =
        validate_advance(&before_state, &base_config(), &git, &todo, &FakeDossier).unwrap_err();
    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string().contains("without a phase dispatch record"),
        "{err}"
    );
    assert!(
        err.fixes()
            .contains(&"phase adopt T-001 --reason \"<why no worker was needed>\"".to_owned()),
        "{:?}",
        err.fixes()
    );

    // Adopt the hand-closed task.
    let report = run_in(
        &args("T-001", "  ten-minute probe outside the repository  "),
        &store,
        &todo,
    )
    .unwrap();

    assert_eq!(report.command, "adopt");
    assert_eq!(report.data["task_id"], "T-001");
    assert_eq!(report.data["title"], "Task T-001");
    assert_eq!(report.data["phase"], "CODE");
    assert_eq!(
        report.data["reason"],
        "ten-minute probe outside the repository"
    );
    assert_eq!(report.next, vec!["phase status".to_owned()]);
    assert!(report.human.contains("Adopted T-001"), "{}", report.human);

    let after_state = store.read_unlocked().unwrap();
    assert_eq!(after_state.adopted.len(), 1);
    let adoption = &after_state.adopted[0];
    assert_eq!(adoption.task_id, "T-001");
    assert_eq!(adoption.title, "Task T-001");
    assert_eq!(adoption.phase, PhaseKind::Code);
    assert_eq!(adoption.reason, "ten-minute probe outside the repository");
    assert!(!adoption.at.is_empty());

    // After adopt: CODE -> TEST gate passes!
    let next = validate_advance(&after_state, &base_config(), &git, &todo, &FakeDossier).unwrap();
    assert_eq!(next, PhaseKind::Test);
}

#[test]
fn adopt_is_allowed_during_test() {
    let (_tmp, store) = cycle(PhaseKind::Test, &[], &[]);
    let todo = FakeTodo::with(&[task("T-001", "done")]);

    run_in(&args("T-001", "closed by hand"), &store, &todo).unwrap();

    let state = store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Test);
    assert_eq!(state.adopted.len(), 1);
    assert_eq!(state.adopted[0].phase, PhaseKind::Test);
}

#[test]
fn hand_closed_task_under_an_in_scope_milestone_is_adopted() {
    let (_tmp, store) = cycle(PhaseKind::Code, &["T-014"], &[]);
    let mut child = task("T-015", "done");
    child.milestone = Some("T-014".to_owned());
    let todo = FakeTodo::with(&[child]);

    run_in(&args("T-015", "probe"), &store, &todo).unwrap();

    assert_eq!(store.read_unlocked().unwrap().adopted[0].task_id, "T-015");
}

#[test]
fn adoption_appends_a_chained_adopt_journal_entry() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &[]);
    let todo = FakeTodo::with(&[task("T-001", "done")]);
    let before = store.read_journal().unwrap().len();

    run_in(&args("T-001", "probe"), &store, &todo).unwrap();

    let journal = store.read_journal().unwrap();
    assert_eq!(journal.len(), before + 1);
    let previous = &journal[journal.len() - 2];
    let entry = &journal[journal.len() - 1];
    assert_eq!(entry.action, "adopt");
    assert_eq!(entry.agent, "orchestrator");
    assert_eq!(entry.details["task_id"], "T-001");
    assert_eq!(entry.details["title"], "Task T-001");
    assert_eq!(entry.details["reason"], "probe");
    assert_eq!(entry.details["phase"], "CODE");
    assert_eq!(entry.prev_hash, previous.hash);
    assert_eq!(
        store.read_unlocked().unwrap().journal_head,
        entry.hash,
        "state.json must point at the adopt entry"
    );
    integrity::verify(&store).unwrap();
}

#[test]
fn an_adoption_does_not_bypass_wrong_finisher_for_a_dispatched_task() {
    let git = FakeGit::new();
    let store = git.store();
    init_state(
        &store,
        CycleState {
            phase: PhaseKind::Code,
            cycle_id: Some("cycle-test".to_owned()),
            dispatches: vec![dispatch_record("T-016", "phase-T-016-claude")],
            adopted: vec![Adoption {
                task_id: "T-016".to_owned(),
                title: "Task T-016".to_owned(),
                phase: PhaseKind::Code,
                reason: "forced".to_owned(),
                at: "2026-12-18T00:01:00Z".to_owned(),
            }],
            ..CycleState::default()
        },
    );
    let mut t = task("T-016", "done");
    t.done_by = Some("rogue-agent".to_owned());
    let todo = FakeTodo::with(&[t]);

    let state = store.read_unlocked().unwrap();
    let err = validate_advance(&state, &base_config(), &git, &todo, &FakeDossier).unwrap_err();
    assert_eq!(err.code(), "gate_refused");
    assert!(err.to_string().contains("rogue-agent"), "{err}");
}

#[test]
fn status_lists_adoptions_in_human_and_json_output() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(root)
            .args([
                "-c",
                "user.name=Phase Test",
                "-c",
                "user.email=phase@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} failed");
    };
    run_git(&["init", "-q", "-b", "main"]);
    fs::write(root.join("README.md"), "hi\n").unwrap();
    run_git(&["add", "-A"]);
    run_git(&["commit", "-q", "-m", "initial"]);

    let repo = Repo::discover(root).unwrap();
    let store = StateStore::from_repo(&repo);
    init_state(
        &store,
        CycleState {
            phase: PhaseKind::Code,
            cycle_id: Some("cycle-test".to_owned()),
            open_at_start: vec!["T-001".to_owned()],
            ..CycleState::default()
        },
    );
    let todo = FakeTodo::with(&[task("T-001", "done")]);
    run_in(&args("T-001", "probe outside repo"), &store, &todo).unwrap();

    let report = status::run_in_with_dossier(&repo, &todo, &FakeDossier, false).unwrap();
    assert!(report.human.contains("Adopted (1):"), "{}", report.human);
    assert!(
        report.human.contains("  T-001: probe outside repo"),
        "{}",
        report.human
    );
    let adopted = report.data["adopted"].as_array().unwrap();
    assert_eq!(adopted.len(), 1);
    assert_eq!(adopted[0]["task_id"], "T-001");
    assert_eq!(adopted[0]["reason"], "probe outside repo");
}

#[test]
fn cli_parses_phase_adopt() {
    let cli = Cli::try_parse_from(["phase", "adopt", "T-251", "--reason", "probe"]).unwrap();
    assert_eq!(cli.command.name(), "adopt");
    assert_eq!(
        cli.command,
        CliCommand::Adopt(AdoptArgs {
            id: "T-251".to_owned(),
            reason: "probe".to_owned(),
        })
    );
}

// ---------------------------------------------------------------------------
// Refusals
// ---------------------------------------------------------------------------

#[test]
fn adopt_is_refused_in_build_and_other_disallowed_phases() {
    for phase in [
        PhaseKind::Off,
        PhaseKind::Build,
        PhaseKind::LiveTest,
        PhaseKind::Done,
    ] {
        let (_tmp, store) = cycle(phase, &[], &[]);
        let todo = FakeTodo::with(&[task("T-001", "done")]);
        let journal_before = store.read_journal().unwrap().len();

        let err = run_in(&args("T-001", "probe"), &store, &todo).unwrap_err();

        assert_eq!(err.code(), "gate_refused", "{phase}");
        assert_eq!(err.exit_code(), EXIT_REFUSED, "{phase}");
        assert!(store.read_unlocked().unwrap().adopted.is_empty(), "{phase}");
        assert_eq!(
            store.read_journal().unwrap().len(),
            journal_before,
            "{phase}"
        );
    }
}

#[test]
fn open_claimed_and_blocked_tasks_are_refused() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &[]);
    let todo = FakeTodo::with(&[
        task("T-001", "open"),
        task("T-002", "claimed"),
        task("T-003", "blocked"),
    ]);
    let state_before = store.read_unlocked().unwrap();
    let journal_before = store.read_journal().unwrap().len();

    for id in ["T-001", "T-002", "T-003"] {
        let err = run_in(&args(id, "probe"), &store, &todo).unwrap_err();

        assert_eq!(err.code(), "gate_refused", "{id}");
        assert_eq!(err.exit_code(), EXIT_REFUSED, "{id}");
        assert!(
            err.to_string()
                .contains("only accepts a task that todo shows as done"),
            "{err}"
        );
    }

    assert_eq!(store.read_unlocked().unwrap(), state_before);
    assert_eq!(store.read_journal().unwrap().len(), journal_before);
}

#[test]
fn dispatched_task_is_refused() {
    let tmp = TempDir::new().unwrap();
    let store = StateStore::open(tmp.path());
    init_state(
        &store,
        CycleState {
            phase: PhaseKind::Code,
            cycle_id: Some("cycle-test".to_owned()),
            dispatches: vec![dispatch_record("T-001", "phase-T-001-claude")],
            ..CycleState::default()
        },
    );
    let todo = FakeTodo::with(&[task("T-001", "done")]);

    let err = run_in(&args("T-001", "probe"), &store, &todo).unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(
        err.to_string().contains("already has a dispatch record"),
        "{err}"
    );
    assert!(store.read_unlocked().unwrap().adopted.is_empty());
}

#[test]
fn milestone_is_refused() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &[]);
    let mut ms = task("T-010", "done");
    ms.is_milestone = true;
    let todo = FakeTodo::with(&[ms]);

    let err = run_in(&args("T-010", "probe"), &store, &todo).unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.to_string().contains("milestone"), "{err}");
    assert!(store.read_unlocked().unwrap().adopted.is_empty());
}

#[test]
fn out_of_scope_task_is_refused() {
    let (_tmp, store) = cycle(PhaseKind::Code, &["T-010"], &[]);
    let todo = FakeTodo::with(&[task("T-001", "done"), task("T-010", "done")]);

    let err = run_in(&args("T-001", "probe"), &store, &todo).unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string().contains("outside this cycle's scope"),
        "{err}"
    );
    assert!(store.read_unlocked().unwrap().adopted.is_empty());
}

#[test]
fn excluded_task_is_refused() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &["T-001"]);
    let todo = FakeTodo::with(&[task("T-001", "done")]);

    let err = run_in(&args("T-001", "probe"), &store, &todo).unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string().contains("outside this cycle's scope"),
        "{err}"
    );
    assert!(store.read_unlocked().unwrap().adopted.is_empty());
}

#[test]
fn a_task_is_adopted_only_once_per_cycle() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &[]);
    let todo = FakeTodo::with(&[task("T-001", "done")]);
    run_in(&args("T-001", "first reason"), &store, &todo).unwrap();

    let err = run_in(&args("T-001", "second reason"), &store, &todo).unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert!(err.to_string().contains("already adopted"), "{err}");
    let state = store.read_unlocked().unwrap();
    assert_eq!(state.adopted.len(), 1);
    assert_eq!(state.adopted[0].reason, "first reason");
    // One start entry and one adopt entry; the refused call wrote nothing.
    assert_eq!(store.read_journal().unwrap().len(), 2);
}

#[test]
fn unknown_task_is_refused() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &[]);
    let todo = FakeTodo::with(&[]);

    let err = run_in(&args("T-404", "probe"), &store, &todo).unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert!(err.to_string().contains("T-404 not found"), "{err}");
    assert!(store.read_unlocked().unwrap().adopted.is_empty());
}

#[test]
fn empty_task_id_or_reason_is_invalid_arguments() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &[]);
    let todo = FakeTodo::with(&[task("T-001", "done")]);

    for (id, reason) in [("T-001", "   "), ("  ", "probe")] {
        let err = run_in(&args(id, reason), &store, &todo).unwrap_err();

        assert_eq!(err.code(), "invalid_args", "id={id:?} reason={reason:?}");
        assert_eq!(err.exit_code(), EXIT_USAGE, "id={id:?} reason={reason:?}");
    }
    assert!(store.read_unlocked().unwrap().adopted.is_empty());
    assert_eq!(store.read_journal().unwrap().len(), 1);
}
