//! Integration tests for `worktree_ops::remove` with git (T-129, DEC-037): a
//! worktree that git no longer lists is finished, and a registered worktree is
//! removed with its branch as before.
//!
//! Every test uses a temporary repository on `main` with one linked worktree on
//! the branch `t-001`, which is merged into `main` the way a land merges it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use phase::git::normalize_path;
use phase::worktree_ops::{RemovalMethod, is_registered_worktree, remove};
use tempfile::TempDir;

struct TestRepo {
    tmp: TempDir,
    root: PathBuf,
}

impl TestRepo {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-b", "main"]);
        git(&root, &["config", "user.name", "Test User"]);
        git(&root, &["config", "user.email", "test@example.com"]);
        // A global core.autocrlf=true would change the checked-out files.
        git(&root, &["config", "core.autocrlf", "false"]);
        fs::write(root.join("app.txt"), "initial\n").unwrap();
        git(&root, &["add", "app.txt"]);
        git(&root, &["commit", "-m", "initial commit"]);
        Self { tmp, root }
    }

    fn root(&self) -> &Path {
        &self.root
    }

    /// Adds the linked worktree `<tmp>/worktrees/t-001` on a new branch `t-001`
    /// with one commit, merges that branch into `main` and returns the
    /// normalized path of the worktree.
    fn merged_worktree(&self) -> PathBuf {
        let path = self.tmp.path().join("worktrees").join("t-001");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        git(
            &self.root,
            &["worktree", "add", "-b", "t-001", path.to_str().unwrap()],
        );
        fs::write(path.join("t-001.txt"), "work\n").unwrap();
        git(&path, &["add", "t-001.txt"]);
        git(&path, &["commit", "-m", "t-001: work"]);
        git(&self.root, &["merge", "--ff-only", "t-001"]);
        normalize_path(&path)
    }

    /// The worktrees git lists, as the lines `worktree <path>`.
    fn listed_worktrees(&self) -> Vec<String> {
        git_stdout(&self.root, &["worktree", "list", "--porcelain"])
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .map(str::to_owned)
            .collect()
    }

    /// The branches named `t-001`, as `git branch --list` prints them; empty when none.
    fn task_branch_listing(&self) -> String {
        git_stdout(&self.root, &["branch", "--list", "t-001"])
    }
}

fn git(dir: &Path, args: &[&str]) {
    git_stdout(dir, args);
}

/// Runs git in `dir` and returns its trimmed standard output.
fn git_stdout(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[test]
fn a_folder_whose_git_file_is_gone_is_deleted_with_its_branch() {
    let env = TestRepo::new();
    let path = env.merged_worktree();
    // Without its .git file the worktree is no longer a live worktree for git.
    fs::remove_file(path.join(".git")).unwrap();
    git(env.root(), &["worktree", "prune"]);
    assert!(!is_registered_worktree(env.root(), &path));

    remove(RemovalMethod::Git, None, &path, "t-001", env.root()).unwrap();

    assert!(!path.exists(), "the folder is deleted");
    assert_eq!(env.task_branch_listing(), "", "the branch is deleted");
    assert_eq!(env.listed_worktrees().len(), 1, "only main is listed");
}

#[test]
fn a_folder_deleted_before_the_removal_is_pruned_and_its_branch_deleted() {
    let env = TestRepo::new();
    let path = env.merged_worktree();
    fs::remove_dir_all(&path).unwrap();
    // git still lists the missing worktree, marked prunable, until it is pruned.
    assert_eq!(env.listed_worktrees().len(), 2);
    assert!(!is_registered_worktree(env.root(), &path));

    remove(RemovalMethod::Git, None, &path, "t-001", env.root()).unwrap();

    assert!(!path.exists());
    assert_eq!(env.task_branch_listing(), "", "the branch is deleted");
    assert_eq!(env.listed_worktrees().len(), 1, "the stale entry is pruned");
}

#[test]
fn a_registered_worktree_is_removed_with_its_branch() {
    let env = TestRepo::new();
    let path = env.merged_worktree();
    assert!(is_registered_worktree(env.root(), &path));
    // The same folder is recognised when its path is written with forward slashes.
    let slashed = PathBuf::from(path.to_string_lossy().replace('\\', "/"));
    assert!(is_registered_worktree(env.root(), &slashed));

    remove(RemovalMethod::Git, None, &path, "t-001", env.root()).unwrap();

    assert!(!path.exists(), "the folder is removed by git");
    assert!(!is_registered_worktree(env.root(), &path));
    assert_eq!(env.task_branch_listing(), "", "the branch is deleted");
    assert_eq!(env.listed_worktrees().len(), 1, "only main is listed");
}

#[test]
fn a_task_that_left_nothing_behind_is_finished_without_error() {
    let env = TestRepo::new();
    let path = env.merged_worktree();
    git(env.root(), &["worktree", "remove", path.to_str().unwrap()]);
    git(env.root(), &["branch", "-d", "t-001"]);
    assert_eq!(env.task_branch_listing(), "");

    remove(RemovalMethod::Git, None, &path, "t-001", env.root()).unwrap();

    assert!(!path.exists());
    assert_eq!(env.task_branch_listing(), "");
    assert_eq!(env.listed_worktrees().len(), 1, "only main is listed");
}
