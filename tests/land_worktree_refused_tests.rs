//! Integration tests for `phase land` (T-115, T-116, T-117, T-118, T-119, DEC-037),

#[path = "support/land_1.rs"]
mod support1;
#[path = "support/land_2.rs"]
mod support2;

use phase::cmd::land::resolve;
use phase::error::EXIT_REFUSED;
use phase::state::PhaseKind;
use std::fs;
use support1::*;

#[test]
fn land_resolves_the_task_worktree_from_the_worktree_and_from_the_main_checkout() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    let from_worktree = resolve("T-001", &path).unwrap();
    assert_eq!(from_worktree.worktree.root(), path.as_path());
    assert_eq!(from_worktree.main.root(), env.root());
    assert_eq!(from_worktree.branch, "t-001");
    assert_eq!(from_worktree.target, "main");
    assert_eq!(from_worktree.record.task_id, "T-001");

    let from_main = resolve("t-001", env.root()).unwrap();
    assert_eq!(from_main.worktree.root(), path.as_path());
    assert_eq!(from_main.main.root(), env.root());

    let landed = env.land("T-001", &path).unwrap();
    assert_eq!(landed.data["task"].as_str(), Some("T-001"));
    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
}

#[test]
fn land_finds_the_worktree_from_its_checkout_when_no_path_is_recorded() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    let mut without_path = record("T-001", &path, "t-001");
    without_path.worktree_path = None;
    env.set_state(PhaseKind::Code, vec![without_path]);

    let ctx = resolve("T-001", &path).unwrap();
    assert_eq!(ctx.worktree.root(), path.as_path());

    env.land("T-001", &path).unwrap();
    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
}

#[test]
fn land_is_refused_outside_code() {
    for phase in [
        PhaseKind::Off,
        PhaseKind::Test,
        PhaseKind::Build,
        PhaseKind::LiveTest,
        PhaseKind::Done,
    ] {
        let env = TestRepo::new();
        let path = env.add_worktree("t-001");
        env.set_state(phase, vec![record("T-001", &path, "t-001")]);

        let err = env.land("T-001", &path).unwrap_err();

        assert_eq!(err.exit_code(), EXIT_REFUSED, "{phase}");
        assert_eq!(err.code(), "gate_refused", "{phase}");
        assert!(
            err.to_string()
                .contains(&format!("phase land runs in CODE; the cycle is in {phase}")),
            "{phase}: {err}"
        );
        assert!(err.fixes().iter().any(|fix| fix == "phase status"));
    }
}

#[test]
fn unknown_task_is_refused() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    let err = env.land("T-002", &path).unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string()
            .contains("T-002 was not started by phase dispatch in this cycle"),
        "{err}"
    );
    assert!(err.fixes().iter().any(|fix| fix == "phase status"));

    env.set_state(PhaseKind::Code, Vec::new());
    let err = env.land("T-001", &path).unwrap_err();
    assert!(
        err.to_string()
            .contains("T-001 was not started by phase dispatch in this cycle"),
        "{err}"
    );
}

#[test]
fn dirty_worktree_is_refused_and_names_the_paths() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    fs::write(path.join("notes.txt"), "not committed\n").unwrap();
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    let err = env.land("T-001", &path).unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert_eq!(err.code(), "gate_refused");
    assert!(err.to_string().contains("commit your work first"), "{err}");
    assert!(err.to_string().contains("notes.txt"), "{err}");
}

#[test]
fn wrong_branch_is_refused_and_names_both_branches() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    git(&path, &["checkout", "-b", "other"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    let err = env.land("T-001", &path).unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert_eq!(err.code(), "gate_refused");
    let text = err.to_string();
    assert!(text.contains("branch other"), "{text}");
    assert!(text.contains("branch t-001"), "{text}");
}

#[test]
fn missing_worktree_is_reported_as_not_found() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    fs::remove_dir_all(&path).unwrap();

    let err = env.land("T-001", env.root()).unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(
        err.to_string()
            .contains("cannot find the worktree of T-001"),
        "{err}"
    );
}

#[test]
fn land_is_refused_when_the_main_checkout_is_not_on_the_target() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    git(env.root(), &["checkout", "-b", "other"]);
    let other_before = git_stdout(env.root(), &["rev-parse", "other"]);

    let err = env.land("T-001", &path).unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string().contains("is on branch other, not main"),
        "{err}"
    );
    assert_eq!(
        git_stdout(env.root(), &["rev-parse", "other"]),
        other_before
    );
}

#[test]
fn a_non_conflicting_branch_is_rebased_onto_the_moved_target_and_lands() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    env.commit_on_main("main.txt", "newer main commit\n", "main: newer commit");
    let main_before = env.main_sha();

    env.land("T-001", &path).unwrap();

    // The dry run checked the rebased commit, the one that was fast-forwarded.
    let rebased = git_stdout(&path, &["rev-parse", "HEAD"]);
    assert!(
        env.todo_calls()
            .iter()
            .any(|call| call.contains("--dry-run") && call.contains(&format!("--commit {rebased}"))),
        "{:?}",
        env.todo_calls()
    );
    // The task commit sat on top of the newer main commit, and main now points at it.
    assert_eq!(git_stdout(&path, &["rev-parse", "HEAD^"]), main_before);
    assert_eq!(
        git_stdout(&path, &["log", "-1", "--format=%s"]),
        "t-001: work"
    );
    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    assert!(path.join("main.txt").is_file());
    assert!(path.join("t-001.txt").is_file());
}

#[test]
fn a_conflicting_branch_is_refused_and_its_worktree_is_left_unchanged() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    fs::write(path.join("app.txt"), "branch edit\n").unwrap();
    git(&path, &["commit", "-am", "t-001: edit app"]);
    env.commit_on_main("app.txt", "main edit\n", "main: edit app");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let head_before = git_stdout(&path, &["rev-parse", "HEAD"]);

    let err = env.land("T-001", &path).unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert_eq!(err.code(), "gate_refused");
    let text = err.to_string();
    assert!(
        text.contains(
            "land conflict: t-001 does not rebase cleanly onto main; conflicting files: app.txt; nothing was changed"
        ),
        "{text}"
    );
    let hint = err.hint().unwrap_or_default();
    assert!(
        hint.starts_with(
            "report it to the orchestrator; do not resolve another task's conflict yourself."
        ),
        "{hint}"
    );
    // GitHub #23: the hint says how to resolve it, and that merging the target works too.
    assert!(
        hint.contains("git rebase main, resolve the files, git add them, git rebase --continue, then phase land T-001 again"),
        "{hint}"
    );
    assert!(
        hint.contains("Merging main into the branch works too, because phase land squashes such a branch onto its merge base first"),
        "{hint}"
    );
    assert!(
        err.fixes().iter().any(|fix| fix
            == "todo stuck T-001 --note \"land conflict: app.txt\" --agent phase-T-001-claude"),
        "{:?}",
        err.fixes()
    );

    // The rebase was aborted: same commit, branch still checked out, no
    // rebase in progress, clean work tree, and the branch's own content.
    assert_eq!(git_stdout(&path, &["rev-parse", "HEAD"]), head_before);
    assert_eq!(git_stdout(&path, &["branch", "--show-current"]), "t-001");
    assert_eq!(git_stdout(&path, &["status", "--porcelain"]), "");
    assert!(!git_stdout(&path, &["status"]).contains("rebase in progress"));
    assert_eq!(
        fs::read_to_string(path.join("app.txt")).unwrap(),
        "branch edit\n"
    );
}

#[test]
fn a_failing_land_check_refuses_after_the_rebase_and_leaves_the_target_unchanged() {
    let env = TestRepo::new();
    env.set_land_check("exit 1");
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    env.commit_on_main("main.txt", "newer main commit\n", "main: newer commit");
    let main_before = env.main_sha();

    let err = env.land("T-001", &path).unwrap_err();

    assert_eq!(err.code(), "command_failed");
    assert!(
        err.to_string().contains(
            "land check `exit 1` failed with exit 1 after rebasing onto main; nothing was merged"
        ),
        "{err}"
    );
    assert_eq!(
        err.hint(),
        Some(
            "if the error is in your task's files, fix it, commit and run phase land again; otherwise report it with todo stuck"
        )
    );
    assert!(
        err.fixes().iter().any(|fix| fix == "phase land T-001"),
        "{:?}",
        err.fixes()
    );
    assert_eq!(env.main_sha(), main_before);
}

#[test]
fn a_passing_land_check_runs_in_the_task_worktree_and_lands() {
    let env = TestRepo::new();
    // t-001.txt is tracked only in the task worktree, so this check passes there
    // and fails in the main checkout: it proves where the check runs.
    env.set_land_check("git ls-files --error-unmatch t-001.txt");
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    env.land("T-001", env.root()).unwrap();

    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
}

#[test]
fn a_branch_lands_in_the_main_checkout_and_is_pushed_to_origin() {
    let env = TestRepo::new();
    let origin = env.with_origin();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let branch_sha = git_stdout(&path, &["rev-parse", "HEAD"]);

    let landed = env.land("T-001", &path).unwrap();

    assert_eq!(env.main_sha(), branch_sha);
    assert_eq!(
        git_stdout(env.root(), &["rev-parse", "origin/main"]),
        branch_sha
    );
    assert_eq!(git_stdout(&origin, &["rev-parse", "main"]), branch_sha);
    assert_eq!(landed.command, "land");
    assert_eq!(landed.data["sha"].as_str(), Some(branch_sha.as_str()));
    assert_eq!(landed.data["pushed"].as_bool(), Some(true));
    assert!(landed.data["push_warning"].is_null());
    assert_eq!(
        landed.human,
        format!(
            "Landed T-001: main is now at {} (pushed to origin/main). todo done ok.\nReport to the orchestrator now (Orca: worker_done), then run `phase leave T-001` as your last command.",
            &branch_sha[..8]
        )
    );
}

#[test]
fn a_target_that_moved_after_the_rebase_still_lands() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    // The check runs after the rebase and before the fast-forward. Its first run
    // moves main, so the first fast-forward is refused. The second round rebases
    // onto the moved main, and the check does nothing, so the land goes through.
    env.set_land_check(MOVE_MAIN_ONCE);

    let landed = env.land("T-001", &path).unwrap();

    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    assert_eq!(
        git_stdout(env.root(), &["log", "--format=%s", "-n", "3", "main"]),
        "t-001: work\nmain-moved\ninitial commit"
    );
    assert_eq!(landed.data["pushed"].as_bool(), Some(false));
    assert!(landed.data["push_warning"].is_null());
}
