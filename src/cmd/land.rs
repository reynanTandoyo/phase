//! `phase land` and `phase leave` (DEC-037): the worker's own finish.
//!
//! `phase land <id>` (DEC-037) runs in the worker's worktree. It rebases the
//! task branch onto the target branch, runs `land_check_cmd` in the worktree,
//! fast-forwards the target branch in the main checkout (rebasing and checking
//! again when the target moved, up to three rounds), and pushes the target when
//! the main checkout tracks it on an upstream. It reports the landed commit.
//! Recording the land and `todo done` are not implemented yet.
//!
//! `phase leave <id>` removes the task worktree and branch after the worker has
//! reported to its orchestrator. It is still a stub.

use std::io::{self, Write};
use std::path::Path;
use std::thread;
use std::time::Duration;

use serde_json::json;

use crate::accepted;
use crate::cli::{LandArgs, LeaveArgs};
use crate::cmd::{Ctx, Report};
use crate::config::CompiledConfig;
use crate::error::PhaseError;
use crate::git::{FfOutcome, RebaseOutcome, Repo};
use crate::lock::FileLock;
use crate::runner::{self, Echo, RunOptions};
use crate::state::{DispatchRecord, PhaseKind, StateStore};

/// How long `phase land` waits for another land to release the land lock.
const LAND_LOCK_TIMEOUT: Duration = Duration::from_secs(600);
/// How many rounds of rebase, land check and fast-forward `phase land` runs
/// before it gives up because the target branch keeps moving.
const MAX_LAND_ATTEMPTS: u32 = 3;
/// How many times a fast-forward is retried while another git process holds
/// the index lock of the main checkout.
const MAX_BUSY_RETRIES: u32 = 5;
/// The wait before each retry of a busy main checkout.
const BUSY_WAIT: Duration = Duration::from_secs(2);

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

/// Runs `phase land <id>` (DEC-037). It holds the land lock while it checks that
/// the main checkout is on the target branch, then rebases the task branch,
/// runs the land check in the worktree and fast-forwards the target in the main
/// checkout. When the target moved in between, it rebases and checks again, up
/// to [`MAX_LAND_ATTEMPTS`] rounds. Then it pushes the target when the main
/// checkout tracks an upstream of that branch.
///
/// A rebase conflict and a failing land check are refused and nothing is
/// changed: the orchestrator resolves a conflict, so the worker only reports it
/// with `todo stuck`. The recording and `todo done` steps follow in a later change.
pub fn run_land(args: &LandArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let land = resolve(&args.task, &ctx.dir)?;
    // Held until this function returns, so lands never overlap (DEC-037).
    let _land_lock =
        FileLock::acquire_with_timeout(land.main.phase_dir().join("land.lock"), LAND_LOCK_TIMEOUT)?;
    ensure_target_checked_out(&land)?;

    let mut attempt = 1;
    loop {
        rebase_or_refuse(&land)?;
        run_land_check(ctx, &land)?;
        match fast_forward(ctx, &land)? {
            FfOutcome::Merged => break,
            FfOutcome::NotFastForward if attempt < MAX_LAND_ATTEMPTS => attempt += 1,
            FfOutcome::NotFastForward => {
                return Err(PhaseError::command_failed(
                    "the target branch kept moving; run phase land again",
                )
                .with_fix(format!("phase land {}", land.record.task_id)));
            }
            FfOutcome::LocalChanges(message) => {
                return Err(PhaseError::gate_refused(format!(
                    "the main checkout has uncommitted changes in files this task changes: {}",
                    message.trim()
                ))
                .with_fix("git status"));
            }
            FfOutcome::Busy(message) => {
                return Err(PhaseError::command_failed(format!(
                    "the main checkout is busy: {}",
                    message.trim()
                ))
                .with_hint("another git process holds its index lock; run phase land again")
                .with_fix(format!("phase land {}", land.record.task_id)));
            }
        }
    }

    let sha = land.worktree.head_sha()?;
    let (pushed, push_warning) = push_target(&land);
    let short = sha.get(..8).unwrap_or(&sha);
    let mut human = format!(
        "Landed {}: {} is now at {short}.",
        land.record.task_id, land.target
    );
    if let Some(warning) = &push_warning {
        human.push_str(&format!("\nWarning: {warning}"));
    }
    let data = json!({
        "task": land.record.task_id,
        "branch": land.branch,
        "target": land.target,
        "sha": sha,
        "pushed": pushed,
        "push_warning": push_warning,
    });
    Ok(Report::new("land", data, human))
}

/// Refuses unless the main checkout has the target branch checked out. The
/// fast-forward moves the branch checked out there, so any other branch would
/// be moved by mistake.
fn ensure_target_checked_out(land: &LandContext) -> Result<(), PhaseError> {
    let on = land.main.current_branch()?;
    if on.as_deref() == Some(land.target.as_str()) {
        return Ok(());
    }
    let on = on.map_or_else(
        || "a detached HEAD".to_owned(),
        |name| format!("branch {name}"),
    );
    Err(PhaseError::gate_refused(format!(
        "the main checkout {} is on {on}, not {}; nothing was changed",
        land.main.root().display(),
        land.target
    ))
    .with_fix(format!(
        "git -C \"{}\" checkout {}",
        land.main.root().display(),
        land.target
    )))
}

/// Rebases the task branch onto the target branch. A conflict is refused and
/// nothing is changed (DEC-037).
fn rebase_or_refuse(land: &LandContext) -> Result<(), PhaseError> {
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
    Ok(())
}

/// Runs `land_check_cmd` in the task worktree, when one is configured. A failing
/// check is refused and the target branch is not moved.
fn run_land_check(ctx: &Ctx, land: &LandContext) -> Result<(), PhaseError> {
    let Some(check) = land.config.effective_land_check_cmd() else {
        return Ok(());
    };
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
    Ok(())
}

/// Fast-forwards the target branch in the main checkout to the task branch. A
/// busy main checkout is retried after a short wait, up to [`MAX_BUSY_RETRIES`]
/// times; the last outcome is returned.
fn fast_forward(ctx: &Ctx, land: &LandContext) -> Result<FfOutcome, PhaseError> {
    let mut retries = 0;
    loop {
        match land.main.ff_merge(&land.branch)? {
            FfOutcome::Busy(_) if retries < MAX_BUSY_RETRIES => {
                retries += 1;
                echo_line(
                    ctx,
                    "The main checkout is busy; retrying the fast-forward...",
                );
                thread::sleep(BUSY_WAIT);
            }
            outcome => return Ok(outcome),
        }
    }
}

/// Pushes the target branch when the main checkout tracks it on its upstream
/// (DEC-037). A failed push is only a warning: the local target is already
/// fast-forwarded. Returns whether it pushed, and the warning when it did not.
fn push_target(land: &LandContext) -> (bool, Option<String>) {
    let Some((remote, branch)) = land.main.upstream(&land.target) else {
        return (false, None);
    };
    if branch != land.target {
        return (false, None);
    }
    match land.main.push(&remote, &land.target) {
        Ok(()) => (true, None),
        Err(message) => (false, Some(format!("push to {remote} failed: {message}"))),
    }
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
