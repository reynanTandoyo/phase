//! Shared helpers of the `gates_*` tests.

#![allow(dead_code)]

use phase::config::{AgentSpec, CompiledConfig, PhaseConfig, Runner};
use phase::error::{EXIT_REFUSED, PhaseError};
use phase::gates::{DossierInspector, GitInspector, TodoInspector};
use phase::git::UnmergedWorktree;
use phase::state::{CycleState, DispatchRecord, JournalEntry, Stamp, StampOutcome, StateStore};
use phase::todo_cli::TaskInfo;
use serde_json::json;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Test fakes & helpers
// ---------------------------------------------------------------------------

pub struct FakeGit {
    pub _tmp: TempDir,
    pub root: PathBuf,
    pub common_dir: PathBuf,
    pub branch: Option<String>,
    pub dirty: Vec<String>,
    pub stale: BTreeMap<String, Vec<String>>,
    pub unmerged: Vec<UnmergedWorktree>,
}

impl FakeGit {
    pub fn new() -> Self {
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

    pub fn install_claude_hook(&self) {
        write_file(
            &self.root,
            ".claude/settings.json",
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"phase guard"}]}]}}"#,
        );
    }

    pub fn remove_claude_hook(&self) {
        let _ = fs::remove_file(self.root.join(".claude/settings.json"));
    }

    pub fn install_antigravity_hook(&self) {
        write_file(
            &self.root,
            ".agents/hooks.json",
            r#"{"hooks":{"PreToolUse":[{"matcher":"*","command":"phase guard"}]}}"#,
        );
    }

    pub fn persist_state(&self, state: &CycleState) -> CycleState {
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
pub struct FakeTodo {
    pub tasks: BTreeMap<String, TaskInfo>,
    pub open: Vec<TaskInfo>,
    pub finished: Vec<TaskInfo>,
    pub max_id: u32,
    pub max_id_fails: bool,
}

impl FakeTodo {
    pub fn with_task(mut self, task: TaskInfo) -> Self {
        if matches!(task.status.as_str(), "open" | "claimed" | "blocked") {
            self.open.push(task.clone());
        }
        self.tasks.insert(task.id.to_ascii_uppercase(), task);
        self
    }

    pub fn with_finished_this_cycle(mut self, task: TaskInfo) -> Self {
        self.finished.push(task.clone());
        self.tasks.insert(task.id.to_ascii_uppercase(), task);
        self
    }

    pub fn with_max_id(mut self, max_id: u32) -> Self {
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
pub struct FakeDossier {
    pub findings: BTreeMap<String, Vec<String>>,
    pub fail: bool,
    pub queried: RefCell<Vec<String>>,
}

impl FakeDossier {
    pub fn with_finding(mut self, task_id: &str, finding_id: &str) -> Self {
        self.findings
            .entry(task_id.to_ascii_uppercase())
            .or_default()
            .push(finding_id.to_string());
        self
    }

    pub fn failing() -> Self {
        Self {
            fail: true,
            ..Self::default()
        }
    }

    pub fn queried(&self) -> Vec<String> {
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

pub fn write_file(dir: &Path, relative: &str, content: &str) {
    let path = dir.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

/// A configuration whose levels allow only Claude workers, so the gates do not
/// ask for the Antigravity hook the built-in list needs (DEC-067).
pub fn claude_only() -> PhaseConfig {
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

pub fn base_config() -> CompiledConfig {
    let raw = PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        ..claude_only()
    };
    CompiledConfig::compile(raw).unwrap()
}

pub fn make_task(
    id: &str,
    status: &str,
    done_by: Option<&str>,
    milestone: Option<&str>,
) -> TaskInfo {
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

pub fn make_dispatch(task_id: &str, agent_name: &str) -> DispatchRecord {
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
        unconfirmed: false,
    }
}

pub fn make_stamp(sha: &str, outcome: StampOutcome) -> Stamp {
    Stamp {
        sha: sha.to_string(),
        at: "2026-12-15T00:00:00Z".to_string(),
        command: "cargo test".to_string(),
        exit_code: if outcome == StampOutcome::Pass { 0 } else { 1 },
        outcome,
    }
}

pub fn assert_gate_refused(err: PhaseError) -> PhaseError {
    assert_eq!(
        err.code(),
        "gate_refused",
        "expected gate_refused, got {err:?}"
    );
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    err
}

/// The refusal of T-016, finished by somebody else and not landed since its
/// dispatch, offers both ways out (T-306).
pub fn assert_names_already_landed(err: &PhaseError) {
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
