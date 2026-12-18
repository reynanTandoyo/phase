//! `phase defer <id> --reason <text>`: moves a task that `todo` shows as blocked
//! out of the active cycle, so the orchestrator can go past a task that waits on
//! a person without being able to empty the cycle scope (DEC-015).
//!
//! Allowed only while the cycle is in CODE or TEST, and only for an in-scope
//! task that todo reports as blocked and that is not deferred yet. The
//! deferral goes into `CycleState::deferred` and a `defer` journal entry is
//! appended, both under the state lock through
//! [`StateStore::mutate_locked_with_journal`] (DEC-017).
//!
//! [`run`] talks to the real `todo` CLI; [`run_in`] takes any
//! [`TodoInspector`] so tests can supply a fake task tracker.

use chrono::Utc;
use serde::Serialize;
use serde_json::Value;

use crate::cli::DeferArgs;
use crate::cmd::lifecycle::ORCHESTRATOR_ACTOR;
use crate::cmd::{Ctx, Report};
use crate::error::PhaseError;
use crate::gates::{self, TodoInspector};
use crate::git::Repo;
use crate::integrity;
use crate::state::{CycleState, Deferral, JournalEntry, PhaseKind, StateStore};
use crate::todo_cli::{TaskInfo, TodoCli};

/// What `phase defer` records and prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeferData {
    /// The task ID as todo spells it.
    pub task_id: String,
    /// The task's title in todo.
    pub title: String,
    /// The phase the task was deferred in.
    pub phase: PhaseKind,
    /// The trimmed reason given with `--reason`.
    pub reason: String,
    /// RFC 3339 UTC time the deferral was recorded.
    pub at: String,
}

/// Runs `phase defer` in the repository at `ctx.dir`, reading the task from the
/// `todo` CLI.
pub fn run(args: &DeferArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let repo = Repo::discover(&ctx.dir)?;
    let todo = TodoCli::default().with_cwd(repo.root());
    run_in(args, &StateStore::from_repo(&repo), &todo)
}

/// Defers the task named by `args` out of the cycle held in `store`, reading
/// the task from `todo`.
pub fn run_in<T>(args: &DeferArgs, store: &StateStore, todo: &T) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
{
    let id = args.id.trim();
    if id.is_empty() {
        return Err(
            PhaseError::invalid_args("phase defer needs a task ID, got an empty value")
                .with_hint("run `phase defer <id> --reason <text>`"),
        );
    }
    let reason = args.reason.trim();
    if reason.is_empty() {
        return Err(
            PhaseError::invalid_args("--reason needs a non-empty reason").with_hint(
                "say why the task waits, for example `--reason \"waiting for the design review\"`",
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
    let data = DeferData {
        task_id: task.id.clone(),
        title: task.title.clone(),
        phase,
        reason: reason.to_owned(),
        at: at.clone(),
    };
    let entry = JournalEntry::new(ORCHESTRATOR_ACTOR, "defer", to_value(&data)?);
    let deferral = Deferral {
        task_id: task.id.clone(),
        reason: reason.to_owned(),
        at,
        by: Some(ORCHESTRATOR_ACTOR.to_owned()),
    };
    store.mutate_locked_with_journal(entry, |current| {
        // The checks above ran without the lock; refuse if the cycle moved since.
        if current.phase != phase {
            return Err(PhaseError::gate_refused(format!(
                "the cycle moved to {} while the task was checked; nothing was deferred",
                current.phase
            ))
            .with_fix("phase status"));
        }
        check_task(&task, current)?;
        current.deferred.push(deferral);
        Ok(())
    })?;

    let human = format!(
        "Deferred {} ({}) out of the {} cycle.\nReason: {}\nThe cycle's gates skip it from now on.",
        data.task_id, data.title, data.phase, data.reason
    );
    Ok(Report::new("defer", to_value(&data)?, human).with_next(vec!["phase status".to_owned()]))
}

/// `phase defer` is open only while the cycle is in CODE or TEST.
fn check_cycle(state: &CycleState) -> Result<(), PhaseError> {
    match state.phase {
        PhaseKind::Code | PhaseKind::Test => Ok(()),
        PhaseKind::Off => Err(PhaseError::gate_refused(
            "no active cycle; the phase is OFF, so there is no cycle to defer a task from",
        )
        .with_hint("defer works only inside CODE and TEST")
        .with_fix("phase start")),
        PhaseKind::Done => Err(PhaseError::gate_refused(
            "the cycle is already DONE; a task can be deferred only while the cycle is in CODE or TEST",
        )
        .with_hint("start the next cycle to defer tasks again")
        .with_fix("phase start")),
        other => Err(PhaseError::gate_refused(format!(
            "phase defer is only allowed in CODE and TEST; the cycle is in {other}"
        ))
        .with_hint("a blocked task can be deferred only while the cycle is in CODE or TEST")
        .with_fix("phase status")),
    }
}

/// The task must be in the cycle's scope, not deferred yet, and todo must show
/// it as blocked.
fn check_task(task: &TaskInfo, state: &CycleState) -> Result<(), PhaseError> {
    if !gates::is_in_scope(task, state) {
        return Err(PhaseError::gate_refused(format!(
            "task {} is outside this cycle's scope",
            task.id
        ))
        .with_hint("only in-scope tasks can be deferred; the scope is frozen when the cycle starts")
        .with_fix("phase status"));
    }
    if gates::is_deferred(&task.id, state) {
        return Err(PhaseError::gate_refused(format!(
            "task {} is already deferred in this cycle",
            task.id
        ))
        .with_fix("phase status"));
    }
    if !task.status.eq_ignore_ascii_case("blocked") {
        return Err(PhaseError::gate_refused(format!(
            "task {} ({}) is {} in todo; phase defer only moves a task that todo shows as blocked",
            task.id, task.title, task.status
        ))
        .with_hint("if the task waits on a person, block it in todo first, then defer it")
        .with_fix(format!(
            "todo block {} --note \"<why>\" --release --agent <agent>",
            task.id
        )));
    }
    Ok(())
}

fn to_value<S: Serialize>(data: &S) -> Result<Value, PhaseError> {
    serde_json::to_value(data)
        .map_err(|err| PhaseError::command_failed(format!("cannot encode the report: {err}")))
}
