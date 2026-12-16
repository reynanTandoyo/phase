//! Removing worker worktrees and their branches, through Orca when it manages
//! the worktree, else with git (DEC-024, DEC-037). Nothing here forces a
//! removal: Orca deletes the branch with `--delete-branch`, git uses
//! `worktree remove` and `branch -d`.

use std::env;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;
use serde_json::Value;

use crate::runner::{self, RunOptions, RunOutcome};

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
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Orca => "orca",
            Self::Git => "git",
        }
    }
}

/// Removes one worktree and its branch, never forced.
pub fn remove(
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

pub fn branch_exists(main_root: &Path, branch: &str) -> bool {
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

pub fn delete_branch(main_root: &Path, branch: &str) -> Result<(), String> {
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
pub fn orca_manages(orca: &Path, path: &Path, main_root: &Path) -> bool {
    let command = format!(
        "{} worktree show --worktree {} --json",
        quote_arg(&orca.display().to_string()),
        quote_arg(&format!("path:{}", path.display()))
    );
    run_quiet(&command, main_root)
        .is_ok_and(|outcome| outcome.success() && !reported_failure(&outcome.stdout))
}

pub fn reported_failure(stdout: &str) -> bool {
    serde_json::from_str::<Value>(stdout.trim())
        .ok()
        .is_some_and(|json| json.get("ok") == Some(&Value::Bool(false)))
}

pub fn run_quiet(command: &str, cwd: &Path) -> Result<RunOutcome, String> {
    runner::run_shell(command, &RunOptions::new().cwd(cwd)).map_err(|error| error.to_string())
}

pub fn last_line(outcome: &RunOutcome) -> String {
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
pub fn find_orca(search_path: &OsStr) -> Option<PathBuf> {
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
pub fn quote_arg(text: &str) -> String {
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

/// The result of one git invocation, whatever its exit status.
pub struct GitOut {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl GitOut {
    pub fn message(&self) -> String {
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
pub fn git<I, S>(dir: &Path, args: I) -> Result<GitOut, String>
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_arg_quotes_only_when_needed() {
        assert_eq!(quote_arg("path:/w/t-1"), "path:/w/t-1");
        let quoted = quote_arg("path:/w/a b");
        assert!(quoted.starts_with(['"', '\'']), "{quoted}");
    }
}
