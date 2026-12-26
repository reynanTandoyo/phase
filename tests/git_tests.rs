//! Integration tests for `phase::git` against real temporary repositories
//! and linked worktrees.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use phase::git::{FfOutcome, RebaseOutcome, Repo, SquashOutcome, normalize_path};
use tempfile::TempDir;

/// Runs git in `dir` with a fixed identity and returns trimmed stdout.
fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Phase Test",
            "-c",
            "user.email=phase@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn write(dir: &Path, relative: &str, content: &str) {
    let path = dir.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

/// Stages everything, commits it and returns the new HEAD SHA.
fn commit_all(dir: &Path, message: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
    git(dir, &["rev-parse", "HEAD"])
}

fn ignore() -> Vec<String> {
    ["TODO.md", "TODO-archive.md", "DOSSIER/"]
        .iter()
        .map(|entry| (*entry).to_string())
        .collect()
}

/// A temporary repository with one commit; linked worktrees are siblings of `main`.
struct Fixture {
    tmp: TempDir,
    main: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let main = tmp.path().join("main");
        fs::create_dir_all(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        // Rebases create commits, and `git()` passes its identity only to its
        // own calls, so the fixture carries one of its own and no machine settings.
        git(&main, &["config", "user.name", "Phase Test"]);
        git(&main, &["config", "user.email", "phase@example.invalid"]);
        git(&main, &["config", "commit.gpgsign", "false"]);
        git(&main, &["config", "core.autocrlf", "false"]);
        write(&main, "README.md", "readme\n");
        write(&main, "TODO.md", "todo\n");
        write(&main, "DOSSIER/decisions/DEC-001.md", "decision\n");
        write(&main, "src/lib.rs", "pub fn a() {}\n");
        commit_all(&main, "initial");
        Self { tmp, main }
    }

    fn repo(&self) -> Repo {
        Repo::discover(&self.main).unwrap()
    }

    /// Adds a linked worktree `name` on a new branch and returns its path.
    fn add_worktree(&self, name: &str, branch: &str) -> PathBuf {
        let path = self.tmp.path().join(name);
        let path_text = path.to_str().unwrap();
        git(
            &self.main,
            &["worktree", "add", "-q", "-b", branch, path_text],
        );
        path
    }

    /// Creates an empty bare repository and adds it to the main checkout as `origin`.
    fn add_origin(&self) -> PathBuf {
        let origin = self.tmp.path().join("origin.git");
        let origin_text = origin.to_str().unwrap();
        git(self.tmp.path(), &["init", "-q", "--bare", origin_text]);
        git(&self.main, &["remote", "add", "origin", origin_text]);
        origin
    }
}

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

#[test]
fn ff_merge_of_a_diverged_branch_is_not_a_fast_forward() {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt-a", "feature-a");
    write(&wt, "src/feature.rs", "pub fn feature() {}\n");
    commit_all(&wt, "feature work");
    write(&fx.main, "README.md", "readme, changed on main\n");
    let main_head = commit_all(&fx.main, "main work");

    let repo = fx.repo();
    assert_eq!(
        repo.ff_merge("feature-a").unwrap(),
        FfOutcome::NotFastForward
    );
    assert_eq!(repo.head_sha().unwrap(), main_head);
    assert!(!fx.main.join("src/feature.rs").exists());
}

#[test]
fn ff_merge_over_a_local_change_to_a_branch_file_gives_local_changes() {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt-a", "feature-a");
    write(&wt, "src/lib.rs", "pub fn from_branch() {}\n");
    commit_all(&wt, "branch change");
    write(&fx.main, "src/lib.rs", "pub fn uncommitted() {}\n");

    let repo = fx.repo();
    let main_head = repo.head_sha().unwrap();
    match repo.ff_merge("feature-a").unwrap() {
        FfOutcome::LocalChanges(message) => {
            assert!(message.contains("would be overwritten"), "{message}");
        }
        other => panic!("expected LocalChanges, got {other:?}"),
    }
    assert_eq!(repo.head_sha().unwrap(), main_head);
    assert_eq!(
        fs::read_to_string(fx.main.join("src/lib.rs")).unwrap(),
        "pub fn uncommitted() {}\n"
    );
}

#[test]
fn ff_merge_of_an_unknown_or_option_like_branch_is_a_git_error() {
    let fx = Fixture::new();
    fx.add_worktree("wt-a", "feature-a");
    let repo = fx.repo();
    assert_eq!(
        repo.ff_merge("no-such-branch").unwrap_err().code(),
        "git_error"
    );
    assert_eq!(repo.ff_merge("--all").unwrap_err().code(), "git_error");
}

#[test]
fn upstream_is_none_without_a_remote_or_an_upstream() {
    let fx = Fixture::new();
    fx.add_worktree("wt-a", "feature-a");
    let repo = fx.repo();
    assert_eq!(repo.upstream("main"), None);
    assert_eq!(repo.upstream("feature-a"), None);
    assert_eq!(repo.upstream("no-such-branch"), None);
    assert_eq!(repo.upstream("--all"), None);
}

#[test]
fn upstream_is_origin_main_after_a_push_with_u() {
    let fx = Fixture::new();
    fx.add_origin();
    git(&fx.main, &["push", "-q", "-u", "origin", "main"]);

    assert_eq!(
        fx.repo().upstream("main"),
        Some(("origin".to_string(), "main".to_string()))
    );
}

#[test]
fn push_updates_the_remote_branch() {
    let fx = Fixture::new();
    let origin = fx.add_origin();
    git(&fx.main, &["push", "-q", "-u", "origin", "main"]);

    write(&fx.main, "src/lib.rs", "pub fn pushed() {}\n");
    let head = commit_all(&fx.main, "pushed work");
    fx.repo().push("origin", "main").unwrap();

    assert_eq!(git(&origin, &["rev-parse", "main"]), head);
}

#[test]
fn push_to_a_missing_remote_or_an_option_like_name_is_an_error() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let missing = repo.push("no-such-remote", "main").unwrap_err();
    assert!(!missing.is_empty());
    assert!(repo.push("--receive-pack=x", "main").is_err());
}

/// The query ASM-002 is about, as one command line for a shell to run.
#[cfg(windows)]
const COMMON_DIR_LINE: &str = "git rev-parse --path-format=absolute --git-common-dir";

/// Canonical spelling of an existing path, so that every spelling of one folder compares equal.
#[cfg(windows)]
fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path)
        .unwrap_or_else(|error| panic!("{} cannot be canonicalized: {error}", path.display()))
}

/// Canonical form of the first line a finished shell run printed, which must be the common dir.
#[cfg(windows)]
fn printed_common_dir(output: std::process::Output, label: &str) -> PathBuf {
    assert!(
        output.status.success(),
        "{label} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let printed = String::from_utf8_lossy(&output.stdout).trim().to_string();
    assert!(!printed.is_empty(), "{label} printed no common dir");
    canonical(Path::new(&printed))
}

/// ASM-002: a linked worktree reports the same git common dir whichever shell runs git,
/// and phase's own discovery agrees with it from both checkouts.
#[cfg(windows)]
#[test]
fn linked_worktree_common_dir_is_the_same_in_every_shell() -> Result<(), phase::error::PhaseError> {
    let fx = Fixture::new();
    let wt = fx.add_worktree("wt", "wt");
    let expected = canonical(&fx.main.join(".git"));

    let direct = Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(&wt)
        .output()
        .unwrap();
    assert_eq!(printed_common_dir(direct, "git"), expected);

    let cmd = Command::new("cmd.exe")
        .args(["/D", "/S", "/C", COMMON_DIR_LINE])
        .current_dir(&wt)
        .output()
        .unwrap();
    assert_eq!(printed_common_dir(cmd, "cmd.exe"), expected);

    match Command::new("pwsh")
        .args(["-NoProfile", "-NonInteractive", "-Command", COMMON_DIR_LINE])
        .current_dir(&wt)
        .output()
    {
        Ok(output) => assert_eq!(printed_common_dir(output, "pwsh"), expected),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            println!("note: pwsh is not on PATH, skipping the PowerShell variant");
        }
        Err(error) => panic!("cannot start pwsh: {error}"),
    }

    assert_eq!(canonical(Repo::discover(&wt)?.common_dir()), expected);
    assert_eq!(canonical(Repo::discover(&fx.main)?.common_dir()), expected);
    Ok(())
}

#[test]
fn paths_between_lists_both_sides_of_a_rename_and_deleted_files() {
    let fx = Fixture::new();
    let from = git(&fx.main, &["rev-parse", "HEAD"]);
    git(&fx.main, &["mv", "src/lib.rs", "src/moved.rs"]);
    fs::remove_file(fx.main.join("README.md")).unwrap();
    let to = commit_all(&fx.main, "move and delete");

    let paths = fx.repo().paths_between(&from, &to).unwrap();

    assert_eq!(paths, ["README.md", "src/lib.rs", "src/moved.rs"]);
    assert!(fx.repo().paths_between(&to, &to).unwrap().is_empty());
}

#[test]
fn is_ancestor_and_commit_sha_answer_for_contained_and_unknown_commits() {
    let fx = Fixture::new();
    let first = git(&fx.main, &["rev-parse", "HEAD"]);
    write(&fx.main, "README.md", "changed\n");
    let second = commit_all(&fx.main, "second");
    let repo = fx.repo();

    assert!(repo.is_ancestor(&first, "refs/heads/main").unwrap());
    assert!(repo.is_ancestor(&second, &second).unwrap());
    assert!(!repo.is_ancestor(&second, &first).unwrap());
    assert!(repo.is_ancestor("no-such-branch", &first).is_err());

    assert_eq!(repo.commit_sha(&second[..10]).unwrap(), second);
    assert_eq!(repo.commit_sha("main~1").unwrap(), first);
    assert!(repo.commit_sha("no-such-commit").is_err());
    assert!(repo.commit_sha("--all").is_err());
}

#[test]
fn move_branch_to_moves_the_branch_and_keeps_a_local_change_safe() {
    let fx = Fixture::new();
    let first = git(&fx.main, &["rev-parse", "HEAD"]);
    write(&fx.main, "README.md", "changed\n");
    let second = commit_all(&fx.main, "second");
    let repo = fx.repo();

    write(&fx.main, "README.md", "not committed\n");
    assert!(repo.move_branch_to(&first).is_err());
    assert_eq!(git(&fx.main, &["rev-parse", "main"]), second);
    assert_eq!(
        fs::read_to_string(fx.main.join("README.md")).unwrap(),
        "not committed\n"
    );

    write(&fx.main, "README.md", "changed\n");
    repo.move_branch_to(&first).unwrap();
    assert_eq!(git(&fx.main, &["rev-parse", "main"]), first);
    assert_eq!(
        fs::read_to_string(fx.main.join("README.md")).unwrap(),
        "readme\n"
    );
}
