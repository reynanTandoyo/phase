//! Integration tests for `phase defer` (T-039; DEC-015).
//!
//! Each test runs [`run_in`] against a temporary state folder and a fake todo
//! tracker ([`FakeTodo`]), so no `todo` binary or git checkout is needed.

use std::collections::BTreeMap;

use phase::cli::DeferArgs;
use phase::cmd::defer::run_in;
use phase::error::{EXIT_REFUSED, EXIT_USAGE, PhaseError};
use phase::gates::TodoInspector;
use phase::integrity;
use phase::state::{CycleState, JournalEntry, PhaseKind, StateStore};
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

fn task(id: &str, status: &str) -> TaskInfo {
    TaskInfo {
        id: id.to_owned(),
        title: format!("Task {id}"),
        status: status.to_owned(),
        owner: None,
        done_by: None,
        difficulty: Some(1),
        milestone: None,
        waiting_on: Vec::new(),
        ..Default::default()
    }
}

/// A fresh state folder whose cycle is in `phase`, with the given scope. The
/// state is written through the journaled path, so the hash chain verifies.
fn cycle(phase: PhaseKind, only: &[&str], exclude: &[&str]) -> (TempDir, StateStore) {
    let tmp = TempDir::new().unwrap();
    let store = StateStore::open(tmp.path());
    let scope_only: Vec<String> = only.iter().map(|id| (*id).to_owned()).collect();
    let scope_exclude: Vec<String> = exclude.iter().map(|id| (*id).to_owned()).collect();
    store
        .mutate_locked_with_journal(JournalEntry::new("test", "start", json!({})), |state| {
            *state = CycleState {
                phase,
                cycle_id: Some("cycle-test".to_owned()),
                scope_only,
                scope_exclude,
                ..CycleState::default()
            };
            Ok(())
        })
        .unwrap();
    (tmp, store)
}

fn args(id: &str, reason: &str) -> DeferArgs {
    DeferArgs {
        id: id.to_owned(),
        reason: reason.to_owned(),
    }
}

// ---------------------------------------------------------------------------
// Successful deferrals
// ---------------------------------------------------------------------------

#[test]
fn blocked_in_scope_task_is_deferred_and_recorded() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &[]);
    let todo = FakeTodo::with(&[task("T-001", "blocked")]);

    let report = run_in(
        &args("T-001", "  waiting for the design review  "),
        &store,
        &todo,
    )
    .unwrap();

    assert_eq!(report.command, "defer");
    assert_eq!(report.data["task_id"], "T-001");
    assert_eq!(report.data["title"], "Task T-001");
    assert_eq!(report.data["phase"], "CODE");
    assert_eq!(report.data["reason"], "waiting for the design review");
    assert_eq!(report.next, vec!["phase status".to_owned()]);

    let state = store.read_unlocked().unwrap();
    assert_eq!(state.deferred.len(), 1);
    let deferral = &state.deferred[0];
    assert_eq!(deferral.task_id, "T-001");
    assert_eq!(deferral.reason, "waiting for the design review");
    assert_eq!(deferral.by.as_deref(), Some("orchestrator"));
    assert!(!deferral.at.is_empty());
}

#[test]
fn defer_is_allowed_during_test() {
    let (_tmp, store) = cycle(PhaseKind::Test, &[], &[]);
    let todo = FakeTodo::with(&[task("T-001", "blocked")]);

    run_in(&args("T-001", "waiting"), &store, &todo).unwrap();

    let state = store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Test);
    assert_eq!(state.deferred.len(), 1);
}

#[test]
fn blocked_task_under_an_in_scope_milestone_is_deferred() {
    let (_tmp, store) = cycle(PhaseKind::Code, &["T-014"], &[]);
    let mut child = task("T-015", "blocked");
    child.milestone = Some("T-014".to_owned());
    let todo = FakeTodo::with(&[child]);

    run_in(&args("T-015", "waiting"), &store, &todo).unwrap();

    assert_eq!(store.read_unlocked().unwrap().deferred[0].task_id, "T-015");
}

#[test]
fn deferral_appends_a_chained_defer_journal_entry() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &[]);
    let todo = FakeTodo::with(&[task("T-001", "blocked")]);
    let before = store.read_journal().unwrap().len();

    run_in(&args("T-001", "waiting"), &store, &todo).unwrap();

    let journal = store.read_journal().unwrap();
    assert_eq!(journal.len(), before + 1);
    let previous = &journal[journal.len() - 2];
    let entry = &journal[journal.len() - 1];
    assert_eq!(entry.action, "defer");
    assert_eq!(entry.agent, "orchestrator");
    assert_eq!(entry.details["task_id"], "T-001");
    assert_eq!(entry.details["reason"], "waiting");
    assert_eq!(entry.details["phase"], "CODE");
    assert_eq!(entry.prev_hash, previous.hash);
    assert_eq!(
        store.read_unlocked().unwrap().journal_head,
        entry.hash,
        "state.json must point at the defer entry"
    );
    integrity::verify(&store).unwrap();
}

// ---------------------------------------------------------------------------
// Refusals
// ---------------------------------------------------------------------------

#[test]
fn defer_is_refused_outside_code_and_test() {
    for phase in [
        PhaseKind::Off,
        PhaseKind::Build,
        PhaseKind::LiveTest,
        PhaseKind::Done,
    ] {
        let (_tmp, store) = cycle(phase, &[], &[]);
        let todo = FakeTodo::with(&[task("T-001", "blocked")]);
        let journal_before = store.read_journal().unwrap().len();

        let err = run_in(&args("T-001", "waiting"), &store, &todo).unwrap_err();

        assert_eq!(err.code(), "gate_refused", "{phase}");
        assert_eq!(err.exit_code(), EXIT_REFUSED, "{phase}");
        assert!(
            store.read_unlocked().unwrap().deferred.is_empty(),
            "{phase}"
        );
        assert_eq!(
            store.read_journal().unwrap().len(),
            journal_before,
            "{phase}"
        );
    }
}

#[test]
fn open_claimed_and_done_tasks_are_refused_with_the_block_fix() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &[]);
    let todo = FakeTodo::with(&[
        task("T-001", "open"),
        task("T-002", "claimed"),
        task("T-003", "done"),
    ]);
    let state_before = store.read_unlocked().unwrap();
    let journal_before = store.read_journal().unwrap().len();

    for id in ["T-001", "T-002", "T-003"] {
        let err = run_in(&args(id, "waiting"), &store, &todo).unwrap_err();

        assert_eq!(err.code(), "gate_refused", "{id}");
        assert_eq!(err.exit_code(), EXIT_REFUSED, "{id}");
        assert!(
            err.to_string()
                .contains("only moves a task that todo shows as blocked"),
            "{err}"
        );
    }

    let open_err = run_in(&args("T-001", "waiting"), &store, &todo).unwrap_err();
    assert!(
        open_err
            .fixes()
            .iter()
            .any(|fix| fix.starts_with("todo block T-001") && fix.contains("--release")),
        "{:?}",
        open_err.fixes()
    );
    assert_eq!(store.read_unlocked().unwrap(), state_before);
    assert_eq!(store.read_journal().unwrap().len(), journal_before);
}

#[test]
fn blocked_task_outside_the_scope_is_refused() {
    let (_tmp, store) = cycle(PhaseKind::Code, &["T-010"], &[]);
    let todo = FakeTodo::with(&[task("T-001", "blocked"), task("T-010", "blocked")]);

    let err = run_in(&args("T-001", "waiting"), &store, &todo).unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string().contains("outside this cycle's scope"),
        "{err}"
    );
    assert!(store.read_unlocked().unwrap().deferred.is_empty());
}

#[test]
fn blocked_task_excluded_from_the_cycle_is_refused() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &["T-001"]);
    let todo = FakeTodo::with(&[task("T-001", "blocked")]);

    let err = run_in(&args("T-001", "waiting"), &store, &todo).unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string().contains("outside this cycle's scope"),
        "{err}"
    );
    assert!(store.read_unlocked().unwrap().deferred.is_empty());
}

#[test]
fn a_task_is_deferred_only_once_per_cycle() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &[]);
    let todo = FakeTodo::with(&[task("T-001", "blocked")]);
    run_in(&args("T-001", "first reason"), &store, &todo).unwrap();

    let err = run_in(&args("T-001", "second reason"), &store, &todo).unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert!(err.to_string().contains("already deferred"), "{err}");
    let state = store.read_unlocked().unwrap();
    assert_eq!(state.deferred.len(), 1);
    assert_eq!(state.deferred[0].reason, "first reason");
    // One start entry and one defer entry; the refused call wrote nothing.
    assert_eq!(store.read_journal().unwrap().len(), 2);
}

#[test]
fn unknown_task_is_refused_with_the_todo_not_found_message() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &[]);
    let todo = FakeTodo::with(&[]);

    let err = run_in(&args("T-404", "waiting"), &store, &todo).unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert!(err.to_string().contains("T-404 not found"), "{err}");
    assert!(store.read_unlocked().unwrap().deferred.is_empty());
}

#[test]
fn empty_task_id_or_reason_is_invalid_arguments() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &[]);
    let todo = FakeTodo::with(&[task("T-001", "blocked")]);

    for (id, reason) in [("T-001", "   "), ("  ", "waiting")] {
        let err = run_in(&args(id, reason), &store, &todo).unwrap_err();

        assert_eq!(err.code(), "invalid_args", "id={id:?} reason={reason:?}");
        assert_eq!(err.exit_code(), EXIT_USAGE, "id={id:?} reason={reason:?}");
    }
    assert!(store.read_unlocked().unwrap().deferred.is_empty());
    assert_eq!(store.read_journal().unwrap().len(), 1);
}
