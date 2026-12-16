//! Integration tests for `phase land` (T-115, T-116, T-117, T-118, DEC-037).
//!
//! Every test uses a temporary repository. A land that resolves, rebases, passes
//! the land check and fast-forwards returns the land report. The recording and
//! `todo done` steps are not implemented yet.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use phase::accepted;
use phase::cli::LandArgs;
use phase::cmd::land::{resolve, run_land};
use phase::cmd::{Ctx, Report};
use phase::error::{EXIT_REFUSED, PhaseError};
use phase::git::{Repo, normalize_path};
use phase::state::{CycleState, DispatchRecord, JournalEntry, PhaseKind, StateStore};
use serde_json::json;
use tempfile::TempDir;

/// A land check that commits an empty commit to main the first time it runs and
/// does nothing after that. It runs after the rebase and before the
/// fast-forward, so main moves in between. The syntax works in both cmd and sh,
/// and the relative path reaches the main checkout from the task worktree.
const MOVE_MAIN_ONCE: &str = "git -C ../../repo rev-parse -q --verify refs/heads/moved || (git -C ../../repo branch moved && git -C ../../repo commit --allow-empty -q -m main-moved)";

/// A land check that commits an empty commit to main every time it runs.
const MOVE_MAIN_EACH_TIME: &str = "git -C ../../repo commit --allow-empty -q -m main-moved";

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

    /// Adds a bare `origin` next to the repository, pushes `main` to it and
    /// makes `main` track `origin/main`. Returns the bare repository path.
    fn with_origin(&self) -> PathBuf {
        let origin = self.tmp.path().join("origin.git");
        git(
            self.tmp.path(),
            &["init", "--bare", "-b", "main", origin.to_str().unwrap()],
        );
        git(
            self.root(),
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git(self.root(), &["push", "-u", "origin", "main"]);
        origin
    }

    /// Points `origin` at `url` (the upstream of `main` stays as it is).
    fn set_origin_url(&self, url: &Path) {
        git(
            self.root(),
            &["remote", "set-url", "origin", url.to_str().unwrap()],
        );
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

    /// The commit `main` points at in the main checkout.
    fn main_sha(&self) -> String {
        git_stdout(self.root(), &["rev-parse", "main"])
    }

    /// Runs `phase land <task>` from `dir`.
    fn land(&self, task: &str, dir: &Path) -> Result<Report, PhaseError> {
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
        format!("Landed T-001: main is now at {}.", &branch_sha[..8])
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

#[test]
fn a_land_gives_up_after_three_rounds_when_the_target_keeps_moving() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    env.set_land_check(MOVE_MAIN_EACH_TIME);
    let main_before = env.main_sha();

    let err = env.land("T-001", &path).unwrap_err();

    assert_eq!(err.code(), "command_failed");
    assert!(
        err.to_string()
            .contains("the target branch kept moving; run phase land again"),
        "{err}"
    );
    // One commit per round, three rounds, and the task commit is not on main.
    assert_eq!(
        git_stdout(
            env.root(),
            &["rev-list", "--count", &format!("{main_before}..main")]
        ),
        "3"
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

    let err = env.land("T-001", &path).unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string()
            .contains("the main checkout has uncommitted changes in files this task changes:"),
        "{err}"
    );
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
    assert!(landed.human.contains("\nWarning: push to origin failed: "));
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
