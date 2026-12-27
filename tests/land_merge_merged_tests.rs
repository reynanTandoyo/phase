//! Integration tests for `phase land` (T-115, T-116, T-117, T-118, T-119, DEC-037),

#[path = "support/land_1.rs"]
mod support1;
#[path = "support/land_2.rs"]
mod support2;

use phase::cmd::land::squash_message;
use phase::error::EXIT_REFUSED;
use phase::state::PhaseKind;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use support1::*;

/// Sets up GitHub #23 in a fresh fixture: the task branch `t-001` changes
/// app.txt, a later commit on main changes the same line, and the worker merges
/// main into its branch and resolves the conflict with `resolution`. Returns the
/// worktree path and the main commit that was merged in.
fn merged_conflict(env: &TestRepo, resolution: &str) -> (PathBuf, String) {
    let path = env.add_empty_worktree("t-001");
    fs::write(path.join("app.txt"), "branch edit\n").unwrap();
    git(&path, &["commit", "-am", "T-001: edit app"]);
    env.commit_on_main("app.txt", "main edit\n", "T-002: edit app");
    let merged = env.main_sha();

    // The merge stops on the conflict; the worker resolves it and commits the merge.
    let merge = Command::new("git")
        .arg("-C")
        .arg(&path)
        .args(["merge", "--no-edit", "main"])
        .output()
        .unwrap();
    assert!(!merge.status.success(), "the merge should conflict");
    fs::write(path.join("app.txt"), resolution).unwrap();
    git(&path, &["add", "app.txt"]);
    git(
        &path,
        &[
            "commit",
            "--no-edit",
            "-m",
            "Merge branch 'main' into t-001",
        ],
    );
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    (path, merged)
}

/// The parents of `rev` in `dir`, as full SHAs.
fn parents(dir: &Path, rev: &str) -> Vec<String> {
    git_stdout(dir, &["rev-list", "--parents", "-n", "1", rev])
        .split_whitespace()
        .skip(1)
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_redispatched_task_lands_only_its_own_commit_while_first_worktree_stays_at_target_tip() {
    let env = TestRepo::new();
    // Dispatch record 1: branch t-001 with no commits, sitting at the target tip.
    let wt1 = env.add_empty_worktree("t-001");
    let wt1_before = git_stdout(&wt1, &["rev-parse", "HEAD"]);
    // Dispatch record 2 (dispatch --again): branch t-001-2 with one commit changing only its own file.
    let wt2 = env.add_worktree("t-001-2");
    env.set_state(
        PhaseKind::Code,
        vec![
            record("T-001", &wt1, "t-001"),
            record("T-001", &wt2, "t-001-2"),
        ],
    );
    // Two commits of other tasks land on main meanwhile, changing other files (#21).
    env.commit_on_main("other1.txt", "other 1\n", "T-002: other 1");
    env.commit_on_main("other2.txt", "other 2\n", "T-003: other 2");

    let landed = env.land("T-001", &wt2).unwrap();

    let landed_sha = git_stdout(&wt2, &["rev-parse", "HEAD"]);
    assert_eq!(env.main_sha(), landed_sha);
    assert_eq!(landed.data["sha"].as_str(), Some(landed_sha.as_str()));
    assert_eq!(git_stdout(&wt1, &["rev-parse", "HEAD"]), wt1_before);
    assert_eq!(
        git_stdout(
            env.root(),
            &[
                "diff-tree",
                "--no-commit-id",
                "--name-only",
                "-r",
                &format!("{landed_sha}^"),
                &landed_sha,
            ]
        ),
        "t-001-2.txt"
    );
    let calls = env.todo_calls();
    assert!(
        calls.iter().any(|call| call.starts_with("done T-001 ")
            && call.contains("--dry-run")
            && call.contains(&format!("--commit {landed_sha}"))
            && call.contains("--agent phase-T-001-claude")),
        "{calls:?}"
    );
    assert_eq!(
        fs::canonicalize(env.todo_cwd()).unwrap(),
        fs::canonicalize(&wt2).unwrap()
    );
}

#[test]
fn land_from_linked_worktree_refuses_when_dispatch_record_points_to_another_worktree() {
    let env = TestRepo::new();
    // #21 stale-record scenario: record 2 still names the first worktree, while
    // phase land runs from the second worktree.
    let wt1 = env.add_empty_worktree("t-001");
    let wt2 = env.add_worktree("t-001-2");
    env.set_state(
        PhaseKind::Code,
        vec![
            record("T-001", &wt1, "t-001"),
            record("T-001", &wt1, "t-001"),
        ],
    );
    let main_before = env.main_sha();
    let wt1_before = git_stdout(&wt1, &["rev-parse", "HEAD"]);

    let err = env.land("T-001", &wt2).unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert_eq!(err.code(), "gate_refused");
    let text = err.to_string();
    assert!(text.contains(&wt1.display().to_string()), "{text}");
    assert!(text.contains(&wt2.display().to_string()), "{text}");
    assert!(
        text.contains("points to another worktree of the task"),
        "{text}"
    );
    assert!(
        err.fixes().iter().any(|fix| fix == "phase status"),
        "{:?}",
        err.fixes()
    );
    assert_eq!(env.main_sha(), main_before);
    assert_eq!(git_stdout(&wt1, &["rev-parse", "HEAD"]), wt1_before);
    assert!(
        env.store
            .read_unlocked()
            .unwrap()
            .land_for("T-001")
            .is_none()
    );
    assert!(env.todo_calls().is_empty(), "{:?}", env.todo_calls());
}

#[test]
fn land_from_main_checkout_refuses_a_branch_with_no_commits_without_making_an_empty_commit() {
    let env = TestRepo::new();
    let wt = env.add_empty_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &wt, "t-001")]);
    let main_before = env.main_sha();
    let wt_before = git_stdout(&wt, &["rev-parse", "HEAD"]);

    let err = env.land("T-001", env.root()).unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string().contains(
            "the task branch has no commits of its own; run phase land from the task worktree to land it as a no-change task"
        ),
        "{err}"
    );
    assert_eq!(env.main_sha(), main_before);
    assert_eq!(git_stdout(&wt, &["rev-parse", "HEAD"]), wt_before);
    assert!(
        env.store
            .read_unlocked()
            .unwrap()
            .land_for("T-001")
            .is_none()
    );
    assert!(env.todo_calls().is_empty(), "{:?}", env.todo_calls());
}

#[test]
fn a_branch_that_merged_the_target_to_resolve_a_conflict_lands_with_the_resolution() {
    let env = TestRepo::new();
    let (path, merged) = merged_conflict(&env, "main edit\nbranch edit\n");

    let landed = env.land("T-001", &path).unwrap();

    // main got exactly one task commit on top of the merged main commit, not the merge.
    let landed_sha = git_stdout(&path, &["rev-parse", "HEAD"]);
    assert_eq!(env.main_sha(), landed_sha);
    assert_eq!(parents(env.root(), "main"), vec![merged.clone()]);
    assert_eq!(
        git_stdout(
            env.root(),
            &["rev-list", "--count", &format!("{merged}..main")]
        ),
        "1"
    );
    assert_eq!(
        git_stdout(env.root(), &["log", "-1", "--format=%B", "main"]),
        "T-001: edit app"
    );
    // The commit's tree has the worker's resolution.
    assert_eq!(
        git_stdout(env.root(), &["show", "main:app.txt"]),
        "main edit\nbranch edit"
    );
    assert_eq!(
        fs::read_to_string(env.root().join("app.txt")).unwrap(),
        "main edit\nbranch edit\n"
    );
    // todo done --dry-run and todo done see that one commit.
    let calls = env.todo_calls();
    assert!(
        calls.iter().any(|call| call.starts_with("done T-001 ")
            && call.contains("--dry-run")
            && call.contains(&format!("--commit {landed_sha}"))),
        "{calls:?}"
    );
    assert!(
        calls.iter().any(|call| call.starts_with("done T-001 ")
            && !call.contains("--dry-run")
            && call.contains(&format!("--commit {landed_sha}"))),
        "{calls:?}"
    );
    assert!(
        !landed.human.contains("no repository change"),
        "{}",
        landed.human
    );
}

#[test]
fn a_merged_branch_whose_target_moved_again_elsewhere_lands_with_all_its_own_subjects() {
    let env = TestRepo::new();
    let (path, _) = merged_conflict(&env, "main edit\nbranch edit\n");
    fs::write(path.join("notes.txt"), "more work\n").unwrap();
    git(&path, &["add", "notes.txt"]);
    git(&path, &["commit", "-m", "follow-up notes"]);
    // main moves again after the merge, without touching the same lines.
    env.commit_on_main("other.txt", "other work\n", "T-003: other work");
    let main_before = env.main_sha();

    env.land("T-001", &path).unwrap();

    assert_eq!(parents(env.root(), "main"), vec![main_before.clone()]);
    assert_eq!(
        git_stdout(
            env.root(),
            &["rev-list", "--count", &format!("{main_before}..main")]
        ),
        "1"
    );
    assert_eq!(
        git_stdout(env.root(), &["log", "-1", "--format=%B", "main"]),
        "T-001: edit app\n\nfollow-up notes"
    );
    assert_eq!(
        git_stdout(env.root(), &["show", "main:app.txt"]),
        "main edit\nbranch edit"
    );
    assert_eq!(
        git_stdout(env.root(), &["show", "main:notes.txt"]),
        "more work"
    );
    assert_eq!(
        git_stdout(env.root(), &["show", "main:other.txt"]),
        "other work"
    );
}

#[test]
fn a_merge_that_leaves_no_own_change_lands_as_the_no_change_commit() {
    let env = TestRepo::new();
    // The worker resolves the conflict by taking main's side: nothing of its own is left.
    let (path, merged) = merged_conflict(&env, "main edit\n");

    let landed = env.land("T-001", &path).unwrap();

    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    assert_eq!(parents(env.root(), "main"), vec![merged]);
    assert_eq!(
        git_stdout(env.root(), &["log", "-1", "--format=%s", "main"]),
        "T-001: no repository change (landed by phase land)"
    );
    assert_eq!(
        git_stdout(
            env.root(),
            &[
                "diff-tree",
                "--no-commit-id",
                "--name-only",
                "-r",
                "main^",
                "main"
            ]
        ),
        ""
    );
    assert!(
        landed.human.contains("no repository change"),
        "{}",
        landed.human
    );
}

#[test]
fn a_merge_with_no_own_change_is_refused_from_the_main_checkout_and_the_branch_is_kept() {
    let env = TestRepo::new();
    let (path, _) = merged_conflict(&env, "main edit\n");
    let main_before = env.main_sha();
    let head_before = git_stdout(&path, &["rev-parse", "HEAD"]);

    let err = env.land("T-001", env.root()).unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string()
            .contains("the task branch has no commits of its own"),
        "{err}"
    );
    assert_eq!(env.main_sha(), main_before);
    assert_eq!(git_stdout(&path, &["rev-parse", "HEAD"]), head_before);
    assert!(env.todo_calls().is_empty(), "{:?}", env.todo_calls());
}

#[test]
fn a_branch_without_merge_commits_keeps_its_commits_when_it_lands() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    fs::write(path.join("second.txt"), "second\n").unwrap();
    git(&path, &["add", "second.txt"]);
    git(&path, &["commit", "-m", "t-001: second"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let main_before = env.main_sha();

    env.land("T-001", &path).unwrap();

    assert_eq!(
        git_stdout(
            env.root(),
            &["log", "--format=%s", &format!("{main_before}..main")]
        ),
        "t-001: second\nt-001: work"
    );
}

#[test]
fn the_squash_message_keeps_or_adds_the_task_prefix_and_lists_the_other_subjects() {
    let subjects = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        squash_message("T-001", "main", &subjects(&["T-001: edit app"])),
        "T-001: edit app"
    );
    assert_eq!(
        squash_message("T-001", "main", &subjects(&["T-001 edit app", "more"])),
        "T-001 edit app\n\nmore"
    );
    assert_eq!(
        squash_message(
            "T-001",
            "main",
            &subjects(&["edit app", "T-001: more", "last"])
        ),
        "T-001: edit app\n\nT-001: more\nlast"
    );
    assert_eq!(
        squash_message("T-001", "main", &subjects(&["T-0011: other task"])),
        "T-001: T-0011: other task"
    );
    assert_eq!(
        squash_message("T-001", "main", &[]),
        "T-001: merge of main (squashed by phase land)"
    );
}
