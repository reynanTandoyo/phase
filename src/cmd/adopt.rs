//! `phase adopt <id> --reason <text>`: adopts an in-scope task that the
//! orchestrator finished by hand so it passes the dispatch-record gate with a
//! recorded reason (DEC-062).
//!
//! Allowed only while the cycle is in CODE or TEST, and only for an in-scope,
//! non-milestone task that `todo` reports as done, that has no dispatch record
//! in the cycle, and that is not adopted yet. The adoption goes into
//! `CycleState::adopted` and an `adopt` journal entry is appended, both under
//! the state lock through [`StateStore::mutate_locked_with_journal`] (DEC-017).
//!
//! [`run`] talks to the real `todo` CLI; [`run_in`] takes any
//! [`TodoInspector`] so tests can supply a fake task tracker.

use chrono::Utc;
use serde::Serialize;
use serde_json::Value;

use crate::cli::AdoptArgs;
use crate::cmd::lifecycle::ORCHESTRATOR_ACTOR;
use crate::cmd::{Ctx, Report};
use crate::error::PhaseError;
use crate::gates::{self, TodoInspector};
use crate::git::Repo;
use crate::integrity;
use crate::state::{Adoption, CycleState, JournalEntry, PhaseKind, StateStore};
use crate::todo_cli::{TaskInfo, TodoCli};

/// What `phase adopt` records and prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AdoptData {
    /// The task ID as todo spells it.
    pub task_id: String,
    /// The task's title in todo.
    pub title: String,
    /// The phase the task was adopted in.
    pub phase: PhaseKind,
    /// The trimmed reason given with `--reason`.
    pub reason: String,
    /// RFC 3339 UTC time the adoption was recorded.
    pub at: String,
}

/// Runs `phase adopt` in the repository at `ctx.dir`, reading the task from the
/// `todo` CLI.
pub fn run(args: &AdoptArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let repo = Repo::discover(&ctx.dir)?;
    let todo = TodoCli::default().with_cwd(repo.root());
    run_in(args, &StateStore::from_repo(&repo), &todo)
}

/// Adopts the hand-closed task named by `args` in the cycle held in `store`,
/// reading the task from `todo`.
pub fn run_in<T>(args: &AdoptArgs, store: &StateStore, todo: &T) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
{
    let id = args.id.trim();
    if id.is_empty() {
        return Err(
            PhaseError::invalid_args("phase adopt needs a task ID, got an empty value")
                .with_hint("run `phase adopt <id> --reason <text>`"),
        );
    }
    let reason = args.reason.trim();
    if reason.is_empty() {
        return Err(
            PhaseError::invalid_args("--reason needs a non-empty reason").with_hint(
                "say why no worker was needed, for example `--reason \"ten-minute probe outside the repository\"`",
            ),
        );
    }

    let state = store.read_unlocked()?;
    check_cycle(&state)?;
    integrity::verify(store)?;

    let task = todo.task(id)?;
    check_task(&task, &state)?;

    let phase = state.phase;
    let at = Utc::now().to_rfc3339();
    let data = AdoptData {
        task_id: task.id.clone(),
        title: task.title.clone(),
        phase,
        reason: reason.to_owned(),
        at: at.clone(),
    };
    let entry = JournalEntry::new(ORCHESTRATOR_ACTOR, "adopt", to_value(&data)?);
    let adoption = Adoption {
        task_id: task.id.clone(),
        title: task.title.clone(),
        phase,
        reason: reason.to_owned(),
        at,
    };
    store.mutate_locked_with_journal(entry, |current| {
        // The checks above ran without the lock; refuse if the cycle moved since.
        if current.phase != phase {
            return Err(PhaseError::gate_refused(format!(
                "the cycle moved to {} while the task was checked; nothing was adopted",
                current.phase
            ))
            .with_fix("phase status"));
        }
        check_task(&task, current)?;
        current.adopted.push(adoption);
        Ok(())
    })?;

    let human = format!(
        "Adopted {} ({}) in the {} cycle.\nReason: {}\nThe dispatch-record gate now passes it.",
        data.task_id, data.title, data.phase, data.reason
    );
    Ok(Report::new("adopt", to_value(&data)?, human).with_next(vec!["phase status".to_owned()]))
}

/// `phase adopt` is open only while the cycle is in CODE or TEST.
fn check_cycle(state: &CycleState) -> Result<(), PhaseError> {
    match state.phase {
        PhaseKind::Code | PhaseKind::Test => Ok(()),
        PhaseKind::Off => Err(PhaseError::gate_refused(
            "no active cycle; the phase is OFF, so there is no cycle to adopt a task into",
        )
        .with_hint("adopt works only inside CODE and TEST")
        .with_fix("phase start")),
        PhaseKind::Done => Err(PhaseError::gate_refused(
            "the cycle is already DONE; a task can be adopted only while the cycle is in CODE or TEST",
        )
        .with_hint("start the next cycle to adopt tasks again")
        .with_fix("phase start")),
        other => Err(PhaseError::gate_refused(format!(
            "phase adopt is only allowed in CODE and TEST; the cycle is in {other}"
        ))
        .with_hint("a hand-closed task can be adopted only while the cycle is in CODE or TEST")
        .with_fix("phase status")),
    }
}

/// The task must not be a milestone, must be in the cycle's scope, must not be
/// adopted yet, must be done in todo, and must have no dispatch record in this
/// cycle.
fn check_task(task: &TaskInfo, state: &CycleState) -> Result<(), PhaseError> {
    if task.is_milestone {
        return Err(PhaseError::gate_refused(format!(
            "task {} ({}) is a milestone; milestones are never dispatched and need no adoption",
            task.id, task.title
        ))
        .with_fix("phase status"));
    }
    if !gates::is_in_scope(task, state) {
        return Err(PhaseError::gate_refused(format!(
            "task {} is outside this cycle's scope",
            task.id
        ))
        .with_hint("only in-scope tasks can be adopted; the scope is frozen when the cycle starts")
        .with_fix("phase status"));
    }
    if gates::is_adopted(&task.id, state) {
        return Err(PhaseError::gate_refused(format!(
            "task {} is already adopted in this cycle",
            task.id
        ))
        .with_fix("phase status"));
    }
    if !task.status.eq_ignore_ascii_case("done") {
        let fix = if task.status.eq_ignore_ascii_case("open") {
            format!("phase dispatch {}", task.id)
        } else {
            format!("todo show {}", task.id)
        };
        return Err(PhaseError::gate_refused(format!(
            "task {} ({}) is {} in todo; phase adopt only accepts a task that todo shows as done",
            task.id, task.title, task.status
        ))
        .with_hint("close the task in todo first, or dispatch a worker for it")
        .with_fix(fix));
    }
    if state
        .dispatches
        .iter()
        .any(|record| record.task_id.eq_ignore_ascii_case(&task.id))
    {
        return Err(PhaseError::gate_refused(format!(
            "task {} ({}) already has a dispatch record in this cycle; phase adopt is only for tasks finished without a dispatch record",
            task.id, task.title
        ))
        .with_hint("a dispatched task must be finished by its dispatched worker or landed by it")
        .with_fix("phase status"));
    }
    Ok(())
}

fn to_value<S: Serialize>(data: &S) -> Result<Value, PhaseError> {
    serde_json::to_value(data)
        .map_err(|err| PhaseError::command_failed(format!("cannot encode the report: {err}")))
}
