//! `phase finish` (DEC-024): the end-of-cycle cleanup after `DONE`.
//!
//! It removes the linked worktrees that `phase dispatch` started and whose
//! branch is fully merged into `target_branch`, together with that branch,
//! and then runs the effective clean command (the same one `phase run clean`
//! runs). A worktree is only ever removed when all of these hold:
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
//! others. `--dry-run` lists the same entries and changes nothing.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::Serialize;

use crate::accepted;
use crate::cli::FinishArgs;
use crate::cmd::land::shared_land_check_target_dir;
use crate::cmd::lifecycle::{ORCHESTRATOR_ACTOR, format_cycle_times};
use crate::cmd::{Ctx, Report};
use crate::error::PhaseError;
use crate::git::{Repo, Worktree, normalize_path};
use crate::integrity;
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

/// What happened with the clean command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CleanData {
    /// The effective clean command; `None` when none is configured.
    pub command: Option<String>,
    /// Whether the command ran.
    pub ran: bool,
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

/// What happened with `<main checkout>/target/phase-land-check`, the shared
/// target folder of the built-in Rust land check (T-304).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LandCheckCacheData {
    /// Full path of `<main checkout>/target/phase-land-check`.
    pub path: String,
    /// True when the folder was deleted (never true with `--dry-run`).
    pub removed: bool,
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
    let cycle_time = store
        .read_journal()
        .ok()
        .and_then(|entries| timing::cycle_times(&entries, Utc::now()).pop());

    let mut data = FinishData {
        dry_run: args.dry_run,
        target_branch: target.clone(),
        removed: Vec::new(),
        failed: Vec::new(),
        kept: Vec::new(),
        not_phase: Vec::new(),
        land_check_cache: None,
        clean: CleanData {
            command: config.effective_clean_cmd_in(repo.root()),
            ran: false,
            exit_code: None,
            duration_ms: None,
            error: None,
            failed: false,
        },
        cycle_time,
    };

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
                    Ok(()) => data.removed.push(RemovedEntry {
                        task_id: record.task_id.clone(),
                        path: display(&worktree.path),
                        branch,
                        method,
                        line_endings_restored,
                    }),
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

    data.land_check_cache = clean_land_check_cache(&main_root, args.dry_run);

    if !args.dry_run {
        if let Some(command) = data.clean.command.clone() {
            run_clean(&command, &main_root, ctx.echo(), &mut data.clean);
            data.clean.failed = data.clean.failed();
        }
        let details = serde_json::to_value(&data).map_err(|error| {
            PhaseError::command_failed(format!("failed to serialize the finish report: {error}"))
        })?;
        let entry = JournalEntry::new(ORCHESTRATOR_ACTOR, "finish", details);
        store.mutate_locked_with_journal(entry, |_| Ok(()))?;
    }

    let mut human = render(&data);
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

/// Inspects and (unless `dry_run`) removes `<main_root>/target/phase-land-check`
/// without following any symlinks or Windows junctions (T-304).
///
/// `cargo clean --profile dev` keeps `target/phase-land-check`, so `phase finish`
/// deletes it itself. Returns `None` when the folder does not exist.
fn clean_land_check_cache(main_root: &Path, dry_run: bool) -> Option<LandCheckCacheData> {
    let target_dir = main_root.join("target");
    let cache_dir = shared_land_check_target_dir(main_root);
    let target_meta = match fs::symlink_metadata(&target_dir) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(err) => {
            return Some(LandCheckCacheData {
                path: display(&cache_dir),
                removed: false,
                skipped: None,
                error: Some(format!("cannot inspect {}: {err}", target_dir.display())),
            });
        }
    };
    if is_link_or_junction(&target_meta) {
        return Some(LandCheckCacheData {
            path: display(&cache_dir),
            removed: false,
            skipped: Some("target is a link; not followed".to_owned()),
            error: None,
        });
    }
    if !target_meta.is_dir() {
        return None;
    }

    let cache_meta = match fs::symlink_metadata(&cache_dir) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(err) => {
            return Some(LandCheckCacheData {
                path: display(&cache_dir),
                removed: false,
                skipped: None,
                error: Some(format!("cannot inspect {}: {err}", cache_dir.display())),
            });
        }
    };
    if is_link_or_junction(&cache_meta) {
        return Some(LandCheckCacheData {
            path: display(&cache_dir),
            removed: false,
            skipped: Some("path is a link; not followed".to_owned()),
            error: None,
        });
    }
    if !cache_meta.is_dir() {
        return Some(LandCheckCacheData {
            path: display(&cache_dir),
            removed: false,
            skipped: Some("path is not a directory".to_owned()),
            error: None,
        });
    }
    if dry_run {
        return Some(LandCheckCacheData {
            path: display(&cache_dir),
            removed: false,
            skipped: None,
            error: None,
        });
    }
    match remove_dir_no_follow(&cache_dir) {
        Ok(()) => Some(LandCheckCacheData {
            path: display(&cache_dir),
            removed: true,
            skipped: None,
            error: None,
        }),
        Err(err) => Some(LandCheckCacheData {
            path: display(&cache_dir),
            removed: false,
            skipped: None,
            error: Some(err.to_string()),
        }),
    }
}

/// Removes the directory `root` and everything inside it iteratively without
/// following symlinks or Windows junctions. Links inside `root` are unlinked
/// themselves without touching their targets.
fn remove_dir_no_follow(root: &Path) -> io::Result<()> {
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

/// True for a symlink or, on Windows, any reparse point (including junctions).
fn is_link_or_junction(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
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

fn render(data: &FinishData) -> String {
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
    lines.push(render_clean(&data.clean, data.dry_run));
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
    if dry_run {
        format!("Land check cache: would remove {}.", cache.path)
    } else if cache.removed {
        format!("Land check cache: removed {}.", cache.path)
    } else {
        format!("Land check cache: {} was not removed.", cache.path)
    }
}

fn render_clean(clean: &CleanData, dry_run: bool) -> String {
    let Some(command) = &clean.command else {
        return "Clean: no clean command found (clean_cmd is not set and no preset default applies here, for example no Cargo.toml was found); set clean_cmd in phase.toml.".to_owned();
    };
    if dry_run {
        return format!("Clean: would run `{command}`.");
    }
    if let Some(error) = &clean.error {
        return format!("Clean: `{command}` could not be started: {error}");
    }
    match (clean.exit_code, clean.duration_ms) {
        (Some(0), Some(ms)) => format!("Clean: `{command}` passed (exit 0) in {ms} ms."),
        (Some(code), _) => format!("Clean: `{command}` failed with exit code {code}."),
        _ => format!("Clean: `{command}` did not run."),
    }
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
}
