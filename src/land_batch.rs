//! Grouping waiting tasks for one shared land check (DEC-099, GitHub #84).
//!
//! Tasks that finish side by side change different files, so one check can judge
//! them together instead of running a separate check for each task:
//!
//! 1. Before joining [`LandCheckLine`], each task writes its commit, merge base
//!    with the target, check command and PID to
//!    `<phase_dir>/run/land-ready/<task>.json` via [`write_ready`]. The
//!    returned [`ReadyGuard`] removes the file when the process leaves the line.
//! 2. The process that holds the [`LandCheckLine`] lock collects the waiting
//!    tasks with the same check command and a living process via [`members`].
//! 3. [`combine`] builds cumulative git trees onto the target with
//!    `git merge-tree --write-tree --merge-base=<base> <tree> <commit>`, leaving
//!    any conflicting member out without touching any branch, index or folder.
//! 4. [`judge`] checks the last tree first; if it passes, every combined member
//!    passes in one check. Otherwise halving finds the shortest failing prefix:
//!    its last member failed, those before it passed, and those behind it stay
//!    undecided.
//! 5. Results are written to `<phase_dir>/run/land-result/<task>.json` via
//!    [`write_result`] and consumed by waiting tasks via [`take_result`].

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::atomic::write_atomic;
use crate::error::PhaseError;
use crate::queue::LandCheckLine;

/// Windows process creation flag that stops a console window from opening.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Environment variables of the caller that would point git elsewhere.
const GIT_REDIRECT_ENV: [&str; 5] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_PREFIX",
];

/// Git's exit code for unknown options or usage errors (git < 2.40 does not
/// support `git merge-tree --write-tree --merge-base`).
const GIT_USAGE_EXIT: i32 = 129;

/// One task waiting to be judged in a shared land check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ready {
    /// Task ID, e.g. `"T-471"`.
    pub task: String,
    /// Full commit SHA of the task branch (rebased onto the target and clean).
    pub commit: String,
    /// Merge base of `commit` with the target branch.
    pub base: String,
    /// Exact check command that must run for this task.
    pub command: String,
    /// Process ID of the waiting `phase land` process.
    pub pid: u32,
}

impl Ready {
    /// Creates a ready entry belonging to the current process.
    pub fn new(
        task: impl Into<String>,
        commit: impl Into<String>,
        base: impl Into<String>,
        command: impl Into<String>,
    ) -> Self {
        Self {
            task: task.into(),
            commit: commit.into(),
            base: base.into(),
            command: command.into(),
            pid: std::process::id(),
        }
    }
}

/// Removes `<phase_dir>/run/land-ready/<task>.json` when the task leaves the
/// land-check line.
#[derive(Debug)]
pub struct ReadyGuard {
    path: PathBuf,
    ready: Ready,
}

impl ReadyGuard {
    /// Path of the ready file on disk.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Entry written to disk when this guard was created.
    pub fn ready(&self) -> &Ready {
        &self.ready
    }
}

impl Drop for ReadyGuard {
    fn drop(&mut self) {
        // Only remove the file if it still belongs to this entry (or cannot be
        // parsed), so a late drop never removes a newer attempt's entry.
        let still_ours = read_json::<Ready>(&self.path).is_none_or(|current| current == self.ready);
        if still_ours {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// One member included in a batch together with the cumulative git tree SHA
/// holding the target plus all included members up to and including it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CombinedTree {
    pub member: Ready,
    pub tree: String,
}

/// Output of [`combine`]: cumulative trees for included members and any members
/// that were left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Combined {
    /// `trees[i]` holds the target tree plus the first `i + 1` included
    /// members.
    pub trees: Vec<CombinedTree>,
    /// Members that conflicted (or were skipped on git < 2.40) and stay in line
    /// for the next check.
    pub left_out: Vec<Ready>,
}

/// Outcome of [`judge`] over a slice of combined trees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    /// Members confirmed to pass together (a prefix of the combined trees).
    pub passed: Vec<Ready>,
    /// First member whose inclusion broke the check, when any.
    pub failed: Option<Ready>,
    /// The tree SHA whose check failed for [`Self::failed`], so callers can
    /// look up the captured failure output of that exact check.
    pub failed_tree: Option<String>,
    /// Members behind the failing member, left for the next check.
    pub undecided: Vec<Ready>,
}

/// Outcome of a shared land check for one task, stored in
/// `<phase_dir>/run/land-result/<task>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LandResult {
    /// Commit SHA of the task that this result judges.
    pub commit: String,
    /// True when the task passed, false when it failed.
    pub passed: bool,
    /// Target commit SHA the batch was combined onto.
    pub target_commit: String,
    /// Task IDs of the members checked together (in batch order).
    #[serde(default)]
    pub checked_with: Vec<String>,
    /// Commit SHAs of all members that passed together (empty on failure).
    #[serde(default)]
    pub passed_commits: Vec<String>,
    /// End of the check command's output when `passed` is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

impl LandResult {
    /// Builds a passing result for one member of a group that passed together.
    pub fn passed(
        commit: impl Into<String>,
        target_commit: impl Into<String>,
        checked_with: Vec<String>,
        passed_commits: Vec<String>,
    ) -> Self {
        Self {
            commit: commit.into(),
            passed: true,
            target_commit: target_commit.into(),
            checked_with,
            passed_commits,
            output: None,
        }
    }

    /// Builds a failing result for the member that broke the check.
    pub fn failed(
        commit: impl Into<String>,
        target_commit: impl Into<String>,
        checked_with: Vec<String>,
        output: Option<String>,
    ) -> Self {
        Self {
            commit: commit.into(),
            passed: false,
            target_commit: target_commit.into(),
            checked_with,
            passed_commits: Vec::new(),
            output,
        }
    }
}

/// Path of `<phase_dir>/run/land-ready/<task>.json`.
pub fn ready_path(phase_dir: &Path, task: &str) -> PathBuf {
    phase_dir
        .join("run")
        .join("land-ready")
        .join(format!("{}.json", safe_task_name(task)))
}

/// Path of `<phase_dir>/run/land-result/<task>.json`.
pub fn result_path(phase_dir: &Path, task: &str) -> PathBuf {
    phase_dir
        .join("run")
        .join("land-result")
        .join(format!("{}.json", safe_task_name(task)))
}

/// Writes `<phase_dir>/run/land-ready/<task>.json` atomically and returns a
/// [`ReadyGuard`] that removes the file when dropped.
pub fn write_ready(phase_dir: &Path, ready: &Ready) -> Result<ReadyGuard, PhaseError> {
    let path = ready_path(phase_dir, &ready.task);
    write_json(&path, ready)?;
    Ok(ReadyGuard {
        path,
        ready: ready.clone(),
    })
}

/// Reads `<phase_dir>/run/land-ready/<task>.json`, returning `None` if missing
/// or unreadable.
pub fn read_ready(phase_dir: &Path, task: &str) -> Option<Ready> {
    read_json(&ready_path(phase_dir, task))
}

/// Collects the tasks to check together: the entry of `own_task` first, then
/// the other tasks waiting in [`LandCheckLine`] (`LandCheckLine::snapshot`), in
/// order of arrival, with the same check command and a living process.
///
/// Waiters that already have a result on disk for their current commit are
/// skipped so a just-judged task is not checked a second time before it wakes
/// up and leaves the line.
pub fn members(phase_dir: &Path, own_task: &str) -> Vec<Ready> {
    let Some(own) = read_ready(phase_dir, own_task) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    seen.insert(own.task.clone());
    let mut selected = vec![own.clone()];

    let snapshot = LandCheckLine::at(phase_dir).snapshot();
    for waiter in snapshot.waiting {
        if !seen.insert(waiter.task.clone()) {
            continue;
        }
        let Some(entry) = read_ready(phase_dir, &waiter.task) else {
            continue;
        };
        if entry.task != waiter.task || entry.command != own.command {
            continue;
        }
        if !is_process_alive(entry.pid) || !is_process_alive(waiter.pid) {
            continue;
        }
        if has_result(phase_dir, &entry.task, &entry.commit) {
            continue;
        }
        selected.push(entry);
    }
    selected
}

/// Combines `members` onto `target` one after the other using
/// `git merge-tree --write-tree --merge-base=<base> <tree so far> <commit>`.
///
/// `trees[i]` holds the target tree plus the first `i + 1` included members.
/// Exit code 1 is a conflict: that member is placed in `left_out` and stays in
/// line for the next check. No branch, index or working directory changes.
/// When `git` does not support `--write-tree` / `--merge-base` (git < 2.40),
/// only the first member is included (using its own commit tree) and the rest
/// are placed in `left_out`.
pub fn combine(main_root: &Path, target: &str, members: &[Ready]) -> Result<Combined, PhaseError> {
    combine_with_git(OsStr::new("git"), main_root, target, members)
}

/// Combines `passed` (tasks that passed an earlier check but have not landed yet)
/// and `members` behind them with [`combine`].
///
/// A passed task that conflicts with the first member, the one that leads the
/// check, is removed from `passed`: otherwise the leader would be left out and
/// nothing new would be checked.
pub fn combine_behind_passed(
    main_root: &Path,
    target: &str,
    passed: &mut Vec<Ready>,
    members: &[Ready],
) -> Result<Combined, PhaseError> {
    loop {
        let all: Vec<Ready> = passed.iter().chain(members).cloned().collect();
        let combined = combine(main_root, target, &all)?;
        let Some(leader) = members
            .first()
            .filter(|leader| !passed.is_empty() && combined.left_out.contains(leader))
        else {
            return Ok(combined);
        };
        let mut fitting = Vec::new();
        for task in passed.iter() {
            let pair = [task.clone(), leader.clone()];
            if combine(main_root, target, &pair)?.left_out.is_empty() {
                fitting.push(task.clone());
            }
        }
        if fitting.len() == passed.len() {
            // The leader fits each of them, but not all of them together.
            fitting.clear();
        }
        *passed = fitting;
    }
}

fn combine_with_git(
    git_program: &OsStr,
    main_root: &Path,
    target: &str,
    members: &[Ready],
) -> Result<Combined, PhaseError> {
    if members.is_empty() {
        return Ok(Combined {
            trees: Vec::new(),
            left_out: Vec::new(),
        });
    }
    reject_option_like(target, "target")?;
    let mut current_tree = resolve_tree(git_program, main_root, target)?;
    let mut trees = Vec::with_capacity(members.len());
    let mut left_out = Vec::new();

    for member in members {
        reject_option_like(&member.base, "merge base")?;
        reject_option_like(&member.commit, "commit")?;
        let base_arg = format!("--merge-base={}", member.base);
        let out = run_git(
            git_program,
            main_root,
            &[
                "merge-tree",
                "--write-tree",
                &base_arg,
                &current_tree,
                &member.commit,
            ],
        )?;
        match out.code {
            Some(0) => {
                let merged_tree = parse_tree_line(&out.stdout)?;
                current_tree = merged_tree.clone();
                trees.push(CombinedTree {
                    member: member.clone(),
                    tree: merged_tree,
                });
            }
            Some(1) => {
                left_out.push(member.clone());
            }
            code if is_unsupported_merge_tree(code, &out.stderr) => {
                let Some(first) = members.first() else {
                    return Ok(Combined {
                        trees: Vec::new(),
                        left_out: Vec::new(),
                    });
                };
                let first_tree = resolve_tree(git_program, main_root, &first.commit)?;
                return Ok(Combined {
                    trees: vec![CombinedTree {
                        member: first.clone(),
                        tree: first_tree,
                    }],
                    left_out: members.get(1..).unwrap_or_default().to_vec(),
                });
            }
            _ => {
                let detail = if out.stderr.is_empty() {
                    format!("exit {:?}", out.code)
                } else {
                    out.stderr
                };
                return Err(PhaseError::git_error(format!(
                    "git merge-tree failed for {} in {}: {detail}",
                    member.task,
                    main_root.display()
                )));
            }
        }
    }

    Ok(Combined { trees, left_out })
}

/// Judges the cumulative `trees` produced by [`combine`].
///
/// Checks the last tree first: when it passes, every member passes. When it
/// fails and there is only one member, that member failed. Otherwise binary
/// search finds the shortest failing prefix: its last member failed, every
/// member before it passed (their exact combined prefix tree was checked and
/// passed), and the members behind it remain undecided. No tree SHA is checked
/// more than once.
pub fn judge(
    trees: &[CombinedTree],
    mut check: impl FnMut(&str) -> Result<bool, PhaseError>,
) -> Result<Verdict, PhaseError> {
    let Some(last) = trees.last() else {
        return Ok(Verdict {
            passed: Vec::new(),
            failed: None,
            failed_tree: None,
            undecided: Vec::new(),
        });
    };

    let mut judged: HashMap<String, bool> = HashMap::new();
    let mut run_check = |tree: &str| -> Result<bool, PhaseError> {
        if let Some(&passed) = judged.get(tree) {
            return Ok(passed);
        }
        let passed = check(tree)?;
        judged.insert(tree.to_owned(), passed);
        Ok(passed)
    };

    if run_check(&last.tree)? {
        return Ok(Verdict {
            passed: trees.iter().map(|entry| entry.member.clone()).collect(),
            failed: None,
            failed_tree: None,
            undecided: Vec::new(),
        });
    }

    if trees.len() == 1 {
        return Ok(Verdict {
            passed: Vec::new(),
            failed: Some(last.member.clone()),
            failed_tree: Some(last.tree.clone()),
            undecided: Vec::new(),
        });
    }

    // Invariant: every index < lo passed (when lo > 0, trees[lo - 1] was
    // checked and passed); index hi was checked and failed.
    let mut lo = 0;
    let mut hi = trees.len() - 1;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if let Some(entry) = trees.get(mid) {
            if run_check(&entry.tree)? {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        } else {
            break;
        }
    }

    let failed = trees.get(lo).cloned();
    let passed = trees
        .get(..lo)
        .unwrap_or_default()
        .iter()
        .map(|entry| entry.member.clone())
        .collect();
    let undecided = trees
        .get(lo + 1..)
        .unwrap_or_default()
        .iter()
        .map(|entry| entry.member.clone())
        .collect();

    Ok(Verdict {
        passed,
        failed_tree: failed.as_ref().map(|entry| entry.tree.clone()),
        failed: failed.map(|entry| entry.member),
        undecided,
    })
}

/// Atomically writes `result` to `<phase_dir>/run/land-result/<task>.json`.
pub fn write_result(phase_dir: &Path, task: &str, result: &LandResult) -> Result<(), PhaseError> {
    write_json(&result_path(phase_dir, task), result)
}

/// True when a result for `task` at `commit` is present on disk, without
/// removing the file.
pub fn has_result(phase_dir: &Path, task: &str, commit: &str) -> bool {
    read_json::<LandResult>(&result_path(phase_dir, task))
        .is_some_and(|result| result.commit == commit)
}

/// Reads and removes `<phase_dir>/run/land-result/<task>.json`.
///
/// Returns `Some(result)` only when the stored result is for `commit`. A result
/// for any other commit (or an unreadable/corrupt file) is removed and returns
/// `None`.
pub fn take_result(phase_dir: &Path, task: &str, commit: &str) -> Option<LandResult> {
    let path = result_path(phase_dir, task);
    let bytes = read_file_retrying(&path)?;
    let _ = fs::remove_file(&path);
    let result: LandResult = serde_json::from_slice(&bytes).ok()?;
    (result.commit == commit).then_some(result)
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

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), PhaseError> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|err| PhaseError::command_failed(format!("cannot encode json: {err}")))?;
    write_atomic(path, &bytes)
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = read_file_retrying(path)?;
    serde_json::from_slice(&bytes).ok()
}

/// Reads a file, retrying briefly on transient Windows sharing errors while
/// another process atomically replaces it.
pub(crate) fn read_file_retrying(path: &Path) -> Option<Vec<u8>> {
    const ATTEMPTS: u32 = 5;
    for attempt in 1..=ATTEMPTS {
        match fs::read(path) {
            Ok(bytes) => return Some(bytes),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
            Err(_) if attempt < ATTEMPTS => thread::sleep(Duration::from_millis(5)),
            Err(_) => {}
        }
    }
    None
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

struct GitOutput {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn run_git(git_program: &OsStr, dir: &Path, args: &[&str]) -> Result<GitOutput, PhaseError> {
    let mut command = Command::new(git_program);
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
            PhaseError::prereq_missing("git is not installed or not on PATH")
                .with_hint("install git and make sure `git` runs in a terminal")
        } else {
            PhaseError::from(error)
        }
    })?;
    Ok(GitOutput {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    })
}

fn resolve_tree(git_program: &OsStr, main_root: &Path, rev: &str) -> Result<String, PhaseError> {
    let spec = format!("{rev}^{{tree}}");
    let out = run_git(git_program, main_root, &["rev-parse", "--verify", &spec])?;
    if out.code != Some(0) {
        let detail = if out.stderr.is_empty() {
            format!("exit {:?}", out.code)
        } else {
            out.stderr
        };
        return Err(PhaseError::git_error(format!(
            "cannot resolve tree of `{rev}` in {}: {detail}",
            main_root.display()
        )));
    }
    parse_tree_line(&out.stdout)
}

fn parse_tree_line(stdout: &str) -> Result<String, PhaseError> {
    let sha = stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    if (4..=64).contains(&sha.len()) && sha.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(sha.to_owned())
    } else {
        Err(PhaseError::git_error(format!(
            "git returned `{sha}`, not a valid tree SHA"
        )))
    }
}

fn reject_option_like(value: &str, what: &str) -> Result<(), PhaseError> {
    if value.is_empty() || value.starts_with('-') {
        Err(PhaseError::git_error(format!(
            "`{value}` is not a valid {what}"
        )))
    } else {
        Ok(())
    }
}

fn is_unsupported_merge_tree(code: Option<i32>, stderr: &str) -> bool {
    if code == Some(GIT_USAGE_EXIT) {
        return true;
    }
    let lower = stderr.to_ascii_lowercase();
    lower.contains("unknown option") || lower.contains("usage: git merge-tree")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready(task: &str) -> Ready {
        Ready {
            task: task.to_owned(),
            commit: format!("{task}-commit"),
            base: "base".to_owned(),
            command: "cargo clippy".to_owned(),
            pid: std::process::id(),
        }
    }

    fn trees(items: &[(&str, &str)]) -> Vec<CombinedTree> {
        items
            .iter()
            .map(|(task, tree)| CombinedTree {
                member: ready(task),
                tree: (*tree).to_owned(),
            })
            .collect()
    }

    #[test]
    fn judge_empty_and_single_member() {
        let mut calls = 0;
        let empty = judge(&[], |_| {
            calls += 1;
            Ok(true)
        })
        .unwrap();
        assert!(empty.passed.is_empty());
        assert_eq!(empty.failed, None);
        assert_eq!(empty.failed_tree, None);
        assert!(empty.undecided.is_empty());
        assert_eq!(calls, 0);

        let one = trees(&[("T-1", "t1")]);
        let failed = judge(&one, |_| {
            calls += 1;
            Ok(false)
        })
        .unwrap();
        assert!(failed.passed.is_empty());
        assert_eq!(failed.failed.unwrap().task, "T-1");
        assert_eq!(failed.failed_tree.as_deref(), Some("t1"));
        assert!(failed.undecided.is_empty());
        assert_eq!(calls, 1);
    }

    #[test]
    fn judge_never_repeats_a_tree_even_when_trees_match() {
        let input = trees(&[("T-1", "same"), ("T-2", "same"), ("T-3", "same")]);
        let mut seen = Vec::new();
        let verdict = judge(&input, |tree| {
            seen.push(tree.to_owned());
            Ok(false)
        })
        .unwrap();
        assert_eq!(seen, ["same"]);
        assert!(verdict.passed.is_empty());
        assert_eq!(verdict.failed.unwrap().task, "T-1");
        assert_eq!(verdict.undecided.len(), 2);
    }

    #[test]
    fn judge_every_failing_position_of_four_uses_at_most_three_checks() {
        let input = trees(&[("T-1", "t0"), ("T-2", "t1"), ("T-3", "t2"), ("T-4", "t3")]);
        for bad in 0..4 {
            let mut checked = Vec::new();
            let verdict = judge(&input, |tree| {
                assert!(!checked.iter().any(|seen| seen == tree), "repeated {tree}");
                checked.push(tree.to_owned());
                let idx = input.iter().position(|e| e.tree == tree).unwrap();
                Ok(idx < bad)
            })
            .unwrap();
            assert!(checked.len() <= 3, "bad={bad}: {checked:?}");
            assert_eq!(verdict.passed.len(), bad);
            assert_eq!(verdict.failed.unwrap().task, input[bad].member.task);
            assert_eq!(
                verdict.failed_tree.as_deref(),
                Some(input[bad].tree.as_str())
            );
            assert_eq!(verdict.undecided.len(), 3 - bad);
        }
    }

    #[test]
    fn judge_propagates_check_error() {
        let input = trees(&[("T-1", "t0"), ("T-2", "t1")]);
        let err = judge(&input, |_| Err(PhaseError::command_failed("boom"))).unwrap_err();
        assert!(err.to_string().contains("boom"), "{err}");
    }

    #[test]
    fn unsupported_merge_tree_detection_covers_usage_exit_and_messages() {
        assert!(is_unsupported_merge_tree(Some(129), ""));
        assert!(is_unsupported_merge_tree(
            Some(1),
            "error: unknown option `merge-base'"
        ));
        assert!(is_unsupported_merge_tree(
            Some(1),
            "usage: git merge-tree <base-tree> <branch1> <branch2>"
        ));
        assert!(!is_unsupported_merge_tree(Some(1), "CONFLICT (content)"));
        assert!(!is_unsupported_merge_tree(
            Some(128),
            "fatal: Not a valid object name"
        ));
    }

    #[cfg(windows)]
    fn write_old_git_stub(dir: &Path) -> PathBuf {
        let path = dir.join("fake-git.cmd");
        fs::write(
            &path,
            "@echo off\r\nif \"%~4\"==\"merge-tree\" (\r\n  echo error: unknown option merge-base 1>&2\r\n  exit /b 129\r\n)\r\necho 1111111111111111111111111111111111111111\r\nexit /b 0\r\n",
        )
        .unwrap();
        path
    }

    #[cfg(not(windows))]
    fn write_old_git_stub(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("fake-git");
        fs::write(
            &path,
            "#!/bin/sh\nif [ \"$4\" = \"merge-tree\" ]; then\n  echo \"error: unknown option 'merge-base'\" >&2\n  exit 129\nfi\necho 1111111111111111111111111111111111111111\n",
        )
        .unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&path, perms).unwrap();
        path
    }

    #[test]
    fn combine_falls_back_to_first_member_when_git_is_too_old() {
        let tmp = tempfile::TempDir::new().unwrap();
        let fake_git = write_old_git_stub(tmp.path());

        let members = vec![ready("T-1"), ready("T-2"), ready("T-3")];
        let combined =
            combine_with_git(fake_git.as_os_str(), tmp.path(), "main", &members).unwrap();
        assert_eq!(combined.trees.len(), 1);
        assert_eq!(combined.trees[0].member.task, "T-1");
        assert_eq!(
            combined.trees[0].tree,
            "1111111111111111111111111111111111111111"
        );
        let left: Vec<&str> = combined.left_out.iter().map(|m| m.task.as_str()).collect();
        assert_eq!(left, ["T-2", "T-3"]);
    }
}
