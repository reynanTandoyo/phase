//! Integration tests for deterministic transition gate validators in
//! `phase::gates` (DEC-016, DEC-017, DEC-018, DEC-019, DEC-027).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

use phase::config::{AgentSpec, CompiledConfig, Effort, PhaseConfig, Runner};
use phase::error::{EXIT_REFUSED, PhaseError};
use phase::gates::{
    CustomCommands, DossierInspector, GitInspector, TodoInspector, check_advance,
    check_advance_report, check_advance_report_with, is_in_scope, next_phase, validate_advance,
};
use phase::git::{Repo, UnmergedWorktree};
use phase::hookcheck::ANTIGRAVITY_USER_HOOKS_ENV;
use phase::state::{
    Adoption, CycleState, Deferral, DispatchRecord, JournalEntry, LandRecord, PhaseKind, Stamp,
    StampOutcome, StateStore,
};
use phase::todo_cli::TaskInfo;
use serde_json::json;
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Test fakes & helpers
// ---------------------------------------------------------------------------

struct FakeGit {
    _tmp: TempDir,
    root: PathBuf,
    common_dir: PathBuf,
    branch: Option<String>,
    dirty: Vec<String>,
    stale: BTreeMap<String, Vec<String>>,
    unmerged: Vec<UnmergedWorktree>,
}

impl FakeGit {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("repo");
        let common_dir = root.join(".git");
        fs::create_dir_all(&common_dir).unwrap();
        let fake = Self {
            _tmp: tmp,
            root,
            common_dir,
            branch: Some("main".to_string()),
            dirty: Vec::new(),
            stale: BTreeMap::new(),
            unmerged: Vec::new(),
        };
        fake.install_claude_hook();
        fake
    }

    fn install_claude_hook(&self) {
        write_file(
            &self.root,
            ".claude/settings.json",
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"phase guard"}]}]}}"#,
        );
    }

    fn remove_claude_hook(&self) {
        let _ = fs::remove_file(self.root.join(".claude/settings.json"));
    }

    fn install_antigravity_hook(&self) {
        write_file(
            &self.root,
            ".agents/hooks.json",
            r#"{"hooks":{"PreToolUse":[{"matcher":"*","command":"phase guard"}]}}"#,
        );
    }

    fn persist_state(&self, state: &CycleState) -> CycleState {
        let store = StateStore::open(&self.common_dir);
        let desired = state.clone();
        store
            .mutate_locked_with_journal(
                JournalEntry::new("test", "set", json!({"phase": state.phase.as_str()})),
                |current| {
                    *current = desired;
                    Ok(())
                },
            )
            .unwrap();
        store.read_unlocked().unwrap()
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
        Ok(self.branch.clone())
    }

    fn dirty_paths(&self) -> Result<Vec<String>, PhaseError> {
        Ok(self.dirty.clone())
    }

    fn stale_paths(
        &self,
        stamp_sha: &str,
        _clean_ignore: &[String],
    ) -> Result<Vec<String>, PhaseError> {
        Ok(self.stale.get(stamp_sha).cloned().unwrap_or_default())
    }

    fn unmerged_worktree_branches(
        &self,
        _target: &str,
    ) -> Result<Vec<UnmergedWorktree>, PhaseError> {
        Ok(self.unmerged.clone())
    }
}

#[derive(Default)]
struct FakeTodo {
    tasks: BTreeMap<String, TaskInfo>,
    open: Vec<TaskInfo>,
    finished: Vec<TaskInfo>,
    max_id: u32,
    max_id_fails: bool,
}

impl FakeTodo {
    fn with_task(mut self, task: TaskInfo) -> Self {
        if matches!(task.status.as_str(), "open" | "claimed" | "blocked") {
            self.open.push(task.clone());
        }
        self.tasks.insert(task.id.to_ascii_uppercase(), task);
        self
    }

    fn with_finished_this_cycle(mut self, task: TaskInfo) -> Self {
        self.finished.push(task.clone());
        self.tasks.insert(task.id.to_ascii_uppercase(), task);
        self
    }

    fn with_max_id(mut self, max_id: u32) -> Self {
        self.max_id = max_id;
        self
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
        Ok(self.open.clone())
    }

    fn max_task_id(&self) -> Result<u32, PhaseError> {
        if self.max_id_fails {
            return Err(PhaseError::command_failed("todo list failed"));
        }
        Ok(self.max_id)
    }

    fn finished_this_cycle(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        Ok(self.finished.clone())
    }
}

/// Fake dossier: findings per task, an optional failure, and a log of the
/// task IDs it was asked about.
#[derive(Default)]
struct FakeDossier {
    findings: BTreeMap<String, Vec<String>>,
    fail: bool,
    queried: RefCell<Vec<String>>,
}

impl FakeDossier {
    fn with_finding(mut self, task_id: &str, finding_id: &str) -> Self {
        self.findings
            .entry(task_id.to_ascii_uppercase())
            .or_default()
            .push(finding_id.to_string());
        self
    }

    fn failing() -> Self {
        Self {
            fail: true,
            ..Self::default()
        }
    }

    fn queried(&self) -> Vec<String> {
        self.queried.borrow().clone()
    }
}

impl DossierInspector for FakeDossier {
    fn findings_for_task(&self, id: &str) -> Result<Vec<String>, PhaseError> {
        self.queried.borrow_mut().push(id.to_string());
        if self.fail {
            return Err(PhaseError::command_failed(
                "dossier list failed (NO_DOSSIER): no DOSSIER folder found",
            ));
        }
        Ok(self
            .findings
            .get(&id.to_ascii_uppercase())
            .cloned()
            .unwrap_or_default())
    }
}

struct RealGitFixture {
    _tmp: TempDir,
    main: PathBuf,
}

impl RealGitFixture {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let main = tmp.path().join("main");
        fs::create_dir_all(&main).unwrap();
        run_git(&main, &["init", "-q", "-b", "main"]);
        write_file(&main, "README.md", "readme\n");
        write_file(&main, "TODO.md", "- [ ] T-001 initial\n");
        write_file(&main, "src/lib.rs", "pub fn a() {}\n");
        write_file(
            &main,
            ".claude/settings.json",
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"phase guard"}]}]}}"#,
        );
        commit_all(&main, "initial");
        Self { _tmp: tmp, main }
    }

    fn repo(&self) -> Repo {
        Repo::discover(&self.main).unwrap()
    }

    fn write(&self, relative: &str, content: &str) {
        write_file(&self.main, relative, content);
    }

    fn commit(&self, message: &str) -> String {
        commit_all(&self.main, message)
    }

    fn persist_state(&self, state: &CycleState) -> CycleState {
        let repo = self.repo();
        let store = StateStore::from_repo(&repo);
        let desired = state.clone();
        store
            .mutate_locked_with_journal(
                JournalEntry::new("test", "set", json!({"phase": state.phase.as_str()})),
                |current| {
                    *current = desired;
                    Ok(())
                },
            )
            .unwrap();
        store.read_unlocked().unwrap()
    }
}

fn run_git(dir: &Path, args: &[&str]) -> String {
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
    run_git(dir, &["add", "-A"]);
    run_git(dir, &["commit", "-q", "-m", message]);
    run_git(dir, &["rev-parse", "HEAD"])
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
    let raw = PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        ..claude_only()
    };
    CompiledConfig::compile(raw).unwrap()
}

fn config_with_antigravity() -> CompiledConfig {
    let mut raw = PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        ..claude_only()
    };
    raw.agents.levels.insert(
        "3".to_string(),
        vec![
            AgentSpec {
                runner: Runner::Claude,
                model: "claude-opus-5-5".to_string(),
                effort: Some(Effort::High),
            },
            AgentSpec {
                runner: Runner::Antigravity,
                model: "gemini-4-neon".to_string(),
                effort: Some(Effort::Medium),
            },
        ],
    );
    CompiledConfig::compile(raw).unwrap()
}

fn make_task(id: &str, status: &str, done_by: Option<&str>, milestone: Option<&str>) -> TaskInfo {
    TaskInfo {
        id: id.to_string(),
        title: format!("Task {id}"),
        status: status.to_string(),
        owner: None,
        done_by: done_by.map(str::to_string),
        difficulty: Some(3),
        milestone: milestone.map(str::to_string),
        waiting_on: Vec::new(),
        ..Default::default()
    }
}

fn make_dispatch(task_id: &str, agent_name: &str) -> DispatchRecord {
    DispatchRecord {
        task_id: task_id.to_string(),
        level: 3,
        runner: "antigravity".to_string(),
        model: "gemini-4-neon".to_string(),
        effort: "medium".to_string(),
        agent_name: agent_name.to_string(),
        at: "2026-12-15T00:00:00Z".to_string(),
        fallback_reason: None,
        worktree_path: None,
        branch: None,
    }
}

fn make_stamp(sha: &str, outcome: StampOutcome) -> Stamp {
    Stamp {
        sha: sha.to_string(),
        at: "2026-12-15T00:00:00Z".to_string(),
        command: "cargo test".to_string(),
        exit_code: if outcome == StampOutcome::Pass { 0 } else { 1 },
        outcome,
    }
}

fn assert_gate_refused(err: PhaseError) -> PhaseError {
    assert_eq!(
        err.code(),
        "gate_refused",
        "expected gate_refused, got {err:?}"
    );
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    err
}

// ---------------------------------------------------------------------------
// Passing gates for all four phase boundaries
// ---------------------------------------------------------------------------

#[test]
fn next_phase_maps_all_six_variants() {
    assert_eq!(next_phase(PhaseKind::Off), None);
    assert_eq!(next_phase(PhaseKind::Code), Some(PhaseKind::Test));
    assert_eq!(next_phase(PhaseKind::Test), Some(PhaseKind::Build));
    assert_eq!(next_phase(PhaseKind::Build), Some(PhaseKind::LiveTest));
    assert_eq!(next_phase(PhaseKind::LiveTest), Some(PhaseKind::Done));
    assert_eq!(next_phase(PhaseKind::Done), None);
}

#[test]
fn code_to_test_passes_when_all_conditions_met() {
    let mut git = FakeGit::new();
    // Dirty files inside clean_ignore do not block CODE -> TEST.
    git.dirty = vec!["TODO.md".to_string(), "DOSSIER/notes.md".to_string()];

    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        dispatches: vec![make_dispatch("T-016", "phase-T-016-antigravity")],
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_task(make_task(
        "T-016",
        "done",
        Some("phase-T-016-antigravity"),
        None,
    ));

    let next =
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap();
    assert_eq!(next, PhaseKind::Test);
}

#[test]
fn test_to_build_passes_with_fresh_passing_stamp() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Test,
        test_stamp: Some(make_stamp(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            StampOutcome::Pass,
        )),
        ..CycleState::default()
    });

    let next = validate_advance(
        &state,
        &base_config(),
        &git,
        &FakeTodo::default(),
        &FakeDossier::default(),
    )
    .unwrap();
    assert_eq!(next, PhaseKind::Build);
}

#[test]
fn build_to_live_test_passes_with_fresh_passing_stamp() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Build,
        build_stamp: Some(make_stamp(
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            StampOutcome::Pass,
        )),
        ..CycleState::default()
    });

    let next = validate_advance(
        &state,
        &base_config(),
        &git,
        &FakeTodo::default(),
        &FakeDossier::default(),
    )
    .unwrap();
    assert_eq!(next, PhaseKind::LiveTest);
}

#[test]
fn live_test_to_done_passes_with_fresh_passing_stamp() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::LiveTest,
        live_stamp: Some(make_stamp(
            "cccccccccccccccccccccccccccccccccccccccc",
            StampOutcome::Pass,
        )),
        live_start_max_task_id: Some(40),
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_max_id(40);

    let next =
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap();
    assert_eq!(next, PhaseKind::Done);
}

#[test]
fn live_test_to_done_passes_with_failed_live_run_when_new_task_filed() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::LiveTest,
        live_stamp: Some(make_stamp(
            "cccccccccccccccccccccccccccccccccccccccc",
            StampOutcome::Fail,
        )),
        live_start_max_task_id: Some(40),
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_max_id(41);

    let next =
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap();
    assert_eq!(next, PhaseKind::Done);
}

#[test]
fn off_and_done_refuse_advance() {
    let git = FakeGit::new();
    let off = git.persist_state(&CycleState {
        phase: PhaseKind::Off,
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &off,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.fixes().contains(&"phase start".to_string()));

    let done = git.persist_state(&CycleState {
        phase: PhaseKind::Done,
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &done,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.fixes().contains(&"phase start".to_string()));
}

// ---------------------------------------------------------------------------
// Universal prerequisites: integrity & hooks (DEC-017)
// ---------------------------------------------------------------------------

#[test]
fn tampered_state_refuses_every_gate_with_phase_repair_fix() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Test,
        test_stamp: Some(make_stamp(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            StampOutcome::Pass,
        )),
        ..CycleState::default()
    });

    // Tamper with state.json directly without updating the journal hash chain.
    let store = StateStore::open(git.common_dir());
    let mut tampered = state.clone();
    tampered.cycle_id = Some("forged-cycle".to_string());
    fs::write(
        store.state_path(),
        serde_json::to_string_pretty(&tampered).unwrap(),
    )
    .unwrap();

    let err = validate_advance(
        &tampered,
        &base_config(),
        &git,
        &FakeTodo::default(),
        &FakeDossier::default(),
    )
    .unwrap_err();
    assert_eq!(
        err.code(),
        "integrity_error",
        "expected integrity_error, got {err:?}"
    );
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.to_string().contains("hash mismatch"), "{err}");
    assert!(err.fixes().contains(&"phase repair".to_string()));
}

#[test]
fn tampered_journal_refuses_with_integrity_error_and_phase_repair_fix() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Test,
        test_stamp: Some(make_stamp(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            StampOutcome::Pass,
        )),
        ..CycleState::default()
    });

    // Tamper with journal.jsonl (valid JSON, broken hash chain).
    let store = StateStore::open(git.common_dir());
    let original = fs::read_to_string(store.journal_path()).unwrap();
    let tampered = original.replace("\"test\"", "\"forged\"");
    assert_ne!(tampered, original);
    fs::write(store.journal_path(), tampered).unwrap();

    let err = validate_advance(
        &state,
        &base_config(),
        &git,
        &FakeTodo::default(),
        &FakeDossier::default(),
    )
    .unwrap_err();
    assert_eq!(
        err.code(),
        "integrity_error",
        "expected integrity_error, got {err:?}"
    );
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.to_string().contains("hash mismatch"), "{err}");
    assert!(err.fixes().contains(&"phase repair".to_string()));
}

#[test]
fn missing_claude_hook_refuses_with_hooks_install_fix() {
    let git = FakeGit::new();
    git.remove_claude_hook();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Test,
        test_stamp: Some(make_stamp(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            StampOutcome::Pass,
        )),
        ..CycleState::default()
    });

    let err = assert_gate_refused(
        validate_advance(
            &state,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("Claude Code"), "{err}");
    assert!(err.fixes().contains(&"phase hooks install".to_string()));
}

/// Serializes tests that override `PHASE_ANTIGRAVITY_USER_HOOKS` in-process and
/// restores the previous value on drop so no test ever reads the real home file.
struct UserHooksEnvGuard {
    _lock: MutexGuard<'static, ()>,
    _tmp: TempDir,
    path: PathBuf,
    previous: Option<OsString>,
}

impl UserHooksEnvGuard {
    fn new() -> Self {
        static LOCK: Mutex<()> = Mutex::new(());
        let lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("hooks.json");
        let previous = std::env::var_os(ANTIGRAVITY_USER_HOOKS_ENV);
        // SAFETY: Serialized by `LOCK`; only Antigravity gate tests in this binary read this env var.
        unsafe {
            std::env::set_var(ANTIGRAVITY_USER_HOOKS_ENV, &path);
        }
        Self {
            _lock: lock,
            _tmp: tmp,
            path,
            previous,
        }
    }

    fn install_user_level_hook(&self) {
        let content = json!({
            "orca-status": {},
            "phase": {
                "PreToolUse": [{
                    "matcher": "*",
                    "hooks": [{"type": "command", "command": "phase guard --harness antigravity", "timeout": 30}]
                }]
            }
        });
        fs::write(&self.path, content.to_string()).unwrap();
    }
}

impl Drop for UserHooksEnvGuard {
    fn drop(&mut self) {
        // SAFETY: Serialized by `LOCK` (still held until after `drop`).
        unsafe {
            match &self.previous {
                Some(val) => std::env::set_var(ANTIGRAVITY_USER_HOOKS_ENV, val),
                None => std::env::remove_var(ANTIGRAVITY_USER_HOOKS_ENV),
            }
        }
    }
}

#[test]
fn missing_antigravity_hook_refuses_only_when_agents_lists_antigravity() {
    let user_hooks = UserHooksEnvGuard::new();
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Test,
        test_stamp: Some(make_stamp(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            StampOutcome::Pass,
        )),
        ..CycleState::default()
    });

    // Without antigravity in [agents], Claude hook alone is enough.
    assert_eq!(
        validate_advance(
            &state,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default()
        )
        .unwrap(),
        PhaseKind::Build
    );

    // With antigravity in [agents], missing .agents/hooks.json and user-level hooks refuses.
    let ag_config = config_with_antigravity();
    let err = assert_gate_refused(
        validate_advance(
            &state,
            &ag_config,
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("Antigravity"), "{err}");
    assert!(err.fixes().contains(&"phase hooks install".to_string()));

    // Installing only the workspace hook still refuses until the user-level hook is installed.
    git.install_antigravity_hook();
    let err = assert_gate_refused(
        validate_advance(
            &state,
            &ag_config,
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(
        err.to_string().contains(
            "phase guard hook is not installed for Antigravity (user-level ~/.gemini/config/hooks.json)"
        ),
        "{err}"
    );
    assert!(err.fixes().contains(&"phase hooks install".to_string()));

    // Installing the user-level Antigravity hook makes the gate pass.
    user_hooks.install_user_level_hook();
    assert_eq!(
        validate_advance(
            &state,
            &ag_config,
            &git,
            &FakeTodo::default(),
            &FakeDossier::default()
        )
        .unwrap(),
        PhaseKind::Build
    );
}

// ---------------------------------------------------------------------------
// CODE -> TEST refusal reasons
// ---------------------------------------------------------------------------

#[test]
fn code_to_test_refuses_wrong_branch_and_detached_head() {
    let mut git = FakeGit::new();
    git.branch = Some("feature/x".to_string());
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });

    let err = assert_gate_refused(
        validate_advance(
            &state,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("feature/x"), "{err}");
    assert!(err.fixes().contains(&"git checkout main".to_string()));

    git.branch = None;
    let err = assert_gate_refused(
        validate_advance(
            &state,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("detached"), "{err}");
    assert!(err.fixes().contains(&"git checkout main".to_string()));
}

#[test]
fn code_to_test_refuses_dirty_tree_outside_clean_ignore() {
    let mut git = FakeGit::new();
    git.dirty = vec!["TODO.md".to_string(), "src/gates.rs".to_string()];
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });

    let err = assert_gate_refused(
        validate_advance(
            &state,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("src/gates.rs"), "{err}");
    assert!(!err.to_string().contains("TODO.md"), "{err}");
}

#[test]
fn code_to_test_refuses_unmerged_worktree_branch() {
    let mut git = FakeGit::new();
    let wt_path = if cfg!(windows) {
        r"C:\wt\t-016"
    } else {
        "/wt/t-016"
    };
    let recorded_path = if cfg!(windows) {
        // Different casing and separator to verify case-insensitive matching on Windows.
        r"c:/WT/T-016"
    } else {
        "/wt/t-016"
    };
    git.unmerged = vec![UnmergedWorktree {
        path: PathBuf::from(wt_path),
        branch: Some("reynan/t-016".to_string()),
        head: "deadbeef12345678".to_string(),
    }];
    let mut dispatch = make_dispatch("T-016", "phase-T-016-antigravity");
    dispatch.worktree_path = Some(recorded_path.to_string());
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        dispatches: vec![dispatch],
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_task(make_task(
        "T-016",
        "done",
        Some("phase-T-016-antigravity"),
        None,
    ));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    assert!(err.to_string().contains("reynan/t-016"), "{err}");
    assert!(err.fixes().contains(&"git merge reynan/t-016".to_string()));
}

#[test]
fn code_to_test_ignores_unmerged_worktree_not_in_dispatch_records_and_lists_note() {
    let mut git = FakeGit::new();
    git.unmerged = vec![UnmergedWorktree {
        path: PathBuf::from("/wt/owner-side-work"),
        branch: Some("owner/unrelated".to_string()),
        head: "deadbeef12345678".to_string(),
    }];
    // Also include a dispatch record without worktree_path: it must not match or guess.
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        dispatches: vec![make_dispatch("T-016", "phase-T-016-antigravity")],
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_task(make_task(
        "T-016",
        "done",
        Some("phase-T-016-antigravity"),
        None,
    ));

    let report =
        check_advance_report(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap();
    assert!(
        report.blockers.is_empty(),
        "expected no blockers for unrecorded worktree, got {:?}",
        report.blockers
    );
    assert_eq!(
        report.notes.len(),
        1,
        "expected one note: {:?}",
        report.notes
    );
    assert!(
        report.notes[0].contains("owner/unrelated"),
        "expected note to mention branch: {}",
        report.notes[0]
    );
    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );
}

#[test]
fn code_to_test_honors_custom_unmerged_cmd_and_open_tasks_cmd() {
    let mut git = FakeGit::new();
    // Built-in checks would fail if consulted, proving custom commands override them.
    git.unmerged = vec![UnmergedWorktree {
        path: PathBuf::from("/wt/ignored"),
        branch: Some("ignored".to_string()),
        head: "deadbeef12345678".to_string(),
    }];
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_task(make_task("T-099", "open", None, None));

    let passing_cfg = CompiledConfig::compile(PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        unmerged_cmd: Some("exit 0".to_string()),
        open_tasks_cmd: Some("exit 0".to_string()),
        ..claude_only()
    })
    .unwrap();
    assert_eq!(
        validate_advance(&state, &passing_cfg, &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );

    let failing_cfg = CompiledConfig::compile(PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        unmerged_cmd: Some("echo feature/unmerged".to_string()),
        open_tasks_cmd: Some("exit 1".to_string()),
        ..claude_only()
    })
    .unwrap();
    let blockers =
        check_advance(&state, &failing_cfg, &git, &todo, &FakeDossier::default()).unwrap();
    assert_eq!(
        blockers.len(),
        2,
        "expected both custom cmds to fail: {blockers:?}"
    );
    assert!(blockers.iter().any(|b| b.reason.contains("unmerged_cmd")));
    assert!(blockers.iter().any(|b| b.reason.contains("open_tasks_cmd")));
}

#[test]
fn code_to_test_skip_leaves_unmerged_cmd_unrun_and_run_executes_it() {
    let mut git = FakeGit::new();
    // The built-in check would fail if consulted: Skip must not consult it either.
    git.unmerged = vec![UnmergedWorktree {
        path: PathBuf::from("/wt/ignored"),
        branch: Some("ignored".to_string()),
        head: "deadbeef12345678".to_string(),
    }];
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });
    let todo = FakeTodo::default();
    // The command creates marker.txt in the repository root, so a run shows on disk.
    let marker_cmd = if cfg!(windows) {
        "type nul > marker.txt"
    } else {
        "touch marker.txt"
    };
    let cfg = CompiledConfig::compile(PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        unmerged_cmd: Some(marker_cmd.to_string()),
        ..claude_only()
    })
    .unwrap();
    let marker = git.root().join("marker.txt");

    let report = check_advance_report_with(
        &state,
        &cfg,
        &git,
        &todo,
        &FakeDossier::default(),
        CustomCommands::Skip,
    )
    .unwrap();
    assert!(!marker.exists(), "Skip must not run unmerged_cmd");
    assert!(
        report
            .blockers
            .iter()
            .all(|b| !b.reason.contains("unmerged_cmd")),
        "Skip must not raise an unmerged_cmd blocker: {:?}",
        report.blockers
    );
    assert_eq!(
        report.notes.len(),
        1,
        "expected one note: {:?}",
        report.notes
    );
    assert!(
        report.notes[0].starts_with("unmerged_cmd: not run"),
        "expected the skipped-command note: {}",
        report.notes[0]
    );

    check_advance(&state, &cfg, &git, &todo, &FakeDossier::default()).unwrap();
    assert!(marker.exists(), "Run must execute unmerged_cmd");
}

#[test]
fn custom_unmerged_cmd_that_exits_0_with_stdout_refuses_and_gives_the_command_as_fix() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });
    let config = CompiledConfig::compile(PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        unmerged_cmd: Some("echo hello".to_string()),
        ..claude_only()
    })
    .unwrap();

    let blockers = check_advance(
        &state,
        &config,
        &git,
        &FakeTodo::default(),
        &FakeDossier::default(),
    )
    .unwrap();
    assert_eq!(blockers.len(), 1, "{blockers:?}");
    assert!(
        blockers[0]
            .reason
            .contains("exited 0 but printed 1 line(s) on stdout"),
        "{blockers:?}"
    );
    assert_eq!(blockers[0].fix, "echo hello");
}

#[test]
fn custom_open_tasks_cmd_that_exits_nonzero_names_the_exit_code_and_gives_the_command_as_fix() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });
    let config = CompiledConfig::compile(PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        open_tasks_cmd: Some("exit 3".to_string()),
        ..claude_only()
    })
    .unwrap();

    let blockers = check_advance(
        &state,
        &config,
        &git,
        &FakeTodo::default(),
        &FakeDossier::default(),
    )
    .unwrap();
    assert_eq!(blockers.len(), 1, "{blockers:?}");
    assert!(
        blockers[0].reason.contains("failed with exit code 3"),
        "{blockers:?}"
    );
    assert_eq!(blockers[0].fix, "exit 3");
}

#[test]
fn custom_unmerged_cmd_that_prints_20_lines_and_exits_1_shows_the_last_lines() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });
    let command = if cfg!(windows) {
        "(for /L %i in (1,1,20) do @echo line%i) & exit 1"
    } else {
        "for i in $(seq 1 20); do echo line$i; done; exit 1"
    };
    let config = CompiledConfig::compile(PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        unmerged_cmd: Some(command.to_string()),
        ..claude_only()
    })
    .unwrap();

    let blockers = check_advance(
        &state,
        &config,
        &git,
        &FakeTodo::default(),
        &FakeDossier::default(),
    )
    .unwrap();
    assert_eq!(blockers.len(), 1, "{blockers:?}");
    assert!(
        blockers[0].reason.contains("failed with exit code 1"),
        "{blockers:?}"
    );
    assert!(blockers[0].reason.contains("line20"), "{blockers:?}");
    assert_eq!(blockers[0].fix, command);
}

#[test]
fn code_to_test_refuses_open_claimed_or_blocked_task_unless_deferred_or_out_of_scope() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        scope_only: vec!["M4".to_string()],
        scope_exclude: vec!["T-020".to_string()],
        deferred: vec![Deferral {
            task_id: "T-019".to_string(),
            reason: "waiting on external API".to_string(),
            at: "2026-12-15T00:00:00Z".to_string(),
            by: Some("orchestrator".to_string()),
        }],
        ..CycleState::default()
    });

    // T-019 is deferred, T-020 is excluded, T-099 is outside M4 -> all ignored!
    let all_ignored = FakeTodo::default()
        .with_task(make_task("T-019", "blocked", None, Some("M4")))
        .with_task(make_task("T-020", "open", None, Some("M4")))
        .with_task(make_task("T-099", "claimed", None, Some("M5")));
    assert_eq!(
        validate_advance(
            &state,
            &base_config(),
            &git,
            &all_ignored,
            &FakeDossier::default()
        )
        .unwrap(),
        PhaseKind::Test
    );

    // Adding an active in-scope task refuses.
    let with_active = all_ignored.with_task(make_task("T-018", "open", None, Some("M4")));
    let err = assert_gate_refused(
        validate_advance(
            &state,
            &base_config(),
            &git,
            &with_active,
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("T-018"), "{err}");
    assert!(!err.to_string().contains("T-019"), "{err}");
    assert!(!err.to_string().contains("T-020"), "{err}");
    assert!(!err.to_string().contains("T-099"), "{err}");
}

#[test]
fn an_open_task_waiting_on_dependencies_points_at_the_first_dependency_not_dispatch() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });

    let mut waiting = make_task("T-041", "open", None, None);
    waiting.waiting_on = vec!["T-040".to_string(), "T-039".to_string()];
    let todo = FakeTodo::default()
        .with_task(make_task("T-040", "claimed", None, None))
        .with_task(make_task("T-039", "open", None, None))
        .with_task(waiting);

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let message = err.to_string();
    assert!(
        message
            .contains("in-scope task T-041 (Task T-041) is still open; it waits for T-040, T-039"),
        "{message}"
    );
    let fixes = err.fixes();
    assert!(fixes.contains(&"todo show T-040".to_string()), "{fixes:?}");
    assert!(
        !fixes.contains(&"phase dispatch T-041".to_string()),
        "{fixes:?}"
    );
    // The dependency without dependencies of its own is still dispatchable.
    assert!(
        fixes.contains(&"phase dispatch T-039".to_string()),
        "{fixes:?}"
    );
    // A claimed in-scope task suggests the deferred finish command (DEC-029).
    assert!(
        fixes.contains(&"todo done T-040 --commit HEAD --defer-verify --agent <agent>".to_string()),
        "{fixes:?}"
    );
}

#[test]
fn an_open_task_its_dispatched_worker_has_not_claimed_points_at_that_worker() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        dispatches: vec![make_dispatch("T-050", "phase-T-050-claude")],
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_task(make_task("T-050", "open", None, None));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );

    let message = err.to_string();
    assert!(
        message.contains(
            "in-scope task T-050 (Task T-050) is still open; it waits for its dispatched worker phase-T-050-claude"
        ),
        "{message}"
    );
    let fixes = err.fixes();
    assert!(fixes.contains(&"todo show T-050".to_string()), "{fixes:?}");
    assert!(
        !fixes.contains(&"phase dispatch T-050".to_string()),
        "{fixes:?}"
    );
}

#[test]
fn an_open_task_whose_dispatched_worker_landed_it_still_points_at_dispatch() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        dispatches: vec![make_dispatch("T-051", "phase-T-051-claude")],
        lands: vec![LandRecord {
            task_id: "T-051".to_string(),
            sha: "0123456789abcdef0123456789abcdef01234567".to_string(),
            at: "2026-12-15T00:00:00Z".to_string(),
            left_at: None,
        }],
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_task(make_task("T-051", "open", None, None));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );

    let message = err.to_string();
    assert!(
        !message.contains("waits for its dispatched worker"),
        "{message}"
    );
    let fixes = err.fixes();
    assert!(
        fixes.contains(&"phase dispatch T-051".to_string()),
        "{fixes:?}"
    );
    assert!(!fixes.contains(&"todo show T-051".to_string()), "{fixes:?}");
}

/// The refusal of T-016, finished by somebody else and not landed since its
/// dispatch, offers both ways out (T-306).
fn assert_names_already_landed(err: &PhaseError) {
    let fixes = err.fixes();
    assert!(
        fixes.contains(&"phase land T-016 --already-landed <commit>".to_string()),
        "{fixes:?}"
    );
    assert!(
        err.to_string().contains("phase dispatch T-016 --again"),
        "{err}"
    );
}

#[test]
fn code_to_test_refuses_undispatched_and_wrongly_finished_tasks() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        scope_only: vec!["T-016".to_string(), "T-017".to_string()],
        dispatches: vec![make_dispatch("T-016", "phase-T-016-antigravity")],
        ..CycleState::default()
    });

    // T-016 was dispatched to phase-T-016-antigravity, but finished by rogue-agent.
    // T-017 was finished without any DispatchRecord.
    let todo = FakeTodo::default()
        .with_task(make_task("T-016", "done", Some("rogue-agent"), None))
        .with_task(make_task("T-017", "done", Some("rogue-agent"), None));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let msg = err.to_string();
    assert!(
        msg.contains("T-016") && msg.contains("rogue-agent"),
        "{msg}"
    );
    assert!(
        msg.contains("T-017") && msg.contains("without a phase dispatch record"),
        "{msg}"
    );
    assert_names_already_landed(&err);
    assert!(
        err.fixes()
            .contains(&"phase adopt T-017 --reason \"<why no worker was needed>\"".to_string())
    );

    // Turning agents.enforce off skips dispatch enforcement.
    let mut relaxed = PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        ..claude_only()
    };
    relaxed.agents.enforce = false;
    let relaxed = CompiledConfig::compile(relaxed).unwrap();
    assert_eq!(
        validate_advance(&state, &relaxed, &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );
}

#[test]
fn code_to_test_refuses_undispatched_task_reported_via_finished_this_cycle() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_finished_this_cycle(make_task(
        "T-030",
        "done",
        Some("manual-agent"),
        None,
    ));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    assert!(err.to_string().contains("T-030"), "{err}");
    assert!(
        err.fixes()
            .contains(&"phase adopt T-030 --reason \"<why no worker was needed>\"".to_string())
    );
}

#[test]
fn code_to_test_refuses_dispatched_task_with_missing_done_by() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        dispatches: vec![make_dispatch("T-016", "phase-T-016-antigravity")],
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_task(make_task("T-016", "done", None, None));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    assert!(
        err.to_string().contains("without a recorded agent"),
        "{err}"
    );
    assert_names_already_landed(&err);
}

/// Persists a CODE state with the given dispatch records and, when `land_at` is
/// given, one land record of T-016 at that time (GitHub #20, DEC-057).
fn code_state_with_land(
    git: &FakeGit,
    dispatches: Vec<DispatchRecord>,
    land_at: Option<&str>,
) -> CycleState {
    git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        dispatches,
        lands: land_at
            .map(|at| LandRecord {
                task_id: "T-016".to_string(),
                sha: "0123456789abcdef0123456789abcdef01234567".to_string(),
                at: at.to_string(),
                left_at: None,
            })
            .into_iter()
            .collect(),
        ..CycleState::default()
    })
}

#[test]
fn a_task_landed_by_its_worker_and_closed_again_by_phase_passes_the_code_gate() {
    let git = FakeGit::new();
    let state = code_state_with_land(
        &git,
        vec![make_dispatch("T-016", "phase-T-016-claude")],
        Some("2026-12-16T00:00:00Z"),
    );
    let todo = FakeTodo::default().with_task(make_task("T-016", "done", Some("phase"), None));

    let next =
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap();
    assert_eq!(next, PhaseKind::Test);
}

#[test]
fn a_task_landed_by_its_worker_and_closed_again_by_the_orchestrator_passes_the_code_gate() {
    let git = FakeGit::new();
    let state = code_state_with_land(
        &git,
        vec![make_dispatch("T-016", "phase-T-016-claude")],
        Some("2026-12-16T00:00:00Z"),
    );
    let todo =
        FakeTodo::default().with_task(make_task("T-016", "done", Some("orchestrator"), None));

    let next =
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap();
    assert_eq!(next, PhaseKind::Test);
}

#[test]
fn a_land_at_the_dispatch_instant_still_passes_the_code_gate() {
    let git = FakeGit::new();
    let state = code_state_with_land(
        &git,
        vec![make_dispatch("T-016", "phase-T-016-claude")],
        Some("2026-12-15T00:00:00Z"),
    );
    let todo = FakeTodo::default().with_task(make_task("T-016", "done", Some("phase"), None));

    let next =
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap();
    assert_eq!(next, PhaseKind::Test);
}

#[test]
fn a_task_finished_by_phase_without_a_land_is_still_refused() {
    let git = FakeGit::new();
    let state = code_state_with_land(
        &git,
        vec![make_dispatch("T-016", "phase-T-016-claude")],
        None,
    );
    let todo = FakeTodo::default().with_task(make_task("T-016", "done", Some("phase"), None));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let msg = err.to_string();
    assert!(
        msg.contains("T-016") && msg.contains("was finished by `phase`"),
        "{msg}"
    );
    assert_names_already_landed(&err);
}

#[test]
fn a_land_older_than_a_later_dispatch_again_is_still_refused() {
    let git = FakeGit::new();
    let mut again = make_dispatch("T-016", "phase-T-016-claude");
    again.at = "2026-12-17T00:00:00Z".to_string();
    let state = code_state_with_land(
        &git,
        vec![make_dispatch("T-016", "phase-T-016-claude"), again],
        Some("2026-12-16T00:00:00Z"),
    );
    let todo = FakeTodo::default().with_task(make_task("T-016", "done", Some("phase"), None));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let msg = err.to_string();
    assert!(
        msg.contains("T-016") && msg.contains("was finished by `phase`"),
        "{msg}"
    );
    assert_names_already_landed(&err);
}

#[test]
fn scope_only_milestone_covers_tasks_at_any_depth() {
    let state = CycleState {
        scope_only: vec!["M".to_string()],
        ..CycleState::default()
    };

    // T-101 sits under sub-milestone S, which sits under M.
    let mut nested = make_task("T-101", "open", None, Some("S"));
    nested.ancestors = vec!["S".to_string(), "M".to_string()];
    assert!(is_in_scope(&nested, &state));

    // The entry is matched case-insensitively.
    let lowercase = CycleState {
        scope_only: vec!["m".to_string()],
        ..CycleState::default()
    };
    assert!(is_in_scope(&nested, &lowercase));

    // T-102 sits under another milestone tree that does not include M.
    let mut elsewhere = make_task("T-102", "open", None, Some("S2"));
    elsewhere.ancestors = vec!["S2".to_string(), "M2".to_string()];
    assert!(!is_in_scope(&elsewhere, &state));
}

#[test]
fn scope_exclude_milestone_leaves_out_tasks_at_any_depth() {
    let state = CycleState {
        scope_exclude: vec!["M".to_string()],
        ..CycleState::default()
    };

    let mut nested = make_task("T-101", "open", None, Some("S"));
    nested.ancestors = vec!["S".to_string(), "M".to_string()];
    assert!(!is_in_scope(&nested, &state));

    let mut elsewhere = make_task("T-102", "open", None, Some("S2"));
    elsewhere.ancestors = vec!["S2".to_string(), "M2".to_string()];
    assert!(is_in_scope(&elsewhere, &state));
}

#[test]
fn code_to_test_skips_milestones_but_still_refuses_undispatched_tasks() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        scope_only: vec!["M18".to_string()],
        ..CycleState::default()
    });

    // Sub-milestone S1 and its parent M18 were closed during CODE. Neither
    // is dispatched, so neither may block CODE -> TEST.
    let mut milestone = make_task("M18", "done", None, None);
    milestone.is_milestone = true;
    let mut sub_milestone = make_task("S1", "done", None, Some("M18"));
    sub_milestone.is_milestone = true;
    sub_milestone.ancestors = vec!["M18".to_string()];
    let todo = FakeTodo::default()
        .with_finished_this_cycle(milestone)
        .with_finished_this_cycle(sub_milestone);
    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );

    // An in-scope milestone that is still claimed does not block either.
    let mut open_milestone = make_task("S2", "claimed", None, Some("M18"));
    open_milestone.is_milestone = true;
    open_milestone.ancestors = vec!["M18".to_string()];
    let todo = todo.with_task(open_milestone);
    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );

    // A done in-scope task without a dispatch record still refuses, and the
    // fix names the task, never a milestone.
    let mut task = make_task("T-200", "done", Some("manual-agent"), Some("S1"));
    task.ancestors = vec!["S1".to_string(), "M18".to_string()];
    let todo = todo.with_finished_this_cycle(task);
    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let msg = err.to_string();
    assert!(
        msg.contains("T-200") && msg.contains("without a phase dispatch record"),
        "{msg}"
    );
    assert!(
        err.fixes()
            .contains(&"phase adopt T-200 --reason \"<why no worker was needed>\"".to_string()),
        "{:?}",
        err.fixes()
    );
    assert!(!msg.contains("S1") && !msg.contains("M18"), "{msg}");
    assert!(
        !err.fixes()
            .iter()
            .any(|fix| fix.contains("S1") || fix.contains("M18")),
        "{:?}",
        err.fixes()
    );
}

// ---------------------------------------------------------------------------
// Tasks created after phase start (T-256)
// ---------------------------------------------------------------------------

/// A CODE state started when T-256 was the highest task, scoped to milestone `M34`.
fn created_after_start_state(git: &FakeGit, scope_only: &[&str], adopted: &[&str]) -> CycleState {
    git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        scope_only: scope_only.iter().map(|s| (*s).to_string()).collect(),
        start_max_task_id: Some(256),
        adopted: adopted
            .iter()
            .map(|id| Adoption {
                task_id: (*id).to_string(),
                title: format!("Task {id}"),
                phase: PhaseKind::Code,
                reason: "done by hand".to_string(),
                at: "2026-12-18T00:00:00Z".to_string(),
            })
            .collect(),
        ..CycleState::default()
    })
}

#[test]
fn a_task_created_after_start_and_closed_by_hand_is_refused() {
    let git = FakeGit::new();
    let state = created_after_start_state(&git, &["M34"], &[]);
    // T-258 is a gap in the numbers: todo reports it missing and it is ignored.
    let todo = FakeTodo::default()
        .with_task(make_task(
            "T-257",
            "done",
            Some("orchestrator"),
            Some("M34"),
        ))
        .with_max_id(258);

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let msg = err.to_string();
    assert!(
        msg.contains("T-257") && msg.contains("finished without a phase dispatch record"),
        "{msg}"
    );
    assert!(!msg.contains("T-258"), "{msg}");
    assert!(
        err.fixes()
            .contains(&"phase adopt T-257 --reason \"<why no worker was needed>\"".to_string()),
        "{:?}",
        err.fixes()
    );
}

#[test]
fn an_adopted_task_created_after_start_passes() {
    let git = FakeGit::new();
    let state = created_after_start_state(&git, &["M34"], &["T-257"]);
    let todo = FakeTodo::default()
        .with_task(make_task(
            "T-257",
            "done",
            Some("orchestrator"),
            Some("M34"),
        ))
        .with_max_id(257);

    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );
}

#[test]
fn a_milestone_created_after_start_passes() {
    let git = FakeGit::new();
    let state = created_after_start_state(&git, &["M34"], &[]);
    let mut milestone = make_task("T-257", "done", None, Some("M34"));
    milestone.is_milestone = true;
    let todo = FakeTodo::default().with_task(milestone).with_max_id(257);

    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );
}

#[test]
fn a_task_created_after_start_outside_scope_only_passes() {
    let git = FakeGit::new();
    let state = created_after_start_state(&git, &["M34"], &[]);
    let todo = FakeTodo::default()
        .with_task(make_task(
            "T-257",
            "done",
            Some("orchestrator"),
            Some("M99"),
        ))
        .with_max_id(257);

    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );
}

#[test]
fn without_start_max_task_id_created_tasks_are_not_looked_up() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        scope_only: vec!["M34".to_string()],
        start_max_task_id: None,
        ..CycleState::default()
    });
    let todo = FakeTodo::default()
        .with_task(make_task(
            "T-257",
            "done",
            Some("orchestrator"),
            Some("M34"),
        ))
        .with_max_id(257);

    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );
}

#[test]
fn a_max_task_id_error_skips_the_created_task_lookup_and_keeps_other_blockers() {
    let git = FakeGit::new();
    let state = created_after_start_state(&git, &["M34", "T-017"], &[]);
    let mut todo = FakeTodo::default()
        .with_task(make_task(
            "T-257",
            "done",
            Some("orchestrator"),
            Some("M34"),
        ))
        .with_task(make_task("T-017", "done", Some("rogue-agent"), None))
        .with_max_id(257);
    todo.max_id_fails = true;

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let msg = err.to_string();
    assert!(
        msg.contains("T-017") && msg.contains("without a phase dispatch record"),
        "{msg}"
    );
    assert!(!msg.contains("T-257"), "{msg}");
}

#[test]
fn only_the_highest_500_created_task_ids_are_looked_up() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        start_max_task_id: Some(0),
        ..CycleState::default()
    });
    // 600 tasks were created: T-101 is the lowest ID looked up, T-100 is not.
    let todo = FakeTodo::default()
        .with_task(make_task("T-100", "done", Some("orchestrator"), None))
        .with_task(make_task("T-101", "done", Some("orchestrator"), None))
        .with_max_id(600);

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let msg = err.to_string();
    assert!(msg.contains("T-101"), "{msg}");
    assert!(!msg.contains("T-100"), "{msg}");
}

// ---------------------------------------------------------------------------
// TEST -> BUILD and BUILD -> LIVE_TEST with real git repo (DEC-019)
// ---------------------------------------------------------------------------

#[test]
fn test_and_build_gates_refuse_missing_and_failed_stamps() {
    let git = FakeGit::new();

    let no_test = git.persist_state(&CycleState {
        phase: PhaseKind::Test,
        test_stamp: None,
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &no_test,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.fixes().contains(&"phase run test".to_string()));

    let failed_test = git.persist_state(&CycleState {
        phase: PhaseKind::Test,
        test_stamp: Some(make_stamp(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            StampOutcome::Fail,
        )),
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &failed_test,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("failed"), "{err}");
    assert!(err.fixes().contains(&"phase run test".to_string()));

    let no_build = git.persist_state(&CycleState {
        phase: PhaseKind::Build,
        build_stamp: None,
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &no_build,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.fixes().contains(&"phase run build".to_string()));

    let failed_build = git.persist_state(&CycleState {
        phase: PhaseKind::Build,
        build_stamp: Some(make_stamp(
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            StampOutcome::Fail,
        )),
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &failed_build,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("failed"), "{err}");
    assert!(err.fixes().contains(&"phase run build".to_string()));
}

#[test]
fn stamp_stays_fresh_after_todo_commit_and_becomes_stale_after_source_commit() {
    let fixture = RealGitFixture::new();
    let repo = fixture.repo();
    let stamp_sha = repo.head_sha().unwrap();

    // Commit ONLY TODO.md (which is in default clean_ignore).
    fixture.write("TODO.md", "- [x] T-001 done\n");
    let _todo_sha = fixture.commit("chore: update TODO.md");

    let state = fixture.persist_state(&CycleState {
        phase: PhaseKind::Test,
        test_stamp: Some(make_stamp(&stamp_sha, StampOutcome::Pass)),
        ..CycleState::default()
    });
    assert_eq!(
        validate_advance(
            &state,
            &base_config(),
            &repo,
            &FakeTodo::default(),
            &FakeDossier::default()
        )
        .unwrap(),
        PhaseKind::Build
    );

    // Now commit a real source change: stamp must become stale.
    fixture.write("src/lib.rs", "pub fn a() -> u32 { 42 }\n");
    let _src_sha = fixture.commit("feat: change source");

    let err = assert_gate_refused(
        validate_advance(
            &state,
            &base_config(),
            &repo,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("stale"), "{err}");
    assert!(err.to_string().contains("src/lib.rs"), "{err}");
    assert!(err.fixes().contains(&"phase run test".to_string()));

    // Same freshness rule applies to BUILD -> LIVE_TEST.
    let build_state = fixture.persist_state(&CycleState {
        phase: PhaseKind::Build,
        build_stamp: Some(make_stamp(&stamp_sha, StampOutcome::Pass)),
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &build_state,
            &base_config(),
            &repo,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("stale"), "{err}");
    assert!(err.fixes().contains(&"phase run build".to_string()));
}

// ---------------------------------------------------------------------------
// LIVE_TEST -> DONE refusal reasons (DEC-018)
// ---------------------------------------------------------------------------

#[test]
fn live_test_to_done_refuses_missing_or_stale_stamp() {
    let mut git = FakeGit::new();
    let no_stamp = git.persist_state(&CycleState {
        phase: PhaseKind::LiveTest,
        live_stamp: None,
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &no_stamp,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.fixes().contains(&"phase run live-check".to_string()));

    let sha = "dddddddddddddddddddddddddddddddddddddddd";
    git.stale
        .insert(sha.to_string(), vec!["src/main.rs".to_string()]);
    let stale = git.persist_state(&CycleState {
        phase: PhaseKind::LiveTest,
        live_stamp: Some(make_stamp(sha, StampOutcome::Pass)),
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &stale,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("stale"), "{err}");
    assert!(err.fixes().contains(&"phase run live-check".to_string()));
}

#[test]
fn live_test_to_done_refuses_failed_live_run_without_new_todo_task() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::LiveTest,
        live_stamp: Some(make_stamp(
            "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
            StampOutcome::Fail,
        )),
        live_start_max_task_id: Some(40),
        ..CycleState::default()
    });

    // max_task_id == baseline -> refused.
    let todo = FakeTodo::default().with_max_id(40);
    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    assert!(err.to_string().contains("no new todo task"), "{err}");
    assert!(
        err.fixes().iter().any(|fix| fix.starts_with("todo add")),
        "{:?}",
        err.fixes()
    );

    // Missing live_start_max_task_id baseline -> also fails closed.
    let no_baseline = git.persist_state(&CycleState {
        phase: PhaseKind::LiveTest,
        live_stamp: Some(make_stamp(
            "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
            StampOutcome::Fail,
        )),
        live_start_max_task_id: None,
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &no_baseline,
            &base_config(),
            &git,
            &todo,
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("live_start_max_task_id"), "{err}");
}

// ---------------------------------------------------------------------------
// LIVE_TEST -> DONE: every task filed during LIVE_TEST has a finding (DEC-027)
// ---------------------------------------------------------------------------

/// A LIVE_TEST state with a fresh failed live-check and baseline T-040.
fn live_test_state_with_baseline(git: &FakeGit) -> CycleState {
    git.persist_state(&CycleState {
        phase: PhaseKind::LiveTest,
        live_stamp: Some(make_stamp(
            "abababababababababababababababababababab",
            StampOutcome::Fail,
        )),
        live_start_max_task_id: Some(40),
        ..CycleState::default()
    })
}

#[test]
fn live_test_to_done_refuses_task_filed_during_live_test_without_finding() {
    let git = FakeGit::new();
    let state = live_test_state_with_baseline(&git);
    let todo = FakeTodo::default()
        .with_task(make_task("T-041", "open", None, None))
        .with_max_id(41);
    let dossier = FakeDossier::default();

    let blockers = check_advance(&state, &base_config(), &git, &todo, &dossier).unwrap();
    assert_eq!(blockers.len(), 1, "{blockers:?}");
    assert_eq!(
        blockers[0].reason,
        "task T-041 (Task T-041) was filed during LIVE_TEST but has no dossier finding (DEC-027)"
    );
    assert_eq!(
        blockers[0].fix,
        "dossier found \"<what was seen>\" --task T-041 --topic <topic> --evidence \"<how it was seen>\""
    );
    assert_eq!(dossier.queried(), vec!["T-041".to_string()]);

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &dossier).unwrap_err(),
    );
    assert!(err.to_string().contains("DEC-027"), "{err}");
    assert!(
        err.fixes().contains(
            &"dossier found \"<what was seen>\" --task T-041 --topic <topic> --evidence \"<how it was seen>\""
                .to_string()
        ),
        "{:?}",
        err.fixes()
    );
}

#[test]
fn live_test_to_done_passes_when_every_filed_task_has_a_linked_finding() {
    let git = FakeGit::new();
    let state = live_test_state_with_baseline(&git);
    let todo = FakeTodo::default()
        .with_task(make_task("T-041", "open", None, None))
        .with_task(make_task("T-042", "blocked", None, None))
        .with_max_id(42);
    let dossier = FakeDossier::default()
        .with_finding("T-041", "FND-011")
        .with_finding("T-042", "FND-012");

    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &dossier).unwrap(),
        PhaseKind::Done
    );
    assert_eq!(
        dossier.queried(),
        vec!["T-041".to_string(), "T-042".to_string()]
    );

    // One of two filed tasks without a finding still blocks, naming only it.
    let partial = FakeDossier::default().with_finding("T-041", "FND-011");
    let blockers = check_advance(&state, &base_config(), &git, &todo, &partial).unwrap();
    assert_eq!(blockers.len(), 1, "{blockers:?}");
    assert!(
        blockers[0].reason.starts_with("task T-042 "),
        "{blockers:?}"
    );
}

#[test]
fn live_test_to_done_does_not_check_tasks_at_or_below_the_baseline() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::LiveTest,
        live_stamp: Some(make_stamp(
            "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd",
            StampOutcome::Pass,
        )),
        live_start_max_task_id: Some(40),
        ..CycleState::default()
    });
    let todo = FakeTodo::default()
        .with_task(make_task("T-039", "open", None, None))
        .with_task(make_task("T-040", "claimed", None, None))
        .with_max_id(40);
    // A failing dossier proves it is never queried.
    let dossier = FakeDossier::failing();

    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &dossier).unwrap(),
        PhaseKind::Done
    );
    assert!(dossier.queried().is_empty(), "{:?}", dossier.queried());

    // Without a recorded baseline nothing counts as filed during LIVE_TEST.
    let no_baseline = git.persist_state(&CycleState {
        live_start_max_task_id: None,
        ..state.clone()
    });
    let todo = todo.with_task(make_task("T-041", "open", None, None));
    assert_eq!(
        validate_advance(&no_baseline, &base_config(), &git, &todo, &dossier).unwrap(),
        PhaseKind::Done
    );
    assert!(dossier.queried().is_empty(), "{:?}", dossier.queried());
}

#[test]
fn live_test_to_done_fails_closed_when_the_dossier_query_fails() {
    let git = FakeGit::new();
    let state = live_test_state_with_baseline(&git);
    let todo = FakeTodo::default()
        .with_task(make_task("T-041", "open", None, None))
        .with_max_id(41);
    let dossier = FakeDossier::failing();

    let err = validate_advance(&state, &base_config(), &git, &todo, &dossier).unwrap_err();
    assert_eq!(err.code(), "command_failed", "{err:?}");
    assert!(err.to_string().contains("NO_DOSSIER"), "{err}");
    assert_eq!(dossier.queried(), vec!["T-041".to_string()]);
    assert!(check_advance(&state, &base_config(), &git, &todo, &dossier).is_err());
    assert_eq!(
        dossier.queried(),
        vec!["T-041".to_string(), "T-041".to_string()]
    );
}

// ---------------------------------------------------------------------------
// Multi-blocker aggregation
// ---------------------------------------------------------------------------

#[test]
fn validate_advance_collects_every_unmet_condition_and_fix_together() {
    let mut git = FakeGit::new();
    git.remove_claude_hook();
    git.branch = Some("wip".to_string());
    git.dirty = vec!["src/gates.rs".to_string()];

    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_task(make_task("T-050", "open", None, None));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let msg = err.to_string();
    assert!(msg.contains("Claude Code"), "{msg}");
    assert!(msg.contains("wip"), "{msg}");
    assert!(msg.contains("src/gates.rs"), "{msg}");
    assert!(msg.contains("T-050"), "{msg}");
    assert!(err.fixes().contains(&"phase hooks install".to_string()));
    assert!(err.fixes().contains(&"git checkout main".to_string()));
    assert!(err.fixes().contains(&"git status".to_string()));
    assert!(err.fixes().contains(&"phase dispatch T-050".to_string()));
}
