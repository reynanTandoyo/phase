//! Answers three questions about a checkout from the files of git, without
//! starting `git`: where is its root, where is the common directory, and what
//! is HEAD. `phase` asks them many times per command, and on Windows each
//! start of `git` costs 15 to 40 ms.
//!
//! Every function returns `None` for anything out of the ordinary (a bare
//! repository, a submodule, an include in the config, another ref storage, a
//! file that cannot be read). The caller then asks `git` itself, so an answer
//! is never a guess.

use std::fs;
use std::path::{Path, PathBuf};

/// The root and the common directory of the checkout that contains the
/// normalized directory `dir`. Neither path is normalized again.
pub(crate) fn find_checkout(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    // It limits how far up git looks.
    if std::env::var_os("GIT_CEILING_DIRECTORIES").is_some() || !dir.is_dir() {
        return None;
    }
    for candidate in dir.ancestors() {
        // Inside a git directory or a bare repository.
        if is_git_dir(candidate, candidate) {
            return None;
        }
        if fs::symlink_metadata(candidate.join(".git")).is_ok() {
            let git_dir = git_dir_of(candidate)?;
            let common_dir = common_dir_of(&git_dir)?;
            return (is_git_dir(&git_dir, &common_dir) && has_plain_config(&common_dir))
                .then(|| (candidate.to_path_buf(), common_dir));
        }
    }
    None
}

/// The commit HEAD points at in the checkout with the root `root`.
pub(crate) fn head_sha(root: &Path, common_dir: &Path) -> Option<String> {
    let head = read_head(root)?;
    let Some(name) = branch_ref(&head) else {
        return is_sha(&head).then_some(head);
    };
    match fs::read_to_string(common_dir.join(name)) {
        Ok(text) => {
            let sha = text.trim_end();
            is_sha(sha).then(|| sha.to_owned())
        }
        // Git writes packed-refs before it removes the file of the ref.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::read_to_string(common_dir.join("packed-refs"))
                .ok()?
                .lines()
                .filter_map(|line| line.split_once(' '))
                .find(|(sha, packed)| *packed == name && is_sha(sha))
                .map(|(sha, _)| sha.to_owned())
        }
        Err(_) => None,
    }
}

/// The checked-out branch: `Some(None)` when HEAD is detached.
pub(crate) fn current_branch(root: &Path) -> Option<Option<String>> {
    let head = read_head(root)?;
    if is_sha(&head) {
        return Some(None);
    }
    let name = branch_ref(&head)?.strip_prefix("refs/heads/")?;
    Some(Some(name.to_owned()))
}

fn read_head(root: &Path) -> Option<String> {
    let path = git_dir_of(root)?.join("HEAD");
    if !fs::symlink_metadata(&path).ok()?.is_file() {
        return None;
    }
    Some(fs::read_to_string(path).ok()?.trim_end().to_owned())
}

/// The branch a HEAD file names. `refs/heads/.invalid` marks the reftable
/// storage, whose refs are not files.
fn branch_ref(head: &str) -> Option<&str> {
    let name = head.strip_prefix("ref: ")?;
    let branch = name.strip_prefix("refs/heads/")?;
    let is_ordinary = branch
        .split('/')
        .all(|part| !part.is_empty() && !part.starts_with('.'))
        && !branch.contains(['\\', ':']);
    is_ordinary.then_some(name)
}

fn is_sha(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The git directory of the checkout at `root`: `.git`, or the directory that
/// the file `.git` of a linked worktree names.
fn git_dir_of(root: &Path) -> Option<PathBuf> {
    let dot_git = root.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    let text = fs::read_to_string(dot_git).ok()?;
    let named = text
        .strip_prefix("gitdir: ")?
        .trim_end_matches(['\r', '\n']);
    Some(root.join(named))
}

fn common_dir_of(git_dir: &Path) -> Option<PathBuf> {
    match fs::read_to_string(git_dir.join("commondir")) {
        Ok(text) => Some(git_dir.join(text.trim_end_matches(['\r', '\n']))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(git_dir.to_path_buf()),
        Err(_) => None,
    }
}

fn is_git_dir(git_dir: &Path, common_dir: &Path) -> bool {
    git_dir.join("HEAD").is_file()
        && common_dir.join("objects").is_dir()
        && common_dir.join("refs").is_dir()
}

/// True when nothing in the config can move the work tree or the refs.
fn has_plain_config(common_dir: &Path) -> bool {
    let Ok(text) = fs::read_to_string(common_dir.join("config")) else {
        return false;
    };
    text.lines().all(|line| {
        let line = line.trim().to_ascii_lowercase();
        let has_key_after_section =
            line.starts_with('[') && !line.ends_with(']') && !line.contains(['#', ';']);
        !(has_key_after_section
            || line.starts_with("[include")
            || line.starts_with("worktree")
            || line.starts_with("refstorage")
            || (line.starts_with("bare") && !line.ends_with("false")))
    })
}
