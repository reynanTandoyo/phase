//! Integration tests for a follow-up of a landed task with `phase land` (T-460).

#[path = "support/land_1.rs"]
mod support1;

use phase::error::EXIT_REFUSED;
use phase::state::PhaseKind;
use std::fs;
use std::path::{Path, PathBuf};
use support1::*;

/// The reply of a `todo done` that refuses a task its worker does not hold.
const DONE_NOT_CLAIMED: &str = r#"{"schema":"todo.done.v1","ok":false,"error":{"code":"NOT_CLAIMED","message":"T-001 is not claimed","task":"T-001"},"warnings":[]}"#;

/// The reply of `todo show` for T-001 with `status`. It is also a good reply for
/// `todo note` and `todo done`, so the fake can give it for every call.
fn shown(status: &str) -> String {
    format!(
        r#"{{"schema":"todo.show.v1","ok":true,"data":{{"id":"T-001","title":"Work","status":"{status}","files":"extra.txt, docs/"}},"warnings":[]}}"#
    )
}

/// A repository in CODE whose task T-001 has landed and is done in todo.
/// Returns it with the task worktree.
fn landed() -> (TestRepo, PathBuf) {
    let mut env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    env.land("T-001", &path).unwrap();
    env.set_todo_done_reply(&shown("done"), 0);
    (env, path)
}

/// Commits `file` in the task worktree and returns the new commit.
fn commit(path: &Path, file: &str, content: &str) -> String {
    let full = path.join(file);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, content).unwrap();
    git(path, &["add", file]);
    git(path, &["commit", "-m", "T-001: fix"]);
    git_stdout(path, &["rev-parse", "HEAD"])
}

fn done_calls(env: &TestRepo) -> usize {
    env.todo_calls()
        .iter()
        .filter(|call| call.starts_with("done "))
        .count()
}

fn land_count(env: &TestRepo) -> usize {
    env.store.read_unlocked().unwrap().lands.len()
}

#[test]
fn a_second_commit_lands_as_a_follow_up_with_a_note_and_no_todo_done() {
    let (env, path) = landed();
    let done_before = done_calls(&env);
    // The target moved since the landing, so the fix is rebased.
    env.commit_on_main("other.txt", "other\n", "other work");
    commit(&path, "t-001.txt", "fixed\n");

    let report = env.land("T-001", &path).unwrap();

    let sha = git_stdout(&path, &["rev-parse", "HEAD"]);
    let short = &sha[..8];
    assert_eq!(env.main_sha(), sha);
    assert_eq!(report.data["follow_up"], true);
    assert!(report.data["note_warning"].is_null());
    assert_eq!(report.next, vec!["phase leave T-001".to_owned()]);
    assert!(
        report.human.starts_with(&format!(
            "Landed a follow-up of T-001: main is now at {short}"
        )),
        "{}",
        report.human
    );
    assert_eq!(done_calls(&env), done_before);

    let calls = env.todo_calls();
    let note = calls
        .iter()
        .find(|call| call.starts_with("note T-001 "))
        .expect("todo note was run");
    assert!(
        note.contains(&format!("follow-up {short}: landed by phase land")),
        "{note}"
    );
    assert!(note.contains("--agent phase-T-001-claude"), "{note}");

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.lands.len(), 2);
    assert_eq!(state.land_for("T-001").unwrap().sha, sha);
    let journal = env.store.read_journal().unwrap();
    let lands: Vec<_> = journal
        .iter()
        .filter(|entry| entry.action == "land")
        .collect();
    assert_eq!(lands.len(), 2);
    assert!(lands[0].details.get("follow_up").is_none());
    assert_eq!(lands[1].details["follow_up"], true);
    assert_eq!(lands[1].details["sha"], sha.as_str());
}

#[test]
fn a_file_outside_the_task_is_refused_and_nothing_moves() {
    let (env, path) = landed();
    env.commit_on_main("other.txt", "other\n", "other work");
    let main_before = env.main_sha();
    commit(&path, "docs/guide.md", "in a folder of the task\n");
    let head = commit(&path, "app.txt", "outside\n");

    let err = env.land("T-001", &path).unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(
        err.to_string().contains("outside the task: app.txt;"),
        "{err}"
    );
    assert!(
        err.fixes()
            .iter()
            .any(|fix| fix.starts_with("todo set T-001 --add-files \"app.txt\" --note ")),
        "{:?}",
        err.fixes()
    );
    assert_eq!(env.main_sha(), main_before);
    assert_eq!(git_stdout(&path, &["rev-parse", "HEAD"]), head);
    assert_eq!(land_count(&env), 1);
}

#[test]
fn files_of_every_commit_of_the_first_landing_and_of_the_task_are_allowed() {
    let mut env = TestRepo::new();
    let path = env.add_worktree("t-001");
    commit(&path, "second.txt", "second commit of the first landing\n");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    env.land("T-001", &path).unwrap();
    env.set_todo_done_reply(&shown("done"), 0);
    // t-001.txt is from the first of the two landed commits.
    commit(&path, "t-001.txt", "fixed\n");
    commit(&path, "extra.txt", "a file of the task\n");
    let sha = commit(&path, "docs/guide.md", "in a folder of the task\n");

    env.land("T-001", &path).unwrap();

    assert_eq!(env.main_sha(), sha);
}

#[test]
fn a_branch_without_a_new_commit_is_refused() {
    let (env, path) = landed();
    let main_before = env.main_sha();

    let err = env.land("T-001", &path).unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert_eq!(
        err.to_string(),
        format!(
            "T-001 has landed already at {}; commit the fix on the task branch and run phase land T-001 again; do not reopen the task",
            &main_before[..8]
        )
    );
    assert_eq!(env.main_sha(), main_before);
    assert_eq!(land_count(&env), 1);
}

#[test]
fn two_follow_ups_in_a_row_land_and_leave_removes_the_branch() {
    let (env, path) = landed();
    commit(&path, "t-001.txt", "fix one\n");
    env.land("T-001", &path).unwrap();
    let sha = commit(&path, "t-001.txt", "fix two\n");
    env.land("T-001", &path).unwrap();
    assert_eq!(env.main_sha(), sha);
    assert_eq!(land_count(&env), 3);

    env.leave("T-001", env.root(), Some(env.no_orca.as_os_str()))
        .unwrap();

    assert!(!path.exists());
    assert_eq!(git_stdout(env.root(), &["branch", "--list", "t-001"]), "");
    let err = env.land("T-001", env.root()).unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert_eq!(env.main_sha(), sha);
    assert_eq!(land_count(&env), 3);
}

#[test]
fn a_failing_todo_note_is_a_warning() {
    let (mut env, path) = landed();
    env.todo = fail_note(env.tmp.path(), &env.todo);
    let sha = commit(&path, "t-001.txt", "fixed\n");

    let report = env.land("T-001", &path).unwrap();

    assert_eq!(env.main_sha(), sha);
    assert_eq!(land_count(&env), 2);
    let warning = report.data["note_warning"].as_str().expect("a warning");
    assert!(warning.contains("todo note T-001 failed"), "{warning}");
    assert!(report.human.contains(warning), "{}", report.human);
}

#[test]
fn a_reopened_task_that_is_not_claimed_names_the_way_out() {
    let (mut env, path) = landed();
    let landed_sha = env.main_sha();
    env.set_todo_done_reply(&shown("open"), 0);
    env.set_todo_dry_run_reply(DONE_NOT_CLAIMED, 1);
    commit(&path, "t-001.txt", "fixed\n");

    let err = env.land("T-001", &path).unwrap_err();

    let hint = err.hint().expect("a hint");
    assert!(
        hint.contains(&format!(
            "do not claim it again, the orchestrator runs todo done T-001 --commit {landed_sha} --defer-verify --agent phase-T-001-claude, then phase land T-001 lands the fix"
        )),
        "{hint}"
    );
    assert_eq!(env.main_sha(), landed_sha);
}

/// Wraps the fake `todo` so that `todo note` fails.
fn fail_note(dir: &Path, todo: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let script = dir.join("todo_no_note.cmd");
        let content = format!(
            "@echo off\r\nif \"%~1\"==\"note\" goto note\r\ncall \"{}\" %*\r\nexit /b %errorlevel%\r\n:note\r\necho no note today 1>&2\r\nexit /b 1\r\n",
            todo.display()
        );
        fs::write(&script, content).unwrap();
        script
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("todo_no_note.sh");
        let content = format!(
            "#!/bin/sh\nif [ \"$1\" = note ]; then echo 'no note today' >&2; exit 1; fi\nexec \"{}\" \"$@\"\n",
            todo.display()
        );
        fs::write(&script, content).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        script
    }
}
