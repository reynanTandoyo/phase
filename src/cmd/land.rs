//! `phase land` and `phase leave` (DEC-037): the worker's own finish.
//!
//! `phase land <id>` rebases the task branch onto the target branch, runs
//! `land_check_cmd` in the worktree, fast-forwards the target branch in the
//! main checkout, pushes it when it has an upstream, and finishes the task with
//! `todo done`. `phase leave <id>` removes the task worktree and branch after
//! the worker has reported to its orchestrator.
//!
//! So far `phase land` resolves the task worktree (see [`resolve`]), takes the
//! land lock, rebases the task branch and runs the land check; the remaining
//! land steps are not implemented yet. `phase leave` is still a stub.

use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use crate::accepted;
use crate::cli::{LandArgs, LeaveArgs};
use crate::cmd::{Ctx, Report};
use crate::config::CompiledConfig;
use crate::error::PhaseError;
use crate::git::{RebaseOutcome, Repo};
use crate::lock::FileLock;
use crate::runner::{self, Echo, RunOptions};
use crate::state::{DispatchRecord, PhaseKind, StateStore};

/// How long `phase land` waits for another land to release the land lock.
const LAND_LOCK_TIMEOUT: Duration = Duration::from_secs(600);

/// Everything `phase land` needs about one task, resolved before any change
/// is made (DEC-037).
#[derive(Debug)]
pub struct LandContext {
    /// The main checkout, the first worktree git lists. The target branch is
    /// fast-forwarded here.
    pub main: Repo,
    /// The task worktree, which has the task branch checked out.
    pub worktree: Repo,
    /// The task branch, without `refs/heads/`. It equals the recorded branch.
    pub branch: String,
    /// The branch the task branch lands on (`target_branch` of the accepted config).
    pub target: String,
    /// The last dispatch record of the task in this cycle.
    pub record: DispatchRecord,
    /// The accepted configuration the cycle runs with.
    pub config: CompiledConfig,
    /// The state store of the cycle, shared by every worktree of the repository.
    pub store: StateStore,
}

/// Runs `phase land <id>` (DEC-037). It resolves the task worktree, holds the
/// land lock while it rebases the task branch onto the target, runs the land
/// check in the worktree, and then stops, because the remaining land steps are
/// not implemented yet.
///
/// A rebase conflict is refused and nothing is changed: the orchestrator
/// resolves it, so the worker only reports it with `todo stuck`. A failing land
/// check is refused too; the target branch is not moved.
pub fn run_land(args: &LandArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let land = resolve(&args.task, &ctx.dir)?;
    // Held until this function returns, so lands never overlap (DEC-037).
    let _land_lock =
        FileLock::acquire_with_timeout(land.main.phase_dir().join("land.lock"), LAND_LOCK_TIMEOUT)?;

    if let RebaseOutcome::Conflict(files) = land.worktree.rebase_onto(&land.target)? {
        let files = files.join(", ");
        return Err(PhaseError::gate_refused(format!(
            "land conflict: {} does not rebase cleanly onto {}; conflicting files: {files}; nothing was changed",
            land.branch, land.target
        ))
        .with_hint("report it to the orchestrator; do not resolve another task's conflict yourself")
        .with_fix(format!(
            "todo stuck {} --note \"land conflict: {files}\" --agent {}",
            land.record.task_id, land.record.agent_name
        )));
    }

    if let Some(check) = land.config.effective_land_check_cmd() {
        echo_line(ctx, &format!("Running land check (`{check}`)..."));
        let options = RunOptions::new()
            .cwd(land.worktree.root())
            .echo(Echo::Stderr);
        let outcome = runner::run_shell(check, &options)?;
        if !outcome.success() {
            return Err(PhaseError::command_failed(format!(
                "land check `{check}` failed with exit {} after rebasing onto {}; nothing was merged",
                outcome.exit_code, land.target
            ))
            .with_hint("if the error is in your task's files, fix it, commit and run phase land again; otherwise report it with todo stuck")
            .with_fix(format!("phase land {}", land.record.task_id)));
        }
    }

    Err(PhaseError::command_failed(
        "phase land: the remaining land steps are not implemented yet",
    ))
}

/// Prints one progress line: to stderr with `--json`, so stdout stays a single
/// JSON envelope, else to stdout (the same rule as `phase run`).
fn echo_line(ctx: &Ctx, line: &str) {
    let _ = if ctx.json {
        let mut err = io::stderr().lock();
        writeln!(err, "{line}").and_then(|()| err.flush())
    } else {
        let mut out = io::stdout().lock();
        writeln!(out, "{line}").and_then(|()| out.flush())
    };
}

/// Runs `phase leave <id>` (DEC-037). Not implemented yet.
pub fn run_leave(_args: &LeaveArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    Err(PhaseError::command_failed(
        "phase leave is not implemented yet",
    ))
}

/// Finds the task worktree and the target branch for `task`, seen from `dir`
/// (a worktree or the main checkout). It changes nothing.
///
/// It refuses unless the cycle is in CODE, `task` was started by `phase dispatch`
/// in this cycle, its worktree still has the recorded branch checked out, and
/// that worktree has no uncommitted path.
pub fn resolve(task: &str, dir: &Path) -> Result<LandContext, PhaseError> {
    let here = Repo::discover(dir)?;
    let main_path = here
        .worktrees()?
        .first()
        .map_or_else(|| here.root().to_path_buf(), |main| main.path.clone());
    let main = Repo::discover(&main_path)?;
    let store = StateStore::from_repo(&main);
    let state = store.read_unlocked()?;
    if state.phase != PhaseKind::Code {
        return Err(PhaseError::gate_refused(format!(
            "phase land runs in CODE; the cycle is in {}",
            state.phase
        ))
        .with_fix("phase status"));
    }

    let record = state
        .dispatches
        .iter()
        .rev()
        .find(|record| record.task_id.eq_ignore_ascii_case(task))
        .cloned()
        .ok_or_else(|| {
            PhaseError::gate_refused(format!(
                "{task} was not started by phase dispatch in this cycle"
            ))
            .with_fix("phase status")
        })?;
    let branch = record.branch.clone().ok_or_else(|| {
        PhaseError::gate_refused(format!("the dispatch record of {task} names no branch"))
            .with_fix("phase status")
    })?;

    let worktree = find_worktree(task, &record, &branch, &here, &main)?;

    let dirty = worktree.dirty_paths()?;
    if !dirty.is_empty() {
        return Err(PhaseError::gate_refused(format!(
            "commit your work first: {}",
            dirty.join(", ")
        ))
        .with_hint("commit the changes in the task worktree, then run phase land again"));
    }

    let config = accepted::load_accepted(&main)?.ok_or_else(|| {
        PhaseError::gate_refused("no accepted phase.toml found for the current cycle")
            .with_hint("phase land needs the accepted target_branch")
            .with_fix("phase status")
    })?;
    let target = config.target_branch().trim().to_owned();

    Ok(LandContext {
        main,
        worktree,
        branch,
        target,
        record,
        config,
        store,
    })
}

/// Returns the linked worktree of `task` that has `branch` checked out.
///
/// The recorded worktree folder wins when it still exists. Otherwise the
/// checkout `here` is used, when it is a linked worktree on `branch`. The main
/// checkout is never a task worktree.
fn find_worktree(
    task: &str,
    record: &DispatchRecord,
    branch: &str,
    here: &Repo,
    main: &Repo,
) -> Result<Repo, PhaseError> {
    let not_found = || {
        PhaseError::gate_refused(format!("cannot find the worktree of {task}"))
            .with_hint("run phase land from the task worktree, or from the main checkout when its folder still exists")
            .with_fix("phase status")
    };

    let recorded = record
        .worktree_path
        .as_deref()
        .map(Path::new)
        .filter(|path| path.is_dir())
        .and_then(|path| Repo::discover(path).ok());
    let worktree = match recorded {
        Some(repo) => repo,
        None => {
            let linked = here.root() != main.root();
            if linked && here.current_branch()?.as_deref() == Some(branch) {
                here.clone()
            } else {
                return Err(not_found());
            }
        }
    };
    if worktree.root() == main.root() {
        return Err(not_found());
    }

    let actual = worktree.current_branch()?;
    if actual.as_deref() != Some(branch) {
        let on = actual.map_or_else(
            || "a detached HEAD".to_owned(),
            |name| format!("branch {name}"),
        );
        return Err(PhaseError::gate_refused(format!(
            "the worktree {} of {task} is on {on}, but the dispatch record names branch {branch}",
            worktree.root().display(),
        ))
        .with_fix("phase status"));
    }
    Ok(worktree)
}
