//! `phase finish` (DEC-077): the end-of-cycle cleanup after `DONE`.
//!
//! It removes the linked worktrees that `phase dispatch` started and whose
//! branch is fully merged into `target_branch`, together with that branch, then
//! measures the build cache fresh
//! ([`crate::build_cache::measure_build_cache`], `target/phase-land-check`
//! included). At or below `max_build_cache_gb` the cache and the land check
//! cache are kept. Above it, `<main checkout>/target/phase-land-check` is
//! removed first when it alone is larger than half of the limit; then the
//! effective clean command runs while the cache is still above the limit; then
//! the folder is removed when that was not enough. With `max_build_cache_gb` at
//! `0`, or without a preset build-cache folder, the folder is removed and the
//! clean command runs every time. Every new size is stored so `phase status`
//! does not warn with an old one.
//!
//! A worktree is only ever removed when all of these hold:
//!
//! - it is a linked worktree, never the main checkout, and not the checkout
//!   `phase finish` runs in;
//! - its path is recorded in a dispatch record of this repository (the state
//!   of the current cycle or a `dispatch` entry of the journal);
//! - it still has the recorded branch checked out, and that branch is an
//!   ancestor of `target_branch` (`git merge-base --is-ancestor`);
//! - `git status --porcelain` reports nothing, or only line-ending changes of
//!   tracked files with no untracked file: such a worktree is restored to HEAD
//!   first (DEC-035). Gitignored files do not count.
//!
//! Every other linked worktree is listed and left alone: worktrees phase did
//! not start as "not started by phase", recorded ones that fail a check as
//! "kept" with the reason. Removal never forces: Orca removes the worktrees it
//! manages (`orca worktree rm --delete-branch`), git removes the rest
//! (`git worktree remove` and `git branch -d`). One failure does not stop the
//! others. `--dry-run` lists the same entries, leaves out what it would remove
//! when measuring, reports what it would do with the land check cache and
//! whether it would clean, and changes and stores nothing.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::Serialize;

use crate::accepted;
use crate::build_cache::{
    BuildCacheStatus, format_bytes, format_gb, is_link_or_junction, measure_build_cache,
};
use crate::cli::FinishArgs;
use crate::cmd::land::shared_land_check_target_dir;
use crate::cmd::lifecycle::{ORCHESTRATOR_ACTOR, format_cycle_times};
use crate::cmd::status::{Bypass, bypass_lines, bypassed};
use crate::cmd::{Ctx, Report};
use crate::config::CompiledConfig;
use crate::error::PhaseError;
use crate::git::{Repo, Worktree, normalize_path};
use crate::integrity;
use crate::presets::StackPreset;
use crate::runner::{self, Echo, RunOptions};
use crate::state::{CycleState, DispatchRecord, JournalEntry, PhaseKind, StateStore};
use crate::timing::{self, CycleTimes};
use crate::worktree_ops::{find_orca, git, orca_manages, remove};

/// `RemovalMethod` lives in `worktree_ops`; this path stays for existing callers.
pub use crate::worktree_ops::RemovalMethod;

/// A recorded, merged and clean worktree that was (or, with `--dry-run`,
/// would be) removed with its branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemovedEntry {
    /// The task whose dispatch started the worktree.
    pub task_id: String,
    /// The worktree folder.
    pub path: String,
    /// The branch deleted with it.
    pub branch: String,
    /// Who removes it.
    pub method: RemovalMethod,
    /// Whether its only changes were line endings of tracked files, restored
    /// to HEAD before the removal (DEC-035). Never true with `--dry-run`.
    pub line_endings_restored: bool,
}

/// A removal candidate whose removal failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FailedEntry {
    /// The task whose dispatch started the worktree.
    pub task_id: String,
    /// The worktree folder.
    pub path: String,
    /// The recorded branch.
    pub branch: String,
    /// Who tried to remove it.
    pub method: RemovalMethod,
    /// What went wrong.
    pub error: String,
}

/// A worktree started by `phase dispatch` that is left in place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KeptEntry {
    /// The task whose dispatch started the worktree.
    pub task_id: String,
    /// The worktree folder.
    pub path: String,
    /// The branch checked out in it, if any.
    pub branch: Option<String>,
    /// Why it is kept.
    pub reason: String,
}

/// A linked worktree no dispatch record names; phase never touches it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotPhaseEntry {
    /// The worktree folder.
    pub path: String,
    /// The branch checked out in it, if any.
    pub branch: Option<String>,
}

/// Why `phase finish` decided to run or skip the clean command (DEC-077).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanReason {
    /// The build cache is above `max_build_cache_gb`: run the clean command.
    OverLimit,
    /// The build cache is at or below `max_build_cache_gb`: keep the cache.
    UnderLimit,
    /// `max_build_cache_gb` is `0` (no limit set): clean every time.
    NoLimit,
    /// No configured preset defines a build-cache folder: clean every time.
    NoCacheFolder,
}

/// What happened with the clean command (DEC-077).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CleanData {
    /// The effective clean command; `None` when none is configured.
    pub command: Option<String>,
    /// Whether the command ran.
    pub ran: bool,
    /// Why the clean command ran (or would run) or was skipped. Omitted when
    /// no clean command is configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<CleanReason>,
    /// Freshly measured build-cache size in bytes before cleaning (after
    /// removing worktrees, and `target/phase-land-check` when removed first). Omitted when the
    /// cache was not measured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_bytes: Option<u64>,
    /// Configured `max_build_cache_gb` when the limit check applied. Omitted
    /// when no clean command is configured, `max_build_cache_gb` is `0`, or no
    /// preset defines a build-cache folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit_gb: Option<f64>,
    /// Last measured build-cache size in bytes after the clean command ran (and
    /// after the land check cache was removed when that was not enough).
    /// Omitted when the command did not run or the cache was not measured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_bytes_after: Option<u64>,
    /// Its exit code, when it ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// How long it ran, when it ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Why it could not be started, when it could not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Whether the clean command failed: it ran and exited non-zero, or it
    /// could not be started. Set after the command runs; never an exit code.
    pub failed: bool,
}

impl CleanData {
    fn failed(&self) -> bool {
        self.error.is_some() || self.exit_code.is_some_and(|code| code != 0)
    }
}

/// Why `phase finish` kept or removed the land check cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LandCheckReason {
    /// The build cache is at or below `max_build_cache_gb`.
    UnderLimit,
    /// The build cache is above `max_build_cache_gb`.
    OverLimit,
    /// No limit applies (`0`, or no preset build-cache folder): always removed.
    NoLimit,
}

/// What happened with `<main checkout>/target/phase-land-check`, the shared
/// target folder and fixed checkout tree of the built-in Rust land check
/// (T-304, T-459).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LandCheckCacheData {
    /// Full path of `<main checkout>/target/phase-land-check`.
    pub path: String,
    /// True when the folder was deleted (never true with `--dry-run`).
    pub removed: bool,
    /// True when the folder stays (with `--dry-run`: would surely stay) because
    /// the build cache is within its limit.
    pub kept: bool,
    /// Why it was kept or removed. Omitted when the folder was left alone
    /// without a decision (a link, or not a directory).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<LandCheckReason>,
    /// The report line, when it is not the plain removal line.
    #[serde(skip)]
    pub line: Option<String>,
    /// Why the folder was left alone without trying to delete it (for example
    /// because it or `target` is a link).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    /// Why deleting the folder failed, when it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// What `phase finish` prints and journals.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FinishData {
    /// True for `--dry-run`: nothing was changed.
    pub dry_run: bool,
    /// The branch the worktree branches must be merged into.
    pub target_branch: String,
    /// Worktrees removed with their branch (with `--dry-run`: would be removed).
    pub removed: Vec<RemovedEntry>,
    /// Removal candidates whose removal failed.
    pub failed: Vec<FailedEntry>,
    /// Worktrees started by phase that are kept, with the reason.
    pub kept: Vec<KeptEntry>,
    /// Linked worktrees not started by phase dispatch; left alone.
    pub not_phase: Vec<NotPhaseEntry>,
    /// What happened with `<main checkout>/target/phase-land-check`, when
    /// present (or when `target` is a link). `None` when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub land_check_cache: Option<LandCheckCacheData>,
    /// The clean command and its outcome.
    pub clean: CleanData,
    /// The finished cycle's time per phase, when the journal can be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cycle_time: Option<CycleTimes>,
    /// The rules of the cycle that were loosened, oldest first.
    pub bypassed: Vec<Bypass>,
}

/// Runs `phase finish`, looking for `orca` on the process `PATH`.
pub fn run(args: &FinishArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let search_path = env::var_os("PATH");
    run_in(args, ctx, search_path.as_deref())
}

/// Runs `phase finish`, looking for `orca` only in the directories of
/// `search_path` (a `PATH`-style list; `None` means Orca is not available).
pub fn run_in(
    args: &FinishArgs,
    ctx: &Ctx,
    search_path: Option<&OsStr>,
) -> Result<Report, PhaseError> {
    let repo = Repo::discover(&ctx.dir)?;
    let store = StateStore::from_repo(&repo);
    let state = store.read_unlocked()?;
    if state.phase != PhaseKind::Done {
        return Err(PhaseError::gate_refused(format!(
            "cannot run `phase finish` in phase {}; expected DONE",
            state.phase
        ))
        .with_hint("phase finish cleans up after a finished cycle; reach DONE first")
        .with_fix("phase status"));
    }
    integrity::verify(&store)?;
    let config = accepted::load_accepted(&repo)?.ok_or_else(|| {
        PhaseError::gate_refused("no accepted phase.toml found for the current cycle")
            .with_hint("phase finish needs the accepted target_branch and clean command")
            .with_fix("phase status")
    })?;
    let target = config.target_branch().trim().to_owned();
    let orca = search_path.and_then(find_orca);

    let worktrees = repo.worktrees()?;
    let main_root = worktrees
        .first()
        .map_or_else(|| repo.root().to_path_buf(), |main| main.path.clone());
    let recorded = recorded_worktrees(&store, &state);
    let entries = store.read_journal().ok();
    let cycle_time = entries
        .as_deref()
        .and_then(|entries| timing::cycle_times(entries, Utc::now()).pop());

    let mut data = FinishData {
        dry_run: args.dry_run,
        target_branch: target.clone(),
        removed: Vec::new(),
        failed: Vec::new(),
        kept: Vec::new(),
        not_phase: Vec::new(),
        land_check_cache: None,
        clean: CleanData {
            command: config.effective_clean_cmd_in(&main_root),
            ran: false,
            reason: None,
            cache_bytes: None,
            limit_gb: None,
            cache_bytes_after: None,
            exit_code: None,
            duration_ms: None,
            error: None,
            failed: false,
        },
        cycle_time,
        bypassed: entries.as_deref().map_or_else(Vec::new, bypassed),
    };
    let mut dry_run_left_out: Vec<PathBuf> = Vec::new();

    // `git worktree list` prints the main checkout first; it is never touched.
    for worktree in worktrees.iter().skip(1) {
        if worktree.bare || same_path(&worktree.path, &main_root) {
            continue;
        }
        let Some(record) = recorded
            .iter()
            .rev()
            .find(|record| same_path(&record.path, &worktree.path))
        else {
            data.not_phase.push(NotPhaseEntry {
                path: display(&worktree.path),
                branch: worktree.branch.clone(),
            });
            continue;
        };
        let check = check_candidate(worktree, record, &repo, &main_root, &target);
        match check {
            Err(reason) => data.kept.push(KeptEntry {
                task_id: record.task_id.clone(),
                path: display(&worktree.path),
                branch: worktree.branch.clone(),
                reason,
            }),
            Ok(Candidate {
                branch,
                line_endings_only,
            }) => {
                let method = if orca
                    .as_deref()
                    .is_some_and(|orca| orca_manages(orca, &worktree.path, &main_root))
                {
                    RemovalMethod::Orca
                } else {
                    RemovalMethod::Git
                };
                let line_endings_restored = line_endings_only && !args.dry_run;
                let removal = if args.dry_run {
                    Ok(())
                } else {
                    // The removal stays unforced: the restore leaves nothing to discard.
                    let restored = if line_endings_only {
                        restore_line_endings(&worktree.path)
                    } else {
                        Ok(())
                    };
                    restored.and_then(|()| {
                        remove(method, orca.as_deref(), &worktree.path, &branch, &main_root)
                    })
                };
                match removal {
                    Ok(()) => {
                        if args.dry_run {
                            dry_run_left_out.push(worktree.path.clone());
                        }
                        data.removed.push(RemovedEntry {
                            task_id: record.task_id.clone(),
                            path: display(&worktree.path),
                            branch,
                            method,
                            line_endings_restored,
                        });
                    }
                    Err(error) => data.failed.push(FailedEntry {
                        task_id: record.task_id.clone(),
                        path: display(&worktree.path),
                        branch,
                        method,
                        error,
                    }),
                }
            }
        }
    }

    let still_over_after_clean = clean_caches(
        &repo,
        &config,
        &main_root,
        ctx.echo(),
        dry_run_left_out,
        &mut data,
    );

    if !args.dry_run {
        let details = serde_json::to_value(&data).map_err(|error| {
            PhaseError::command_failed(format!("failed to serialize the finish report: {error}"))
        })?;
        let entry = JournalEntry::new(ORCHESTRATOR_ACTOR, "finish", details);
        store.mutate_locked_with_journal(entry, |_| Ok(()))?;
    }

    let has_rust_preset = config
        .raw
        .presets
        .iter()
        .any(|name| StackPreset::from_name(name) == Some(StackPreset::Rust));
    let mut human = render(&data, still_over_after_clean, has_rust_preset);
    for line in bypass_lines(&data.bypassed) {
        human.push('\n');
        human.push_str(&line);
    }
    let cache_failed = data
        .land_check_cache
        .as_ref()
        .is_some_and(|cache| cache.error.is_some());
    // A failed clean is only a warning: every removal succeeded, so the
    // cycle's cleanup is done, and the failure is reported in `clean.failed`.
    if !data.failed.is_empty() {
        let what = if data.clean.failed {
            "some worktrees could not be removed and the clean command failed"
        } else if cache_failed {
            "some worktrees could not be removed and target/phase-land-check could not be removed"
        } else {
            "some worktrees could not be removed"
        };
        return Err(PhaseError::command_failed(format!("{what}:\n{human}"))
            .with_hint("fix the errors listed above, then run phase finish again; it never forces a removal")
            .with_fix("phase finish --dry-run"));
    }
    if data.clean.failed {
        human.push_str("\nWarning: the clean command failed; every worktree removal succeeded.");
    }
    if cache_failed {
        human.push_str("\nWarning: target/phase-land-check could not be removed.");
    }

    let value = serde_json::to_value(&data).map_err(|error| {
        PhaseError::command_failed(format!("failed to serialize the finish report: {error}"))
    })?;
    Ok(Report::new("finish", value, human).with_next(vec!["phase start".to_owned()]))
}

/// True when `a` and `b` name the same folder: compared after
/// normalization, ignoring case and slash direction on Windows.
pub fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        let key = |path: &Path| {
            path.to_string_lossy()
                .replace('/', "\\")
                .trim_end_matches('\\')
                .to_lowercase()
        };
        key(a) == key(b)
    } else {
        a == b
    }
}

/// A worktree path recorded by `phase dispatch`.
#[derive(Debug, Clone)]
struct Recorded {
    task_id: String,
    path: PathBuf,
    branch: Option<String>,
}

/// Every worktree recorded in a dispatch record of this repository: the
/// `dispatch` entries of the journal (earlier cycles included) followed by
/// the dispatches of the current state, so later records come last.
fn recorded_worktrees(store: &StateStore, state: &CycleState) -> Vec<Recorded> {
    let from_journal = store
        .read_journal()
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| entry.action == "dispatch")
        .filter_map(|entry| {
            entry
                .details
                .get("record")
                .cloned()
                .and_then(|record| serde_json::from_value::<DispatchRecord>(record).ok())
        });
    from_journal
        .chain(state.dispatches.iter().cloned())
        .filter_map(|record| {
            let path = record.worktree_path.as_deref()?.trim();
            if path.is_empty() {
                return None;
            }
            Some(Recorded {
                task_id: record.task_id,
                path: normalize_path(Path::new(path)),
                branch: record
                    .branch
                    .map(|branch| branch.trim().to_owned())
                    .filter(|branch| !branch.is_empty()),
            })
        })
        .collect()
}

/// A worktree that may be removed: its recorded branch, and whether its only
/// uncommitted changes are line endings of tracked files.
struct Candidate {
    branch: String,
    line_endings_only: bool,
}

/// Checks a recorded worktree; `Ok` when it may be removed, else the reason
/// it is kept.
fn check_candidate(
    worktree: &Worktree,
    record: &Recorded,
    repo: &Repo,
    main_root: &Path,
    target: &str,
) -> Result<Candidate, String> {
    if same_path(&worktree.path, repo.root()) {
        return Err("phase finish runs inside this worktree".to_owned());
    }
    if worktree.prunable || !worktree.path.is_dir() {
        return Err(
            "the worktree folder is missing; `git worktree prune` removes the entry".to_owned(),
        );
    }
    let Some(branch) = record.branch.clone() else {
        return Err("the dispatch record names no branch".to_owned());
    };
    if branch.starts_with('-') {
        return Err(format!(
            "the recorded branch `{branch}` is not a valid branch name"
        ));
    }
    match worktree.branch.as_deref() {
        Some(current) if current == branch => {}
        Some(current) => {
            return Err(format!(
                "it has branch {current} checked out, not the recorded branch {branch}"
            ));
        }
        None => {
            return Err(format!(
                "its HEAD is detached, not on the recorded branch {branch}"
            ));
        }
    }
    if branch == target {
        return Err(format!("it has the target branch {target} checked out"));
    }
    let heads = format!("refs/heads/{branch}");
    let merged = git(
        main_root,
        [
            OsStr::new("merge-base"),
            OsStr::new("--is-ancestor"),
            OsStr::new(&heads),
            OsStr::new(target),
        ],
    )
    .map_err(|error| format!("cannot check whether {branch} is merged: {error}"))?;
    match merged.code {
        Some(0) => {}
        Some(1) => return Err(format!("branch {branch} is not merged into {target}")),
        _ => {
            return Err(format!(
                "cannot check whether {branch} is merged into {target}: {}",
                merged.message()
            ));
        }
    }
    let status = git(
        &worktree.path,
        [
            OsStr::new("status"),
            OsStr::new("--porcelain"),
            OsStr::new("--untracked-files=normal"),
        ],
    )
    .map_err(|error| format!("cannot read git status: {error}"))?;
    if status.code != Some(0) {
        return Err(format!("cannot read git status: {}", status.message()));
    }
    let changed = !status.stdout.trim().is_empty();
    // An untracked file is never a line-ending change: it keeps the worktree.
    let untracked = status.stdout.lines().any(|line| line.starts_with("??"));
    if changed && (untracked || !only_line_endings_changed(&worktree.path)) {
        return Err(uncommitted_reason(&status.stdout));
    }
    Ok(Candidate {
        branch,
        line_endings_only: changed,
    })
}

/// The reason a worktree with uncommitted changes is kept: the first five
/// changed paths of `git status --porcelain` output, then how many more there
/// are. `porcelain` must be the untrimmed output, since a status column can
/// start with a space.
fn uncommitted_reason(porcelain: &str) -> String {
    const SHOWN: usize = 5;
    // Each line is a 3-character status prefix, then the path.
    let paths: Vec<&str> = porcelain.lines().filter_map(|line| line.get(3..)).collect();
    let shown = paths
        .iter()
        .take(SHOWN)
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    match paths.len().saturating_sub(SHOWN) {
        0 => format!("it has uncommitted changes: {shown}"),
        more => format!("it has uncommitted changes: {shown} ... ({more} more)"),
    }
}

/// True when `git diff` and `git diff --cached`, both ignoring carriage
/// returns at line ends, report no change: the only changes are line endings.
fn only_line_endings_changed(path: &Path) -> bool {
    let unstaged = git(
        path,
        [
            OsStr::new("diff"),
            OsStr::new("--quiet"),
            OsStr::new("--ignore-cr-at-eol"),
        ],
    );
    let staged = git(
        path,
        [
            OsStr::new("diff"),
            OsStr::new("--cached"),
            OsStr::new("--quiet"),
            OsStr::new("--ignore-cr-at-eol"),
        ],
    );
    unstaged.is_ok_and(|output| output.code == Some(0))
        && staged.is_ok_and(|output| output.code == Some(0))
}

/// Restores every tracked file of a worktree to HEAD, index and folder alike,
/// so that the removal that follows discards nothing (DEC-035).
fn restore_line_endings(path: &Path) -> Result<(), String> {
    let output = git(
        path,
        [
            OsStr::new("restore"),
            OsStr::new("--source=HEAD"),
            OsStr::new("--staged"),
            OsStr::new("--worktree"),
            OsStr::new("--"),
            OsStr::new("."),
        ],
    )
    .map_err(|error| format!("cannot restore the line endings: {error}"))?;
    if output.code == Some(0) {
        Ok(())
    } else {
        Err(format!(
            "cannot restore the line endings: {}",
            output.message()
        ))
    }
}

/// Decides about the land check cache and the clean command: both are driven by
/// one measurement of the whole build cache. Returns true when the cache is
/// still above the limit after the clean command ran.
fn clean_caches(
    repo: &Repo,
    config: &CompiledConfig,
    main_root: &Path,
    echo: Echo,
    mut left_out: Vec<PathBuf>,
    data: &mut FinishData,
) -> bool {
    let dry_run = data.dry_run;
    let mut cache = inspect_land_check_cache(main_root);
    let command = data.clean.command.clone();
    let limit_gb = config.max_build_cache_gb();
    let has_cache_dirs = !config.build_cache_dirs().is_empty();

    if limit_gb <= 0.0 || !has_cache_dirs {
        if let Some(cache) = cache.as_mut().filter(|cache| removable(cache)) {
            cache.reason = Some(LandCheckReason::NoLimit);
            if !dry_run {
                remove_land_check_cache(cache, main_root);
            }
        }
        data.land_check_cache = cache;
        if let Some(command) = command {
            data.clean.reason = Some(if limit_gb <= 0.0 {
                CleanReason::NoLimit
            } else {
                CleanReason::NoCacheFolder
            });
            if !dry_run {
                run_clean(&command, main_root, echo, &mut data.clean);
                data.clean.failed = data.clean.failed();
            }
        }
        return false;
    }

    let cache_dir = shared_land_check_target_dir(main_root);
    if dry_run && left_out.is_empty() {
        // `measure_build_cache` stores to `build-cache.json` whenever
        // `left_out` is empty; pass a non-existent path inside the phase
        // directory so `--dry-run` stores nothing (DEC-077).
        left_out.push(repo.phase_dir().join("dry-run"));
    }
    // Outside a dry run `left_out` is empty, so each measurement is stored.
    let measure =
        |left_out: &[PathBuf]| -> BuildCacheStatus { measure_build_cache(repo, config, left_out) };
    let mut status = measure(&left_out);
    let first_over = status.over;
    let mut removed_first = false;
    if first_over && let Some(cache) = cache.as_mut().filter(|cache| removable(cache)) {
        let mut without = left_out.clone();
        without.push(cache_dir.clone());
        let rest = measure(&without);
        let folder = status.bytes.saturating_sub(rest.bytes);
        // Larger than half of the limit (the limit is in SI gigabytes).
        if folder as f64 > limit_gb * 500_000_000.0 {
            removed_first = true;
            if dry_run {
                status = rest;
            } else {
                remove_land_check_cache(cache, main_root);
                status = measure(&left_out);
            }
        }
    }

    if let Some(command) = command.as_deref() {
        data.clean.reason = Some(if status.over {
            CleanReason::OverLimit
        } else {
            CleanReason::UnderLimit
        });
        data.clean.cache_bytes = Some(status.bytes);
        data.clean.limit_gb = Some(status.limit_gb);
        if !dry_run && status.over {
            run_clean(command, main_root, echo, &mut data.clean);
            data.clean.failed = data.clean.failed();
            status = measure(&left_out);
        }
    }

    if !dry_run
        && status.over
        && let Some(cache) = cache
            .as_mut()
            .filter(|cache| removable(cache) && !cache.removed)
    {
        remove_land_check_cache(cache, main_root);
        status = measure(&left_out);
    }

    if let Some(cache) = cache.as_mut().filter(|cache| removable(cache)) {
        cache.reason = Some(if first_over {
            LandCheckReason::OverLimit
        } else {
            LandCheckReason::UnderLimit
        });
        let size = format!(
            "{} of {} GB",
            format_bytes(status.bytes),
            format_gb(limit_gb)
        );
        if dry_run {
            if removed_first {
                cache.line = Some(format!(
                    "Land check cache: would be removed first: {}.",
                    cache.path
                ));
            } else if !status.over {
                cache.kept = true;
                cache.line = Some(format!("Land check cache: would be kept ({size})."));
            } else if command.is_some() {
                cache.line = Some(format!(
                    "Land check cache: would be removed if the clean command is not enough: {}.",
                    cache.path
                ));
            }
        } else if !cache.removed {
            cache.kept = true;
            cache.line = Some(format!("Land check cache: kept ({size})."));
        }
    }
    data.land_check_cache = cache;

    let mut still_over = false;
    if data.clean.ran {
        data.clean.cache_bytes_after = Some(status.bytes);
        still_over = status.over;
    }
    still_over
}

/// Looks at `<main_root>/target/phase-land-check` (with its `tree/` checkout
/// and `tree.index`) without following any symlinks or Windows junctions
/// (T-304, T-459). Returns `None` when the folder does not exist, and `skipped`
/// or `error` when it must not be touched.
fn inspect_land_check_cache(main_root: &Path) -> Option<LandCheckCacheData> {
    let target_dir = main_root.join("target");
    let cache_dir = shared_land_check_target_dir(main_root);
    let found = |skipped: Option<&str>, error: Option<String>| {
        Some(LandCheckCacheData {
            path: display(&cache_dir),
            removed: false,
            kept: false,
            reason: None,
            line: None,
            skipped: skipped.map(str::to_owned),
            error,
        })
    };
    let target_meta = match fs::symlink_metadata(&target_dir) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(err) => {
            let error = format!("cannot inspect {}: {err}", target_dir.display());
            return found(None, Some(error));
        }
    };
    if is_link_or_junction(&target_meta) {
        return found(Some("target is a link; not followed"), None);
    }
    if !target_meta.is_dir() {
        return None;
    }

    let cache_meta = match fs::symlink_metadata(&cache_dir) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(err) => {
            let error = format!("cannot inspect {}: {err}", cache_dir.display());
            return found(None, Some(error));
        }
    };
    if is_link_or_junction(&cache_meta) {
        return found(Some("path is a link; not followed"), None);
    }
    if !cache_meta.is_dir() {
        return found(Some("path is not a directory"), None);
    }
    found(None, None)
}

/// True when the folder may be deleted: a real folder with no earlier failure.
fn removable(cache: &LandCheckCacheData) -> bool {
    cache.skipped.is_none() && cache.error.is_none()
}

/// Deletes the land check cache. `cargo clean --profile dev` keeps it, so
/// `phase finish` deletes it itself.
fn remove_land_check_cache(cache: &mut LandCheckCacheData, main_root: &Path) {
    match remove_dir_no_follow(&shared_land_check_target_dir(main_root)) {
        Ok(()) => cache.removed = true,
        Err(err) => cache.error = Some(err.to_string()),
    }
}

/// Removes the directory `root` and everything inside it iteratively without
/// following symlinks or Windows junctions. Links inside `root` are unlinked
/// themselves without touching their targets.
pub(crate) fn remove_dir_no_follow(root: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(root)?;
    if is_link_or_junction(&meta) || !meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to delete a link or non-directory",
        ));
    }
    let mut dirs = vec![(root.to_path_buf(), false)];
    while let Some((dir, visited)) = dirs.pop() {
        if visited {
            fs::remove_dir(&dir)?;
            continue;
        }
        dirs.push((dir.clone(), true));
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            if is_link_or_junction(&meta) {
                remove_link(&path, &meta)?;
            } else if meta.is_dir() {
                dirs.push((path, false));
            } else {
                fs::remove_file(&path)?;
            }
        }
    }
    Ok(())
}

/// Removes a symlink or Windows junction itself without touching its target.
#[cfg(windows)]
fn remove_link(path: &Path, meta: &fs::Metadata) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0010;
    if meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0 {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

/// Removes a symlink itself without touching its target.
#[cfg(not(windows))]
fn remove_link(path: &Path, _meta: &fs::Metadata) -> io::Result<()> {
    fs::remove_file(path)
}

/// Runs the effective clean command in the main checkout and records the outcome.
fn run_clean(command: &str, main_root: &Path, echo: Echo, clean: &mut CleanData) {
    match runner::run_shell(command, &RunOptions::new().cwd(main_root).echo(echo)) {
        Ok(outcome) => {
            clean.ran = true;
            clean.exit_code = Some(outcome.exit_code);
            clean.duration_ms = Some(outcome.duration_ms);
        }
        Err(error) => clean.error = Some(error.to_string()),
    }
}

fn display(path: &Path) -> String {
    path.display().to_string()
}

fn describe(path: &str, branch: Option<&str>) -> String {
    match branch {
        Some(branch) => format!("{path} ({branch})"),
        None => format!("{path} (detached)"),
    }
}

fn render(data: &FinishData, still_over_after_clean: bool, has_rust_preset: bool) -> String {
    let mut lines: Vec<String> = Vec::new();
    if data.dry_run {
        lines.push("Dry run: nothing was changed.".to_owned());
    }
    let removed_title = if data.dry_run {
        "Would remove"
    } else {
        "Removed"
    };
    if data.removed.is_empty() {
        lines.push(format!(
            "{removed_title}: none (no merged, clean worktree started by phase dispatch)."
        ));
    } else {
        lines.push(format!("{removed_title} ({}):", data.removed.len()));
        for entry in &data.removed {
            let note = if entry.line_endings_restored {
                " (only line-ending changes; restored before removal)"
            } else {
                ""
            };
            lines.push(format!(
                "  - {} [{}] via {}{note}",
                describe(&entry.path, Some(&entry.branch)),
                entry.task_id,
                entry.method.as_str()
            ));
        }
    }
    if !data.failed.is_empty() {
        lines.push(format!("Failed ({}):", data.failed.len()));
        for entry in &data.failed {
            lines.push(format!(
                "  - {} [{}] via {}: {}",
                describe(&entry.path, Some(&entry.branch)),
                entry.task_id,
                entry.method.as_str(),
                entry.error
            ));
        }
    }
    if !data.kept.is_empty() {
        lines.push(format!("Kept ({}):", data.kept.len()));
        for entry in &data.kept {
            lines.push(format!(
                "  - {} [{}]: {}",
                describe(&entry.path, entry.branch.as_deref()),
                entry.task_id,
                entry.reason
            ));
        }
    }
    if !data.not_phase.is_empty() {
        lines.push(format!(
            "Not started by phase dispatch, left alone ({}):",
            data.not_phase.len()
        ));
        for entry in &data.not_phase {
            lines.push(format!(
                "  - {}",
                describe(&entry.path, entry.branch.as_deref())
            ));
        }
    }
    if let Some(cache) = &data.land_check_cache {
        lines.push(render_land_check_cache(cache, data.dry_run));
    }
    lines.push(render_clean(
        &data.clean,
        data.dry_run,
        still_over_after_clean,
        has_rust_preset,
    ));
    if let Some(times) = &data.cycle_time {
        lines.push(format!("Cycle time: {}", format_cycle_times(times)));
    }
    lines.join("\n")
}

fn render_land_check_cache(cache: &LandCheckCacheData, dry_run: bool) -> String {
    if let Some(reason) = &cache.skipped {
        return format!("Land check cache: skipped {} ({reason}).", cache.path);
    }
    if let Some(error) = &cache.error {
        return format!("Land check cache: could not remove {}: {error}", cache.path);
    }
    if let Some(line) = &cache.line {
        return line.clone();
    }
    if dry_run {
        format!("Land check cache: would remove {}.", cache.path)
    } else if cache.removed {
        format!("Land check cache: removed {}.", cache.path)
    } else {
        format!("Land check cache: {} was not removed.", cache.path)
    }
}

fn render_clean(
    clean: &CleanData,
    dry_run: bool,
    still_over: bool,
    has_rust_preset: bool,
) -> String {
    let Some(command) = &clean.command else {
        return "Clean: no clean command found (clean_cmd is not set and no preset default applies here, for example no Cargo.toml was found); set clean_cmd in phase.toml.".to_owned();
    };
    let size_limit = || match (clean.cache_bytes, clean.limit_gb) {
        (Some(bytes), Some(limit)) => Some((format_bytes(bytes), format_gb(limit))),
        _ => None,
    };

    if dry_run {
        return match clean.reason {
            Some(CleanReason::UnderLimit) => match size_limit() {
                Some((size, limit)) => format!(
                    "Build cache would be kept: {size} (limit {limit} GB); `{command}` would not run."
                ),
                None => format!("Build cache would be kept; `{command}` would not run."),
            },
            Some(CleanReason::OverLimit) => match size_limit() {
                Some((size, limit)) => format!(
                    "Clean: would run `{command}` (build cache {size} exceeds limit {limit} GB)."
                ),
                None => format!("Clean: would run `{command}` (build cache is over the limit)."),
            },
            Some(CleanReason::NoLimit) => {
                format!("Clean: would run `{command}` (max_build_cache_gb is 0; no limit set).")
            }
            Some(CleanReason::NoCacheFolder) => {
                format!("Clean: would run `{command}` (no preset build-cache folder).")
            }
            None => format!("Clean: would run `{command}`."),
        };
    }

    if clean.reason == Some(CleanReason::UnderLimit) {
        return match size_limit() {
            Some((size, limit)) => format!("Build cache kept: {size} (limit {limit} GB)."),
            None => "Build cache kept.".to_owned(),
        };
    }

    let detail = match clean.reason {
        Some(CleanReason::OverLimit) => {
            match (clean.cache_bytes, clean.cache_bytes_after, clean.limit_gb) {
                (Some(before), Some(after), Some(limit)) => format!(
                    " (build cache {} -> {}, limit {} GB)",
                    format_bytes(before),
                    format_bytes(after),
                    format_gb(limit)
                ),
                (Some(before), None, Some(limit)) => format!(
                    " (build cache {}, limit {} GB)",
                    format_bytes(before),
                    format_gb(limit)
                ),
                _ => String::new(),
            }
        }
        Some(CleanReason::NoLimit) => " (max_build_cache_gb is 0; no limit set)".to_owned(),
        Some(CleanReason::NoCacheFolder) => " (no preset build-cache folder)".to_owned(),
        Some(CleanReason::UnderLimit) | None => String::new(),
    };

    let mut line = if let Some(error) = &clean.error {
        format!("Clean: `{command}` could not be started{detail}: {error}")
    } else {
        match (clean.exit_code, clean.duration_ms) {
            (Some(0), Some(ms)) => {
                format!("Clean: `{command}` passed (exit 0) in {ms} ms{detail}.")
            }
            (Some(code), _) => {
                format!("Clean: `{command}` failed with exit code {code}{detail}.")
            }
            _ => format!("Clean: `{command}` did not run{detail}."),
        }
    };

    if still_over && let (Some(after), Some(limit)) = (clean.cache_bytes_after, clean.limit_gb) {
        let advice = if has_rust_preset {
            "for the rust preset the release build stays (run `cargo clean` to remove it, clean kept worktrees, or raise max_build_cache_gb in phase.toml)"
        } else {
            "remove remaining build output or kept worktrees, or raise max_build_cache_gb in phase.toml"
        };
        line.push_str(&format!(
            "\nBuild cache is still above the limit after clean: {} (limit {} GB); {advice}.",
            format_bytes(after),
            format_gb(limit)
        ));
    }

    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_path_ignores_case_and_slashes_only_on_windows() {
        let a = Path::new("C:/Work/T-057");
        let b = Path::new(r"c:\work\t-057\");
        assert_eq!(same_path(a, b), cfg!(windows));
        assert!(same_path(Path::new("/a/b"), Path::new("/a/b")));
        assert!(!same_path(Path::new("/a/b"), Path::new("/a/c")));
    }

    #[test]
    fn clean_failure_is_an_exit_code_or_a_start_error() {
        let mut clean = CleanData {
            command: Some("x".to_owned()),
            ran: true,
            reason: None,
            cache_bytes: None,
            limit_gb: None,
            cache_bytes_after: None,
            exit_code: Some(0),
            duration_ms: Some(1),
            error: None,
            failed: false,
        };
        assert!(!clean.failed());
        clean.exit_code = Some(2);
        assert!(clean.failed());
        clean.exit_code = None;
        clean.error = Some("no shell".to_owned());
        assert!(clean.failed());
    }

    #[test]
    fn render_clean_reports_still_over_for_non_rust_preset() {
        let clean = CleanData {
            command: Some("flutter clean".to_owned()),
            ran: true,
            reason: Some(CleanReason::OverLimit),
            cache_bytes: Some(30_000_000_000),
            limit_gb: Some(20.0),
            cache_bytes_after: Some(22_000_000_000),
            exit_code: Some(0),
            duration_ms: Some(10),
            error: None,
            failed: false,
        };
        let text = render_clean(&clean, false, true, false);
        assert!(
            text.contains("Clean: `flutter clean` passed (exit 0) in 10 ms (build cache 30.00 GB -> 22.00 GB, limit 20 GB)."),
            "{text}"
        );
        assert!(
            text.contains("Build cache is still above the limit after clean: 22.00 GB (limit 20 GB); remove remaining build output or kept worktrees, or raise max_build_cache_gb in phase.toml."),
            "{text}"
        );
    }
}
