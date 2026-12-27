//! Integration tests for `phase land` (T-115, T-116, T-117, T-118, T-119, DEC-037),

#[path = "support/land_1.rs"]
mod support1;
#[path = "support/land_2.rs"]
mod support2;

use phase::cmd::land::CleanMainWait;
use phase::error::EXIT_REFUSED;
use phase::state::PhaseKind;
use std::fs;
use std::path::Path;
use std::time::Duration;
use support1::*;

/// The reply of a `todo done` that refuses the task.
const DONE_REFUSED: &str = r#"{"schema":"todo.done.v1","ok":false,"error":{"code":"NOT_CLAIMED","message":"T-001 is not claimed by phase-T-001-claude","task":"T-001"},"warnings":[]}"#;

/// The reply of a `todo done --dry-run` that finds a changed file outside the task's files.
const DRY_RUN_OUT_OF_SCOPE: &str = r#"{"schema":"todo.done.v1","ok":false,"error":{"code":"OUT_OF_SCOPE","message":"T-001 changed files outside its files list: notes.txt","task":"T-001"},"warnings":[]}"#;

/// Writes a check script that appends to `main-moved.txt` in `main` and commits
/// it on every run.
fn install_move_main_script(dir: &Path, main: &Path) -> String {
    let file = main.join("main-moved.txt");
    #[cfg(windows)]
    {
        let script = dir.join("move_main.cmd");
        let content = format!(
            "@echo off\r\n>> \"{file}\" echo tick\r\ngit -C \"{main}\" add main-moved.txt\r\ngit -C \"{main}\" commit -q -m main-moved\r\nexit /b %errorlevel%\r\n",
            file = file.display(),
            main = main.display(),
        );
        fs::write(&script, content).unwrap();
        toml_cmd_path(&script)
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("move_main.sh");
        let content = format!(
            "#!/bin/sh\nprintf 'tick\\n' >> \"{file}\"\ngit -C \"{main}\" add main-moved.txt\ngit -C \"{main}\" commit -q -m main-moved\n",
            file = file.display(),
            main = main.display(),
        );
        fs::write(&script, content).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
        toml_cmd_path(&script)
    }
}

#[test]
fn a_land_gives_up_after_three_rounds_when_the_target_keeps_moving() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    // Commits a non-ignored file to main on every check run (once before the
    // lock and once on each of the three under-lock rounds), so every fast-forward
    // sees a moved target and triggers another round until phase land gives up.
    let cmd = install_move_main_script(env.tmp.path(), env.root());
    env.set_land_check(&cmd);
    let main_before = env.main_sha();

    let err = env.land("T-001", &path).unwrap_err();

    assert_eq!(err.code(), "command_failed");
    assert!(
        err.to_string()
            .contains("the target branch kept moving; run phase land again"),
        "{err}"
    );
    // One commit during the pre-lock check plus one per round under the lock (4),
    // and the task commit is not on main.
    assert_eq!(
        git_stdout(
            env.root(),
            &["rev-list", "--count", &format!("{main_before}..main")]
        ),
        "4"
    );
    assert_ne!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
}

#[test]
fn a_local_change_in_the_main_checkout_to_a_file_the_branch_changes_is_refused() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    fs::write(path.join("app.txt"), "branch edit\n").unwrap();
    git(&path, &["commit", "-am", "t-001: edit app"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    fs::write(env.root().join("app.txt"), "local edit\n").unwrap();
    let main_before = env.main_sha();

    let wait = CleanMainWait {
        retry_interval: Duration::from_millis(20),
        wait_limit: Duration::from_millis(60),
    };
    let err = env.land_with_wait("T-001", &path, wait).unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string()
            .contains("the main checkout has uncommitted changes in files this task changes:"),
        "{err}"
    );
    assert!(err.to_string().contains("app.txt"), "{err}");
    assert!(
        err.fixes().iter().any(|fix| fix == "git status"),
        "{:?}",
        err.fixes()
    );
    assert_eq!(env.main_sha(), main_before);
    assert_eq!(
        fs::read_to_string(env.root().join("app.txt")).unwrap(),
        "local edit\n"
    );
}

#[test]
fn a_push_failure_still_lands_and_sets_the_push_warning() {
    let env = TestRepo::new();
    env.with_origin();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    // origin keeps the upstream of main, but its path does not exist, so the push fails.
    env.set_origin_url(&env.tmp.path().join("missing.git"));
    let branch_sha = git_stdout(&path, &["rev-parse", "HEAD"]);

    let landed = env.land("T-001", &path).unwrap();

    assert_eq!(env.main_sha(), branch_sha);
    assert_eq!(landed.data["pushed"].as_bool(), Some(false));
    let warning = landed.data["push_warning"]
        .as_str()
        .expect("a push warning");
    assert!(warning.starts_with("push to origin failed: "), "{warning}");
    assert!(
        landed
            .human
            .contains("(not pushed: push to origin failed: "),
        "{}",
        landed.human
    );
}

#[test]
fn main_checkout_is_never_the_task_worktree() {
    let env = TestRepo::new();
    let root = env.root().to_path_buf();
    env.set_state(PhaseKind::Code, vec![record("T-001", &root, "main")]);

    let err = env.land("T-001", &root).unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string()
            .contains("cannot find the worktree of T-001"),
        "{err}"
    );
}

#[test]
fn a_land_records_the_commit_runs_todo_done_and_puts_phase_leave_first() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let branch_sha = git_stdout(&path, &["rev-parse", "HEAD"]);

    let landed = env.land("T-001", &path).unwrap();

    assert_eq!(landed.next, vec!["phase leave T-001".to_owned()]);
    assert_eq!(
        landed.human,
        format!(
            "Landed T-001: main is now at {} (no upstream). todo done ok.\nReport to the orchestrator now (Orca: worker_done), then run `phase leave T-001` as your last command.",
            &branch_sha[..8]
        )
    );

    // state.json holds one land record with the landed commit, not yet left.
    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.lands.len(), 1);
    let land_record = state.land_for("T-001").expect("the land is recorded");
    assert_eq!(land_record.sha, branch_sha);
    assert!(land_record.left_at.is_none());
    chrono::DateTime::parse_from_rfc3339(&land_record.at).expect("an RFC 3339 time");

    // The journal has one land entry, written under the worker's agent name.
    let journal = fs::read_to_string(env.store.journal_path()).unwrap();
    let entry = journal
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|entry| entry["action"] == "land")
        .expect("a land journal entry");
    assert_eq!(entry["agent"], "phase-T-001-claude");
    assert_eq!(entry["details"]["task"], "T-001");
    assert_eq!(entry["details"]["branch"], "t-001");
    assert_eq!(entry["details"]["target"], "main");
    assert_eq!(entry["details"]["sha"], branch_sha.as_str());
    assert_eq!(entry["details"]["pushed"], false);

    // todo done --dry-run ran first, with the same arguments as the real todo done.
    let calls = env.todo_calls();
    let dry_run = calls
        .iter()
        .position(|call| call.starts_with("done T-001 ") && call.contains("--dry-run"))
        .expect("todo done --dry-run was run");
    assert!(
        calls[dry_run].contains(&format!("--commit {branch_sha}")),
        "{}",
        calls[dry_run]
    );
    assert!(
        calls[dry_run].contains("--agent phase-T-001-claude"),
        "{}",
        calls[dry_run]
    );
    assert!(
        calls[dry_run].contains("--defer-verify"),
        "{}",
        calls[dry_run]
    );

    // todo done ran from the worktree, with the commit, the agent name and the deferred check.
    let done_at = calls
        .iter()
        .position(|call| call.starts_with("done T-001 ") && !call.contains("--dry-run"))
        .expect("todo done was run");
    assert!(dry_run < done_at, "the dry run comes first: {calls:?}");
    let done = &calls[done_at];
    assert!(done.contains(&format!("--commit {branch_sha}")), "{done}");
    assert!(done.contains("--agent phase-T-001-claude"), "{done}");
    assert!(done.contains("landed by phase land"), "{done}");
    assert!(done.contains("--defer-verify"), "{done}");
    assert_eq!(
        fs::canonicalize(env.todo_cwd()).unwrap(),
        fs::canonicalize(&path).unwrap()
    );
    // The --no-verify --force fallback for old todo is gone (DEC-038).
    assert!(
        calls.iter().all(|call| !call.contains("--no-verify")),
        "{calls:?}"
    );
}

#[test]
fn a_refused_todo_done_keeps_the_land_and_names_the_todo_done_command() {
    let mut env = TestRepo::new();
    env.set_todo_done_reply(DONE_REFUSED, 1);
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let branch_sha = git_stdout(&path, &["rev-parse", "HEAD"]);

    let err = env.land("T-001", &path).unwrap_err();

    let expected = format!(
        "todo done T-001 --commit {branch_sha} --agent phase-T-001-claude --note \"landed by phase land\" --defer-verify"
    );
    assert!(
        err.fixes().iter().any(|fix| fix == &expected),
        "{:?}",
        err.fixes()
    );
    // The commit is already on main and recorded, so only todo done is left to run.
    assert_eq!(env.main_sha(), branch_sha);
    let state = env.store.read_unlocked().unwrap();
    assert_eq!(
        state.land_for("T-001").map(|land| land.sha.as_str()),
        Some(branch_sha.as_str())
    );
}

#[test]
fn a_refused_todo_dry_run_refuses_the_land_before_the_target_moves_or_is_pushed() {
    let mut env = TestRepo::new();
    let origin = env.with_origin();
    env.set_todo_dry_run_reply(DRY_RUN_OUT_OF_SCOPE, 1);
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let main_before = env.main_sha();

    let err = env.land("T-001", &path).unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string().contains(
            "todo done --dry-run refused T-001: T-001 changed files outside its files list: notes.txt; nothing was merged"
        ),
        "{err}"
    );
    assert_eq!(
        err.hint(),
        Some(
            "fix what todo reports (for example add the file to the task's files with todo set, if the orchestrator agrees), then run phase land again"
        )
    );
    assert!(
        err.fixes().iter().any(|fix| fix == "phase land T-001"),
        "{:?}",
        err.fixes()
    );
    // The local target and origin are untouched, nothing is recorded, and the
    // real todo done never ran.
    assert_eq!(env.main_sha(), main_before);
    assert_eq!(git_stdout(&origin, &["rev-parse", "main"]), main_before);
    assert!(
        env.store
            .read_unlocked()
            .unwrap()
            .land_for("T-001")
            .is_none()
    );
    let calls = env.todo_calls();
    assert!(
        calls
            .iter()
            .any(|call| call.starts_with("done T-001 ") && call.contains("--dry-run")),
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .all(|call| !call.starts_with("done T-001 ") || call.contains("--dry-run")),
        "{calls:?}"
    );
}
