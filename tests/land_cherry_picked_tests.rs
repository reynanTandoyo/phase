//! Integration tests for `phase land` (T-115, T-116, T-117, T-118, T-119, DEC-037),

#[path = "support/land_1.rs"]
mod support1;
#[path = "support/land_2.rs"]
mod support2;

use phase::accepted;
use phase::cmd::finish::same_path;
use phase::cmd::land::{CLEAN_MAIN_RETRY_INTERVAL, CLEAN_MAIN_WAIT_LIMIT, CleanMainWait};
use phase::error::PhaseError;
use phase::gates::{DossierInspector, TodoInspector, check_advance};
use phase::state::{DispatchRecord, JournalEntry, PhaseKind};
use phase::todo_cli::TaskInfo;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use support1::*;
use support2::*;

/// The reply of a `todo` that knows T-001 with `status`, for `todo show` and `todo done`.
fn task_reply(status: &str) -> String {
    format!(r#"{{"ok":true,"data":{{"id":"T-001","title":"Task T-001","status":"{status}"}}}}"#)
}

/// A repository whose cycle started at the current commit of main, with the
/// worker's branch t-001 (edits app.txt, adds new.txt, deletes old.txt) in its
/// worktree. todo shows the task with `status`.
fn taken_over_env(status: &str) -> (TestRepo, PathBuf) {
    let mut env = TestRepo::new();
    env.commit_on_main("old.txt", "old\n", "add old.txt");
    env.set_todo_done_reply(&task_reply(status), 0);
    // A land check that would fail shows that none runs.
    env.set_land_check("exit 1");
    let path = env.add_empty_worktree("t-001");
    fs::write(path.join("app.txt"), "worker\n").unwrap();
    fs::write(path.join("new.txt"), "new\n").unwrap();
    fs::remove_file(path.join("old.txt")).unwrap();
    git(&path, &["add", "-A"]);
    git(&path, &["commit", "-m", "T-001: work"]);
    start_cycle(&env, vec![record("T-001", &path, "t-001")]);
    (env, path)
}

/// Puts the state in CODE with `dispatches`, started at the current commit of main.
fn start_cycle(env: &TestRepo, dispatches: Vec<DispatchRecord>) {
    env.set_state(PhaseKind::Code, dispatches);
    let start = env.main_sha();
    let entry = JournalEntry::new("test", "setup", json!({}));
    env.store
        .mutate_locked_with_journal(entry, |state| {
            state.start_sha = Some(start);
            Ok(())
        })
        .unwrap();
}

/// Cherry-picks the tip of t-001 onto a main that moved, as the orchestrator does by hand.
fn cherry_pick(env: &TestRepo) -> String {
    env.commit_on_main("other.txt", "other\n", "other work");
    git(env.root(), &["cherry-pick", "t-001"]);
    env.main_sha()
}

/// Asserts that `err` refuses with `text` and that no land was recorded.
fn assert_not_taken_over(env: &TestRepo, err: &PhaseError, text: &str) {
    assert_eq!(err.code(), "gate_refused", "{err}");
    assert!(err.to_string().contains(text), "{err}");
    let state = env.store.read_unlocked().unwrap();
    assert!(state.land_for("T-001").is_none());
    assert!(
        env.todo_calls()
            .iter()
            .all(|call| !call.starts_with("done ")),
        "{:?}",
        env.todo_calls()
    );
}

/// todo as the CODE gate sees it: T-001 was finished by the orchestrator.
struct FinishedByOrchestrator;

impl TodoInspector for FinishedByOrchestrator {
    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        Ok(TaskInfo {
            id: id.to_owned(),
            title: format!("Task {id}"),
            status: "done".to_owned(),
            done_by: Some("orchestrator".to_owned()),
            ..TaskInfo::default()
        })
    }

    fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        Ok(Vec::new())
    }

    fn max_task_id(&self) -> Result<u32, PhaseError> {
        Ok(1)
    }
}

struct NoDossier;

impl DossierInspector for NoDossier {
    fn findings_for_task(&self, _id: &str) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }
}

/// The blockers of CODE -> TEST that name the task or its branch.
fn code_blockers_of_task(env: &TestRepo) -> Vec<String> {
    let state = env.store.read_unlocked().unwrap();
    let config = accepted::load_accepted(&env.repo).unwrap().unwrap();
    check_advance(
        &state,
        &config,
        &env.repo,
        &FinishedByOrchestrator,
        &NoDossier,
    )
    .unwrap()
    .iter()
    .map(|blocker| format!("{blocker:?}"))
    .filter(|text| text.to_ascii_lowercase().contains("t-001"))
    .collect()
}

/// A dispatch record of T-001 that names neither a branch nor a folder.
fn record_without_branch(path: &Path) -> DispatchRecord {
    let mut bare = record("T-001", path, "unused");
    bare.branch = None;
    bare.worktree_path = None;
    bare
}

#[test]
fn a_cherry_picked_commit_is_accepted_and_then_leave_and_the_code_gate_pass() {
    let (env, path) = taken_over_env("done");
    let origin = env.with_origin();
    let origin_before = git_stdout(&origin, &["rev-parse", "main"]);
    let tip = git_stdout(&path, &["rev-parse", "HEAD"]);
    let sha = cherry_pick(&env);
    assert_ne!(sha, tip);
    assert!(!code_blockers_of_task(&env).is_empty());

    let report = env.already_landed("T-001", &sha[..10], env.root()).unwrap();

    assert_eq!(report.data["sha"], json!(sha));
    assert_eq!(report.data["taken_over"], json!(true));
    assert_eq!(report.data["already_done"], json!(true));
    assert_eq!(report.next, vec!["phase leave T-001".to_owned()]);
    let entry = last_land_journal_entry(&env.store).to_string();
    assert!(entry.contains(r#""taken_over":true"#), "{entry}");
    assert!(entry.contains(&tip), "{entry}");
    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.land_for("T-001").unwrap().sha, sha);
    // Nothing was merged or pushed, and the done task was left as it is.
    assert_eq!(env.main_sha(), sha);
    assert_eq!(git_stdout(&origin, &["rev-parse", "main"]), origin_before);
    assert!(
        env.todo_calls()
            .iter()
            .all(|call| !call.starts_with("done ")),
        "{:?}",
        env.todo_calls()
    );
    assert_eq!(code_blockers_of_task(&env), Vec::<String>::new());

    let left = env
        .leave("T-001", env.root(), Some(env.no_orca.as_os_str()))
        .unwrap();

    assert_eq!(left.data["removed"], json!(true));
    assert!(!path.exists());
    assert_eq!(git_stdout(env.root(), &["branch", "--list", "t-001"]), "");
    assert_eq!(code_blockers_of_task(&env), Vec::<String>::new());
}

#[test]
fn a_taken_over_task_that_is_not_done_is_finished_under_the_workers_agent() {
    let (env, path) = taken_over_env("claimed");
    let sha = cherry_pick(&env);

    let report = env.already_landed("T-001", &sha, &path).unwrap();

    assert_eq!(report.data["already_done"], json!(false));
    let calls = env.todo_calls();
    let done = calls
        .iter()
        .find(|call| {
            call.starts_with("done T-001 ")
                && !call.contains("--dry-run")
                && !call.contains("--help")
        })
        .unwrap_or_else(|| panic!("todo done was not run: {calls:?}"));
    assert!(done.contains(&sha), "{done}");
    assert!(done.contains("--agent phase-T-001-claude"), "{done}");
}

#[test]
fn a_commit_that_misses_a_change_is_refused_with_the_path() {
    let (env, path) = taken_over_env("done");
    let tip = git_stdout(&path, &["rev-parse", "HEAD"]);
    // The orchestrator took everything but the deletion of old.txt.
    git(env.root(), &["cherry-pick", "--no-commit", "t-001"]);
    git(env.root(), &["checkout", "HEAD", "--", "old.txt"]);
    git(env.root(), &["commit", "-m", "T-001: most of the work"]);

    let err = env
        .already_landed("T-001", &env.main_sha(), env.root())
        .unwrap_err();

    assert_not_taken_over(&env, &err, "differing paths: old.txt;");
    assert!(!err.to_string().contains("new.txt"), "{err}");
    assert_eq!(err.fixes(), ["phase land T-001".to_owned()]);
    assert_eq!(git_stdout(&path, &["rev-parse", "HEAD"]), tip);
}

#[test]
fn a_refusal_lists_at_most_ten_differing_paths() {
    let (env, path) = taken_over_env("done");
    for number in 10..22 {
        fs::write(path.join(format!("f{number}.txt")), "work\n").unwrap();
    }
    git(&path, &["add", "-A"]);
    git(&path, &["commit", "-m", "T-001: more files"]);
    // Only the first commit of the branch reached main.
    git(env.root(), &["cherry-pick", "t-001~1"]);

    let err = env
        .already_landed("T-001", &env.main_sha(), env.root())
        .unwrap_err();

    assert_not_taken_over(&env, &err, "f19.txt (and 2 more)");
    assert!(!err.to_string().contains("f20.txt"), "{err}");
}

#[test]
fn a_commit_outside_the_target_or_the_cycle_is_refused() {
    let (env, path) = taken_over_env("done");
    let tip = git_stdout(&path, &["rev-parse", "HEAD"]);

    let err = env.already_landed("T-001", &tip, &path).unwrap_err();
    assert_not_taken_over(&env, &err, "is not on the target branch main");

    let start = env.main_sha();
    let err = env.already_landed("T-001", &start, &path).unwrap_err();
    assert_not_taken_over(&env, &err, "is not newer than the start commit");

    let err = env
        .already_landed("T-001", "no-such-commit", &path)
        .unwrap_err();
    assert_not_taken_over(&env, &err, "is not a commit of this repository");
}

#[test]
fn a_branch_without_changes_does_not_match_any_commit() {
    let env = TestRepo::new();
    let path = env.add_empty_worktree("t-001");
    start_cycle(&env, vec![record("T-001", &path, "t-001")]);
    env.commit_on_main("other.txt", "other\n", "other work");

    let err = env
        .already_landed("T-001", &env.main_sha(), env.root())
        .unwrap_err();

    assert_not_taken_over(&env, &err, "has no changes");
}

#[test]
fn a_record_without_a_branch_lands_and_leaves_from_the_main_checkout() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001-2");
    // The worktree of another task whose ID starts the same does not match.
    env.add_worktree("t-0011");
    env.set_state(PhaseKind::Code, vec![record_without_branch(&path)]);

    env.land("T-001", env.root()).unwrap();

    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.dispatches[0].branch.as_deref(), Some("t-001-2"));
    let recorded = state.dispatches[0].worktree_path.as_deref().unwrap();
    assert!(same_path(Path::new(recorded), &path), "{recorded}");

    env.leave("T-001", env.root(), Some(env.no_orca.as_os_str()))
        .unwrap();
    assert!(!path.exists());
    let again = env
        .leave("T-001", env.root(), Some(env.no_orca.as_os_str()))
        .unwrap();
    assert_eq!(again.data["already_left"], json!(true));
}

#[test]
fn a_record_without_a_branch_is_refused_when_two_worktrees_match() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.add_worktree("t-001-2");
    env.set_state(PhaseKind::Code, vec![record_without_branch(&path)]);
    let before = env.main_sha();

    let err = env.land("T-001", env.root()).unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    let text = err.to_string();
    assert!(text.contains("more than one worktree matches"), "{text}");
    assert!(
        text.contains("(t-001)") && text.contains("(t-001-2)"),
        "{text}"
    );
    assert_eq!(env.main_sha(), before);
}

#[test]
fn clean_main_wait_constants_are_five_seconds_and_ten_minutes() {
    assert_eq!(CLEAN_MAIN_RETRY_INTERVAL, Duration::from_secs(5));
    assert_eq!(CLEAN_MAIN_WAIT_LIMIT, Duration::from_secs(10 * 60));
    let defaults = CleanMainWait::default();
    assert_eq!(defaults.retry_interval, CLEAN_MAIN_RETRY_INTERVAL);
    assert_eq!(defaults.wait_limit, CLEAN_MAIN_WAIT_LIMIT);
}
