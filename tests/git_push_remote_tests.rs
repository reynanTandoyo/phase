//! Integration tests for `phase::git` against real temporary repositories

#[path = "support/git.rs"]
mod support;

use phase::git::{FfOutcome, Repo};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use support::*;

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
