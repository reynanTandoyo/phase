//! Integration tests for `worktree_ops::remove` with git (T-129, DEC-037): a
//! worktree that git no longer lists is finished, and a registered worktree is
//! removed with its branch as before. The detached temporary worktrees of
//! T-164 (`add_detached`, `remove_temporary`) are tested at the end of the file.
//!
//! Every test uses a temporary repository on `main` with one linked worktree on
//! the branch `t-001`, which is merged into `main` the way a land merges it.

#[path = "support/new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use phase::git::normalize_path;
use phase::worktree_ops::{
    RemovalMethod, add_detached, is_registered_worktree, remove, remove_temporary,
};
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
        // A global core.autocrlf=true would change the checked-out files.
        new_repo(
            &root,
            &[
                ("user.name", "Test User"),
                ("user.email", "test@example.com"),
                ("core.autocrlf", "false"),
            ],
        );
        fs::write(root.join("app.txt"), "initial\n").unwrap();
        git(&root, &["add", "app.txt"]);
        git(&root, &["commit", "-m", "initial commit"]);
        Self { tmp, root }
    }

    fn root(&self) -> &Path {
        &self.root
    }

    /// The commit checked out in the main checkout.
    fn head(&self) -> String {
        git_stdout(&self.root, &["rev-parse", "HEAD"])
    }

    /// Writes `content` to `name` in the main checkout and commits that file.
    fn commit_file(&self, name: &str, content: &str, message: &str) {
        fs::write(self.root.join(name), content).unwrap();
        git(&self.root, &["add", name]);
        git(&self.root, &["commit", "-m", message]);
    }

    /// The path of a temporary worktree that is not created yet.
    fn temporary_path(&self, name: &str) -> PathBuf {
        self.tmp.path().join("temp").join(name)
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

#[test]
fn a_detached_worktree_is_added_at_an_older_commit() {
    let env = TestRepo::new();
    let old = env.head();
    env.commit_file("app.txt", "later\n", "later commit");
    let path = env.temporary_path("start");

    add_detached(env.root(), &path, &old).unwrap();

    assert_eq!(
        fs::read_to_string(path.join("app.txt")).unwrap(),
        "initial\n",
        "the old content is checked out"
    );
    assert_eq!(git_stdout(&path, &["rev-parse", "HEAD"]), old);
    assert_eq!(
        git_stdout(&path, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "HEAD",
        "the worktree is detached"
    );
    assert!(is_registered_worktree(env.root(), &path));
    assert_eq!(
        fs::read_to_string(env.root().join("app.txt")).unwrap(),
        "later\n",
        "the main checkout is unchanged"
    );
}

#[test]
fn a_temporary_worktree_is_removed_with_its_folder() {
    let env = TestRepo::new();
    let old = env.head();
    let path = env.temporary_path("start");
    add_detached(env.root(), &path, &old).unwrap();

    remove_temporary(env.root(), &path).unwrap();

    assert!(!path.exists(), "the folder is removed");
    assert!(!is_registered_worktree(env.root(), &path));
    assert_eq!(env.listed_worktrees().len(), 1, "only main is listed");
}

#[test]
fn add_detached_replaces_a_leftover_folder() {
    let env = TestRepo::new();
    let old = env.head();
    let path = env.temporary_path("start");
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("leftover.txt"), "an earlier run\n").unwrap();

    add_detached(env.root(), &path, &old).unwrap();

    assert!(
        !path.join("leftover.txt").exists(),
        "the leftover file is gone"
    );
    assert_eq!(
        fs::read_to_string(path.join("app.txt")).unwrap(),
        "initial\n"
    );
    assert!(is_registered_worktree(env.root(), &path));
}

#[test]
fn add_detached_prunes_a_stale_registration_before_adding() {
    let env = TestRepo::new();
    let old = env.head();
    let path = env.temporary_path("start");
    add_detached(env.root(), &path, &old).unwrap();
    // The folder is gone but git still lists the worktree, marked prunable.
    fs::remove_dir_all(&path).unwrap();
    assert!(!is_registered_worktree(env.root(), &path));

    add_detached(env.root(), &path, &old).unwrap();

    assert!(is_registered_worktree(env.root(), &path));
    assert_eq!(
        fs::read_to_string(path.join("app.txt")).unwrap(),
        "initial\n"
    );
    assert_eq!(env.listed_worktrees().len(), 2, "main and the new worktree");
}

#[test]
fn add_detached_rejects_a_value_that_is_not_a_commit_sha() {
    let env = TestRepo::new();
    let path = env.temporary_path("start");

    assert!(add_detached(env.root(), &path, "--orphan").is_err());

    assert!(!path.exists(), "no folder is created");
    assert_eq!(env.listed_worktrees().len(), 1, "only main is listed");
}

#[test]
fn remove_temporary_accepts_a_missing_folder() {
    let env = TestRepo::new();
    let path = env.temporary_path("never-created");

    remove_temporary(env.root(), &path).unwrap();

    assert!(!path.exists());
    assert_eq!(env.listed_worktrees().len(), 1, "only main is listed");
}

#[test]
fn remove_temporary_prunes_a_stale_registration() {
    let env = TestRepo::new();
    let old = env.head();
    let path = env.temporary_path("start");
    add_detached(env.root(), &path, &old).unwrap();
    fs::remove_dir_all(&path).unwrap();
    assert_eq!(
        env.listed_worktrees().len(),
        2,
        "the stale entry is still listed"
    );

    remove_temporary(env.root(), &path).unwrap();

    assert!(!path.exists());
    assert_eq!(env.listed_worktrees().len(), 1, "the stale entry is pruned");
}

#[test]
fn remove_temporary_deletes_a_leftover_folder_that_git_does_not_list() {
    let env = TestRepo::new();
    let path = env.temporary_path("start");
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("leftover.txt"), "an earlier run\n").unwrap();

    remove_temporary(env.root(), &path).unwrap();

    assert!(!path.exists(), "the leftover folder is deleted");
    assert_eq!(env.listed_worktrees().len(), 1, "only main is listed");
}
