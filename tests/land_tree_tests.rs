//! Integration tests for `land_tree` (T-458, GitHub #81): the fixed folder that
//! git keeps at the tree to check, and the tree of a worktree.

#[path = "support/git.rs"]
mod support;
use support::{commit_all, git, new_repo, write};

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use phase::land_tree::{prepare, tree_of};
use tempfile::TempDir;

struct TestRepo {
    _tmp: TempDir,
    root: PathBuf,
    first: String,
    second: String,
}

/// Two commits: the second changes one file, adds one and deletes one.
fn two_commits() -> TestRepo {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("main");
    new_repo(&root, &[("core.autocrlf", "false")]);
    write(&root, ".gitignore", "target/\n");
    write(&root, "same.txt", "same\n");
    write(&root, "changed.txt", "one\n");
    write(&root, "dir/deleted.txt", "gone soon\n");
    let first = commit_all(&root, "first");
    write(&root, "changed.txt", "two, longer\n");
    write(&root, "added.txt", "new\n");
    fs::remove_file(root.join("dir/deleted.txt")).unwrap();
    let second = commit_all(&root, "second");
    TestRepo {
        _tmp: tmp,
        root,
        first,
        second,
    }
}

fn read(folder: &Path, file: &str) -> String {
    fs::read_to_string(folder.join(file)).unwrap()
}

fn modified(folder: &Path, file: &str) -> SystemTime {
    fs::metadata(folder.join(file)).unwrap().modified().unwrap()
}

/// Long enough for a newly written file to get a later time.
fn tick() {
    std::thread::sleep(Duration::from_millis(50));
}

#[test]
fn prepare_changes_adds_and_deletes_and_keeps_unchanged_times() {
    let repo = two_commits();
    let folder = prepare(&repo.root, &repo.first).unwrap();
    assert!(folder.ends_with("target/phase-land-check/tree"));
    assert_eq!(read(&folder, "changed.txt"), "one\n");
    assert!(folder.join("dir/deleted.txt").is_file());
    assert!(!folder.join("added.txt").exists());
    let same = modified(&folder, "same.txt");
    let changed = modified(&folder, "changed.txt");

    tick();
    assert_eq!(prepare(&repo.root, &repo.second).unwrap(), folder);
    assert_eq!(read(&folder, "changed.txt"), "two, longer\n");
    assert_eq!(read(&folder, "added.txt"), "new\n");
    assert!(!folder.join("dir/deleted.txt").exists());
    assert_eq!(modified(&folder, "same.txt"), same);
    let changed_second = modified(&folder, "changed.txt");
    assert!(changed_second > changed);

    tick();
    prepare(&repo.root, &repo.first).unwrap();
    assert_eq!(read(&folder, "changed.txt"), "one\n");
    assert_eq!(modified(&folder, "same.txt"), same);
    assert!(modified(&folder, "changed.txt") > changed_second);
}

#[test]
fn prepare_repairs_damaged_files_and_keeps_ignored_ones() {
    let repo = two_commits();
    let folder = prepare(&repo.root, &repo.second).unwrap();
    write(&folder, "same.txt", "damaged by a build\n");
    fs::remove_file(folder.join("added.txt")).unwrap();
    write(&folder, "target/built.txt", "output\n");

    prepare(&repo.root, &repo.second).unwrap();
    assert_eq!(read(&folder, "same.txt"), "same\n");
    assert_eq!(read(&folder, "added.txt"), "new\n");
    assert_eq!(read(&folder, "target/built.txt"), "output\n");
}

#[test]
fn prepare_replaces_a_broken_index_and_stays_out_of_the_checkout() {
    let repo = two_commits();
    let worktrees = git(&repo.root, &["worktree", "list"]);
    let folder = prepare(&repo.root, &repo.first).unwrap();
    write(folder.parent().unwrap(), "tree.index", "no index at all");

    prepare(&repo.root, &repo.second).unwrap();
    assert_eq!(read(&folder, "changed.txt"), "two, longer\n");
    assert_eq!(git(&repo.root, &["worktree", "list"]), worktrees);
    assert_eq!(git(&repo.root, &["status", "--porcelain"]), "");
}

#[test]
fn prepare_reports_an_unknown_tree() {
    let repo = two_commits();
    let error = prepare(&repo.root, "no-such-commit").unwrap_err();
    assert!(error.to_string().contains("no-such-commit"), "{error}");
}

#[test]
fn tree_of_takes_uncommitted_files_without_touching_the_index() {
    let repo = two_commits();
    let head = git(&repo.root, &["rev-parse", "HEAD^{tree}"]);
    write(&repo.root, "new.txt", "untracked\n");
    write(&repo.root, "changed.txt", "not committed\n");
    fs::remove_file(repo.root.join("added.txt")).unwrap();
    let status = git(&repo.root, &["status", "--porcelain"]);

    assert_eq!(tree_of(&repo.root, false).unwrap(), head);
    let tree = tree_of(&repo.root, true).unwrap();
    assert_ne!(tree, head);
    assert_eq!(git(&repo.root, &["status", "--porcelain"]), status);

    let folder = prepare(&repo.root, &tree).unwrap();
    assert_eq!(read(&folder, "new.txt"), "untracked\n");
    assert_eq!(read(&folder, "changed.txt"), "not committed\n");
    assert!(!folder.join("added.txt").exists());
}
