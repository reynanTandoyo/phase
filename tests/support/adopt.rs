//! Shared helpers of the `adopt_*` tests.

#![allow(dead_code)]

use phase::cli::AdoptArgs;
use phase::error::PhaseError;
use phase::gates::{DossierInspector, TodoInspector};
use phase::state::{CycleState, DispatchRecord, JournalEntry, PhaseKind, StateStore};
use phase::todo_cli::TaskInfo;
use serde_json::json;
use std::collections::BTreeMap;
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// A todo tracker holding a fixed set of tasks.
#[derive(Default)]
pub struct FakeTodo {
    pub tasks: BTreeMap<String, TaskInfo>,
}

impl FakeTodo {
    pub fn with(tasks: &[TaskInfo]) -> Self {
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
pub struct FakeDossier;

impl DossierInspector for FakeDossier {
    fn findings_for_task(&self, _id: &str) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }
}

pub fn task(id: &str, status: &str) -> TaskInfo {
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

pub fn dispatch_record(task_id: &str, agent_name: &str) -> DispatchRecord {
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
        unconfirmed: false,
    }
}

pub fn init_state(store: &StateStore, desired: CycleState) {
    store
        .mutate_locked_with_journal(JournalEntry::new("test", "start", json!({})), |state| {
            *state = desired;
            Ok(())
        })
        .unwrap();
}

/// A fresh state folder whose cycle is in `phase`, with the given scope.
pub fn cycle(phase: PhaseKind, only: &[&str], exclude: &[&str]) -> (TempDir, StateStore) {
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

pub fn args(id: &str, reason: &str) -> AdoptArgs {
    AdoptArgs {
        id: id.to_owned(),
        reason: reason.to_owned(),
    }
}
