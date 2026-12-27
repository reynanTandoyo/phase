//! Integration tests for `phase::git` against real temporary repositories

#[path = "support/git.rs"]
mod support;

use phase::git::{Repo, normalize_path};
use std::fs;
use support::*;
use tempfile::TempDir;

#[test]
fn main_and_linked_worktree_share_one_common_dir() {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt-a", "feature-a");
    let main_repo = Repo::discover(&fx.main).unwrap();
    let wt_repo = Repo::discover(&wt).unwrap();

    assert_eq!(main_repo.common_dir(), wt_repo.common_dir());
    assert_eq!(main_repo.phase_dir(), wt_repo.phase_dir());
    assert_eq!(
        main_repo.common_dir(),
        normalize_path(&fx.main.join(".git")).as_path()
    );
    assert_eq!(
        main_repo.phase_dir(),
        normalize_path(&fx.main.join(".git")).join("phase")
    );
    assert_ne!(main_repo.root(), wt_repo.root());
}

#[test]
fn roots_are_normalized_absolute_paths() {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt-a", "feature-a");
    assert_eq!(fx.repo().root(), normalize_path(&fx.main).as_path());
    assert_eq!(
        Repo::discover(&wt).unwrap().root(),
        normalize_path(&wt).as_path()
    );
    assert!(fx.repo().root().is_absolute());
    assert!(fx.repo().common_dir().is_absolute());
}

#[test]
fn discovery_works_from_subdirectories_and_odd_spellings() {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt-a", "feature-a");
    let expected = fx.repo();

    let sub = fx.main.join("src");
    assert_eq!(Repo::discover(&sub).unwrap(), expected);

    let roundabout = fx.main.join("src").join("..").join("DOSSIER");
    assert_eq!(Repo::discover(&roundabout).unwrap(), expected);

    write(&wt, "deep/er/file.txt", "x");
    let wt_sub = wt.join("deep").join("er");
    assert_eq!(
        Repo::discover(&wt_sub).unwrap().common_dir(),
        expected.common_dir()
    );
    assert_eq!(
        Repo::discover(&wt_sub).unwrap().root(),
        normalize_path(&wt).as_path()
    );
}

#[test]
fn discovery_outside_a_repository_is_a_git_error() {
    let tmp = TempDir::new().unwrap();
    let missing = tmp.path().join("does-not-exist");
    let error = Repo::discover(&missing).unwrap_err();
    assert_eq!(error.code(), "git_error");
    assert_eq!(error.exit_code(), 1);
}

#[test]
fn head_sha_is_the_full_sha_and_follows_commits() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let first = repo.head_sha().unwrap();
    assert_eq!(first, git(&fx.main, &["rev-parse", "HEAD"]));
    assert_eq!(first.len(), 40);
    assert!(first.chars().all(|c| c.is_ascii_hexdigit()));

    write(&fx.main, "src/lib.rs", "pub fn b() {}\n");
    let second = commit_all(&fx.main, "second");
    assert_ne!(first, second);
    assert_eq!(repo.head_sha().unwrap(), second);
}

#[test]
fn head_sha_of_a_repository_without_commits_is_an_error() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("empty");
    fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    let repo = Repo::discover(&dir).unwrap();
    assert_eq!(repo.head_sha().unwrap_err().code(), "git_error");
}

#[test]
fn current_branch_follows_checkouts_and_detached_head() {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt-a", "feature-a");
    let repo = fx.repo();
    assert_eq!(repo.current_branch().unwrap().as_deref(), Some("main"));
    assert_eq!(
        Repo::discover(&wt)
            .unwrap()
            .current_branch()
            .unwrap()
            .as_deref(),
        Some("feature-a")
    );

    git(&fx.main, &["checkout", "-q", "--detach"]);
    assert_eq!(repo.current_branch().unwrap(), None);
}

#[test]
fn clean_tree_has_no_dirty_paths() {
    let fx = Fixture::new();
    assert!(fx.repo().dirty_paths().unwrap().is_empty());
}

#[test]
fn dirty_paths_cover_modified_staged_and_untracked_files() {
    let fx = Fixture::new();
    let repo = fx.repo();
    write(&fx.main, "src/lib.rs", "pub fn changed() {}\n");
    write(&fx.main, "new file.txt", "untracked\n");
    write(&fx.main, "docs/deep/a.md", "untracked in a new directory\n");
    write(&fx.main, "staged.txt", "staged\n");
    git(&fx.main, &["add", "staged.txt"]);

    assert_eq!(
        repo.dirty_paths().unwrap(),
        vec!["docs/deep/a.md", "new file.txt", "src/lib.rs", "staged.txt"]
    );
}

#[test]
fn dirty_paths_cover_deleted_files_and_both_sides_of_a_rename() {
    let fx = Fixture::new();
    let repo = fx.repo();
    fs::remove_file(fx.main.join("README.md")).unwrap();
    git(&fx.main, &["mv", "src/lib.rs", "src/core.rs"]);

    assert_eq!(
        repo.dirty_paths().unwrap(),
        vec!["README.md", "src/core.rs", "src/lib.rs"]
    );
}

#[test]
fn dirty_paths_keep_unusual_file_names_intact() {
    let fx = Fixture::new();
    write(&fx.main, "caf\u{e9} \u{fc}ber.txt", "x");
    assert_eq!(
        fx.repo().dirty_paths().unwrap(),
        vec!["caf\u{e9} \u{fc}ber.txt"]
    );
}

#[test]
fn dirty_paths_ignore_files_excluded_by_gitignore() {
    let fx = Fixture::new();
    write(&fx.main, ".gitignore", "target/\n");
    commit_all(&fx.main, "ignore target");
    write(&fx.main, "target/debug/out.bin", "binary");
    assert!(fx.repo().dirty_paths().unwrap().is_empty());
}

#[test]
fn dirty_state_is_per_work_tree() {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt-a", "feature-a");
    let main_repo = fx.repo();
    let wt_repo = Repo::discover(&wt).unwrap();

    write(&wt, "src/lib.rs", "pub fn in_worktree() {}\n");
    assert_eq!(wt_repo.dirty_paths().unwrap(), vec!["src/lib.rs"]);
    assert!(main_repo.dirty_paths().unwrap().is_empty());

    write(&fx.main, "only-in-main.txt", "x");
    assert_eq!(main_repo.dirty_paths().unwrap(), vec!["only-in-main.txt"]);
    assert_eq!(wt_repo.dirty_paths().unwrap(), vec!["src/lib.rs"]);
}

#[test]
fn changed_paths_lists_files_committed_since_the_sha() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let base = repo.head_sha().unwrap();
    assert!(repo.changed_paths(&base).unwrap().is_empty());

    write(&fx.main, "a.txt", "new");
    write(&fx.main, "src/lib.rs", "pub fn changed() {}\n");
    fs::remove_file(fx.main.join("README.md")).unwrap();
    commit_all(&fx.main, "change things");

    assert_eq!(
        repo.changed_paths(&base).unwrap(),
        vec!["README.md", "a.txt", "src/lib.rs"]
    );
    assert!(
        repo.changed_paths(&repo.head_sha().unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn changed_paths_ignores_uncommitted_edits() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let base = repo.head_sha().unwrap();
    write(&fx.main, "src/lib.rs", "pub fn uncommitted() {}\n");
    assert!(repo.changed_paths(&base).unwrap().is_empty());
}

#[test]
fn changed_paths_rejects_bad_or_unknown_shas() {
    let fx = Fixture::new();
    let repo = fx.repo();
    assert!(repo.changed_paths("--output=leak.txt").is_err());
    assert!(repo.changed_paths("not-a-sha").is_err());
    assert!(repo.changed_paths("").is_err());
    let unknown = "0123456789abcdef0123456789abcdef01234567";
    assert_eq!(repo.changed_paths(unknown).unwrap_err().code(), "git_error");
    assert!(!fx.main.join("leak.txt").exists());
}

#[test]
fn stamp_is_fresh_right_after_it_was_taken() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let stamp = repo.head_sha().unwrap();
    assert!(repo.is_fresh(&stamp, &ignore()));
    assert!(repo.is_fresh(&stamp, &[]));
    assert!(repo.stale_paths(&stamp, &ignore()).unwrap().is_empty());
}

#[test]
fn committed_todo_and_dossier_changes_keep_the_stamp_fresh() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let stamp = repo.head_sha().unwrap();

    write(&fx.main, "TODO.md", "todo, updated\n");
    write(&fx.main, "TODO-archive.md", "archive\n");
    write(
        &fx.main,
        "DOSSIER/decisions/DEC-002.md",
        "another decision\n",
    );
    commit_all(&fx.main, "tracker update");

    assert_ne!(repo.head_sha().unwrap(), stamp);
    assert_eq!(
        repo.changed_paths(&stamp).unwrap(),
        vec!["DOSSIER/decisions/DEC-002.md", "TODO-archive.md", "TODO.md"]
    );
    assert!(repo.is_fresh(&stamp, &ignore()));
    assert!(repo.stale_paths(&stamp, &ignore()).unwrap().is_empty());
}

#[test]
fn uncommitted_todo_and_dossier_edits_keep_the_stamp_fresh() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let stamp = repo.head_sha().unwrap();

    write(&fx.main, "TODO.md", "todo, edited\n");
    write(&fx.main, "DOSSIER/new-note.md", "untracked note\n");
    assert!(!repo.dirty_paths().unwrap().is_empty());
    assert!(repo.is_fresh(&stamp, &ignore()));
}

#[test]
fn committed_source_change_makes_the_stamp_stale() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let stamp = repo.head_sha().unwrap();

    write(&fx.main, "src/lib.rs", "pub fn changed() {}\n");
    commit_all(&fx.main, "code change");

    assert!(!repo.is_fresh(&stamp, &ignore()));
    assert_eq!(
        repo.stale_paths(&stamp, &ignore()).unwrap(),
        vec!["src/lib.rs"]
    );
}

#[test]
fn uncommitted_source_change_makes_the_stamp_stale() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let stamp = repo.head_sha().unwrap();

    write(&fx.main, "src/lib.rs", "pub fn edited() {}\n");
    assert!(!repo.is_fresh(&stamp, &ignore()));
    assert_eq!(
        repo.stale_paths(&stamp, &ignore()).unwrap(),
        vec!["src/lib.rs"]
    );
}

#[test]
fn untracked_source_file_makes_the_stamp_stale() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let stamp = repo.head_sha().unwrap();

    write(&fx.main, "src/extra.rs", "pub fn extra() {}\n");
    assert!(!repo.is_fresh(&stamp, &ignore()));
}

#[test]
fn stale_paths_report_only_the_paths_outside_clean_ignore() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let stamp = repo.head_sha().unwrap();

    write(&fx.main, "TODO.md", "todo, updated\n");
    write(&fx.main, "src/lib.rs", "pub fn committed() {}\n");
    commit_all(&fx.main, "mixed commit");
    write(&fx.main, "src/dirty.rs", "pub fn dirty() {}\n");
    write(&fx.main, "DOSSIER/x.md", "note\n");

    assert_eq!(
        repo.stale_paths(&stamp, &ignore()).unwrap(),
        vec!["src/dirty.rs", "src/lib.rs"]
    );
    assert!(!repo.is_fresh(&stamp, &ignore()));
}

#[test]
fn tracker_commit_is_stale_when_clean_ignore_is_empty() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let stamp = repo.head_sha().unwrap();

    write(&fx.main, "TODO.md", "todo, updated\n");
    commit_all(&fx.main, "tracker update");

    assert!(!repo.is_fresh(&stamp, &[]));
    assert!(repo.is_fresh(&stamp, &ignore()));
    assert_eq!(repo.stale_paths(&stamp, &[]).unwrap(), vec!["TODO.md"]);
}

#[test]
fn clean_ignore_is_exact_not_a_substring() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let stamp = repo.head_sha().unwrap();

    write(&fx.main, "docs/TODO.md", "not the root todo\n");
    commit_all(&fx.main, "nested todo");
    assert!(!repo.is_fresh(&stamp, &ignore()));
}

#[test]
fn a_change_that_is_reverted_leaves_the_stamp_fresh() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let stamp = repo.head_sha().unwrap();

    write(&fx.main, "src/lib.rs", "pub fn temporary() {}\n");
    commit_all(&fx.main, "change");
    assert!(!repo.is_fresh(&stamp, &ignore()));

    write(&fx.main, "src/lib.rs", "pub fn a() {}\n");
    commit_all(&fx.main, "revert");
    assert!(repo.is_fresh(&stamp, &ignore()));
}

#[test]
fn line_ending_only_rewrite_keeps_the_stamp_fresh() {
    let fx = Fixture::new();
    let repo = fx.repo();
    write(&fx.main, "a.txt", "a\nb\n");
    let stamp = commit_all(&fx.main, "add a.txt");

    write(&fx.main, "a.txt", "a\r\nb\r\n");
    assert!(repo.stale_paths(&stamp, &ignore()).unwrap().is_empty());
    assert!(repo.is_fresh(&stamp, &ignore()));

    commit_all(&fx.main, "crlf rewrite");
    assert_eq!(repo.changed_paths(&stamp).unwrap(), vec!["a.txt"]);
    assert!(repo.stale_paths(&stamp, &ignore()).unwrap().is_empty());
    assert!(repo.is_fresh(&stamp, &ignore()));
}

#[test]
fn content_change_and_untracked_file_are_listed_next_to_a_line_ending_rewrite() {
    let fx = Fixture::new();
    let repo = fx.repo();
    write(&fx.main, "a.txt", "a\nb\n");
    let stamp = commit_all(&fx.main, "add a.txt");

    write(&fx.main, "a.txt", "a\r\nc\r\n");
    assert_eq!(repo.stale_paths(&stamp, &ignore()).unwrap(), vec!["a.txt"]);

    write(&fx.main, "new.txt", "untracked\n");
    assert_eq!(
        repo.stale_paths(&stamp, &ignore()).unwrap(),
        vec!["a.txt", "new.txt"]
    );
    assert!(!repo.is_fresh(&stamp, &ignore()));
}
