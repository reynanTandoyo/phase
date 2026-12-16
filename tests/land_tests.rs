//! Integration tests for `phase land` (T-115, T-116, T-117, DEC-037).
//!
//! Every test uses a temporary repository. The remaining land steps are not
//! implemented yet, so a land that resolves its worktree, rebases and passes
//! the land check ends with the not-implemented error, which these tests use as
//! the success signal.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use phase::accepted;
use phase::cli::LandArgs;
use phase::cmd::Ctx;
use phase::cmd::land::{resolve, run_land};
use phase::error::{EXIT_REFUSED, PhaseError};
use phase::git::{Repo, normalize_path};
use phase::state::{CycleState, DispatchRecord, JournalEntry, PhaseKind, StateStore};
use serde_json::json;
use tempfile::TempDir;

/// The error a land returns once its worktree resolved and rebased.
const NOT_IMPLEMENTED: &str = "phase land: the remaining land steps are not implemented yet";

struct TestRepo {
    tmp: TempDir,
    repo: Repo,
    store: StateStore,
}

impl TestRepo {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-b", "main"]);
        git(&root, &["config", "user.name", "Test User"]);
        git(&root, &["config", "user.email", "test@example.com"]);
        fs::write(root.join("app.txt"), "initial\n").unwrap();
        git(&root, &["add", "app.txt"]);
        git(&root, &["commit", "-m", "initial commit"]);

        let repo = Repo::discover(&root).unwrap();
        let store = StateStore::from_repo(&repo);
        accepted::write_accepted_bytes(&repo, accepted_toml("exit 0").as_bytes()).unwrap();
        Self { tmp, repo, store }
    }

    fn root(&self) -> &Path {
        self.repo.root()
    }

    /// Rewrites the accepted phase.toml so that `land_check_cmd` is `land_check`.
    fn set_land_check(&self, land_check: &str) {
        accepted::write_accepted_bytes(&self.repo, accepted_toml(land_check).as_bytes()).unwrap();
    }

    /// Adds a linked worktree `<tmp>/worktrees/<name>` on a new branch
    /// `<name>` with one commit, and returns its normalized path.
    fn add_worktree(&self, name: &str) -> PathBuf {
        let path = self.tmp.path().join("worktrees").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        git(
            self.root(),
            &["worktree", "add", "-b", name, path.to_str().unwrap()],
        );
        fs::write(path.join(format!("{name}.txt")), "work\n").unwrap();
        git(&path, &["add", "."]);
        git(&path, &["commit", "-m", &format!("{name}: work")]);
        normalize_path(&path)
    }

    fn set_state(&self, phase: PhaseKind, dispatches: Vec<DispatchRecord>) {
        let entry = JournalEntry::new("test", "setup", json!({}));
        self.store
            .mutate_locked_with_journal(entry, |state| {
                *state = CycleState {
                    phase,
                    dispatches,
                    journal_head: state.journal_head.clone(),
                    ..CycleState::default()
                };
                Ok(())
            })
            .unwrap();
    }

    /// Commits `content` to `file` on the main checkout (branch `main`).
    fn commit_on_main(&self, file: &str, content: &str, message: &str) {
        fs::write(self.root().join(file), content).unwrap();
        git(self.root(), &["add", file]);
        git(self.root(), &["commit", "-m", message]);
    }

    /// Runs `phase land <task>` from `dir`; the success value is dropped because
    /// a land that resolves always ends with the not-implemented error.
    fn land(&self, task: &str, dir: &Path) -> Result<(), PhaseError> {
        let ctx = Ctx {
            json: false,
            dir: dir.to_path_buf(),
        };
        run_land(
            &LandArgs {
                task: task.to_owned(),
                note: None,
            },
            &ctx,
        )
        .map(|_| ())
    }
}

/// The accepted phase.toml of the fixture, with `land_check_cmd` set to `land_check`.
fn accepted_toml(land_check: &str) -> String {
    format!(
        "target_branch = \"main\"\nland_check_cmd = \"{land_check}\"\ntest_cmd = \"echo test\"\nbuild_cmd = \"echo build\"\nlive_check_cmd = \"echo live\"\nclean_cmd = \"echo clean\"\n"
    )
}

fn git(dir: &Path, args: &[&str]) {
    git_stdout(dir, args);
}

/// Runs git in `dir` and returns its trimmed standard output.
fn git_stdout(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn record(task_id: &str, path: &Path, branch: &str) -> DispatchRecord {
    DispatchRecord {
        task_id: task_id.to_owned(),
        level: 1,
        runner: "claude".to_owned(),
        model: "claude-haiku-5-5".to_owned(),
        effort: "xhigh".to_owned(),
        agent_name: format!("phase-{task_id}-claude"),
        at: "2026-12-16T12:00:00Z".to_owned(),
        fallback_reason: None,
        worktree_path: Some(path.display().to_string()),
        branch: Some(branch.to_owned()),
    }
}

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

    let land_from_worktree = env.land("T-001", &path).unwrap_err();
    assert_eq!(land_from_worktree.code(), "command_failed");
    assert!(
        land_from_worktree.to_string().contains(NOT_IMPLEMENTED),
        "{land_from_worktree}"
    );
    let land_from_main = env.land("T-001", env.root()).unwrap_err();
    assert!(
        land_from_main.to_string().contains(NOT_IMPLEMENTED),
        "{land_from_main}"
    );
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

    let err = env.land("T-001", &path).unwrap_err();
    assert!(err.to_string().contains(NOT_IMPLEMENTED), "{err}");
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
fn a_non_conflicting_branch_is_rebased_onto_the_moved_target() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    env.commit_on_main("main.txt", "newer main commit\n", "main: newer commit");

    let err = env.land("T-001", &path).unwrap_err();

    assert_eq!(err.code(), "command_failed");
    assert!(err.to_string().contains(NOT_IMPLEMENTED), "{err}");
    // The task commit now sits on top of the newer main commit.
    assert_eq!(
        git_stdout(&path, &["rev-parse", "HEAD^"]),
        git_stdout(env.root(), &["rev-parse", "main"])
    );
    assert_eq!(
        git_stdout(&path, &["log", "-1", "--format=%s"]),
        "t-001: work"
    );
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
    assert_eq!(
        err.hint(),
        Some("report it to the orchestrator; do not resolve another task's conflict yourself")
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
    let main_before = git_stdout(env.root(), &["rev-parse", "main"]);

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
    assert_eq!(git_stdout(env.root(), &["rev-parse", "main"]), main_before);
}

#[test]
fn a_passing_land_check_runs_in_the_task_worktree_and_goes_on() {
    let env = TestRepo::new();
    // t-001.txt is tracked only in the task worktree, so this check passes there
    // and fails in the main checkout: it proves where the check runs.
    env.set_land_check("git ls-files --error-unmatch t-001.txt");
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    let err = env.land("T-001", env.root()).unwrap_err();

    assert_eq!(err.code(), "command_failed");
    assert!(err.to_string().contains(NOT_IMPLEMENTED), "{err}");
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
