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
//! - `git status --porcelain` reports nothing (gitignored files do not count).
//!
//! Every other linked worktree is listed and left alone: worktrees phase did
//! not start as "not started by phase", recorded ones that fail a check as
//! "kept" with the reason. Removal never forces: Orca removes the worktrees it
//! manages (`orca worktree rm --delete-branch`), git removes the rest
//! (`git worktree remove` and `git branch -d`). One failure does not stop the
//! others. `--dry-run` lists the same entries and changes nothing.

use std::env;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;
use serde_json::Value;

use crate::accepted;
use crate::cli::FinishArgs;
use crate::cmd::lifecycle::ORCHESTRATOR_ACTOR;
use crate::cmd::{Ctx, Report};
use crate::error::PhaseError;
use crate::git::{Repo, Worktree, normalize_path};
use crate::integrity;
use crate::runner::{self, Echo, RunOptions, RunOutcome};
use crate::state::{CycleState, DispatchRecord, JournalEntry, PhaseKind, StateStore};

/// Windows process creation flag that stops a console window from opening.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Environment variables that would point git at another repository.
const GIT_REDIRECT_ENV: [&str; 5] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_PREFIX",
];

/// How a worktree is (or would be) removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemovalMethod {
    /// `orca worktree rm --worktree path:<path> --delete-branch --json`.
    Orca,
    /// `git worktree remove <path>` and `git branch -d <branch>`.
    Git,
}

impl RemovalMethod {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Orca => "orca",
            Self::Git => "git",
        }
    }
}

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
}

impl CleanData {
    fn failed(&self) -> bool {
        self.error.is_some() || self.exit_code.is_some_and(|code| code != 0)
    }
}

/// What `phase finish` prints and journals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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
    /// The clean command and its outcome.
    pub clean: CleanData,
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

    let mut data = FinishData {
        dry_run: args.dry_run,
        target_branch: target.clone(),
        removed: Vec::new(),
        failed: Vec::new(),
        kept: Vec::new(),
        not_phase: Vec::new(),
        clean: CleanData {
            command: config.effective_clean_cmd().map(str::to_owned),
            ran: false,
            exit_code: None,
            duration_ms: None,
            error: None,
        },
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
            Ok(branch) => {
                let method = if orca
                    .as_deref()
                    .is_some_and(|orca| orca_manages(orca, &worktree.path, &main_root))
                {
                    RemovalMethod::Orca
                } else {
                    RemovalMethod::Git
                };
                let removal = if args.dry_run {
                    Ok(())
                } else {
                    remove(method, orca.as_deref(), &worktree.path, &branch, &main_root)
                };
                match removal {
                    Ok(()) => data.removed.push(RemovedEntry {
                        task_id: record.task_id.clone(),
                        path: display(&worktree.path),
                        branch,
                        method,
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

    if !args.dry_run {
        if let Some(command) = data.clean.command.clone() {
            run_clean(&command, &main_root, ctx.json, &mut data.clean);
        }
        let details = serde_json::to_value(&data).map_err(|error| {
            PhaseError::command_failed(format!("failed to serialize the finish report: {error}"))
        })?;
        let entry = JournalEntry::new(ORCHESTRATOR_ACTOR, "finish", details);
        store.mutate_locked_with_journal(entry, |_| Ok(()))?;
    }

    let human = render(&data);
    if !data.failed.is_empty() || data.clean.failed() {
        let what = match (data.failed.is_empty(), data.clean.failed()) {
            (false, true) => "some worktrees could not be removed and the clean command failed",
            (false, false) => "some worktrees could not be removed",
            _ => "the clean command failed",
        };
        return Err(PhaseError::command_failed(format!("{what}:\n{human}"))
            .with_hint("fix the errors listed above, then run phase finish again; it never forces a removal")
            .with_fix("phase finish --dry-run"));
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

/// Checks a recorded worktree; `Ok(branch)` when it may be removed, else the
/// reason it is kept.
fn check_candidate(
    worktree: &Worktree,
    record: &Recorded,
    repo: &Repo,
    main_root: &Path,
    target: &str,
) -> Result<String, String> {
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
    if !status.stdout.trim().is_empty() {
        return Err("it has uncommitted changes".to_owned());
    }
    Ok(branch)
}

/// Removes one worktree and its branch, never forced.
fn remove(
    method: RemovalMethod,
    orca: Option<&Path>,
    path: &Path,
    branch: &str,
    main_root: &Path,
) -> Result<(), String> {
    match (method, orca) {
        (RemovalMethod::Orca, Some(orca)) => {
            let command = format!(
                "{} worktree rm --worktree {} --delete-branch --json",
                quote_arg(&orca.display().to_string()),
                quote_arg(&format!("path:{}", path.display()))
            );
            let outcome = run_quiet(&command, main_root)?;
            if !outcome.success() || reported_failure(&outcome.stdout) {
                return Err(format!(
                    "`orca worktree rm` failed (exit code {}): {}",
                    outcome.exit_code,
                    last_line(&outcome)
                ));
            }
            // Orca normally deletes the branch; delete it safely if it is left.
            if branch_exists(main_root, branch) {
                delete_branch(main_root, branch)?;
            }
            Ok(())
        }
        _ => {
            let removed = git(
                main_root,
                [
                    OsStr::new("worktree"),
                    OsStr::new("remove"),
                    path.as_os_str(),
                ],
            )?;
            if removed.code != Some(0) {
                return Err(format!(
                    "`git worktree remove` failed: {}",
                    removed.message()
                ));
            }
            delete_branch(main_root, branch)
        }
    }
}

fn branch_exists(main_root: &Path, branch: &str) -> bool {
    let heads = format!("refs/heads/{branch}");
    git(
        main_root,
        [
            OsStr::new("rev-parse"),
            OsStr::new("--verify"),
            OsStr::new("--quiet"),
            OsStr::new(&heads),
        ],
    )
    .is_ok_and(|out| out.code == Some(0))
}

fn delete_branch(main_root: &Path, branch: &str) -> Result<(), String> {
    let deleted = git(
        main_root,
        [OsStr::new("branch"), OsStr::new("-d"), OsStr::new(branch)],
    )?;
    if deleted.code == Some(0) {
        Ok(())
    } else {
        Err(format!(
            "the worktree was removed, but `git branch -d {branch}` failed: {}",
            deleted.message()
        ))
    }
}

/// True when Orca knows the worktree: `orca worktree show` exits 0 and does
/// not report `ok: false`.
fn orca_manages(orca: &Path, path: &Path, main_root: &Path) -> bool {
    let command = format!(
        "{} worktree show --worktree {} --json",
        quote_arg(&orca.display().to_string()),
        quote_arg(&format!("path:{}", path.display()))
    );
    run_quiet(&command, main_root)
        .is_ok_and(|outcome| outcome.success() && !reported_failure(&outcome.stdout))
}

fn reported_failure(stdout: &str) -> bool {
    serde_json::from_str::<Value>(stdout.trim())
        .ok()
        .is_some_and(|json| json.get("ok") == Some(&Value::Bool(false)))
}

fn run_quiet(command: &str, cwd: &Path) -> Result<RunOutcome, String> {
    runner::run_shell(command, &RunOptions::new().cwd(cwd)).map_err(|error| error.to_string())
}

fn last_line(outcome: &RunOutcome) -> String {
    let last = |text: &str| {
        text.lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_owned)
    };
    last(&outcome.stderr)
        .or_else(|| last(&outcome.stdout))
        .unwrap_or_else(|| "no output".to_owned())
}

/// Finds an `orca` executable in the directories of `search_path`.
fn find_orca(search_path: &OsStr) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["orca.exe", "orca.cmd", "orca.bat", "orca.com"]
    } else {
        &["orca"]
    };
    env::split_paths(search_path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|candidate| candidate.is_file())
}

/// Quotes one shell argument when it holds spaces or shell characters.
fn quote_arg(text: &str) -> String {
    if cfg!(windows) {
        let needs = text
            .chars()
            .any(|c| c.is_whitespace() || "&|<>()^;'!,=%\"".contains(c));
        if needs {
            format!("\"{}\"", text.replace('"', ""))
        } else {
            text.to_owned()
        }
    } else {
        let safe = text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-:+@".contains(c));
        if safe {
            text.to_owned()
        } else {
            format!("'{}'", text.replace('\'', "'\\''"))
        }
    }
}

/// Runs the effective clean command in the main checkout and records the outcome.
fn run_clean(command: &str, main_root: &Path, json: bool, clean: &mut CleanData) {
    let echo = if json { Echo::Stderr } else { Echo::Split };
    match runner::run_shell(command, &RunOptions::new().cwd(main_root).echo(echo)) {
        Ok(outcome) => {
            clean.ran = true;
            clean.exit_code = Some(outcome.exit_code);
            clean.duration_ms = Some(outcome.duration_ms);
        }
        Err(error) => clean.error = Some(error.to_string()),
    }
}

/// The result of one git invocation, whatever its exit status.
struct GitOut {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl GitOut {
    fn message(&self) -> String {
        let status = self.code.map_or_else(
            || "was killed".to_owned(),
            |code| format!("exit code {code}"),
        );
        if self.stderr.is_empty() {
            status
        } else {
            format!("{} ({status})", self.stderr)
        }
    }
}

/// Runs `git -C <dir> <args>` without judging the exit status.
fn git<I, S>(dir: &Path, args: I) -> Result<GitOut, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut command = Command::new("git");
    command
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0");
    for name in GIT_REDIRECT_ENV {
        command.env_remove(name);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command.output().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            "git is not installed or not on PATH".to_owned()
        } else {
            format!("cannot run git: {error}")
        }
    })?;
    Ok(GitOut {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    })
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
            lines.push(format!(
                "  - {} [{}] via {}",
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
    lines.push(render_clean(&data.clean, data.dry_run));
    lines.join("\n")
}

fn render_clean(clean: &CleanData, dry_run: bool) -> String {
    let Some(command) = &clean.command else {
        return "Clean: no clean command is configured (clean_cmd is not set and no preset has a default).".to_owned();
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
    fn quote_arg_quotes_only_when_needed() {
        assert_eq!(quote_arg("path:/w/t-1"), "path:/w/t-1");
        let quoted = quote_arg("path:/w/a b");
        assert!(quoted.starts_with(['"', '\'']), "{quoted}");
    }

    #[test]
    fn clean_failure_is_an_exit_code_or_a_start_error() {
        let mut clean = CleanData {
            command: Some("x".to_owned()),
            ran: true,
            exit_code: Some(0),
            duration_ms: Some(1),
            error: None,
        };
        assert!(!clean.failed());
        clean.exit_code = Some(2);
        assert!(clean.failed());
        clean.exit_code = None;
        clean.error = Some("no shell".to_owned());
        assert!(clean.failed());
    }
}
