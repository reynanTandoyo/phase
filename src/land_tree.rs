//! The fixed folder in which the land check sees the code to check (GitHub #81).
//!
//! Cargo takes over build results by path and file time, so checks of different
//! tasks must run in one folder where only changed files get a new time. git
//! keeps that folder at a tree through an index of its own. It is no git
//! worktree, so `git worktree list`, `phase finish` and the merge checks do not
//! see it.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::PhaseError;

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

/// Brings `<main_root>/target/phase-land-check/tree` to `tree_ish` and returns it.
///
/// Only files whose content changes are written. Files that were changed or
/// removed in the folder are repaired, and ignored files stay. When a git call
/// fails, the folder and its index are deleted and made once more.
pub fn prepare(main_root: &Path, tree_ish: &str) -> Result<PathBuf, PhaseError> {
    let base = std::path::absolute(main_root)?
        .join("target")
        .join("phase-land-check");
    let folder = base.join("tree");
    let index = base.join("tree.index");
    if check_out(main_root, &folder, &index, tree_ish).is_ok() {
        return Ok(folder);
    }
    remove_if_present(fs::remove_dir_all(&folder))?;
    remove_if_present(fs::remove_file(&index))?;
    remove_if_present(fs::remove_file(base.join("tree.index.lock")))?;
    check_out(main_root, &folder, &index, tree_ish)?;
    Ok(folder)
}

/// The tree of `worktree`: that of HEAD, or with `include_uncommitted` that of
/// the files as they are now. The index of the worktree is not changed.
pub fn tree_of(worktree: &Path, include_uncommitted: bool) -> Result<String, PhaseError> {
    if !include_uncommitted {
        return git(worktree, None, &["rev-parse", "HEAD^{tree}"]);
    }
    let found = git(worktree, None, &["rev-parse", "--git-path", "index"])?;
    let index = std::path::absolute(worktree.join(found))?;

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut name = index.clone().into_os_string();
    name.push(format!(
        ".phase-tree-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let copy = PathBuf::from(name);

    let tree = copy_index(&index, &copy)
        .map_err(PhaseError::from)
        .and_then(|()| {
            git(worktree, Some(&copy), &["add", "-A"])?;
            git(worktree, Some(&copy), &["write-tree"])
        });
    // Best effort: a leftover copy in the git directory harms nothing.
    let _ = fs::remove_file(&copy);
    tree
}

/// Copies the index and keeps its time: git compares file times with the time
/// of the index to find changes made just after it was written.
fn copy_index(index: &Path, copy: &Path) -> io::Result<()> {
    if !index.exists() {
        return Ok(());
    }
    fs::copy(index, copy)?;
    let modified = fs::metadata(index)?.modified()?;
    fs::File::options()
        .write(true)
        .open(copy)?
        .set_modified(modified)
}

fn check_out(
    main_root: &Path,
    folder: &Path,
    index: &Path,
    tree_ish: &str,
) -> Result<(), PhaseError> {
    fs::create_dir_all(folder)?;
    let mut work_tree = std::ffi::OsString::from("--work-tree=");
    work_tree.push(folder);
    let read: [&OsStr; 5] = [
        &work_tree,
        OsStr::new("read-tree"),
        OsStr::new("--reset"),
        OsStr::new("-u"),
        OsStr::new(tree_ish),
    ];
    git(main_root, Some(index), &read)?;
    let checkout: [&OsStr; 5] = [
        &work_tree,
        OsStr::new("checkout-index"),
        OsStr::new("--all"),
        OsStr::new("--force"),
        OsStr::new("--index"),
    ];
    git(main_root, Some(index), &checkout)?;
    Ok(())
}

fn remove_if_present(removed: io::Result<()>) -> Result<(), PhaseError> {
    match removed {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

/// Runs `git -C <dir> <args>`, with `index` as the index file when given, and
/// returns the trimmed stdout.
fn git<S: AsRef<OsStr>>(
    dir: &Path,
    index: Option<&Path>,
    args: &[S],
) -> Result<String, PhaseError> {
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
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command
        .output()
        .map_err(|error| PhaseError::command_failed(format!("cannot run git: {error}")))?;
    if !output.status.success() {
        return Err(PhaseError::command_failed(format!(
            "git failed in {}: {}",
            dir.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}
