//! Integration tests for `phase::git` against real temporary repositories

#[path = "support/git.rs"]
mod support;

use phase::git::{FfOutcome, RebaseOutcome, Repo, SquashOutcome, normalize_path};
use std::fs;
use std::path::PathBuf;
use support::*;

/// A worktree `wt-a` on `feature-a` with one own commit, a later main commit on
/// another file, and main merged into the branch. Returns the worktree path and
/// the main commit that was merged in.
fn merged_branch(fx: &Fixture) -> (PathBuf, String) {
    let wt = fx.add_worktree("wt-a", "feature-a");
    write(&wt, "src/feature.rs", "pub fn feature() {}\n");
    commit_all(&wt, "T-001: feature work");
    write(&fx.main, "README.md", "readme, changed on main\n");
    let main_head = commit_all(&fx.main, "main work");
    git(&wt, &["merge", "-q", "--no-edit", "main"]);
    (wt, main_head)
}

#[test]
fn deleted_tracked_file_is_listed_even_after_a_line_ending_rewrite() {
    let fx = Fixture::new();
    let repo = fx.repo();
    write(&fx.main, "a.txt", "a\nb\n");
    let stamp = commit_all(&fx.main, "add a.txt");

    write(&fx.main, "a.txt", "a\r\nb\r\n");
    fs::remove_file(fx.main.join("a.txt")).unwrap();
    assert_eq!(repo.stale_paths(&stamp, &ignore()).unwrap(), vec!["a.txt"]);

    fs::remove_file(fx.main.join("README.md")).unwrap();
    assert_eq!(
        repo.stale_paths(&stamp, &ignore()).unwrap(),
        vec!["README.md", "a.txt"]
    );
}

#[test]
fn line_ending_check_compares_names_with_glob_characters_literally() {
    let fx = Fixture::new();
    let repo = fx.repo();
    write(&fx.main, "a[1].txt", "a\nb\n");
    write(&fx.main, "a1.txt", "a\nb\n");
    let stamp = commit_all(&fx.main, "two similar names");

    // `a[1].txt` has a real change; `a1.txt` only its line endings. A glob
    // match of `a[1].txt` would wrongly read the line-ending file instead.
    write(&fx.main, "a[1].txt", "changed\n");
    write(&fx.main, "a1.txt", "a\r\nb\r\n");
    assert_eq!(
        repo.stale_paths(&stamp, &ignore()).unwrap(),
        vec!["a[1].txt"]
    );
}

#[test]
fn line_ending_check_runs_for_at_most_fifty_paths() {
    let fx = Fixture::new();
    let repo = fx.repo();
    for index in 0..51 {
        write(&fx.main, &format!("crlf/f{index:02}.txt"), "x\ny\n");
    }
    let stamp = commit_all(&fx.main, "51 files");

    for index in 0..50 {
        write(&fx.main, &format!("crlf/f{index:02}.txt"), "x\r\ny\r\n");
    }
    assert!(repo.stale_paths(&stamp, &ignore()).unwrap().is_empty());

    // With 51 candidates the check does not run, so every path is listed.
    write(&fx.main, "crlf/f50.txt", "x\r\ny\r\n");
    assert_eq!(repo.stale_paths(&stamp, &ignore()).unwrap().len(), 51);
}

#[test]
fn unknown_stamp_sha_counts_as_stale() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let unknown = "0123456789abcdef0123456789abcdef01234567";
    assert!(!repo.is_fresh(unknown, &ignore()));
    assert!(repo.stale_paths(unknown, &ignore()).is_err());
    assert!(!repo.is_fresh("--output=x", &ignore()));
}

#[test]
fn freshness_works_inside_a_linked_worktree() {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt-a", "feature-a");
    let wt_repo = Repo::discover(&wt).unwrap();
    let stamp = wt_repo.head_sha().unwrap();

    write(&wt, "TODO.md", "todo in worktree\n");
    commit_all(&wt, "tracker update in worktree");
    assert!(wt_repo.is_fresh(&stamp, &ignore()));

    write(&wt, "src/lib.rs", "pub fn in_worktree() {}\n");
    assert!(!wt_repo.is_fresh(&stamp, &ignore()));
    // The main checkout is untouched by the worktree's edits.
    assert!(fx.repo().is_fresh(&stamp, &ignore()));
}

#[test]
fn worktrees_lists_main_first_and_linked_worktrees() {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt-a", "feature-a");
    let worktrees = fx.repo().worktrees().unwrap();

    assert_eq!(worktrees.len(), 2);
    assert_eq!(worktrees[0].path, normalize_path(&fx.main));
    assert_eq!(worktrees[0].branch.as_deref(), Some("main"));
    assert_eq!(worktrees[1].path, normalize_path(&wt));
    assert_eq!(worktrees[1].branch.as_deref(), Some("feature-a"));
    assert!(worktrees.iter().all(|worktree| !worktree.bare));
}

#[test]
fn worktree_without_new_commits_is_not_unmerged() {
    let fx = Fixture::new();
    fx.add_worktree("wt-a", "feature-a");
    assert!(
        fx.repo()
            .unmerged_worktree_branches("main")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn worktree_with_unmerged_commits_is_reported_until_it_is_merged() {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt-a", "feature-a");
    write(&wt, "src/feature.rs", "pub fn feature() {}\n");
    let feature_head = commit_all(&wt, "feature work");

    let repo = fx.repo();
    let unmerged = repo.unmerged_worktree_branches("main").unwrap();
    assert_eq!(unmerged.len(), 1);
    assert_eq!(unmerged[0].branch.as_deref(), Some("feature-a"));
    assert_eq!(unmerged[0].path, normalize_path(&wt));
    assert_eq!(unmerged[0].head, feature_head);

    git(
        &fx.main,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "merge feature-a",
            "feature-a",
        ],
    );
    assert!(repo.unmerged_worktree_branches("main").unwrap().is_empty());
}

#[test]
fn only_the_unmerged_worktrees_are_reported() {
    let fx = Fixture::new();
    let merged = fx.add_worktree("wt-merged", "merged-branch");
    let open = fx.add_worktree("wt-open", "open-branch");

    write(&merged, "merged.txt", "m");
    commit_all(&merged, "merged work");
    write(&open, "open.txt", "o");
    commit_all(&open, "open work");
    git(
        &fx.main,
        &["merge", "-q", "--no-ff", "-m", "merge", "merged-branch"],
    );

    let unmerged = fx.repo().unmerged_worktree_branches("main").unwrap();
    assert_eq!(unmerged.len(), 1);
    assert_eq!(unmerged[0].branch.as_deref(), Some("open-branch"));
    assert_eq!(unmerged[0].path, normalize_path(&open));
}

#[test]
fn detached_worktree_with_unmerged_commits_is_reported_without_a_branch() {
    let fx = Fixture::new();
    let path = fx.tmp.path().join("wt-detached");
    git(
        &fx.main,
        &["worktree", "add", "-q", "--detach", path.to_str().unwrap()],
    );
    write(&path, "detached.txt", "d");
    let head = commit_all(&path, "detached work");

    let unmerged = fx.repo().unmerged_worktree_branches("main").unwrap();
    assert_eq!(unmerged.len(), 1);
    assert_eq!(unmerged[0].branch, None);
    assert_eq!(unmerged[0].head, head);
}

#[test]
fn unmerged_audit_rejects_unknown_and_option_like_targets() {
    let fx = Fixture::new();
    fx.add_worktree("wt-a", "feature-a");
    let repo = fx.repo();
    assert!(repo.unmerged_worktree_branches("--all").is_err());
    assert!(repo.unmerged_worktree_branches("").is_err());
    assert_eq!(
        repo.unmerged_worktree_branches("no-such-branch")
            .unwrap_err()
            .code(),
        "git_error"
    );
}

#[test]
fn unmerged_audit_works_when_run_from_a_linked_worktree() {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt-a", "feature-a");
    let other = fx.add_worktree("wt-b", "feature-b");
    write(&other, "b.txt", "b");
    commit_all(&other, "b work");

    let unmerged = Repo::discover(&wt)
        .unwrap()
        .unmerged_worktree_branches("main")
        .unwrap();
    assert_eq!(unmerged.len(), 1);
    assert_eq!(unmerged[0].branch.as_deref(), Some("feature-b"));
}

#[test]
fn rebase_onto_replays_the_branch_on_top_of_the_moved_target() {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt-a", "feature-a");
    write(&wt, "src/feature.rs", "pub fn feature() {}\n");
    commit_all(&wt, "feature work");
    write(&fx.main, "README.md", "readme, changed on main\n");
    let main_head = commit_all(&fx.main, "main work");

    let repo = Repo::discover(&wt).unwrap();
    assert_eq!(repo.rebase_onto("main").unwrap(), RebaseOutcome::Rebased);

    assert_eq!(git(&wt, &["rev-parse", "HEAD^"]), main_head);
    assert_eq!(
        fs::read_to_string(wt.join("README.md")).unwrap(),
        "readme, changed on main\n"
    );
    assert!(wt.join("src/feature.rs").exists());
    assert_eq!(repo.current_branch().unwrap().as_deref(), Some("feature-a"));
    assert!(repo.dirty_paths().unwrap().is_empty());
}

#[test]
fn rebase_onto_reports_conflicts_and_leaves_the_branch_as_it_was() {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt-a", "feature-a");
    write(&wt, "src/lib.rs", "pub fn from_branch() {}\n");
    let branch_head = commit_all(&wt, "branch change");
    write(&fx.main, "src/lib.rs", "pub fn from_main() {}\n");
    commit_all(&fx.main, "main change");

    let repo = Repo::discover(&wt).unwrap();
    assert_eq!(
        repo.rebase_onto("main").unwrap(),
        RebaseOutcome::Conflict(vec!["src/lib.rs".to_string()])
    );

    // The abort puts the branch back on its own commit, not a detached rebase HEAD.
    assert_eq!(repo.head_sha().unwrap(), branch_head);
    assert_eq!(repo.current_branch().unwrap().as_deref(), Some("feature-a"));
    assert!(repo.dirty_paths().unwrap().is_empty());
    assert_eq!(
        fs::read_to_string(wt.join("src/lib.rs")).unwrap(),
        "pub fn from_branch() {}\n"
    );
}

#[test]
fn rebase_onto_a_missing_or_option_like_target_is_a_git_error() {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt-a", "feature-a");
    write(&wt, "src/feature.rs", "pub fn feature() {}\n");
    let branch_head = commit_all(&wt, "feature work");

    let repo = Repo::discover(&wt).unwrap();
    let missing = repo.rebase_onto("no-such-branch").unwrap_err();
    assert_eq!(missing.code(), "git_error");
    assert_eq!(repo.rebase_onto("--root").unwrap_err().code(), "git_error");

    // Nothing started, so nothing moved and no rebase is left in progress.
    assert_eq!(repo.head_sha().unwrap(), branch_head);
    assert_eq!(repo.current_branch().unwrap().as_deref(), Some("feature-a"));
    assert!(repo.dirty_paths().unwrap().is_empty());
}

#[test]
fn merge_commits_since_lists_only_the_merges_the_target_lacks() {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt-b", "feature-b");
    write(&wt, "src/b.rs", "pub fn b() {}\n");
    commit_all(&wt, "branch work");
    let plain = Repo::discover(&wt).unwrap();
    assert!(plain.merge_commits_since("main").unwrap().is_empty());

    let (merged_wt, _) = merged_branch(&fx);
    let repo = Repo::discover(&merged_wt).unwrap();
    let merges = repo.merge_commits_since("main").unwrap();
    assert_eq!(merges, vec![git(&merged_wt, &["rev-parse", "HEAD"])]);
    assert_eq!(
        repo.own_commit_subjects("main").unwrap(),
        vec!["T-001: feature work".to_string()]
    );

    assert_eq!(
        repo.merge_commits_since("--all").unwrap_err().code(),
        "git_error"
    );
    assert_eq!(
        repo.merge_commits_since("no-such-branch")
            .unwrap_err()
            .code(),
        "git_error"
    );
}

#[test]
fn merge_base_of_a_merged_branch_is_the_merged_target_commit() {
    let fx = Fixture::new();
    let (wt, main_head) = merged_branch(&fx);
    let repo = Repo::discover(&wt).unwrap();

    assert_eq!(repo.merge_base("HEAD", "main").unwrap(), main_head);
    assert_eq!(
        repo.merge_base("-x", "main").unwrap_err().code(),
        "git_error"
    );
}

#[test]
fn squash_onto_makes_one_commit_with_heads_tree_on_the_base() {
    let fx = Fixture::new();
    let (wt, main_head) = merged_branch(&fx);
    let repo = Repo::discover(&wt).unwrap();
    let tree_before = git(&wt, &["rev-parse", "HEAD^{tree}"]);

    let outcome = repo
        .squash_onto(&main_head, "T-001: feature work\n\nmore")
        .unwrap();

    let SquashOutcome::Squashed(sha) = outcome else {
        panic!("expected a squashed commit, got {outcome:?}");
    };
    assert_eq!(repo.head_sha().unwrap(), sha);
    assert_eq!(
        git(&wt, &["rev-list", "--parents", "-n", "1", "HEAD"]),
        format!("{sha} {main_head}")
    );
    assert_eq!(git(&wt, &["rev-parse", "HEAD^{tree}"]), tree_before);
    assert_eq!(
        git(&wt, &["log", "-1", "--format=%B"]),
        "T-001: feature work\n\nmore"
    );
    // The branch moved, the index and the work tree are unchanged and clean.
    assert_eq!(repo.current_branch().unwrap().as_deref(), Some("feature-a"));
    assert!(repo.dirty_paths().unwrap().is_empty());
    assert!(repo.merge_commits_since("main").unwrap().is_empty());
    assert_eq!(repo.commits_ahead("main").unwrap(), 1);
}

#[test]
fn squash_onto_with_no_change_moves_the_branch_to_the_base() {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt-a", "feature-a");
    write(&wt, "src/lib.rs", "pub fn changed() {}\n");
    commit_all(&wt, "change");
    write(&wt, "src/lib.rs", "pub fn a() {}\n");
    commit_all(&wt, "change back");
    let base = git(&fx.main, &["rev-parse", "main"]);
    let repo = Repo::discover(&wt).unwrap();

    assert_eq!(
        repo.squash_onto("main", "T-001: nothing").unwrap(),
        SquashOutcome::NoChange
    );
    assert_eq!(repo.head_sha().unwrap(), base);
    assert_eq!(repo.current_branch().unwrap().as_deref(), Some("feature-a"));
    assert!(repo.dirty_paths().unwrap().is_empty());
}

#[test]
fn squash_onto_refuses_option_like_bases_and_empty_messages_without_moving() {
    let fx = Fixture::new();
    let (wt, main_head) = merged_branch(&fx);
    let repo = Repo::discover(&wt).unwrap();
    let head_before = repo.head_sha().unwrap();

    assert_eq!(
        repo.squash_onto("--root", "T-001: x").unwrap_err().code(),
        "git_error"
    );
    assert_eq!(
        repo.squash_onto("no-such-branch", "T-001: x")
            .unwrap_err()
            .code(),
        "git_error"
    );
    assert_eq!(
        repo.squash_onto(&main_head, "  ").unwrap_err().code(),
        "git_error"
    );
    assert_eq!(repo.head_sha().unwrap(), head_before);
}

#[test]
fn ff_merge_moves_the_target_to_a_branch_ahead_of_it() {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt-a", "feature-a");
    write(&wt, "src/feature.rs", "pub fn feature() {}\n");
    let feature_head = commit_all(&wt, "feature work");

    let repo = fx.repo();
    assert_eq!(repo.ff_merge("feature-a").unwrap(), FfOutcome::Merged);

    assert_eq!(git(&fx.main, &["rev-parse", "main"]), feature_head);
    assert_eq!(repo.head_sha().unwrap(), feature_head);
    assert!(fx.main.join("src/feature.rs").exists());
    assert!(repo.dirty_paths().unwrap().is_empty());
}
