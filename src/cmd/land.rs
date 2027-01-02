//! `phase land` and `phase leave` (DEC-037): the worker's own finish.
//!
//! `phase land <id>` (DEC-037, DEC-070, DEC-099) runs in the worker's worktree.
//! Before joining the land line it squashes any merge commits (DEC-061),
//! rebases the task branch onto the target branch, and runs `land_check_cmd`
//! (in the fixed folder `<main checkout>/target/phase-land-check/tree` for the
//! shared built-in Rust check, otherwise in the worktree; skipping the built-in
//! Rust check when no Cargo package or workspace file changed). For the shared
//! built-in Rust check in the fixed folder, waiting tasks are combined onto the
//! newest target commit and checked together in one go (`land_batch`, DEC-099):
//! each task verifies `todo done --dry-run` before joining a group, and when
//! the group passes its members land one after the other without repeating the
//! check as long as everything that reached the target since the group's target
//! commit is a passing member of the group or touched only files the check does
//! not depend on.
//!
//! Between the first and the last landing of a group the target branch can hold
//! only a part of the group for a moment. That is accepted because the group as
//! a whole passed the check, its members land within seconds, and the next
//! check always starts from the newest target commit.
//!
//! Under the land lock it rebases again when the target moved. The check is
//! repeated only when the incoming commits changed a file the check depends on
//! outside a valid group pass. For the shared built-in Rust check the task then
//! gives the lock back and joins the next group check, at most twice. Any other
//! check, and a check that no other task could share, is repeated under the lock
//! for this task alone. It then runs `todo done --dry-run` for the rebased
//! commit (T-138), fast-forwards the target branch in the main
//! checkout (retrying up to three rounds when the target keeps moving), and
//! pushes the target when the main checkout tracks it on an upstream. It
//! records the landed commit in the cycle state and the journal, then runs
//! `todo done` for the task from the worktree under the worker's agent name.
//!
//! `phase land <id> --already-landed <commit>` (T-306) records a landing that
//! the orchestrator made by hand, after checking that the commit holds every
//! change of the task branch.
//!
//! A task that is done and has landed, and whose worker has not left, can land
//! once more with the same command (T-460, GitHub #76): a follow-up. The task
//! stays done, phase checks the changed files itself, and todo gets a note.
//!
//! `phase leave <id>` removes the task worktree and branch after the worker has
//! reported to its orchestrator. When Orca manages the worktree it does the
//! removal and ends the worker's session (T-120). Otherwise git removes it
//! (T-121). When the folder is still in use, a detached `phase leave --wait`
//! retries in the background for up to 30 minutes. `phase leave` takes the
//! folder from the path recorded at dispatch (T-130), so a folder that git only
//! half removed is finished, and a second leave reports that the task already
//! left.

use std::collections::{BTreeSet, HashMap};
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::mem;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::accepted;
use crate::atomic::{write_atomic, write_atomic_str};
use crate::build_cache::is_link_or_junction;
use crate::cli::{LandArgs, LeaveArgs};
use crate::cmd::finish::{remove_dir_no_follow, same_path};
use crate::cmd::run::{changed_list_env, output_tail};
use crate::cmd::{Ctx, Report};
use crate::config::{CompiledConfig, EffectiveLandCheck, LandCheckSource};
use crate::error::PhaseError;
use crate::git::{
    FfOutcome, RebaseOutcome, Repo, SquashOutcome, Worktree, is_clean_ignored, normalize_path,
};
use crate::land_batch;
use crate::land_tree;
use crate::presets::{LandCheckDependency, ReferencedPath, SkipReason, StackPreset};
use crate::queue::{self, LandCheckLine, LandLine, LandWait};
use crate::runner::{self, Echo, RunOptions};
use crate::state::{CycleState, DispatchRecord, JournalEntry, LandRecord, PhaseKind, StateStore};
use crate::todo_cli::TodoCli;
use crate::worktree_ops::{RemovalMethod, find_orca, git, orca_manages, remove};

/// Environment variable that points Cargo at a shared target directory.
const CARGO_TARGET_DIR_ENV: &str = "CARGO_TARGET_DIR";
/// Name of the shared target folder inside `<main checkout>/target/` used by
/// fresh worktrees running the built-in Rust land check (T-304).
pub const SHARED_LAND_CHECK_DIR_NAME: &str = "phase-land-check";
/// Repository-relative path passed to `git check-ignore` (trailing slash marks
/// it as a directory so directory-only ignore patterns match before creation).
const SHARED_LAND_CHECK_GITIGNORE_PATH: &str = "target/phase-land-check/";
/// Name of the git index kept inside `<main checkout>/target/phase-land-check`
/// for the fixed checkout tree (T-458, T-459).
const LAND_CHECK_TREE_INDEX_NAME: &str = "tree.index";
/// Hint note added to land-check failures when the check ran in the fixed folder (T-459).
const FIXED_FOLDER_HINT: &str = "the check ran on a copy of the commit in target/phase-land-check/tree, without files that git ignores";
/// Prefix written to `LandEntry.reason` on `LandCheckLine` while checking
/// several tasks together (DEC-099).
const CHECKING_TOGETHER_PREFIX: &str = "together: ";
/// Prefix written to `LandEntry.reason` on `LandCheckLine` when the leader
/// itself was left out and is checking one waiting task (DEC-099).
const CHECKING_SINGLE_PREFIX: &str = "checking: ";
/// Maximum number of batch rounds a leader runs without receiving a result for
/// itself (for example after being placed in `left_out`) before falling back to
/// a solo check (T-472).
const MAX_BATCH_ROUNDS_WITHOUT_RESULT: u32 = 2;
/// How often one `phase land` gives the land lock back to repeat the shared check
/// together with other tasks. After that it repeats the check under the lock, so
/// it cannot go round for ever while others keep landing (GitHub #90).
const MAX_REJOIN_ROUNDS: u32 = 2;
/// Maximum time a new batch leader waits for just-checked tasks from the
/// previous batch to finish fast-forwarding the target branch (DEC-099).
const MERGING_WAIT_LIMIT: Duration = Duration::from_secs(30);
/// Poll interval while waiting for just-checked tasks to finish fast-forwarding.
const MERGING_POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Formats the `LandEntry.reason` for a batch of two or more tasks (DEC-099).
fn checking_together_reason(tasks: &[String]) -> String {
    format!("{CHECKING_TOGETHER_PREFIX}{}", tasks.join(", "))
}

/// Formats the `LandEntry.reason` when the leader checks one other task alone.
fn checking_single_reason(task: &str) -> String {
    format!("{CHECKING_SINGLE_PREFIX}{task}")
}

/// The `LandEntry.reason` while `own_task` checks `tasks`; `None` when it checks
/// only itself.
fn checking_reason(tasks: &[String], own_task: &str) -> Option<String> {
    match tasks {
        [] => None,
        [only] if only.eq_ignore_ascii_case(own_task) => None,
        [only] => Some(checking_single_reason(only)),
        _ => Some(checking_together_reason(tasks)),
    }
}

/// The task IDs in the trees of `combined`, in batch order.
fn combined_task_ids(combined: &land_batch::Combined) -> Vec<String> {
    combined
        .trees
        .iter()
        .map(|entry| entry.member.task.clone())
        .collect()
}

fn is_member(members: &[land_batch::Ready], task: &str) -> bool {
    members
        .iter()
        .any(|member| member.task.eq_ignore_ascii_case(task))
}

/// Extracts the task IDs currently being checked from a `LandCheckLine`
/// holder's `reason` when a grouped check is running (DEC-099).
pub(crate) fn checking_tasks(reason: Option<&str>) -> Option<Vec<&str>> {
    let reason = reason?.trim();
    let list = reason
        .strip_prefix(CHECKING_TOGETHER_PREFIX)
        .or_else(|| reason.strip_prefix(CHECKING_SINGLE_PREFIX))?;
    let tasks: Vec<&str> = list
        .split(',')
        .map(str::trim)
        .filter(|task| !task.is_empty())
        .collect();
    (!tasks.is_empty()).then_some(tasks)
}

/// Formats task IDs for progress lines: `T-1`, `T-1 and T-2`, or
/// `T-1, T-2 and T-3`.
fn format_task_list_with_and(tasks: &[&str]) -> String {
    match tasks {
        [] => String::new(),
        [only] => (*only).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Deletes `<phase_dir>/run/land-result/<task>.json` and this process's
/// `land-merging` marker whenever `phase land` ends for any reason (T-472).
struct LandRunCleanup {
    phase_dir: PathBuf,
    task: String,
    pid: u32,
}

impl LandRunCleanup {
    fn new(phase_dir: PathBuf, task: impl Into<String>) -> Self {
        Self {
            phase_dir,
            task: task.into(),
            pid: std::process::id(),
        }
    }
}

impl Drop for LandRunCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_file(land_batch::result_path(&self.phase_dir, &self.task));
        remove_merging_if_pid(&self.phase_dir, &self.task, self.pid);
    }
}

/// The shared target folder `<main checkout>/target/phase-land-check` used by
/// fresh worktrees running the built-in Rust land check (T-304) and deleted by
/// `phase finish`.
pub fn shared_land_check_target_dir(main_root: &Path) -> PathBuf {
    main_root.join("target").join(SHARED_LAND_CHECK_DIR_NAME)
}

/// The note `todo done` gets when `phase land` was run without `--note`.
const DEFAULT_DONE_NOTE: &str = "landed by phase land";

/// How many rounds of rebase, land check and fast-forward `phase land` runs
/// before it gives up because the target branch keeps moving.
const MAX_LAND_ATTEMPTS: u32 = 3;
/// How many times a fast-forward is retried while another git process holds
/// the index lock of the main checkout.
const MAX_BUSY_RETRIES: u32 = 5;
/// The wait before each retry of a busy main checkout.
const BUSY_WAIT: Duration = Duration::from_secs(2);

/// How long `phase land` waits between fast-forward retries when the main
/// checkout has uncommitted changes in files the branch changes (T-307).
pub const CLEAN_MAIN_RETRY_INTERVAL: Duration = Duration::from_secs(5);
/// How long `phase land` keeps waiting for a clean main checkout before
/// refusing (T-307).
pub const CLEAN_MAIN_WAIT_LIMIT: Duration = Duration::from_secs(10 * 60);

/// Retry interval and maximum wait while the main checkout has uncommitted
/// changes in files the landing branch changes (T-307).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CleanMainWait {
    /// How long to wait between fast-forward retries.
    pub retry_interval: Duration,
    /// Maximum total wait before refusing.
    pub wait_limit: Duration,
}

impl Default for CleanMainWait {
    fn default() -> Self {
        Self {
            retry_interval: CLEAN_MAIN_RETRY_INTERVAL,
            wait_limit: CLEAN_MAIN_WAIT_LIMIT,
        }
    }
}

/// How long a detached `phase leave --wait` waits between two removal attempts.
const LEAVE_RETRY_INTERVAL: Duration = Duration::from_secs(10);
/// How long a detached `phase leave --wait` keeps retrying before it gives up.
const LEAVE_WAIT_LIMIT: Duration = Duration::from_secs(30 * 60);

/// Windows process creation flags of the detached `phase leave --wait` (DEC-037).
#[cfg(windows)]
const DETACHED_PROCESS: u32 = 0x0000_0008;
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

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
    /// True when `phase land` runs inside the task worktree (`here`'s root is
    /// the worktree root), rather than from the main checkout.
    pub in_worktree: bool,
}

/// Runs `phase land <id>` (DEC-037) with the `todo` on `PATH` for `todo done`.
pub fn run_land(args: &LandArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    run_land_with_todo(args, ctx, OsStr::new("todo"))
}

/// Runs `phase land <id>` (DEC-037, DEC-070), with `todo_program` as the
/// program that runs `todo` (`todo done` and its `--dry-run` check, T-138).
///
/// Before joining the land line, it checks that the main checkout is on the
/// target branch, rebases the task branch onto the current target commit, and
/// runs the land check (skipping the built-in check when the branch changed no
/// file it depends on). A rebase conflict or failing check is refused without
/// taking the land lock.
///
/// Under the land lock (served in arrival order, DEC-070), it re-checks the
/// cycle and worktree, rebases again when the target moved, and repeats the
/// land check only when the incoming commits changed a file the check depends
/// on. Then it runs `todo done --dry-run` for the rebased commit, fast-forwards
/// the target in the main checkout (retrying up to [`MAX_LAND_ATTEMPTS`] rounds
/// when the target moves in between), pushes the target when the main checkout
/// tracks an upstream of that branch, records the landed commit in the cycle
/// state and the journal, and runs `todo done` from the task worktree under the
/// worker's agent name.
///
/// A rebase conflict, a failing land check and a refused dry run are refused and
/// nothing is changed: the orchestrator resolves a conflict, so the worker only
/// reports it with `todo stuck`. A failing real `todo done` comes after the land
/// is recorded, so its error names the `todo done` command to run by hand.
///
/// A follow-up of a landed task (see [`find_follow_up`]) goes the same way, but
/// [`check_follow_up_files`] takes the place of the dry run and `todo note` that
/// of `todo done` (T-460).
pub fn run_land_with_todo(
    args: &LandArgs,
    ctx: &Ctx,
    todo_program: &OsStr,
) -> Result<Report, PhaseError> {
    run_land_with_wait(args, ctx, todo_program, CleanMainWait::default())
}

/// Like [`run_land_with_todo`], with configurable wait times when the main
/// checkout has uncommitted changes in overlapping files (T-307).
pub fn run_land_with_wait(
    args: &LandArgs,
    ctx: &Ctx,
    todo_program: &OsStr,
    clean_wait: CleanMainWait,
) -> Result<Report, PhaseError> {
    run_land_with_progress(args, ctx, todo_program, clean_wait, |line| {
        echo_line(ctx, line);
    })
}

/// Like [`run_land_with_wait`], forwarding each progress line to `on_line`
/// instead of writing directly to stdout/stderr.
pub fn run_land_with_progress(
    args: &LandArgs,
    ctx: &Ctx,
    todo_program: &OsStr,
    clean_wait: CleanMainWait,
    mut on_line: impl FnMut(&str),
) -> Result<Report, PhaseError> {
    run_land_inner(args, ctx, todo_program, clean_wait, &mut on_line)
}

fn run_land_inner(
    args: &LandArgs,
    ctx: &Ctx,
    todo_program: &OsStr,
    clean_wait: CleanMainWait,
    echo: &mut dyn FnMut(&str),
) -> Result<Report, PhaseError> {
    if args.check {
        return run_land_check_only(args, ctx, echo);
    }
    if let Some(commit) = args.already_landed.as_deref() {
        return run_already_landed(args, commit, ctx, todo_program);
    }
    let mut land = resolve(&args.task, &ctx.dir)?;
    let _run_cleanup = LandRunCleanup::new(land.main.phase_dir(), land.record.task_id.clone());
    ensure_target_checked_out(&land)?;
    let note = args.note.as_deref().unwrap_or(DEFAULT_DONE_NOTE);
    let todo = TodoCli::new(todo_program);
    let mut follow_up = find_follow_up(&land, &todo)?;
    if let Some(landed) = &follow_up {
        // Before the branch is rebased, so a refusal moves nothing.
        refuse_follow_up_without_commit(&land, landed)?;
        let base = land.worktree.merge_base("HEAD", &land.target)?;
        check_follow_up_files(&land, &todo, &base, "HEAD")?;
    }

    // Before joining the line (DEC-070): rebase onto the current target commit
    // and run (or skip) the land check so other workers never wait for it.
    squash_merged_branch(&land, echo)?;
    refuse_empty_from_main(&land)?;
    let mut head_before_rebase = land.worktree.head_sha()?;
    let pre_target = land.worktree.merge_base(&land.target, &land.target)?;
    rebase_onto_or_refuse(&land, &pre_target)?;
    if let Some(landed) = &follow_up {
        refuse_follow_up_without_commit(&land, landed)?;
    }
    refuse_empty_from_main(&land)?;
    let pre_head = land.worktree.head_sha()?;

    let pre_overlap = overlapping_main_dirty_paths(&land, &pre_target, &pre_head)?;
    if !pre_overlap.is_empty() {
        echo(&format!(
            "Main checkout has uncommitted changes in files this task changes ({}); commit them while the land check runs.",
            pre_overlap.join(", ")
        ));
    }

    let mut check_report = LandCheckReport::none();
    let mut check_target = pre_target;
    let mut check_head = pre_head;
    let mut rejoin_rounds = 0;
    // The report of the rounds before, and why the check is repeated.
    let mut rejoined: Option<(LandCheckReport, String)> = None;
    // Each round checks before the lock and then lands under it. A round ends
    // early when the shared check has to be repeated together with other tasks.
    let (_land_guard, check_state, no_repo_change, landed_on) = 'rounds: loop {
        let mut check_state = {
            let mut check_ctx = CheckCtx {
                ctx,
                land: &land,
                report: &mut check_report,
                echo,
            };
            pre_lock_land_check(
                &mut check_ctx,
                &check_target,
                &head_before_rebase,
                &check_head,
                &DoneCheck {
                    todo_program,
                    note,
                    follow_up: follow_up.as_ref(),
                },
            )?
        };
        if let Some((before, reason)) = rejoined.take() {
            check_report.add_earlier_rounds(before, reason);
            remove_rejoining_marker(&land.main.phase_dir(), &land.record.task_id);
        }

        // Held until this function returns, so lands never overlap (DEC-037, DEC-070).
        let mut land_guard =
            LandLine::at(land.main.phase_dir()).acquire(&land.record.task_id, write_wait_line)?;
        // Always check the cycle and worktree again after acquiring the lock: the
        // pre-lock check or wait has no time limit, so either may have changed.
        land = resolve(&args.task, &ctx.dir)?;
        ensure_target_checked_out(&land)?;
        // The task may have been reopened or finished during the wait as well.
        follow_up = find_follow_up(&land, &todo)?;
        if let Some(landed) = &follow_up {
            refuse_follow_up_without_commit(&land, landed)?;
        }
        squash_merged_branch(&land, echo)?;

        let mut attempt = 1;
        let mut no_repo_change = false;
        let mut dirty_wait_started: Option<Instant> = None;
        let mut last_dirty_printed: Option<Vec<String>> = None;
        let mut last_todo_checked_sha: Option<String> = None;
        let landed_on = loop {
            ensure_target_checked_out(&land)?;
            refuse_empty_from_main(&land)?;
            let target_now = land.main.head_sha()?;
            let head_before_under_lock_rebase = land.worktree.head_sha()?;
            let base = land.worktree.merge_base("HEAD", &target_now)?;
            if base != target_now {
                land_guard.set_reason(None);
                rebase_onto_or_refuse(&land, &target_now)?;
            }
            if let Some(landed) = &follow_up {
                refuse_follow_up_without_commit(&land, landed)?;
            }
            if land.worktree.commits_ahead(&target_now)? == 0 {
                refuse_empty_from_main(&land)?;
            }
            let current_head = land.worktree.head_sha()?;
            let check_again = {
                let mut check_ctx = CheckCtx {
                    ctx,
                    land: &land,
                    report: &mut check_report,
                    echo,
                };
                under_lock_land_check(
                    &mut check_ctx,
                    &target_now,
                    &head_before_under_lock_rebase,
                    &current_head,
                    &mut check_state,
                    rejoin_rounds < MAX_REJOIN_ROUNDS,
                )?
            };
            if let Some(reason) = check_again {
                rejoin_rounds += 1;
                echo(&format!(
                    "Checking again together with the waiting tasks: {reason}."
                ));
                // Before the lock is free, so that the next leader waits for this
                // task to join the line.
                mark_rejoining(&land.main.phase_dir(), &land.record.task_id);
                let before = mem::replace(&mut check_report, LandCheckReport::none());
                rejoined = Some((before, reason));
                check_target = target_now;
                head_before_rebase = current_head.clone();
                check_head = current_head;
                // Drops the land guard.
                continue 'rounds;
            }
            if land.worktree.commits_ahead(&target_now)? == 0 {
                refuse_empty_from_main(&land)?;
                let message = format!(
                    "{}: no repository change (landed by phase land)",
                    land.record.task_id
                );
                land.worktree.commit_empty(&message)?;
                no_repo_change = true;
            }
            let head_for_merge = land.worktree.head_sha()?;
            if last_todo_checked_sha.as_deref() != Some(head_for_merge.as_str()) {
                if follow_up.is_some() {
                    check_follow_up_files(&land, &todo, &target_now, &head_for_merge)?;
                } else {
                    check_todo_done(&land, todo_program, note, &head_for_merge)?;
                }
                last_todo_checked_sha = Some(head_for_merge.clone());
            }
            match fast_forward(&land, echo)? {
                FfOutcome::Merged => {
                    land_guard.set_reason(None);
                    remove_merging_if_pid(
                        &land.main.phase_dir(),
                        &land.record.task_id,
                        std::process::id(),
                    );
                    break target_now;
                }
                FfOutcome::NotFastForward if attempt < MAX_LAND_ATTEMPTS => {
                    land_guard.set_reason(None);
                    attempt += 1;
                }
                FfOutcome::NotFastForward => {
                    return Err(PhaseError::command_failed(
                        "the target branch kept moving; run phase land again",
                    )
                    .with_fix(format!("phase land {}", land.record.task_id)));
                }
                FfOutcome::LocalChanges(message) => {
                    // The next group check contains this task, but does not wait for it.
                    mark_merging_waiting(&land.main.phase_dir(), &land.record.task_id);
                    let wait_start = *dirty_wait_started.get_or_insert_with(Instant::now);
                    let elapsed = wait_start.elapsed();
                    if elapsed >= clean_wait.wait_limit {
                        return Err(local_changes_refusal(&message));
                    }
                    let mut dirty =
                        overlapping_main_dirty_paths(&land, &target_now, &head_for_merge)?;
                    if dirty.is_empty() {
                        dirty = paths_from_merge_message(&message);
                    }
                    if last_dirty_printed.as_ref() != Some(&dirty) {
                        let line = if dirty.is_empty() {
                            "Waiting for a clean main checkout...".to_owned()
                        } else {
                            format!(
                                "Waiting for a clean main checkout ({})...",
                                dirty.join(", ")
                            )
                        };
                        echo(&line);
                        last_dirty_printed = Some(dirty.clone());
                    }
                    land_guard.set_reason(Some(clean_main_reason(&dirty)));
                    let remaining = clean_wait.wait_limit.saturating_sub(elapsed);
                    thread::sleep(clean_wait.retry_interval.min(remaining));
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
        };
        break (land_guard, check_state, no_repo_change, landed_on);
    };

    let sha = land.worktree.head_sha()?;
    let push = push_target(&land);
    let is_follow_up = follow_up.is_some();
    let checked_commit = match &check_state {
        // Also after a check of this task alone: a later group may contain it.
        CheckState::Passed {
            group: Some(group), ..
        } => Some(group.own_commit.as_str()),
        _ => None,
    };
    record_land(
        &land,
        &landed_on,
        &sha,
        &push,
        &check_report,
        checked_commit,
        is_follow_up,
    )?;
    remove_saved_land_check(&land.main.phase_dir(), &land.record.task_id);
    let task = land.record.task_id.as_str();
    let short = sha.get(..8).unwrap_or(&sha);
    let note_warning = if is_follow_up {
        // The code has landed, so a missing note is only a warning.
        todo.clone()
            .with_cwd(land.worktree.root())
            .note(
                task,
                &format!("follow-up {short}: {note}"),
                &land.record.agent_name,
            )
            .err()
            .map(|err| format!("todo note {task} failed: {err}"))
    } else {
        finish_task(&land, &sha, note, &todo)?;
        None
    };

    let label = if no_repo_change {
        format!("{task} (no repository change)")
    } else {
        task.to_owned()
    };
    let (what, todo_text) = match (&note_warning, is_follow_up) {
        (Some(warning), _) => (
            format!("a follow-up of {task}"),
            format!("The task stays done. warning: {warning}"),
        ),
        (None, true) => (
            format!("a follow-up of {task}"),
            "The task stays done; todo note ok.".to_owned(),
        ),
        (None, false) => (label, "todo done ok.".to_owned()),
    };
    let human = format!(
        "Landed {what}: {} is now at {short} ({}). {todo_text}\nReport to the orchestrator now (Orca: worker_done), then run `phase leave {task}` as your last command.",
        land.target,
        push.describe(&land.target)
    );
    let push_warning = match &push {
        Push::Failed(warning) => Some(warning.as_str()),
        Push::Pushed { .. } | Push::NoUpstream => None,
    };
    let data = json!({
        "task": task,
        "branch": land.branch,
        "target": land.target,
        "sha": sha,
        "pushed": matches!(push, Push::Pushed { .. }),
        "push_warning": push_warning,
        "land_check": check_report,
        "follow_up": is_follow_up,
        "note_warning": note_warning,
    });
    Ok(Report::new("land", data, human).with_next(vec![format!("phase leave {task}")]))
}

/// The last landing of the task when this land is a follow-up of it (T-460): the
/// task has a [`LandRecord`] in this cycle, its worker has not left, and todo
/// shows the task as done. A task that was reopened lands as before.
fn find_follow_up(land: &LandContext, todo: &TodoCli) -> Result<Option<LandRecord>, PhaseError> {
    let Some(landed) = landing_not_left(land)? else {
        return Ok(None);
    };
    let task = todo
        .clone()
        .with_cwd(land.worktree.root())
        .task(&land.record.task_id)?;
    Ok(task.status.eq_ignore_ascii_case("done").then_some(landed))
}

/// The last [`LandRecord`] of the task, unless its worker has left.
fn landing_not_left(land: &LandContext) -> Result<Option<LandRecord>, PhaseError> {
    let state = land.store.read_unlocked()?;
    Ok(state
        .land_for(&land.record.task_id)
        .filter(|landed| landed.left_at.is_none())
        .cloned())
}

/// Refuses a follow-up whose branch has no commit that the target lacks. The
/// landed commit is on the target, so every such commit came after the landing.
fn refuse_follow_up_without_commit(
    land: &LandContext,
    landed: &LandRecord,
) -> Result<(), PhaseError> {
    if land.worktree.commits_ahead(&land.target)? > 0 {
        return Ok(());
    }
    let task = land.record.task_id.as_str();
    let short = landed.sha.get(..8).unwrap_or(&landed.sha);
    Err(PhaseError::gate_refused(format!(
        "{task} has landed already at {short}; commit the fix on the task branch and run phase land {task} again; do not reopen the task"
    ))
    .with_hint(format!(
        "without a fix to land, run phase leave {task} as your last command"
    ))
    .with_fix(format!("phase land {task}")))
}

/// Checks the files of a follow-up, in place of `todo done --dry-run` (T-460).
/// Every path that differs between `base` and `head` must have been changed by an
/// earlier landing of the task, lie in the task's `files` in todo, or be in
/// `clean_ignore`.
fn check_follow_up_files(
    land: &LandContext,
    todo: &TodoCli,
    base: &str,
    head: &str,
) -> Result<(), PhaseError> {
    let task = land.record.task_id.as_str();
    let landed = landed_paths(land)?;
    let mut outside: Vec<String> = land
        .worktree
        .paths_between(base, head)?
        .into_iter()
        .filter(|path| {
            !landed.contains(path) && !is_clean_ignored(path, land.config.clean_ignore())
        })
        .collect();
    if outside.is_empty() {
        return Ok(());
    }
    let files = todo
        .clone()
        .with_cwd(land.worktree.root())
        .task_files(task)?;
    outside.retain(|path| !files.iter().any(|entry| is_in_files_entry(path, entry)));
    if outside.is_empty() {
        return Ok(());
    }
    Err(PhaseError::gate_refused(format!(
        "the follow-up of {task} changes files outside the task: {}; nothing was merged",
        outside.join(", ")
    ))
    .with_hint("add the files to the task if the orchestrator agrees, else take them out of the commit, then run phase land again; do not reopen the task")
    .with_fix(format!(
        "todo set {task} --add-files \"{}\" --note \"<why>\" --agent {}",
        outside.join(","),
        land.record.agent_name
    ))
    .with_fix(format!("phase land {task}")))
}

/// True when `path` is the `files` entry `entry` or lies in it. Only an entry
/// that ends in `/` is a folder.
fn is_in_files_entry(path: &str, entry: &str) -> bool {
    let entry = entry.replace('\\', "/");
    let entry = entry.trim_start_matches("./");
    if entry.ends_with('/') {
        path.starts_with(entry)
    } else {
        path == entry
    }
}

/// Every path that the landings of the task in this cycle changed. The journal
/// has the target commit each one landed on; a landing without it (taken over, or
/// written by an older version) counts with its last commit only.
fn landed_paths(land: &LandContext) -> Result<BTreeSet<String>, PhaseError> {
    let task = land.record.task_id.as_str();
    let state = land.store.read_unlocked()?;
    let journal = land.store.read_journal()?;
    let mut paths = BTreeSet::new();
    for landed in state
        .lands
        .iter()
        .filter(|landed| landed.task_id.eq_ignore_ascii_case(task))
    {
        let base = journal
            .iter()
            .rev()
            .filter(|entry| entry.action == "land")
            .find(|entry| entry.details["sha"].as_str() == Some(landed.sha.as_str()))
            .and_then(|entry| entry.details["base"].as_str())
            .map_or_else(|| format!("{}^1", landed.sha), str::to_owned);
        paths.extend(land.worktree.paths_between(&base, &landed.sha)?);
    }
    Ok(paths)
}

/// The most differing paths a refused `phase land --already-landed` lists.
const MAX_LISTED_PATHS: usize = 10;

/// Runs `phase land <id> --already-landed <commit>` (T-306, GitHub #33): records
/// a landing that the orchestrator made by hand, for example with a cherry-pick.
///
/// The commit must be on the target branch, newer than the start of the cycle,
/// and hold every change of the task branch (see [`check_taken_over`]). Then the
/// task branch moves to the commit, because its own commits are not on the target
/// and git would refuse to delete it in `phase leave`. The land is recorded with
/// `taken_over`, and `todo done` runs unless the task is done already. Nothing is
/// merged or pushed and no land check runs.
fn run_already_landed(
    args: &LandArgs,
    rev: &str,
    ctx: &Ctx,
    todo_program: &OsStr,
) -> Result<Report, PhaseError> {
    let land = resolve(&args.task, &ctx.dir)?;
    let _land_guard =
        LandLine::at(land.main.phase_dir()).acquire(&land.record.task_id, write_wait_line)?;
    // The wait has no time limit, so the cycle or the worktree may have changed.
    let land = resolve(&args.task, &ctx.dir)?;
    let task = land.record.task_id.as_str();

    let sha = check_taken_over(&land, rev)?;
    let note = args.note.as_deref().unwrap_or(DEFAULT_DONE_NOTE);
    let todo = TodoCli::new(todo_program);
    let status = todo
        .clone()
        .with_cwd(land.worktree.root())
        .task(task)?
        .status;
    let already_done = status.eq_ignore_ascii_case("done");
    if !already_done {
        check_todo_done(&land, todo_program, note, &sha)?;
    }

    let branch_tip = land.worktree.head_sha()?;
    land.worktree.move_branch_to(&sha)?;
    append_land_record(
        &land,
        &sha,
        json!({
            "task": task,
            "branch": land.branch,
            "target": land.target,
            "sha": sha,
            "pushed": false,
            "taken_over": true,
            "branch_tip": branch_tip,
        }),
    )?;
    remove_saved_land_check(&land.main.phase_dir(), task);
    if !already_done {
        finish_task(&land, &sha, note, &todo)?;
    }

    let short = sha.get(..8).unwrap_or(&sha);
    let todo_text = if already_done {
        "The task was already done in todo."
    } else {
        "todo done ok."
    };
    let human = format!(
        "Recorded the landing of {task} that was taken over: {short} on {} holds every change of {}. Nothing was pushed. {todo_text}\nRun `phase leave {task}` to remove the worktree and branch.",
        land.target, land.branch
    );
    let data = json!({
        "task": task,
        "branch": land.branch,
        "target": land.target,
        "sha": sha,
        "pushed": false,
        "taken_over": true,
        "branch_tip": branch_tip,
        "already_done": already_done,
    });
    Ok(Report::new("land", data, human).with_next(vec![format!("phase leave {task}")]))
}

/// Checks that the commit `rev` is a landing of the task and returns its full
/// SHA (T-306). It must be on the target branch and newer than the start commit
/// of the cycle. Every path the task branch changed since its merge base with the
/// parent of the commit must be the same at the commit and at the branch tip; a
/// deleted file must be missing in both.
fn check_taken_over(land: &LandContext, rev: &str) -> Result<String, PhaseError> {
    let task = land.record.task_id.as_str();
    let target = land.target.as_str();
    let refuse = |message: String| {
        PhaseError::gate_refused(format!("{message}; nothing was recorded"))
            .with_hint(format!(
                "name the commit on {target} that holds the work of {task}, or resolve the difference in the worktree {} and run phase land {task} as usual",
                land.worktree.root().display()
            ))
            .with_fix(format!("phase land {task}"))
    };

    let from = if land.in_worktree {
        &land.worktree
    } else {
        &land.main
    };
    let sha = from
        .commit_sha(rev)
        .map_err(|_| refuse(format!("`{rev}` is not a commit of this repository")))?;
    let short = sha.get(..8).unwrap_or(&sha);
    if !land
        .main
        .is_ancestor(&sha, &format!("refs/heads/{target}"))?
    {
        return Err(refuse(format!(
            "commit {short} is not on the target branch {target}"
        )));
    }
    let state = land.store.read_unlocked()?;
    let start = state.start_sha.as_deref().ok_or_else(|| {
        refuse("the cycle has no recorded start commit to compare with".to_owned())
    })?;
    if sha == start || !land.main.is_ancestor(start, &sha)? {
        return Err(refuse(format!(
            "commit {short} is not newer than the start commit {} of the cycle",
            start.get(..8).unwrap_or(start)
        )));
    }

    let tip = land.worktree.head_sha()?;
    let base = land.worktree.merge_base(&tip, &format!("{sha}^1"))?;
    let changed = land.worktree.paths_between(&base, &tip)?;
    // Without a change of its own the branch would match any commit.
    if changed.is_empty() {
        return Err(refuse(format!(
            "the task branch {} has no changes that commit {short} could have landed",
            land.branch
        )));
    }
    let differing: BTreeSet<String> = land
        .worktree
        .paths_between(&sha, &tip)?
        .into_iter()
        .collect();
    let missing: Vec<&str> = changed
        .iter()
        .filter(|path| differing.contains(*path))
        .map(String::as_str)
        .collect();
    if missing.is_empty() {
        return Ok(sha);
    }
    let mut listed = missing
        .iter()
        .take(MAX_LISTED_PATHS)
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    if missing.len() > MAX_LISTED_PATHS {
        listed.push_str(&format!(" (and {} more)", missing.len() - MAX_LISTED_PATHS));
    }
    Err(refuse(format!(
        "commit {short} does not hold the changes of {}; differing paths: {listed}",
        land.branch
    )))
}

/// Appends the landed commit to the cycle state as a [`LandRecord`] and writes a
/// `land` journal entry under the worker's agent name (DEC-037, DEC-070).
/// `phase leave` sets `left_at` on the record later. `base` is the target commit
/// the branch landed on; a follow-up needs it to know the landed files (T-460).
fn record_land(
    land: &LandContext,
    base: &str,
    sha: &str,
    push: &Push,
    check_report: &LandCheckReport,
    checked_commit: Option<&str>,
    follow_up: bool,
) -> Result<(), PhaseError> {
    let mut details = json!({
        "task": land.record.task_id,
        "branch": land.branch,
        "target": land.target,
        "base": base,
        "sha": sha,
        "pushed": matches!(push, Push::Pushed { .. }),
        "land_check": check_report,
    });
    if !check_report.checked_with.is_empty() {
        details["checked_with"] = json!(check_report.checked_with);
    }
    if let Some(checked) = checked_commit {
        details["checked_commit"] = Value::String(checked.to_owned());
    }
    if follow_up {
        details["follow_up"] = Value::Bool(true);
    }
    append_land_record(land, sha, details)
}

/// Writes the [`LandRecord`] and its `land` journal entry with `details`. A
/// dispatch record that names no branch gets the branch and the worktree that
/// were found for it, so `phase leave` and `phase finish` need no search (T-306).
fn append_land_record(land: &LandContext, sha: &str, details: Value) -> Result<(), PhaseError> {
    let entry = JournalEntry::new(land.record.agent_name.clone(), "land", details);
    land.store.mutate_locked_with_journal(entry, |state| {
        state.lands.push(LandRecord {
            task_id: land.record.task_id.clone(),
            sha: sha.to_owned(),
            at: Utc::now().to_rfc3339(),
            left_at: None,
        });
        if let Some(dispatch) = state
            .dispatches
            .iter_mut()
            .rev()
            .find(|dispatch| dispatch.task_id == land.record.task_id)
        {
            if dispatch.branch.is_none() {
                dispatch.branch = Some(land.branch.clone());
                dispatch.worktree_path = Some(land.worktree.root().display().to_string());
            }
            dispatch.unconfirmed = false;
        }
        Ok(())
    })
}

/// Runs `todo done` for the task from its worktree, with the landed commit and
/// the worker's agent name, and the deferred check (DEC-038). A failure is
/// returned with the `todo done` command to run by hand: the land itself stays
/// recorded.
fn finish_task(
    land: &LandContext,
    sha: &str,
    note: &str,
    todo: &TodoCli,
) -> Result<(), PhaseError> {
    let todo = todo.clone().with_cwd(land.worktree.root());
    let task = land.record.task_id.as_str();
    let agent = land.record.agent_name.as_str();
    todo.done(task, sha, agent, note)
        .map_err(|err| err.with_fix(todo_done_command(task, sha, agent, note)))
}

/// The `todo done` command that finishes the task by hand, with the same
/// arguments as [`TodoCli::done`] (`--defer-verify`, DEC-038).
fn todo_done_command(task: &str, sha: &str, agent: &str, note: &str) -> String {
    format!("todo done {task} --commit {sha} --agent {agent} --note \"{note}\" --defer-verify")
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

/// Refuses to land a branch with no commits of its own when `phase land` runs
/// outside that worktree (e.g. from the main checkout). DEC-055's empty commit
/// is only for the worker's own land inside the task worktree.
fn refuse_empty_from_main(land: &LandContext) -> Result<(), PhaseError> {
    if !land.in_worktree && land.worktree.commits_ahead(&land.target)? == 0 {
        return Err(empty_from_main_error(land));
    }
    Ok(())
}

/// The refusal of a no-change land from outside the task worktree.
fn empty_from_main_error(land: &LandContext) -> PhaseError {
    PhaseError::gate_refused(
        "the task branch has no commits of its own; run phase land from the task worktree to land it as a no-change task",
    )
    .with_fix(format!("phase land {}", land.record.task_id))
}

/// Squashes a task branch that has merge commits the target does not have onto
/// `merge-base(HEAD, target)` (DEC-061, GitHub #23). A worker that resolved a
/// land conflict by merging the target into its branch keeps the resolution:
/// the one new commit holds HEAD's tree, and the merged-in target changes are
/// part of its base, so the rebase after it replays only the task's own,
/// resolved changes. A branch without merge commits is left as it is. A merge
/// that leaves no change of its own moves the branch to the merge base, so the
/// land ends in the no-change path (GitHub #18); from outside the task worktree
/// that is refused before the branch is touched, as [`refuse_empty_from_main`] does.
fn squash_merged_branch(land: &LandContext, echo: &mut dyn FnMut(&str)) -> Result<(), PhaseError> {
    let merges = land.worktree.merge_commits_since(&land.target)?;
    if merges.is_empty() {
        return Ok(());
    }
    let base = land.worktree.merge_base("HEAD", &land.target)?;
    if !land.in_worktree && land.worktree.same_tree("HEAD", &base)? {
        return Err(empty_from_main_error(land));
    }
    let subjects = land.worktree.own_commit_subjects(&land.target)?;
    let message = squash_message(&land.record.task_id, &land.target, &subjects);
    let short_base = base.get(..8).unwrap_or(&base);
    let count = merges.len();
    let merge_commits = if count == 1 {
        "a merge commit".to_owned()
    } else {
        format!("{count} merge commits")
    };
    let line = match land.worktree.squash_onto(&base, &message)? {
        SquashOutcome::Squashed(_) => format!(
            "Squashed {} into one commit on its merge base with {} ({short_base}): the branch has {merge_commits}, and a commit-by-commit rebase would drop the merge resolution.",
            land.branch, land.target
        ),
        SquashOutcome::NoChange => format!(
            "Squashed {} onto its merge base with {} ({short_base}): the branch has {merge_commits} and no change of its own left, so it lands as a no-change task.",
            land.branch, land.target
        ),
    };
    echo(&line);
    Ok(())
}

/// The message of the squashed commit (DEC-061): the task's own commit subjects,
/// oldest first. The first subject is the first line and keeps its task ID
/// prefix, or gets `<task>: ` when it has none; the others follow as body lines
/// after a blank line. Without any own commit the message says the branch only
/// merged the target.
pub fn squash_message(task: &str, target: &str, subjects: &[String]) -> String {
    let mut subjects = subjects
        .iter()
        .map(|subject| subject.trim())
        .filter(|subject| !subject.is_empty());
    let first = match subjects.next() {
        Some(first) if has_task_prefix(first, task) => first.to_owned(),
        Some(first) => format!("{task}: {first}"),
        None => format!("{task}: merge of {target} (squashed by phase land)"),
    };
    let rest: Vec<&str> = subjects.collect();
    if rest.is_empty() {
        first
    } else {
        format!("{first}\n\n{}", rest.join("\n"))
    }
}

/// True when `subject` starts with the task ID as a whole word, as in
/// `T-250: fix` or `T-250 fix`, but not `T-2501: fix`.
fn has_task_prefix(subject: &str, task: &str) -> bool {
    subject.strip_prefix(task).is_some_and(|rest| {
        !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}

/// Rebases the task branch onto `onto_rev` (an exact SHA of the target branch).
/// A conflict is refused and nothing is changed (DEC-037).
fn rebase_onto_or_refuse(land: &LandContext, onto_rev: &str) -> Result<(), PhaseError> {
    if let RebaseOutcome::Conflict(files) = land.worktree.rebase_onto(onto_rev)? {
        let files = files.join(", ");
        let target = &land.target;
        let task = &land.record.task_id;
        return Err(PhaseError::gate_refused(format!(
            "land conflict: {} does not rebase cleanly onto {target}; conflicting files: {files}; nothing was changed",
            land.branch
        ))
        .with_hint(format!(
            "report it to the orchestrator; do not resolve another task's conflict yourself. The orchestrator may have you resolve it in this worktree: git rebase {target}, resolve the files, git add them, git rebase --continue, then phase land {task} again. Merging {target} into the branch works too, because phase land squashes such a branch onto its merge base first"
        ))
        .with_fix(format!(
            "todo stuck {} --note \"land conflict: {files}\" --agent {}",
            land.record.task_id, land.record.agent_name
        )));
    }
    Ok(())
}

/// Environment variables set for `land_check_cmd` (DEC-063).
const LAND_CHECK_VARS: [&str; 4] = [
    "PHASE_TASK",
    "PHASE_CHANGED_FILES",
    "PHASE_CHANGED_FILES_PATH",
    "PHASE_CHANGED_FILES_TRUNCATED",
];

/// Runs `phase land <id> --check` (DEC-063): runs only `land_check_cmd` on the
/// task worktree's current state (in the fixed folder for the shared built-in
/// Rust check, otherwise in the worktree), with no rebase, no todo call, no
/// fast-forward, no push and no journal entry. Changed files are the committed
/// changes since `merge-base(HEAD, target)` plus uncommitted and untracked paths.
fn run_land_check_only(
    args: &LandArgs,
    ctx: &Ctx,
    echo: &mut dyn FnMut(&str),
) -> Result<Report, PhaseError> {
    let land = resolve_inner(&args.task, &ctx.dir, false)?;
    let task = land.record.task_id.as_str();
    let Some(check) = land.config.effective_land_check() else {
        let data = json!({
            "task": task,
            "check": Value::Null,
            "passed": true,
            "configured": false,
        });
        return Ok(Report::new("land", data, "No land check configured."));
    };
    let changed = land_check_changed_files(&land, true)?;
    let execution = execute_land_check(ctx, &land, check, &changed, true, echo)?;
    if !execution.outcome.success() {
        let hint = if execution.in_fixed_folder {
            format!(
                "{FIXED_FOLDER_HINT}; fix the errors in your task's files and run phase land --check again"
            )
        } else {
            "fix the errors in your task's files and run phase land --check again".to_owned()
        };
        return Err(PhaseError::command_failed(format!(
            "land check `{}` failed with exit {}",
            check.command, execution.outcome.exit_code
        ))
        .with_hint(hint)
        .with_fix(format!("phase land {task} --check")));
    }
    let data = json!({
        "task": task,
        "check": check.command,
        "passed": true,
        "configured": true,
        "changed_files": changed,
    });
    let human = format!("land check passed (`{}`).", check.command);
    Ok(Report::new("land", data, human))
}

/// Summary of what `phase land` did with the land check (DEC-070, DEC-099),
/// included in the JSON report and in the `land` journal entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct LandCheckReport {
    /// `"none"`, `"skipped"`, `"passed"`, `"reused"`, or `"repeated"`.
    status: &'static str,
    /// Number of times the check command ran during this land.
    runs: u32,
    /// Why a check was skipped or repeated, when one was.
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    /// Changed files outside every Cargo package that made the check necessary,
    /// each with the Rust file that names it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    referenced: Vec<ReferencedPath>,
    /// Tasks checked together with this task in one shared batch (DEC-099), in
    /// batch order. Empty when checked alone.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    checked_with: Vec<String>,
}

impl LandCheckReport {
    fn none() -> Self {
        Self {
            status: "none",
            runs: 0,
            reason: None,
            referenced: Vec::new(),
            checked_with: Vec::new(),
        }
    }

    fn skipped(reason: String) -> Self {
        Self {
            status: "skipped",
            runs: 0,
            reason: Some(reason),
            referenced: Vec::new(),
            checked_with: Vec::new(),
        }
    }

    fn note_passed(&mut self) {
        self.status = "passed";
        self.runs = 1;
        self.reason = None;
        self.checked_with.clear();
    }

    fn note_batch_passed(&mut self, runs: u32, checked_with: &[String]) {
        self.status = "passed";
        self.runs = runs;
        self.reason = None;
        self.checked_with = if checked_with.len() > 1 {
            checked_with.to_vec()
        } else {
            Vec::new()
        };
    }

    /// Prints which Rust file names a changed file, and keeps it for the report.
    fn note_referenced(&mut self, referenced: &[ReferencedPath], echo: &mut dyn FnMut(&str)) {
        let Some(first) = referenced.first() else {
            return;
        };
        let more = match referenced.len() - 1 {
            0 => String::new(),
            count => format!(" (and {count} more)"),
        };
        echo(&format!(
            "Land check needed: {} is named by {}{more}.",
            first.path, first.named_by
        ));
        for item in referenced {
            if !self.referenced.contains(item) {
                self.referenced.push(item.clone());
            }
        }
    }

    fn note_reused(&mut self, reason: String) {
        if self.status != "repeated" {
            self.status = "reused";
            self.reason = Some(reason);
        }
    }

    fn note_repeated(&mut self, reason: String) {
        self.status = "repeated";
        self.runs = self.runs.saturating_add(1);
        self.reason = Some(reason);
        self.checked_with.clear();
    }

    /// Adds what the rounds before this one did, when the task gave the land lock
    /// back because of `reason` and was checked again together with others.
    fn add_earlier_rounds(&mut self, before: Self, reason: String) {
        if self.status == "skipped" && before.runs > 0 {
            *self = before;
            return;
        }
        self.runs = self.runs.saturating_add(before.runs);
        for item in before.referenced {
            if !self.referenced.contains(&item) {
                self.referenced.push(item);
            }
        }
        if self.status == "passed" {
            self.status = "repeated";
            self.reason = Some(reason);
        }
    }

    fn note_ran_under_lock(&mut self, reason: String) {
        self.status = if self.runs > 0 { "repeated" } else { "passed" };
        self.runs = self.runs.saturating_add(1);
        self.reason = Some(reason);
        self.checked_with.clear();
    }
}

/// Group-check provenance kept across the pre-lock check and under-lock
/// landings (DEC-099).
#[derive(Debug, Clone)]
struct GroupPass {
    /// Target commit SHA the batch was combined onto.
    target_commit: String,
    /// Task IDs that passed together, in batch order.
    tasks: Vec<String>,
    /// Pre-rebase commit SHAs of the tasks in [`Self::tasks`], matching by index.
    passed_commits: Vec<String>,
    /// This task's own commit SHA that passed in the batch.
    own_commit: String,
    /// Latest commit SHA of this task's branch after phase's own rebases; if the
    /// branch head before an under-lock rebase differs, the branch was modified
    /// externally and the group pass no longer applies.
    expected_head: String,
}

/// Outcome of the land check tracked between the pre-lock check and the
/// under-lock merge attempts (DEC-070, DEC-099).
enum CheckState {
    /// No land check is configured.
    None,
    /// The built-in check was skipped on the branch because no changed file mattered.
    SkippedBranch,
    /// The check passed on `head_sha` sitting on top of `target_sha`.
    /// `verified_target` and `verified_head` record the latest commit pair
    /// already verified against `(target_sha, head_sha)`, so repeated polls
    /// without a move do not re-diff or print duplicate reuse lines.
    Passed {
        command: String,
        source: LandCheckSource,
        target_sha: String,
        head_sha: String,
        verified_target: String,
        verified_head: String,
        group: Option<Box<GroupPass>>,
    },
}

/// Shared state passed to land-check helpers.
struct CheckCtx<'a, 'e> {
    ctx: &'a Ctx,
    land: &'a LandContext,
    report: &'a mut LandCheckReport,
    echo: &'e mut dyn FnMut(&str),
}

/// Inputs for reusing or repeating an already-passed land check (DEC-070, T-307).
struct CheckPassRequest<'a> {
    check: EffectiveLandCheck<'a>,
    branch_changed: &'a [String],
    target_now: &'a str,
    head_before_rebase: &'a str,
    current_head: &'a str,
    from_saved_pass: bool,
}

/// Outcome of [`reuse_or_repeat_passed_check`] when a saved check file cannot
/// be compared against the repository anymore.
enum ReuseError {
    /// A commit recorded in `run/land-check-<task>.json` is no longer readable;
    /// callers fall back to running the check fresh.
    StaleCache,
    /// The shared built-in Rust check has to be repeated for this reason, and runs
    /// through the shared batch path before the lock instead of alone.
    NeedsBatch(String),
    Phase(PhaseError),
}

/// Persisted result of a passed land check in
/// `<phase-dir>/run/land-check-<task>.json` (T-307).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SavedLandCheck {
    command: String,
    source: String,
    target_commit: String,
    head_commit: String,
}

impl SavedLandCheck {
    fn new(check: EffectiveLandCheck<'_>, target_commit: &str, head_commit: &str) -> Self {
        Self {
            command: check.command.to_owned(),
            source: encode_check_source(check.source),
            target_commit: target_commit.to_owned(),
            head_commit: head_commit.to_owned(),
        }
    }

    fn parsed_source(&self) -> Option<LandCheckSource> {
        decode_check_source(&self.source)
    }

    /// True when this saved pass belongs to `check` and the branch head
    /// (before or after the pre-lock rebase) is the commit that passed.
    fn matches(
        &self,
        check: EffectiveLandCheck<'_>,
        head_before_rebase: &str,
        rebased_head: &str,
    ) -> bool {
        self.command == check.command
            && self.parsed_source() == Some(check.source)
            && (self.head_commit == rebased_head || self.head_commit == head_before_rebase)
    }
}

fn encode_check_source(source: LandCheckSource) -> String {
    match source {
        LandCheckSource::Configured => "configured".to_owned(),
        LandCheckSource::Preset(preset) => format!("preset:{}", preset.name()),
    }
}

fn decode_check_source(text: &str) -> Option<LandCheckSource> {
    if text == "configured" {
        return Some(LandCheckSource::Configured);
    }
    text.strip_prefix("preset:")
        .and_then(StackPreset::from_name)
        .map(LandCheckSource::Preset)
}

fn safe_task_name(task: &str) -> String {
    task.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn land_check_cache_path(phase_dir: &Path, task: &str) -> PathBuf {
    phase_dir
        .join("run")
        .join(format!("land-check-{}.json", safe_task_name(task)))
}

fn load_saved_land_check(phase_dir: &Path, task: &str) -> Option<SavedLandCheck> {
    let text = fs::read_to_string(land_check_cache_path(phase_dir, task)).ok()?;
    serde_json::from_str(&text).ok()
}

fn save_land_check(
    phase_dir: &Path,
    task: &str,
    check: EffectiveLandCheck<'_>,
    target_commit: &str,
    head_commit: &str,
) -> Result<(), PhaseError> {
    let saved = SavedLandCheck::new(check, target_commit, head_commit);
    let json = serde_json::to_string_pretty(&saved).map_err(|err| {
        PhaseError::command_failed(format!("cannot encode land check cache: {err}"))
    })?;
    write_atomic_str(land_check_cache_path(phase_dir, task), &json)
}

fn remove_saved_land_check(phase_dir: &Path, task: &str) {
    let _ = fs::remove_file(land_check_cache_path(phase_dir, task));
}

/// Returns the dirty paths in the main checkout that overlap with the files
/// changed between `target_sha` and `head_sha`, sorted and unique (T-307).
/// Two paths overlap when they are equal or when one lies under the other as
/// a directory.
fn overlapping_main_dirty_paths(
    land: &LandContext,
    target_sha: &str,
    head_sha: &str,
) -> Result<Vec<String>, PhaseError> {
    let dirty = land.main.dirty_paths()?;
    if dirty.is_empty() {
        return Ok(Vec::new());
    }
    let branch_paths = land.worktree.paths_between(target_sha, head_sha)?;
    if branch_paths.is_empty() {
        return Ok(Vec::new());
    }
    let branch_set: BTreeSet<&str> = branch_paths.iter().map(String::as_str).collect();
    Ok(dirty
        .into_iter()
        .filter(|path| {
            branch_set.contains(path.as_str())
                || branch_paths
                    .iter()
                    .any(|branch| is_path_under(path, branch) || is_path_under(branch, path))
        })
        .collect())
}

fn is_path_under(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Extracts tab-indented paths from a `git merge --ff-only` local-changes
/// message as a fallback when `overlapping_main_dirty_paths` is empty.
fn paths_from_merge_message(message: &str) -> Vec<String> {
    let paths: BTreeSet<String> = message
        .lines()
        .filter_map(|line| line.strip_prefix('\t'))
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect();
    paths.into_iter().collect()
}

fn clean_main_reason(dirty: &[String]) -> String {
    if dirty.is_empty() {
        "waits for a clean main checkout".to_owned()
    } else {
        format!("waits for a clean main checkout ({})", dirty.join(", "))
    }
}

fn local_changes_refusal(message: &str) -> PhaseError {
    PhaseError::gate_refused(format!(
        "the main checkout has uncommitted changes in files this task changes: {}",
        message.trim()
    ))
    .with_fix("git status")
}

/// Runs (or skips or reuses) the land check before joining the land line
/// (DEC-070, DEC-099, T-307).
///
/// An owner-configured `land_check_cmd` (DEC-063) always runs on the branch
/// itself unless a saved pass in `run/land-check-<task>.json` already covers
/// it. A built-in preset check is skipped when the branch changed no file that
/// the check depends on. When the built-in Rust check uses the shared fixed
/// folder (T-459), waiting tasks are checked together in one batch (`land_batch`,
/// DEC-099) after verifying `todo done --dry-run` (or follow-up file scope). A
/// failing check is refused without taking the land lock.
fn pre_lock_land_check(
    check_ctx: &mut CheckCtx<'_, '_>,
    pre_target: &str,
    head_before_rebase: &str,
    pre_head: &str,
    done: &DoneCheck<'_>,
) -> Result<CheckState, PhaseError> {
    let Some(check) = check_ctx.land.config.effective_land_check() else {
        return Ok(CheckState::None);
    };
    let branch_changed = check_ctx.land.worktree.changed_paths(pre_target)?;
    let dependency = match check.source {
        LandCheckSource::Preset(preset) => Some(preset.land_check_dependency(
            check_ctx.land.worktree.root(),
            &branch_changed,
            check_ctx.land.config.clean_ignore(),
        )),
        LandCheckSource::Configured => None,
    };
    if let Some(LandCheckDependency::Independent(skip_reason)) = &dependency {
        let reason = branch_skip_reason(skip_reason);
        (check_ctx.echo)(&format!("Land check skipped: {reason}."));
        *check_ctx.report = LandCheckReport::skipped(reason);
        return Ok(CheckState::SkippedBranch);
    }

    let shared_target_dir = shared_rust_target_dir(check_ctx.land, check.source);

    if let Some(saved) = load_saved_land_check(
        &check_ctx.land.main.phase_dir(),
        &check_ctx.land.record.task_id,
    ) && saved.matches(check, head_before_rebase, pre_head)
    {
        let mut state = CheckState::Passed {
            command: check.command.to_owned(),
            source: check.source,
            target_sha: saved.target_commit.clone(),
            head_sha: saved.head_commit.clone(),
            verified_target: saved.target_commit,
            verified_head: saved.head_commit,
            group: None,
        };
        let req = CheckPassRequest {
            check,
            branch_changed: &branch_changed,
            target_now: pre_target,
            head_before_rebase,
            current_head: pre_head,
            from_saved_pass: true,
        };
        match reuse_or_repeat_passed_check(check_ctx, &req, &mut state, shared_target_dir.is_some())
        {
            Ok(()) => return Ok(state),
            Err(ReuseError::StaleCache | ReuseError::NeedsBatch(_)) => {}
            Err(ReuseError::Phase(err)) => return Err(err),
        }
    }

    if let Some(LandCheckDependency::Referenced(referenced)) = &dependency {
        check_ctx.report.note_referenced(referenced, check_ctx.echo);
    }

    if let Some(shared_dir) = &shared_target_dir {
        let batch = match run_shared_rust_batch_check(
            check_ctx,
            check,
            shared_dir,
            pre_target,
            pre_head,
            &branch_changed,
            done,
        )? {
            BatchCheckOutcome::Passed(batch) => batch,
            BatchCheckOutcome::Skipped(skip_reason) => {
                let reason = branch_skip_reason(&skip_reason);
                (check_ctx.echo)(&format!("Land check skipped: {reason}."));
                *check_ctx.report = LandCheckReport::skipped(reason);
                return Ok(CheckState::SkippedBranch);
            }
        };
        if batch.checked_with.len() <= 1 && batch.target_commit == pre_target {
            save_land_check(
                &check_ctx.land.main.phase_dir(),
                &check_ctx.land.record.task_id,
                check,
                &batch.target_commit,
                &batch.own_commit,
            )?;
        }
        check_ctx
            .report
            .note_batch_passed(batch.runs, &batch.checked_with);
        return Ok(CheckState::Passed {
            command: check.command.to_owned(),
            source: check.source,
            target_sha: batch.target_commit.clone(),
            head_sha: batch.own_commit.clone(),
            verified_target: batch.target_commit.clone(),
            verified_head: batch.own_commit.clone(),
            group: Some(Box::new(GroupPass {
                target_commit: batch.target_commit,
                tasks: batch.checked_with,
                passed_commits: batch.passed_commits,
                own_commit: batch.own_commit.clone(),
                expected_head: batch.own_commit,
            })),
        });
    }

    execute_land_check_or_fail(check_ctx, check, &branch_changed)?;
    save_land_check(
        &check_ctx.land.main.phase_dir(),
        &check_ctx.land.record.task_id,
        check,
        pre_target,
        pre_head,
    )?;
    check_ctx.report.note_passed();
    Ok(CheckState::Passed {
        command: check.command.to_owned(),
        source: check.source,
        target_sha: pre_target.to_owned(),
        head_sha: pre_head.to_owned(),
        verified_target: pre_target.to_owned(),
        verified_head: pre_head.to_owned(),
        group: None,
    })
}

/// Verifies under the land lock that `current_head` (rebased onto `target_now`)
/// either already passed the check (alone or in a group whose other landings
/// are all members of the group or non-dependent files), differs from a passing
/// commit only in files the check does not depend on, or passes a repeated
/// check now for this task alone (DEC-070, DEC-099).
///
/// With `may_rejoin` the shared built-in Rust check is not repeated here when
/// other tasks can share it: the reason is returned, and the caller gives the
/// lock back and joins the next group check (GitHub #90).
fn under_lock_land_check(
    check_ctx: &mut CheckCtx<'_, '_>,
    target_now: &str,
    head_before_rebase: &str,
    current_head: &str,
    state: &mut CheckState,
    may_rejoin: bool,
) -> Result<Option<String>, PhaseError> {
    let Some(check) = check_ctx.land.config.effective_land_check() else {
        return Ok(None);
    };
    let branch_changed = check_ctx.land.worktree.changed_paths(target_now)?;
    let dependency = match check.source {
        LandCheckSource::Preset(preset) => Some(preset.land_check_dependency(
            check_ctx.land.worktree.root(),
            &branch_changed,
            check_ctx.land.config.clean_ignore(),
        )),
        LandCheckSource::Configured => None,
    };
    if let Some(LandCheckDependency::Independent(skip_reason)) = &dependency {
        if !matches!(state, CheckState::SkippedBranch) {
            let reason = branch_skip_reason(skip_reason);
            (check_ctx.echo)(&format!("Land check skipped: {reason}."));
            if check_ctx.report.runs == 0 {
                *check_ctx.report = LandCheckReport::skipped(reason);
            }
        }
        return Ok(None);
    }

    if let CheckState::Passed {
        command, source, ..
    } = state
        && command == check.command
        && *source == check.source
    {
        let req = CheckPassRequest {
            check,
            branch_changed: &branch_changed,
            target_now,
            head_before_rebase,
            current_head,
            from_saved_pass: false,
        };
        match reuse_or_repeat_passed_check(check_ctx, &req, state, may_rejoin) {
            Ok(()) => return Ok(None),
            Err(ReuseError::Phase(err)) => return Err(err),
            Err(ReuseError::NeedsBatch(reason)) => return Ok(Some(reason)),
            Err(ReuseError::StaleCache) => {}
        }
    }

    // Either the branch was skipped before the lock and now affects the check
    // after rebasing, or no pre-lock pass matches the active check.
    let reason = format!(
        "{} moved so branch changes now affect the check",
        check_ctx.land.target
    );
    if let Some(LandCheckDependency::Referenced(referenced)) = &dependency {
        check_ctx.report.note_referenced(referenced, check_ctx.echo);
    }
    (check_ctx.echo)(&format!("Running land check under lock: {reason}."));
    remove_merging_if_pid(
        &check_ctx.land.main.phase_dir(),
        &check_ctx.land.record.task_id,
        std::process::id(),
    );
    execute_land_check_or_fail(check_ctx, check, &branch_changed)?;
    save_land_check(
        &check_ctx.land.main.phase_dir(),
        &check_ctx.land.record.task_id,
        check,
        target_now,
        current_head,
    )?;
    check_ctx.report.note_ran_under_lock(reason);
    *state = CheckState::Passed {
        command: check.command.to_owned(),
        source: check.source,
        target_sha: target_now.to_owned(),
        head_sha: current_head.to_owned(),
        verified_target: target_now.to_owned(),
        verified_head: current_head.to_owned(),
        group: None,
    };
    Ok(None)
}

/// Applies the DEC-070 and DEC-099 moved-target rules to an existing
/// [`CheckState::Passed`], either from earlier in this invocation or from
/// `run/land-check-<task>.json`.
fn reuse_or_repeat_passed_check(
    check_ctx: &mut CheckCtx<'_, '_>,
    req: &CheckPassRequest<'_>,
    state: &mut CheckState,
    use_batch_on_repeat: bool,
) -> Result<(), ReuseError> {
    let CheckState::Passed {
        target_sha,
        head_sha,
        verified_target,
        verified_head,
        group,
        ..
    } = state
    else {
        return Ok(());
    };
    if !req.from_saved_pass
        && req.target_now == verified_target.as_str()
        && req.current_head == verified_head.as_str()
    {
        return Ok(());
    }

    // Group pass validation (DEC-099): holds when our branch only moved via
    // phase's own rebase onto `target_now` and everything that reached the
    // target since `group.target_commit` is a passing member of the group or
    // changed only files the check does not depend on.
    if !req.from_saved_pass
        && let Some(group_pass) = group.as_mut()
        && group_pass.expected_head == req.head_before_rebase
    {
        match group_pass_holds(check_ctx, req.check.source, group_pass, req.target_now) {
            Ok(GroupHold::Held(reason)) => {
                if let Some(reason) = reason {
                    (check_ctx.echo)(&format!(
                        "Land check not repeated: {reason}; keeping the previous pass."
                    ));
                    check_ctx.report.note_reused(reason);
                }
                *verified_target = req.target_now.to_owned();
                *verified_head = req.current_head.to_owned();
                group_pass.expected_head = req.current_head.to_owned();
                return Ok(());
            }
            Ok(GroupHold::Voided(reason)) => {
                if use_batch_on_repeat
                    && can_share_repeated_check(
                        check_ctx.land,
                        req.check.source,
                        Some(&*group_pass),
                    )
                {
                    return Err(ReuseError::NeedsBatch(reason));
                }
                (check_ctx.echo)(&format!("Repeating land check: {reason}."));
                remove_merging_if_pid(
                    &check_ctx.land.main.phase_dir(),
                    &check_ctx.land.record.task_id,
                    std::process::id(),
                );
                execute_land_check_or_fail(check_ctx, req.check, req.branch_changed)
                    .map_err(ReuseError::Phase)?;
                save_land_check(
                    &check_ctx.land.main.phase_dir(),
                    &check_ctx.land.record.task_id,
                    req.check,
                    req.target_now,
                    req.current_head,
                )
                .map_err(ReuseError::Phase)?;
                check_ctx.report.note_repeated(reason);
                *state = CheckState::Passed {
                    command: req.check.command.to_owned(),
                    source: req.check.source,
                    target_sha: req.target_now.to_owned(),
                    head_sha: req.current_head.to_owned(),
                    verified_target: req.target_now.to_owned(),
                    verified_head: req.current_head.to_owned(),
                    group: None,
                };
                return Ok(());
            }
            Err(err) => return Err(ReuseError::Phase(err)),
        }
    }

    let target_moved = req.target_now != target_sha.as_str();
    let head_moved = req.current_head != head_sha.as_str();
    if !target_moved && !head_moved {
        if req.from_saved_pass {
            let reason = "this commit already passed the land check".to_owned();
            (check_ctx.echo)(&format!(
                "Land check not repeated: {reason}; keeping the previous pass."
            ));
            check_ctx.report.note_reused(reason);
        }
        *verified_target = req.target_now.to_owned();
        *verified_head = req.current_head.to_owned();
        return Ok(());
    }

    let map_diff_err = |err: PhaseError| {
        if req.from_saved_pass {
            ReuseError::StaleCache
        } else {
            ReuseError::Phase(err)
        }
    };
    let mut delta_set = BTreeSet::new();
    if target_moved {
        delta_set.extend(
            check_ctx
                .land
                .main
                .paths_between(target_sha, req.target_now)
                .map_err(map_diff_err)?,
        );
    }
    if head_moved {
        delta_set.extend(
            check_ctx
                .land
                .worktree
                .paths_between(head_sha, req.current_head)
                .map_err(map_diff_err)?,
        );
    }
    let delta: Vec<String> = delta_set.into_iter().collect();
    let subject = if target_moved {
        check_ctx.land.target.as_str()
    } else {
        check_ctx.land.branch.as_str()
    };
    if delta.is_empty() {
        let reason = format!("{subject} moved with no file changes");
        (check_ctx.echo)(&format!(
            "Land check not repeated: {reason}; keeping the previous pass."
        ));
        check_ctx.report.note_reused(reason);
        *verified_target = req.target_now.to_owned();
        *verified_head = req.current_head.to_owned();
        return Ok(());
    }

    match req.check.source {
        LandCheckSource::Configured => {
            let non_ignored: Vec<String> = delta
                .iter()
                .filter(|path| !is_clean_ignored(path, check_ctx.land.config.clean_ignore()))
                .cloned()
                .collect();
            if non_ignored.is_empty() {
                let reason = format!(
                    "{subject} moved only in clean_ignore paths ({})",
                    format_path_sample(&delta)
                );
                (check_ctx.echo)(&format!(
                    "Land check not repeated: {reason}; keeping the previous pass."
                ));
                check_ctx.report.note_reused(reason);
                *verified_target = req.target_now.to_owned();
                *verified_head = req.current_head.to_owned();
                return Ok(());
            }
            let reason = format!(
                "{subject} moved outside clean_ignore ({})",
                format_path_sample(&non_ignored)
            );
            (check_ctx.echo)(&format!("Repeating land check: {reason}."));
            execute_land_check_or_fail(check_ctx, req.check, req.branch_changed)
                .map_err(ReuseError::Phase)?;
            save_land_check(
                &check_ctx.land.main.phase_dir(),
                &check_ctx.land.record.task_id,
                req.check,
                req.target_now,
                req.current_head,
            )
            .map_err(ReuseError::Phase)?;
            check_ctx.report.note_repeated(reason);
            *state = CheckState::Passed {
                command: req.check.command.to_owned(),
                source: req.check.source,
                target_sha: req.target_now.to_owned(),
                head_sha: req.current_head.to_owned(),
                verified_target: req.target_now.to_owned(),
                verified_head: req.current_head.to_owned(),
                group: None,
            };
            Ok(())
        }
        LandCheckSource::Preset(preset) => {
            let depends_on = |paths: &[String]| {
                format!(
                    "{subject} moved in files the check depends on ({})",
                    format_path_sample(paths)
                )
            };
            let reason = match preset.land_check_dependency(
                check_ctx.land.worktree.root(),
                &delta,
                check_ctx.land.config.clean_ignore(),
            ) {
                LandCheckDependency::Independent(skip_reason) => {
                    let reason = target_skip_reason(subject, &skip_reason);
                    (check_ctx.echo)(&format!(
                        "Land check not repeated: {reason}; keeping the previous pass."
                    ));
                    check_ctx.report.note_reused(reason);
                    *verified_target = req.target_now.to_owned();
                    *verified_head = req.current_head.to_owned();
                    return Ok(());
                }
                LandCheckDependency::Affected(affected) => depends_on(&affected),
                LandCheckDependency::Referenced(referenced) => {
                    check_ctx
                        .report
                        .note_referenced(&referenced, check_ctx.echo);
                    let paths: Vec<String> = referenced.into_iter().map(|item| item.path).collect();
                    depends_on(&paths)
                }
                LandCheckDependency::Unsure(detail) => format!(
                    "{subject} moved and check dependencies could not be determined ({detail})"
                ),
            };
            if use_batch_on_repeat
                && (req.from_saved_pass
                    || can_share_repeated_check(check_ctx.land, req.check.source, group.as_deref()))
            {
                return Err(ReuseError::NeedsBatch(reason));
            }
            (check_ctx.echo)(&format!("Repeating land check: {reason}."));
            remove_merging_if_pid(
                &check_ctx.land.main.phase_dir(),
                &check_ctx.land.record.task_id,
                std::process::id(),
            );
            execute_land_check_or_fail(check_ctx, req.check, req.branch_changed)
                .map_err(ReuseError::Phase)?;
            save_land_check(
                &check_ctx.land.main.phase_dir(),
                &check_ctx.land.record.task_id,
                req.check,
                req.target_now,
                req.current_head,
            )
            .map_err(ReuseError::Phase)?;
            check_ctx.report.note_repeated(reason);
            *state = CheckState::Passed {
                command: req.check.command.to_owned(),
                source: req.check.source,
                target_sha: req.target_now.to_owned(),
                head_sha: req.current_head.to_owned(),
                verified_target: req.target_now.to_owned(),
                verified_head: req.current_head.to_owned(),
                group: None,
            };
            Ok(())
        }
    }
}

/// True when a check that has to be repeated under the land lock is the shared
/// built-in Rust check and other tasks can share it: the other members of the
/// group lost their pass too, or another task waits for a check or to land. With
/// nobody to share it, giving the lock back would only cost time.
fn can_share_repeated_check(
    land: &LandContext,
    source: LandCheckSource,
    group: Option<&GroupPass>,
) -> bool {
    if shared_rust_target_dir(land, source).is_none() {
        return false;
    }
    let phase_dir = land.main.phase_dir();
    group.is_some_and(|group| group.tasks.len() > 1)
        || !LandLine::at(&phase_dir).snapshot().waiting.is_empty()
        || !LandCheckLine::at(&phase_dir).snapshot().waiting.is_empty()
}

/// Outcome of checking whether a [`GroupPass`] still holds under the land lock.
enum GroupHold {
    /// Pass holds; `Some(reason)` when the target moved and the pass is reused.
    Held(Option<String>),
    /// Pass no longer holds; repeat the check with this reason.
    Voided(String),
}

/// Checks whether everything that reached `target_now` since
/// `group.target_commit` is a passing member of `group` (`LandRecord` for a
/// task/commit that passed with `group`) or touched only files the built-in
/// check does not depend on (DEC-099).
fn group_pass_holds(
    check_ctx: &mut CheckCtx<'_, '_>,
    source: LandCheckSource,
    group: &GroupPass,
    target_now: &str,
) -> Result<GroupHold, PhaseError> {
    let target = check_ctx.land.target.as_str();
    if target_now == group.target_commit {
        return Ok(GroupHold::Held(None));
    }
    let LandCheckSource::Preset(preset) = source else {
        return Ok(GroupHold::Voided(format!(
            "{target} moved since the group check"
        )));
    };
    if !check_ctx
        .land
        .main
        .is_ancestor(&group.target_commit, target_now)?
    {
        return Ok(GroupHold::Voided(format!(
            "{target} moved off the group check's base commit"
        )));
    }
    let Some(chain) =
        first_parent_chain(check_ctx.land.main.root(), &group.target_commit, target_now)
    else {
        return Ok(GroupHold::Voided(format!(
            "{target} moved along a non-linear history since the group check"
        )));
    };

    let state = check_ctx.land.store.read_unlocked()?;
    let journal = check_ctx.land.store.read_journal()?;
    let own_task = check_ctx.land.record.task_id.as_str();

    // Map landed commit SHA -> (base SHA, checked_commit SHA) from `land` journal entries.
    let mut journal_by_sha: HashMap<&str, (Option<&str>, Option<&str>)> = HashMap::new();
    for entry in &journal {
        if entry.action == "land"
            && let Some(sha) = entry.details["sha"].as_str()
        {
            journal_by_sha.insert(
                sha,
                (
                    entry.details["base"].as_str(),
                    entry.details["checked_commit"].as_str(),
                ),
            );
        }
    }

    let mut landed_members: Vec<String> = Vec::new();
    let mut non_group_delta: BTreeSet<String> = BTreeSet::new();
    let mut idx = chain.len() - 1;
    while idx > 0 {
        let Some(commit) = chain.get(idx) else {
            break;
        };
        let matched = state.lands.iter().rev().find_map(|lr| {
            if lr.sha != *commit || lr.task_id.eq_ignore_ascii_case(own_task) {
                return None;
            }
            let expected_commit = group
                .tasks
                .iter()
                .zip(&group.passed_commits)
                .find(|(task, _)| task.eq_ignore_ascii_case(&lr.task_id))
                .map(|(_, sha)| sha.as_str())?;
            let (base, checked_commit) = journal_by_sha
                .get(lr.sha.as_str())
                .copied()
                .unwrap_or((None, None));
            let commit_matches =
                lr.sha == expected_commit || checked_commit == Some(expected_commit);
            if !commit_matches {
                return None;
            }
            let prev_idx = match base {
                Some(base_sha) => chain.get(..idx)?.iter().rposition(|sha| sha == base_sha)?,
                None => idx - 1,
            };
            Some((lr.task_id.clone(), prev_idx))
        });

        if let Some((member_task, prev_idx)) = matched {
            if !landed_members
                .iter()
                .any(|task| task.eq_ignore_ascii_case(&member_task))
            {
                landed_members.push(member_task);
            }
            idx = prev_idx;
        } else {
            let Some(parent) = chain.get(idx - 1) else {
                break;
            };
            non_group_delta.extend(check_ctx.land.main.paths_between(parent, commit)?);
            idx -= 1;
        }
    }

    landed_members.reverse();

    if non_group_delta.is_empty() {
        let reason = if landed_members.is_empty() {
            format!("{target} moved with no file changes")
        } else {
            format!(
                "{target} moved only with tasks checked together ({})",
                landed_members.join(", ")
            )
        };
        return Ok(GroupHold::Held(Some(reason)));
    }

    let delta: Vec<String> = non_group_delta.into_iter().collect();
    let depends_on = |paths: &[String]| {
        format!(
            "{target} moved in files the check depends on ({})",
            format_path_sample(paths)
        )
    };
    match preset.land_check_dependency(
        check_ctx.land.worktree.root(),
        &delta,
        check_ctx.land.config.clean_ignore(),
    ) {
        LandCheckDependency::Independent(skip_reason) => {
            let reason = if landed_members.is_empty() {
                target_skip_reason(target, &skip_reason)
            } else {
                format!(
                    "{target} moved only with tasks checked together ({}) and files outside the check ({})",
                    landed_members.join(", "),
                    format_path_sample(&delta)
                )
            };
            Ok(GroupHold::Held(Some(reason)))
        }
        LandCheckDependency::Affected(affected) => Ok(GroupHold::Voided(depends_on(&affected))),
        LandCheckDependency::Referenced(referenced) => {
            check_ctx
                .report
                .note_referenced(&referenced, check_ctx.echo);
            let paths: Vec<String> = referenced.into_iter().map(|item| item.path).collect();
            Ok(GroupHold::Voided(depends_on(&paths)))
        }
        LandCheckDependency::Unsure(detail) => Ok(GroupHold::Voided(format!(
            "{target} moved and check dependencies could not be determined ({detail})"
        ))),
    }
}

/// Returns `[base, c1, c2, ..., tip]` along the first-parent chain from `base`
/// to `tip`, or `None` when `base` is not on the first-parent lineage of `tip`.
fn first_parent_chain(main_root: &Path, base: &str, tip: &str) -> Option<Vec<String>> {
    let range = format!("{base}..{tip}");
    let out = git(
        main_root,
        [
            OsStr::new("rev-list"),
            OsStr::new("--first-parent"),
            OsStr::new("--reverse"),
            OsStr::new("--parents"),
            OsStr::new(&range),
        ],
    )
    .ok()?;
    if out.code != Some(0) {
        return None;
    }
    let mut chain = vec![base.to_owned()];
    for line in out.stdout.lines() {
        let mut parts = line.split_whitespace();
        let commit = parts.next()?;
        let first_parent = parts.next()?;
        if chain.last().map(String::as_str) != Some(first_parent) {
            return None;
        }
        chain.push(commit.to_owned());
    }
    (chain.len() >= 2 && chain.last().map(String::as_str) == Some(tip)).then_some(chain)
}

/// What a task needs to ask todo, before it joins a group, whether it may finish.
struct DoneCheck<'a> {
    todo_program: &'a OsStr,
    note: &'a str,
    /// The earlier landing when this land is a follow-up fix (T-460).
    follow_up: Option<&'a LandRecord>,
}

/// Result of running a shared built-in Rust batch check in `pre_lock_land_check`.
struct BatchOutcome {
    target_commit: String,
    own_commit: String,
    checked_with: Vec<String>,
    passed_commits: Vec<String>,
    runs: u32,
}

enum BatchCheckOutcome {
    Passed(BatchOutcome),
    Skipped(SkipReason),
}

/// Runs the shared built-in Rust land check in the fixed folder by grouping
/// waiting tasks on [`LandCheckLine`] (DEC-099, GitHub #84).
fn run_shared_rust_batch_check(
    check_ctx: &mut CheckCtx<'_, '_>,
    check: EffectiveLandCheck<'_>,
    shared_target_dir: &Path,
    initial_target: &str,
    initial_head: &str,
    initial_changed: &[String],
    done: &DoneCheck<'_>,
) -> Result<BatchCheckOutcome, PhaseError> {
    let phase_dir = check_ctx.land.main.phase_dir();
    let task = check_ctx.land.record.task_id.as_str();
    let mut current_target = initial_target.to_owned();
    let mut current_head = initial_head.to_owned();
    let mut current_changed = initial_changed.to_vec();
    let mut rounds_without_result: u32 = 0;

    // Remove any stale result left behind by a previously killed run of this task.
    let _ = fs::remove_file(land_batch::result_path(&phase_dir, task));

    loop {
        // Verify todo accepts the task before it can join a group (T-472).
        if done.follow_up.is_some() {
            let todo = TodoCli::new(done.todo_program);
            check_follow_up_files(check_ctx.land, &todo, &current_target, &current_head)?;
        } else {
            check_todo_done(check_ctx.land, done.todo_program, done.note, &current_head)?;
        }

        let own_ready = land_batch::Ready::new(task, &current_head, &current_target, check.command);
        let ready_guard = land_batch::write_ready(&phase_dir, &own_ready)?;

        let check_line = LandCheckLine::at(&phase_dir);
        let guard = check_line.acquire_unless(task, write_wait_line, || {
            land_batch::has_result(&phase_dir, task, &current_head)
        })?;

        let Some(mut check_guard) = guard else {
            // Drop ready_guard first (the ticket is already dropped by
            // acquire_unless), then consume the result file so no other leader
            // can pick this task up in between.
            drop(ready_guard);
            if let Some(result) = land_batch::take_result(&phase_dir, task, &current_head) {
                return handle_received_batch_result(check_ctx, check, result)
                    .map(BatchCheckOutcome::Passed);
            }
            rounds_without_result += 1;
            if rounds_without_result >= MAX_BATCH_ROUNDS_WITHOUT_RESULT {
                break;
            }
            continue;
        };

        // Wait briefly for any just-passed tasks from the preceding batch to
        // finish fast-forwarding the target branch before reading target HEAD.
        wait_for_merging(&phase_dir, task);

        // Read before the target: a task that lands in between is then on the
        // target and left out, instead of missing from both.
        let mut already_passed = passed_not_landed(&phase_dir, task, check.command);
        let batch_target = check_ctx
            .land
            .main
            .commit_sha(&format!("refs/heads/{}", check_ctx.land.target))?;
        let mut batch_members = land_batch::members(&phase_dir, task);
        if batch_members.is_empty() {
            batch_members.push(own_ready.clone());
        }
        already_passed.retain(|passed| {
            !is_member(&batch_members, &passed.task)
                && check_ctx
                    .land
                    .main
                    .is_ancestor(&passed.commit, &batch_target)
                    .is_ok_and(|is_on_target| !is_on_target)
        });
        let mut combined = land_batch::combine_behind_passed(
            check_ctx.land.main.root(),
            &batch_target,
            &mut already_passed,
            &batch_members,
        )?;

        if !combined.trees.is_empty() {
            let combined_tasks = combined_task_ids(&combined);
            check_guard.set_reason(checking_reason(&combined_tasks, task));

            clear_legacy_land_check_cache(
                check_ctx.land.main.root(),
                shared_target_dir,
                check_ctx.echo,
            )?;
            if !check_ctx.ctx.quiet
                && let Some(warning) = queue::lower_priority()
            {
                (check_ctx.echo)(&format!("warning: {warning}"));
            }
            if combined_tasks.len() > 1 {
                let names: Vec<&str> = combined_tasks.iter().map(String::as_str).collect();
                (check_ctx.echo)(&format!(
                    "Checking {} together (`{}`)...",
                    format_task_list_with_and(&names),
                    check.command
                ));
            } else {
                (check_ctx.echo)(&format!("Running land check (`{}`)...", check.command));
            }

            let mut outcomes: HashMap<String, runner::RunOutcome> = HashMap::new();
            let mut runs: u32 = 0;
            let verdict = loop {
                let verdict = land_batch::judge(&combined.trees, |tree| {
                    if let Some(outcome) = outcomes.get(tree) {
                        return Ok(outcome.success());
                    }
                    let folder = land_tree::prepare(check_ctx.land.main.root(), tree)?;
                    runs = runs.saturating_add(1);
                    let outcome = run_check_command(
                        check_ctx.land,
                        &folder,
                        Some(shared_target_dir),
                        check.command,
                        &current_changed,
                    )?;
                    let passed = outcome.success();
                    outcomes.insert(tree.to_owned(), outcome);
                    Ok(passed)
                })?;
                // A task that already passed never gets a failure from here: it
                // is left out and the rest is judged again.
                let Some(breaking) = verdict
                    .failed
                    .as_ref()
                    .filter(|failed| is_member(&already_passed, &failed.task))
                else {
                    break verdict;
                };
                (check_ctx.echo)(&format!(
                    "{} passed before but breaks on the current {}; checking the rest without it...",
                    breaking.task, check_ctx.land.target
                ));
                already_passed.retain(|passed| passed.task != breaking.task);
                combined = land_batch::combine_behind_passed(
                    check_ctx.land.main.root(),
                    &batch_target,
                    &mut already_passed,
                    &batch_members,
                )?;
                check_guard.set_reason(checking_reason(&combined_task_ids(&combined), task));
            };

            // Write merging markers and results for all judged members BEFORE
            // releasing the LandCheckLine lock.
            let passed_tasks: Vec<String> = verdict
                .passed
                .iter()
                .map(|member| member.task.clone())
                .collect();
            let passed_commits: Vec<String> = verdict
                .passed
                .iter()
                .map(|member| member.commit.clone())
                .collect();
            let mut own_passed = false;
            for member in &verdict.passed {
                if is_member(&already_passed, &member.task) {
                    // It has its pass and its marker from an earlier check.
                    continue;
                }
                let _ = write_merging(&phase_dir, member);
                if member.task.eq_ignore_ascii_case(task) {
                    own_passed = true;
                } else {
                    let result = land_batch::LandResult::passed(
                        &member.commit,
                        &batch_target,
                        passed_tasks.clone(),
                        passed_commits.clone(),
                    );
                    land_batch::write_result(&phase_dir, &member.task, &result)?;
                }
            }

            let mut own_failed: Option<(Vec<String>, Option<runner::RunOutcome>)> = None;
            if let Some(failed_member) = &verdict.failed {
                let mut fail_checked_with = passed_tasks.clone();
                fail_checked_with.push(failed_member.task.clone());
                let failed_outcome = verdict
                    .failed_tree
                    .as_deref()
                    .and_then(|tree| outcomes.remove(tree));
                if failed_member.task.eq_ignore_ascii_case(task) {
                    own_failed = Some((fail_checked_with, failed_outcome));
                } else {
                    let tail = failed_outcome
                        .as_ref()
                        .and_then(|out| output_tail(&out.stdout, &out.stderr));
                    let result = land_batch::LandResult::failed(
                        &failed_member.commit,
                        &batch_target,
                        fail_checked_with,
                        tail,
                    );
                    land_batch::write_result(&phase_dir, &failed_member.task, &result)?;
                }
            }

            drop(check_guard);
            drop(ready_guard);

            if own_passed {
                return Ok(BatchCheckOutcome::Passed(BatchOutcome {
                    target_commit: batch_target,
                    own_commit: current_head,
                    checked_with: passed_tasks,
                    passed_commits,
                    runs,
                }));
            }
            if let Some((fail_checked_with, failed_outcome)) = own_failed {
                let exit_code = failed_outcome.as_ref().map(|out| out.exit_code);
                return Err(batch_failed_error(
                    check_ctx.land,
                    check.command,
                    &fail_checked_with,
                    exit_code,
                    None,
                ));
            }
            // Otherwise the leader itself was put into `combined.left_out`.
        } else {
            drop(check_guard);
            drop(ready_guard);
        }

        // The leader was left out by `combine()`: release the line (done above)
        // and rebase onto the newest target so a conflict is reported as today.
        rounds_without_result += 1;
        let newest_target = check_ctx
            .land
            .main
            .commit_sha(&format!("refs/heads/{}", check_ctx.land.target))?;
        rebase_onto_or_refuse(check_ctx.land, &newest_target)?;
        if let Some(landed) = done.follow_up {
            refuse_follow_up_without_commit(check_ctx.land, landed)?;
        }
        refuse_empty_from_main(check_ctx.land)?;
        current_target = newest_target;
        current_head = check_ctx.land.worktree.head_sha()?;
        current_changed = check_ctx.land.worktree.changed_paths(&current_target)?;
        if let LandCheckSource::Preset(preset) = check.source
            && let LandCheckDependency::Independent(skip_reason) = preset.land_check_dependency(
                check_ctx.land.worktree.root(),
                &current_changed,
                check_ctx.land.config.clean_ignore(),
            )
        {
            return Ok(BatchCheckOutcome::Skipped(skip_reason));
        }
        if rounds_without_result >= MAX_BATCH_ROUNDS_WITHOUT_RESULT {
            break;
        }
    }

    // Fallback after two rounds without a result for the leader: run a solo
    // check as before so the leader never loops.
    execute_land_check_or_fail(check_ctx, check, &current_changed)?;
    Ok(BatchCheckOutcome::Passed(BatchOutcome {
        target_commit: current_target,
        own_commit: current_head.clone(),
        checked_with: vec![task.to_owned()],
        passed_commits: vec![current_head],
        runs: 1,
    }))
}

fn handle_received_batch_result(
    check_ctx: &mut CheckCtx<'_, '_>,
    check: EffectiveLandCheck<'_>,
    result: land_batch::LandResult,
) -> Result<BatchOutcome, PhaseError> {
    if result.passed {
        let task = check_ctx.land.record.task_id.as_str();
        let others: Vec<&str> = result
            .checked_with
            .iter()
            .filter(|id| !id.eq_ignore_ascii_case(task))
            .map(String::as_str)
            .collect();
        if !others.is_empty() {
            (check_ctx.echo)(&format!(
                "Land check passed together with {}.",
                format_task_list_with_and(&others)
            ));
        }
        return Ok(BatchOutcome {
            target_commit: result.target_commit,
            own_commit: result.commit,
            checked_with: result.checked_with,
            passed_commits: result.passed_commits,
            runs: 0,
        });
    }
    Err(batch_failed_error(
        check_ctx.land,
        check.command,
        &result.checked_with,
        None,
        result.output.as_deref(),
    ))
}

fn batch_failed_error(
    land: &LandContext,
    command: &str,
    checked_with: &[String],
    exit_code: Option<i32>,
    output: Option<&str>,
) -> PhaseError {
    let task = land.record.task_id.as_str();
    let others: Vec<&str> = checked_with
        .iter()
        .filter(|id| !id.eq_ignore_ascii_case(task))
        .map(String::as_str)
        .collect();
    let mut message = match exit_code {
        Some(code) => format!(
            "land check `{command}` failed with exit {code} after rebasing onto {}; nothing was merged",
            land.target
        ),
        None => format!(
            "land check `{command}` failed after rebasing onto {}; nothing was merged",
            land.target
        ),
    };
    if !others.is_empty() {
        message.push_str(&format!(
            "\nchecked together with {}, and this task is the one that breaks",
            others.join(", ")
        ));
    }
    if let Some(output) = output.map(str::trim).filter(|text| !text.is_empty()) {
        message.push('\n');
        message.push_str(output);
    }
    let hint = format!(
        "{FIXED_FOLDER_HINT}; if the error is in your task's files, fix it, commit and run phase land again; otherwise report it with todo stuck"
    );
    PhaseError::command_failed(message)
        .with_hint(hint)
        .with_fix(format!("phase land {task}"))
}

/// Marker for a task that passed a shared batch check and has not landed yet.
/// The next group check contains it (GitHub #90).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct MergingMarker {
    task: String,
    pid: u32,
    /// The commit that passed, as in [`land_batch::Ready`]. Missing in markers of
    /// older versions, like the next two.
    #[serde(default)]
    commit: Option<String>,
    /// Merge base of `commit` with the target.
    #[serde(default)]
    base: Option<String>,
    /// The check command that passed.
    #[serde(default)]
    command: Option<String>,
    /// True while the task waits for a clean main checkout, which can take long:
    /// the next leader does not wait for it.
    #[serde(default)]
    is_waiting: bool,
    /// True when the pass is void and the task is on its way back to the
    /// land-check line: the next leader waits until it is there.
    #[serde(default)]
    is_rejoining: bool,
}

impl MergingMarker {
    fn into_ready(self) -> Option<land_batch::Ready> {
        Some(land_batch::Ready {
            task: self.task,
            commit: self.commit?,
            base: self.base?,
            command: self.command?,
            pid: self.pid,
        })
    }
}

fn merging_dir(phase_dir: &Path) -> PathBuf {
    phase_dir.join("run").join("land-merging")
}

fn merging_path(phase_dir: &Path, task: &str) -> PathBuf {
    merging_dir(phase_dir).join(format!("{}.json", safe_task_name(task)))
}

fn write_merging(phase_dir: &Path, member: &land_batch::Ready) -> Result<(), PhaseError> {
    write_merging_marker(
        phase_dir,
        &MergingMarker {
            task: member.task.clone(),
            pid: member.pid,
            commit: Some(member.commit.clone()),
            base: Some(member.base.clone()),
            command: Some(member.command.clone()),
            is_waiting: false,
            is_rejoining: false,
        },
    )
}

/// Marks the marker of this process, when it has one, as waiting for a clean
/// main checkout.
fn mark_merging_waiting(phase_dir: &Path, task: &str) {
    let marker = land_batch::read_file_retrying(&merging_path(phase_dir, task))
        .and_then(|bytes| serde_json::from_slice::<MergingMarker>(&bytes).ok());
    if let Some(mut marker) = marker
        && marker.pid == std::process::id()
        && !marker.is_waiting
    {
        marker.is_waiting = true;
        let _ = write_merging_marker(phase_dir, &marker);
    }
}

/// Replaces the marker of this process: its pass is void, and it joins the
/// land-check line again. Without a commit it is no member of a group check.
fn mark_rejoining(phase_dir: &Path, task: &str) {
    let marker = MergingMarker {
        task: task.to_owned(),
        pid: std::process::id(),
        commit: None,
        base: None,
        command: None,
        is_waiting: false,
        is_rejoining: true,
    };
    if write_merging_marker(phase_dir, &marker).is_err() {
        // An old marker would claim a pass that is void.
        remove_merging_if_pid(phase_dir, task, marker.pid);
    }
}

/// Removes the marker of [`mark_rejoining`], unless the new check has replaced
/// it with the marker of a pass.
fn remove_rejoining_marker(phase_dir: &Path, task: &str) {
    let is_rejoining = land_batch::read_file_retrying(&merging_path(phase_dir, task))
        .and_then(|bytes| serde_json::from_slice::<MergingMarker>(&bytes).ok())
        .is_some_and(|marker| marker.is_rejoining);
    if is_rejoining {
        remove_merging_if_pid(phase_dir, task, std::process::id());
    }
}

/// The tasks that passed `command` in an earlier check and have not landed yet,
/// in the order of the land line; those not in the line yet come last.
fn passed_not_landed(phase_dir: &Path, own_task: &str, command: &str) -> Vec<land_batch::Ready> {
    let mut passed: Vec<land_batch::Ready> = read_living_merging(&merging_dir(phase_dir), own_task)
        .into_iter()
        .filter_map(MergingMarker::into_ready)
        .filter(|ready| ready.command == command)
        .collect();
    let line = LandLine::at(phase_dir).snapshot();
    let order: Vec<&str> = line
        .holder
        .iter()
        .chain(&line.waiting)
        .map(|entry| entry.task.as_str())
        .collect();
    passed.sort_by_key(|ready| {
        order
            .iter()
            .position(|task| task.eq_ignore_ascii_case(&ready.task))
            .unwrap_or(order.len())
    });
    passed
}

fn write_merging_marker(phase_dir: &Path, marker: &MergingMarker) -> Result<(), PhaseError> {
    let bytes = serde_json::to_vec(marker).map_err(|err| {
        PhaseError::command_failed(format!("cannot encode land merging marker: {err}"))
    })?;
    write_atomic(merging_path(phase_dir, &marker.task), &bytes)
}

fn remove_merging_if_pid(phase_dir: &Path, task: &str, pid: u32) {
    let path = merging_path(phase_dir, task);
    let remove = match fs::read(&path) {
        Ok(bytes) => {
            serde_json::from_slice::<MergingMarker>(&bytes).map_or(true, |marker| marker.pid == pid)
        }
        Err(_) => false,
    };
    if remove {
        let _ = fs::remove_file(&path);
    }
}

fn read_living_merging(dir: &Path, own_task: &str) -> Vec<MergingMarker> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut living = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(OsStr::to_str) != Some("json") {
            continue;
        }
        let Some(bytes) = land_batch::read_file_retrying(&path) else {
            continue;
        };
        let Ok(marker) = serde_json::from_slice::<MergingMarker>(&bytes) else {
            let _ = fs::remove_file(&path);
            continue;
        };
        if marker.task.eq_ignore_ascii_case(own_task) {
            continue;
        }
        if is_process_alive(marker.pid) {
            living.push(marker);
        } else {
            let _ = fs::remove_file(&path);
        }
    }
    living
}

/// Waits briefly for tasks that just passed the previous batch check to finish
/// fast-forwarding the target branch, so the next batch starts from the target
/// commit that already contains them. Tasks that lost their pass are waited for
/// until they are in the land-check line, so the next check contains them all.
fn wait_for_merging(phase_dir: &Path, own_task: &str) {
    let dir = merging_dir(phase_dir);
    let started = Instant::now();
    loop {
        let mut entries = read_living_merging(&dir, own_task);
        let check_waiting = LandCheckLine::at(phase_dir).snapshot().waiting;
        // A task that repeats its check under the land lock needs the line this
        // process holds: nobody behind it can land before it gets the line.
        let is_blocked_by_us = |task: &str| {
            check_waiting
                .iter()
                .any(|waiter| waiter.task.eq_ignore_ascii_case(task))
        };
        entries.retain(|entry| {
            !entry.is_waiting && !(entry.is_rejoining && is_blocked_by_us(&entry.task))
        });
        if entries.is_empty() || started.elapsed() >= MERGING_WAIT_LIMIT {
            return;
        }
        let land_snap = LandLine::at(phase_dir).snapshot();
        if land_snap
            .holder
            .as_ref()
            .is_some_and(|holder| holder.reason.is_some())
        {
            return;
        }
        if land_snap
            .holder
            .as_ref()
            .is_some_and(|holder| is_blocked_by_us(&holder.task))
            || entries.iter().any(|entry| is_blocked_by_us(&entry.task))
        {
            return;
        }
        thread::sleep(MERGING_POLL_INTERVAL);
    }
}

#[cfg(windows)]
fn is_process_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if pid == 0 {
        return false;
    }
    // SAFETY: `OpenProcess` is safe to call with any PID; a null handle means
    // the process does not exist or cannot be opened.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return io::Error::last_os_error().raw_os_error() == Some(ERROR_ACCESS_DENIED as i32);
    }
    let mut exit_code: u32 = 0;
    // SAFETY: `handle` is a valid non-null process handle, and `exit_code`
    // points to valid writable memory.
    let ok = unsafe { GetExitCodeProcess(handle, &mut exit_code) };
    // SAFETY: `handle` was returned by `OpenProcess` and is closed once.
    unsafe {
        CloseHandle(handle);
    }
    ok != 0 && exit_code == STILL_ACTIVE as u32
}

#[cfg(unix)]
fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 sends nothing; it only tests whether the process exists.
    let rc = unsafe { libc::kill(pid, 0) };
    rc == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(any(windows, unix)))]
fn is_process_alive(pid: u32) -> bool {
    pid != 0
}

/// Runs `check` and returns the standard land-check failure error when it
/// exits non-zero.
fn execute_land_check_or_fail(
    check_ctx: &mut CheckCtx<'_, '_>,
    check: EffectiveLandCheck<'_>,
    changed: &[String],
) -> Result<(), PhaseError> {
    let execution = execute_land_check(
        check_ctx.ctx,
        check_ctx.land,
        check,
        changed,
        false,
        check_ctx.echo,
    )?;
    if !execution.outcome.success() {
        let hint = if execution.in_fixed_folder {
            format!(
                "{FIXED_FOLDER_HINT}; if the error is in your task's files, fix it, commit and run phase land again; otherwise report it with todo stuck"
            )
        } else {
            "if the error is in your task's files, fix it, commit and run phase land again; otherwise report it with todo stuck".to_owned()
        };
        return Err(PhaseError::command_failed(format!(
            "land check `{}` failed with exit {} after rebasing onto {}; nothing was merged",
            check.command, execution.outcome.exit_code, check_ctx.land.target
        ))
        .with_hint(hint)
        .with_fix(format!("phase land {}", check_ctx.land.record.task_id)));
    }
    Ok(())
}

fn branch_skip_reason(reason: &SkipReason) -> String {
    match reason {
        SkipReason::NoFiles => "no files changed on the branch".to_owned(),
        SkipReason::CleanIgnoreOnly(paths) => format!(
            "branch changed only clean_ignore paths ({})",
            format_path_sample(paths)
        ),
        SkipReason::OutsideRustPackages(paths) => format!(
            "branch changes lie outside every Cargo package and workspace file set ({})",
            format_path_sample(paths)
        ),
    }
}

fn target_skip_reason(subject: &str, reason: &SkipReason) -> String {
    match reason {
        SkipReason::NoFiles => format!("{subject} moved with no file changes"),
        SkipReason::CleanIgnoreOnly(paths) => format!(
            "{subject} moved only in clean_ignore paths ({})",
            format_path_sample(paths)
        ),
        SkipReason::OutsideRustPackages(paths) => format!(
            "{subject} moved only outside every Cargo package and workspace file set ({})",
            format_path_sample(paths)
        ),
    }
}

/// Formats up to three paths for one-line skip/repeat explanations.
fn format_path_sample(paths: &[String]) -> String {
    const LIMIT: usize = 3;
    if paths.len() <= LIMIT {
        paths.join(", ")
    } else {
        format!(
            "{}, and {} more",
            paths[..LIMIT].join(", "),
            paths.len() - LIMIT
        )
    }
}

/// Returns the files changed by the task branch against `land.target`:
/// committed changes since `merge-base(HEAD, target)` (`git diff --name-only <target>...HEAD`),
/// plus uncommitted and untracked paths when `include_dirty` is true (DEC-063).
fn land_check_changed_files(
    land: &LandContext,
    include_dirty: bool,
) -> Result<Vec<String>, PhaseError> {
    let base = land.worktree.merge_base("HEAD", &land.target)?;
    let committed = land.worktree.changed_paths(&base)?;
    if !include_dirty {
        return Ok(committed);
    }
    let mut paths: BTreeSet<String> = committed.into_iter().collect();
    paths.extend(land.worktree.dirty_paths()?);
    Ok(paths.into_iter().collect())
}

/// Returns `<main checkout>/target/phase-land-check` when the check should
/// share compiled Rust dependencies (T-304, T-517): only for the built-in Rust
/// check, when `CARGO_TARGET_DIR` is not set, and git ignores
/// `target/phase-land-check/` in the main checkout.
fn shared_rust_target_dir(land: &LandContext, source: LandCheckSource) -> Option<PathBuf> {
    if source != LandCheckSource::Preset(StackPreset::Rust) {
        return None;
    }
    if env::var_os(CARGO_TARGET_DIR_ENV).is_some_and(|value| !value.is_empty()) {
        return None;
    }
    if !git_ignores_shared_target(land.main.root()) {
        return None;
    }
    Some(shared_land_check_target_dir(land.main.root()))
}

/// True when `git check-ignore -q -- target/phase-land-check/` exits 0 in
/// `main_root`. Any git error answers false so the check runs as before.
fn git_ignores_shared_target(main_root: &Path) -> bool {
    git(
        main_root,
        [
            OsStr::new("check-ignore"),
            OsStr::new("-q"),
            OsStr::new("--"),
            OsStr::new(SHARED_LAND_CHECK_GITIGNORE_PATH),
        ],
    )
    .is_ok_and(|out| out.code == Some(0))
}

/// Writes one line about waiting on a repository-local line to stderr.
fn write_wait_line(wait: &LandWait) {
    let mut err = io::stderr().lock();
    let _ = writeln!(err, "{}", wait.line()).and_then(|()| err.flush());
}

/// Outcome of running a land check command and where it ran.
struct LandCheckExecution {
    outcome: runner::RunOutcome,
    /// True when the check ran in `<main checkout>/target/phase-land-check/tree`.
    in_fixed_folder: bool,
}

/// Deletes an old `<main_root>/target/phase-land-check` cache filled by an
/// earlier version from worktrees (T-459): when the folder exists and
/// `tree.index` does not, removes it first and reports that in one line.
fn clear_legacy_land_check_cache(
    main_root: &Path,
    cache_dir: &Path,
    echo: &mut dyn FnMut(&str),
) -> Result<(), PhaseError> {
    let cache_meta = match fs::symlink_metadata(cache_dir) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
    };
    if cache_dir.join(LAND_CHECK_TREE_INDEX_NAME).is_file() {
        return Ok(());
    }
    let target_dir = main_root.join("target");
    let target_meta = fs::symlink_metadata(&target_dir)?;
    if is_link_or_junction(&target_meta) || is_link_or_junction(&cache_meta) {
        return Err(PhaseError::command_failed(format!(
            "refusing to delete old land check cache {}: path or target is a link",
            cache_dir.display()
        )));
    }
    if cache_meta.is_dir() {
        remove_dir_no_follow(cache_dir)?;
    } else {
        fs::remove_file(cache_dir)?;
    }
    echo(
        "Deleted old land check cache in target/phase-land-check (switching to the fixed folder).",
    );
    Ok(())
}

/// Executes `check` at below-normal priority (unless `ctx.quiet`, for
/// in-process callers), passing `PHASE_TASK`, `PHASE_CHANGED_FILES`,
/// `PHASE_CHANGED_FILES_PATH` and (when truncated)
/// `PHASE_CHANGED_FILES_TRUNCATED` (DEC-063).
///
/// For the built-in Rust check (when `CARGO_TARGET_DIR` is unset and git
/// ignores `target/phase-land-check/` in the main checkout), sets
/// `CARGO_TARGET_DIR` to `<main checkout>/target/phase-land-check`, takes
/// [`LandCheckLine`] from before preparing the tree until the check has ended
/// (also under [`LandLine`]), checks out the tree to check into
/// `<main checkout>/target/phase-land-check/tree`, and runs the check there
/// (T-304, T-459, T-517). Every other check runs in `land.worktree` as before.
fn execute_land_check(
    ctx: &Ctx,
    land: &LandContext,
    check: EffectiveLandCheck<'_>,
    changed: &[String],
    include_uncommitted: bool,
    echo: &mut dyn FnMut(&str),
) -> Result<LandCheckExecution, PhaseError> {
    let shared_target_dir = shared_rust_target_dir(land, check.source);
    // Only one check may use `target/phase-land-check/tree` at a time, so take
    // `LandCheckLine` from before preparing the tree until the check has ended,
    // also when called under `LandLine`. This cannot block for ever: a check
    // before the lock gives its place in `LandCheckLine` back when
    // `execute_land_check` returns, before it waits for `LandLine`, and
    // `phase land --check` never takes `LandLine`.
    let _check_guard = if shared_target_dir.is_some() {
        Some(
            LandCheckLine::at(land.main.phase_dir())
                .acquire(&land.record.task_id, write_wait_line)?,
        )
    } else {
        None
    };

    let (run_dir, in_fixed_folder) = if let Some(dir) = &shared_target_dir {
        clear_legacy_land_check_cache(land.main.root(), dir, echo)?;
        let tree = land_tree::tree_of(land.worktree.root(), include_uncommitted)?;
        let folder = land_tree::prepare(land.main.root(), &tree)?;
        (folder, true)
    } else {
        (land.worktree.root().to_path_buf(), false)
    };

    if !ctx.quiet
        && let Some(warning) = queue::lower_priority()
    {
        echo(&format!("warning: {warning}"));
    }
    echo(&format!("Running land check (`{}`)...", check.command));
    let outcome = run_check_command(
        land,
        &run_dir,
        shared_target_dir.as_deref(),
        check.command,
        changed,
    )?;
    Ok(LandCheckExecution {
        outcome,
        in_fixed_folder,
    })
}

/// Runs `command` in `run_dir` with `PHASE_TASK`, `PHASE_CHANGED_FILES*`, and
/// optional `CARGO_TARGET_DIR`.
fn run_check_command(
    land: &LandContext,
    run_dir: &Path,
    shared_target_dir: Option<&Path>,
    command: &str,
    changed: &[String],
) -> Result<runner::RunOutcome, PhaseError> {
    let task = land.record.task_id.as_str();
    let safe_task = safe_task_name(task);
    let list_path = land
        .main
        .phase_dir()
        .join("run")
        .join(format!("land-changed-{safe_task}.txt"));
    let mut content = String::new();
    for path in changed {
        content.push_str(path);
        content.push('\n');
    }
    write_atomic_str(&list_path, &content)?;

    let (text, truncated) = changed_list_env(changed);
    let mut options = LAND_CHECK_VARS.iter().fold(
        RunOptions::new().cwd(run_dir).echo(Echo::Stderr),
        |options, var| options.unset(*var),
    );
    options = options
        .env("PHASE_TASK", task)
        .env("PHASE_CHANGED_FILES_PATH", list_path.as_os_str())
        .env("PHASE_CHANGED_FILES", text);
    if truncated {
        options = options.env("PHASE_CHANGED_FILES_TRUNCATED", "1");
    }
    if let Some(dir) = shared_target_dir {
        options = options.env(CARGO_TARGET_DIR_ENV, dir.as_os_str());
    }
    runner::run_shell(command, &options)
}

/// Runs `todo done --dry-run` for the task in its worktree, with the commit
/// `sha` and the arguments [`finish_task`] uses (T-138, DEC-037). todo checks the
/// task's files against that commit before it finishes the task, so a refusal
/// shows here, before the target branch moves or is pushed. The real `todo done`
/// after the push would refuse the same way, but only after the commit is on the
/// target.
fn check_todo_done(
    land: &LandContext,
    todo_program: &OsStr,
    note: &str,
    sha: &str,
) -> Result<(), PhaseError> {
    let task = land.record.task_id.as_str();
    let agent = land.record.agent_name.as_str();
    #[cfg(windows)]
    use std::os::windows::process::CommandExt;

    let mut command = Command::new(todo_program);
    command
        .args([
            "done",
            task,
            "--commit",
            sha,
            "--agent",
            agent,
            "--note",
            note,
            "--json",
            "--defer-verify",
            "--dry-run",
        ])
        .current_dir(land.worktree.root());
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    let output = command.output().map_err(|err| {
        PhaseError::command_failed(format!(
            "failed to run todo for the dry run of {task}: {err}"
        ))
    })?;

    let envelope: Option<Value> = serde_json::from_slice(&output.stdout).ok();
    let ok = envelope
        .as_ref()
        .and_then(|env| env["ok"].as_bool())
        .unwrap_or(true);
    if output.status.success() && ok {
        return Ok(());
    }
    let message = envelope
        .as_ref()
        .and_then(|env| env["error"]["message"].as_str())
        .map(str::trim)
        .filter(|message| !message.is_empty())
        .map_or_else(|| last_output_line(&output), str::to_owned);
    let code = envelope
        .as_ref()
        .and_then(|env| env["error"]["code"].as_str())
        .unwrap_or_default();
    let mut hint = "fix what todo reports (for example add the file to the task's files with todo set, if the orchestrator agrees), then run phase land again".to_owned();
    // A landed task that was reopened and that its worker does not hold (T-460).
    if matches!(code, "NOT_CLAIMED" | "NOT_OWNER" | "ALREADY_CLAIMED")
        && let Some(landed) = landing_not_left(land)?
    {
        hint.push_str(&format!(
            ". {task} has landed already: do not claim it again, the orchestrator runs todo done {task} --commit {} --defer-verify --agent {agent}, then phase land {task} lands the fix",
            landed.sha
        ));
    }
    Err(PhaseError::gate_refused(format!(
        "todo done --dry-run refused {task}: {message}; nothing was merged"
    ))
    .with_hint(hint)
    .with_fix(format!("phase land {task}")))
}

/// The last non-empty line of the standard error, else of the standard output,
/// else the exit status of a command that printed nothing.
fn last_output_line(output: &Output) -> String {
    let last_line = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .map(|line| line.trim().to_owned())
    };
    last_line(&output.stderr)
        .or_else(|| last_line(&output.stdout))
        .unwrap_or_else(|| format!("todo exited with status {}", output.status))
}

/// Fast-forwards the target branch in the main checkout to the task branch. A
/// busy main checkout is retried after a short wait, up to [`MAX_BUSY_RETRIES`]
/// times; the last outcome is returned.
fn fast_forward(land: &LandContext, echo: &mut dyn FnMut(&str)) -> Result<FfOutcome, PhaseError> {
    let mut retries = 0;
    loop {
        match land.main.ff_merge(&land.branch)? {
            FfOutcome::Busy(_) if retries < MAX_BUSY_RETRIES => {
                retries += 1;
                echo("The main checkout is busy; retrying the fast-forward...");
                thread::sleep(BUSY_WAIT);
            }
            outcome => return Ok(outcome),
        }
    }
}

/// What `phase land` did with the target branch on its upstream (DEC-037).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Push {
    /// The target was pushed to `remote`.
    Pushed { remote: String },
    /// The push failed. The local target is landed anyway; the text is the warning.
    Failed(String),
    /// The main checkout tracks no upstream of the target branch.
    NoUpstream,
}

impl Push {
    /// The part of the report that says where the target went, for example
    /// `pushed to origin/main`.
    fn describe(&self, target: &str) -> String {
        match self {
            Self::Pushed { remote } => format!("pushed to {remote}/{target}"),
            Self::Failed(warning) => format!("not pushed: {warning}"),
            Self::NoUpstream => "no upstream".to_owned(),
        }
    }
}

/// Pushes the target branch when the main checkout tracks it on its upstream
/// (DEC-037). A failed push is only a warning: the local target is already
/// fast-forwarded.
fn push_target(land: &LandContext) -> Push {
    let Some((remote, branch)) = land.main.upstream(&land.target) else {
        return Push::NoUpstream;
    };
    if branch != land.target {
        return Push::NoUpstream;
    }
    match land.main.push(&remote, &land.target) {
        Ok(()) => Push::Pushed { remote },
        Err(message) => Push::Failed(format!("push to {remote} failed: {message}")),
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

/// Runs `phase leave <id>` (DEC-037), looking for `orca` on the process `PATH`.
pub fn run_leave(args: &LeaveArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let search_path = env::var_os("PATH");
    run_leave_in(args, ctx, search_path.as_deref())
}

/// Runs `phase leave <id>` (DEC-037), looking for `orca` only in the directories
/// of `search_path` (a `PATH`-style list; `None` means Orca is not available).
///
/// It refuses unless the task has landed (a `land` record exists). A task whose
/// land record already has `left_at` is reported as already left, and nothing
/// else happens. The worktree is the folder recorded at dispatch, whether or not
/// that folder still exists or is still a git worktree (see [`leave_path`]). It
/// runs in any cycle phase and skips the dirty check: a landed worktree may only
/// hold build output. When Orca manages the worktree, it records `left_at` and a
/// `leave` journal entry first, prints the line before the removal, then runs
/// `orca worktree rm --delete-branch`. Orca stops this process after its checks,
/// so nothing may be left to do after the removal starts. Without Orca the git
/// removal runs (see [`leave_with_git`]).
pub fn run_leave_in(
    args: &LeaveArgs,
    ctx: &Ctx,
    search_path: Option<&OsStr>,
) -> Result<Report, PhaseError> {
    let cycle = read_cycle(&ctx.dir)?;
    let record = find_record(&args.task, &cycle)?;
    let task = record.task_id.clone();
    let land = cycle.state.land_for(&task).ok_or_else(|| {
        PhaseError::gate_refused(format!("{task} has not landed yet"))
            .with_fix(format!("phase land {task}"))
    })?;
    if land.left_at.is_some() {
        return Ok(already_left_report(&task));
    }
    let (record, branch) = with_branch(record, &cycle)?;
    let path = leave_path(&task, &record, &branch, &cycle)?;
    let site = LeaveSite {
        record,
        branch,
        path,
    };

    let main_root = cycle.main.root().to_path_buf();
    let orca = search_path
        .and_then(find_orca)
        .filter(|orca| orca_manages(orca, &site.path, &main_root));
    let Some(orca) = orca else {
        return leave_with_git(args, &cycle, &site);
    };

    let entry = JournalEntry::new(
        site.record.agent_name.clone(),
        "leave",
        json!({ "task": task, "method": RemovalMethod::Orca.as_str() }),
    );
    cycle.store.mutate_locked_with_journal(entry, |state| {
        let land = state.land_for_mut(&task).ok_or_else(|| {
            PhaseError::gate_refused(format!("{task} has not landed yet"))
                .with_fix(format!("phase land {task}"))
        })?;
        land.left_at = Some(Utc::now().to_rfc3339());
        Ok(())
    })?;
    echo_line(
        ctx,
        &format!("Leaving {task}: Orca removes the worktree and branch and ends this session."),
    );

    match remove(
        RemovalMethod::Orca,
        Some(orca.as_path()),
        &site.path,
        &site.branch,
        &main_root,
    ) {
        Ok(()) => {
            let data =
                json!({ "task": task, "method": RemovalMethod::Orca.as_str(), "removed": true });
            let human = format!("Removed the worktree and branch of {task} through Orca.");
            Ok(Report::new("leave", data, human))
        }
        Err(error) => Err(PhaseError::command_failed(error).with_fix("phase finish")),
    }
}

/// The report of a `phase leave` for a task that already left: nothing was done.
fn already_left_report(task: &str) -> Report {
    let data = json!({ "task": task, "already_left": true });
    Report::new("leave", data, format!("{task} already left."))
}

/// Removes the worktree and branch of a landed task with git, when Orca does not
/// manage it (DEC-037, T-121).
///
/// The removal runs with the main checkout as `git -C`. When git cannot remove
/// the folder, because a shell is still in it on Windows, the command either
/// retries in the foreground (`--wait`, see [`wait_for_git_removal`]) or starts a
/// detached `phase leave --wait` that does the same in the background. Both
/// record `left_at` once the removal succeeds, and the removal of a worktree that
/// is still in use is reported as scheduled, not as a failure.
fn leave_with_git(args: &LeaveArgs, cycle: &Cycle, site: &LeaveSite) -> Result<Report, PhaseError> {
    let task = site.record.task_id.clone();
    let main_root = cycle.main.root();
    match remove(
        RemovalMethod::Git,
        None,
        &site.path,
        &site.branch,
        main_root,
    ) {
        Ok(()) => {
            journal_leave(
                cycle,
                site,
                "leave",
                json!({ "task": task, "method": RemovalMethod::Git.as_str() }),
                true,
            )?;
            Ok(git_removed_report(
                &task,
                format!("Left {task}: worktree and branch removed."),
            ))
        }
        Err(error) if args.wait => wait_for_git_removal(cycle, site, error),
        Err(error) => {
            let exe = env::current_exe().map_err(|err| {
                PhaseError::command_failed(format!(
                    "the worktree of {task} is in use ({error}), and the phase binary cannot be found: {err}"
                ))
                .with_fix(format!("phase leave {task}"))
            })?;
            // Windows may refuse the breakaway from a job object; then start it without the flag.
            let started = spawn_detached_leave(&exe, main_root, &task, true)
                .or_else(|_| spawn_detached_leave(&exe, main_root, &task, false));
            let _child: Child = started.map_err(|spawn_error| {
                PhaseError::command_failed(format!(
                    "the worktree of {task} is in use ({error}), and the background phase leave could not start: {spawn_error}"
                ))
                .with_fix(format!("phase leave {task}"))
            })?;
            journal_leave(
                cycle,
                site,
                "leave",
                json!({ "task": task, "method": RemovalMethod::Git.as_str(), "scheduled": true }),
                false,
            )?;
            Ok(Report::new(
                "leave",
                json!({ "task": task, "method": RemovalMethod::Git.as_str(), "removed": false, "scheduled": true }),
                format!(
                    "Left {task}: the worktree is still in use; a background phase leave removes it when it is free (phase dispatch and phase finish also clean it up)."
                ),
            ))
        }
    }
}

/// Retries the git removal every [`LEAVE_RETRY_INTERVAL`] until it succeeds or
/// [`LEAVE_WAIT_LIMIT`] has passed (the detached `phase leave --wait`, DEC-037).
///
/// On success it records `left_at` and a `leave` journal entry with `waited`.
/// When it gives up, it journals `leave_failed` with the last error and returns
/// normally: the worktree is then left for `phase dispatch` or `phase finish`.
fn wait_for_git_removal(
    cycle: &Cycle,
    site: &LeaveSite,
    first_error: String,
) -> Result<Report, PhaseError> {
    let task = site.record.task_id.clone();
    let started = Instant::now();
    let mut last_error = first_error;
    while started.elapsed() < LEAVE_WAIT_LIMIT {
        thread::sleep(LEAVE_RETRY_INTERVAL);
        match remove(
            RemovalMethod::Git,
            None,
            &site.path,
            &site.branch,
            cycle.main.root(),
        ) {
            Ok(()) => {
                journal_leave(
                    cycle,
                    site,
                    "leave",
                    json!({ "task": task, "method": RemovalMethod::Git.as_str(), "waited": true }),
                    true,
                )?;
                return Ok(git_removed_report(
                    &task,
                    format!("Left {task}: worktree and branch removed after waiting."),
                ));
            }
            Err(error) => last_error = error,
        }
    }
    journal_leave(
        cycle,
        site,
        "leave_failed",
        json!({ "task": task, "error": last_error }),
        false,
    )?;
    Ok(Report::new(
        "leave",
        json!({ "task": task, "method": RemovalMethod::Git.as_str(), "removed": false }),
        format!(
            "Left {task}: the worktree is still in use after 30 minutes; phase dispatch and phase finish still remove it."
        ),
    ))
}

/// The report of a git removal that succeeded, with `human` as its text.
fn git_removed_report(task: &str, human: String) -> Report {
    let data = json!({ "task": task, "method": RemovalMethod::Git.as_str(), "removed": true });
    Report::new("leave", data, human)
}

/// Writes one journal entry of `action` under the worker's agent name (DEC-037).
/// When `left` is true, it also sets `left_at` on the task's land record.
fn journal_leave(
    cycle: &Cycle,
    site: &LeaveSite,
    action: &str,
    details: Value,
    left: bool,
) -> Result<(), PhaseError> {
    let task = site.record.task_id.as_str();
    let entry = JournalEntry::new(site.record.agent_name.clone(), action, details);
    cycle.store.mutate_locked_with_journal(entry, |state| {
        if left {
            let land = state.land_for_mut(task).ok_or_else(|| {
                PhaseError::gate_refused(format!("{task} has not landed yet"))
                    .with_fix(format!("phase land {task}"))
            })?;
            land.left_at = Some(Utc::now().to_rfc3339());
        }
        Ok(())
    })
}

/// Starts `<exe> leave <task> --wait --dir <main_root>` detached from this
/// process, with no stdio and `main_root` as its working directory, so the
/// folder of the worktree is not held by the child (DEC-037). `breakaway` adds
/// `CREATE_BREAKAWAY_FROM_JOB` on Windows. The child is not waited for.
fn spawn_detached_leave(
    exe: &Path,
    main_root: &Path,
    task: &str,
    breakaway: bool,
) -> io::Result<Child> {
    let mut command = Command::new(exe);
    command
        .arg("leave")
        .arg(task)
        .arg("--wait")
        .arg("--dir")
        .arg(main_root)
        .current_dir(main_root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    detach(&mut command, breakaway);
    command.spawn()
}

/// Gives the command the Windows flags that keep it running after this process
/// and its console end (DEC-037).
#[cfg(windows)]
fn detach(command: &mut Command, breakaway: bool) {
    use std::os::windows::process::CommandExt;

    let mut flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;
    if breakaway {
        flags |= CREATE_BREAKAWAY_FROM_JOB;
    }
    command.creation_flags(flags);
}

/// Nothing to set on this platform: the child is detached by its stdio being null.
#[cfg(not(windows))]
fn detach(_command: &mut Command, _breakaway: bool) {}

/// Finds the task worktree and the target branch for `task`, seen from `dir`
/// (a worktree or the main checkout). It changes nothing.
///
/// It refuses unless the cycle is in CODE, `task` was started by `phase dispatch`
/// in this cycle, its worktree still has the recorded branch checked out, and
/// that worktree has no uncommitted path.
pub fn resolve(task: &str, dir: &Path) -> Result<LandContext, PhaseError> {
    resolve_inner(task, dir, true)
}

/// Resolves `task` for `phase land` (`require_clean = true`) or
/// `phase land --check` (`require_clean = false`).
fn resolve_inner(task: &str, dir: &Path, require_clean: bool) -> Result<LandContext, PhaseError> {
    let cycle = read_cycle(dir)?;
    if cycle.state.phase != PhaseKind::Code {
        return Err(PhaseError::gate_refused(format!(
            "phase land runs in CODE; the cycle is in {}",
            cycle.state.phase
        ))
        .with_fix("phase status"));
    }
    let site = find_task(task, &cycle)?;

    if require_clean {
        let dirty = site.worktree.dirty_paths()?;
        if !dirty.is_empty() {
            return Err(PhaseError::gate_refused(format!(
                "commit your work first: {}",
                dirty.join(", ")
            ))
            .with_hint("commit the changes in the task worktree, then run phase land again"));
        }
    }

    let config = accepted::load_accepted(&cycle.main)?.ok_or_else(|| {
        PhaseError::gate_refused("no accepted phase.toml found for the current cycle")
            .with_hint("phase land needs the accepted target_branch")
            .with_fix("phase status")
    })?;
    let target = config.target_branch().trim().to_owned();

    let in_worktree = same_path(cycle.here.root(), site.worktree.root());

    Ok(LandContext {
        main: cycle.main,
        worktree: site.worktree,
        branch: site.branch,
        target,
        record: site.record,
        config,
        store: cycle.store,
        in_worktree,
    })
}

/// The cycle state read from the repository that holds `dir`, with its checkouts.
struct Cycle {
    /// The checkout the command runs in: the main checkout or a worktree.
    here: Repo,
    /// The main checkout, the first worktree git lists.
    main: Repo,
    /// The state store of the cycle, shared by every worktree of the repository.
    store: StateStore,
    /// The cycle state as it is on disk.
    state: CycleState,
}

/// Where one task's work is: its last dispatch record, the branch and the worktree.
struct TaskSite {
    /// The last dispatch record of the task in this cycle.
    record: DispatchRecord,
    /// The task branch, without `refs/heads/`.
    branch: String,
    /// The task worktree, which has `branch` checked out.
    worktree: Repo,
}

/// What `phase leave` removes for a landed task (T-130). The folder is a plain
/// path: it may be gone or no longer a git worktree, so nothing asks git about
/// it. Only the main checkout is read for git state.
#[derive(Debug)]
struct LeaveSite {
    /// The last dispatch record of the task in this cycle.
    record: DispatchRecord,
    /// The task branch, without `refs/heads/`.
    branch: String,
    /// The worktree folder: the recorded one, or the current linked worktree.
    path: PathBuf,
}

/// Reads the cycle state of the repository that holds `dir`. It does not check
/// the phase.
fn read_cycle(dir: &Path) -> Result<Cycle, PhaseError> {
    let here = Repo::discover(dir)?;
    let main_path = here
        .worktrees()?
        .first()
        .map_or_else(|| here.root().to_path_buf(), |main| main.path.clone());
    let main = Repo::discover(&main_path)?;
    let store = StateStore::from_repo(&main);
    let state = store.read_unlocked()?;
    Ok(Cycle {
        here,
        main,
        store,
        state,
    })
}

/// Finds the last dispatch record of `task` in the cycle and its worktree. It
/// does not check the phase or the dirty state.
fn find_task(task: &str, cycle: &Cycle) -> Result<TaskSite, PhaseError> {
    let (record, branch) = with_branch(find_record(task, cycle)?, cycle)?;
    let worktree = find_worktree(task, &record, &branch, &cycle.here, &cycle.main)?;
    Ok(TaskSite {
        record,
        branch,
        worktree,
    })
}

/// Finds the last dispatch record of `task` in the cycle. It looks at no folder
/// and no git state.
fn find_record(task: &str, cycle: &Cycle) -> Result<DispatchRecord, PhaseError> {
    cycle
        .state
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
        })
}

/// Returns `record` with the branch of its task. A record that names no branch
/// (T-306), such as one written by an older version, gets the branch and the
/// folder of the linked worktree at the recorded path, else of the one whose
/// folder or branch name matches the task. Several matches are refused.
fn with_branch(
    mut record: DispatchRecord,
    cycle: &Cycle,
) -> Result<(DispatchRecord, String), PhaseError> {
    if let Some(branch) = record.branch.clone() {
        return Ok((record, branch));
    }
    let task = record.task_id.clone();
    // git lists the main checkout first; it is never a task worktree.
    let linked: Vec<Worktree> = cycle
        .main
        .worktrees()?
        .into_iter()
        .skip(1)
        .filter(|worktree| !worktree.bare && !worktree.prunable)
        .collect();
    let recorded = record.worktree_path.as_deref().and_then(|path| {
        let path = normalize_path(Path::new(path));
        linked
            .iter()
            .find(|worktree| same_path(&worktree.path, &path))
    });
    let matches: Vec<&Worktree> = match recorded {
        Some(worktree) => vec![worktree],
        None => {
            let id_lower = task.to_ascii_lowercase();
            linked
                .iter()
                .filter(|worktree| is_worktree_of_task(worktree, &id_lower))
                .collect()
        }
    };
    if matches.len() > 1 {
        let names: Vec<String> = matches
            .iter()
            .map(|worktree| {
                let branch = worktree.branch.as_deref().unwrap_or("detached HEAD");
                format!("{} ({branch})", worktree.path.display())
            })
            .collect();
        return Err(PhaseError::gate_refused(format!(
            "the dispatch record of {task} names no branch, and more than one worktree matches the task: {}",
            names.join(", ")
        ))
        .with_hint("remove the worktree that does not hold the work, then run the command again")
        .with_fix("git worktree list"));
    }
    let found = matches
        .first()
        .and_then(|worktree| Some((worktree.path.clone(), worktree.branch.clone()?)));
    let Some((path, branch)) = found else {
        return Err(PhaseError::gate_refused(format!(
            "the dispatch record of {task} names no branch, and no worktree on a branch matches the task"
        ))
        .with_fix("phase status"));
    };
    record.worktree_path = Some(path.display().to_string());
    record.branch = Some(branch.clone());
    Ok((record, branch))
}

/// True when the folder name, or the last `/` segment of the branch name, is the
/// task ID or `<id>-<number>`, ignoring case: the rule by which `phase dispatch`
/// finds the worktree of a worker (`matches_task_worktree_name`).
pub(crate) fn is_worktree_of_task(worktree: &Worktree, id_lower: &str) -> bool {
    let matches_task = |name: &str| {
        let lower = name.to_ascii_lowercase();
        lower.strip_prefix(id_lower).is_some_and(|rest| {
            rest.is_empty()
                || rest.strip_prefix('-').is_some_and(|digits| {
                    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
                })
        })
    };
    let folder = worktree.path.file_name().and_then(|name| name.to_str());
    let branch = worktree
        .branch
        .as_deref()
        .and_then(|branch| branch.rsplit('/').next());
    folder.is_some_and(matches_task) || branch.is_some_and(matches_task)
}

/// The folder `phase leave` removes for a landed task (DEC-037, T-130).
///
/// It is the folder recorded at dispatch, whether or not that folder still
/// exists or is still a git worktree: git may have removed the files and the
/// registration and left the folder behind. Without a recorded folder it is the
/// checkout `phase leave` runs in, when that is a linked worktree on `branch`.
/// The main checkout is never a task folder.
fn leave_path(
    task: &str,
    record: &DispatchRecord,
    branch: &str,
    cycle: &Cycle,
) -> Result<PathBuf, PhaseError> {
    let not_found = || {
        PhaseError::gate_refused(format!("cannot find the worktree of {task}"))
            .with_hint("run phase leave from the task worktree, or from the main checkout when the worktree folder was recorded")
            .with_fix("phase status")
    };
    let path = match record.worktree_path.as_deref() {
        Some(recorded) => PathBuf::from(recorded),
        None => {
            let linked = cycle.here.root() != cycle.main.root();
            if linked && cycle.here.current_branch()?.as_deref() == Some(branch) {
                cycle.here.root().to_path_buf()
            } else {
                return Err(not_found());
            }
        }
    };
    if normalize_path(&path) == normalize_path(cycle.main.root()) {
        return Err(not_found());
    }
    Ok(path)
}

/// Returns the linked worktree of `task` that has `branch` checked out.
///
/// When run from a linked worktree (`here` is not the main checkout), it never
/// lands a different worktree: if the recorded `worktree_path` differs from
/// `here`, it refuses naming both folders. From the main checkout, the recorded
/// worktree folder wins when it still exists. Without a recorded folder, `here`
/// is used when it is a linked worktree on `branch`. The main checkout is never
/// a task worktree.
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

    let linked = !same_path(here.root(), main.root());
    if linked && let Some(recorded_path) = record.worktree_path.as_deref() {
        let recorded_norm = normalize_path(Path::new(recorded_path));
        if !same_path(&recorded_norm, here.root()) {
            return Err(PhaseError::gate_refused(format!(
                "phase land is running in {}, but the dispatch record of {task} points to another worktree of the task ({})",
                here.root().display(),
                recorded_norm.display(),
            ))
            .with_fix("phase status"));
        }
    }

    let recorded = record
        .worktree_path
        .as_deref()
        .map(Path::new)
        .filter(|path| path.is_dir())
        .and_then(|path| Repo::discover(path).ok());
    let worktree = match recorded {
        Some(repo) => repo,
        None => {
            if linked && here.current_branch()?.as_deref() == Some(branch) {
                here.clone()
            } else {
                return Err(not_found());
            }
        }
    };
    if same_path(worktree.root(), main.root()) {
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
