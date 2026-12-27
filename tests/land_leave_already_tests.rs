//! Integration tests for `phase land` (T-115, T-116, T-117, T-118, T-119, DEC-037),

#[path = "support/land_1.rs"]
mod support1;
#[path = "support/land_2.rs"]
mod support2;

use phase::error::EXIT_REFUSED;
use phase::state::PhaseKind;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use support1::*;

/// A fake `orca` in its own folder. `worktree show` succeeds, and `worktree rm`
/// removes the worktree folder with git, the way Orca removes it, after the
/// call is logged to `orca.log`. Any other call exits 1.
struct FakeOrca {
    dir: PathBuf,
    log: PathBuf,
}

impl FakeOrca {
    /// Writes the fake into `parent/orca-bin`. Its `worktree rm` removes
    /// `worktree`, a linked worktree of the repository at `main`.
    fn install(parent: &Path, main: &Path, worktree: &Path) -> Self {
        let dir = parent.join("orca-bin");
        fs::create_dir_all(&dir).unwrap();
        let fake = Self {
            log: dir.join("orca.log"),
            dir,
        };
        fake.write_script(main, worktree);
        fake
    }

    #[cfg(windows)]
    fn write_script(&self, main: &Path, worktree: &Path) {
        let script = format!(
            "@echo off\r\n>>\"{log}\" echo %*\r\nif /I \"%~1\"==\"worktree\" if /I \"%~2\"==\"show\" exit /b 0\r\nif /I \"%~1\"==\"worktree\" if /I \"%~2\"==\"rm\" goto remove\r\nexit /b 1\r\n:remove\r\ngit -C \"{main}\" worktree remove \"{worktree}\"\r\nexit /b %errorlevel%\r\n",
            log = self.log.display(),
            main = main.display(),
            worktree = worktree.display(),
        );
        fs::write(self.dir.join("orca.cmd"), script).unwrap();
    }

    #[cfg(unix)]
    fn write_script(&self, main: &Path, worktree: &Path) {
        use std::os::unix::fs::PermissionsExt;

        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{log}'\nif [ \"$1\" = worktree ] && [ \"$2\" = show ]; then exit 0; fi\nif [ \"$1\" = worktree ] && [ \"$2\" = rm ]; then git -C '{main}' worktree remove '{worktree}'; exit $?; fi\nexit 1\n",
            log = self.log.display(),
            main = main.display(),
            worktree = worktree.display(),
        );
        let path = self.dir.join("orca");
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A search path that holds only the fake, so it is the `orca` that is found.
    fn search_path(&self) -> &OsStr {
        self.dir.as_os_str()
    }

    /// The arguments of every call the fake received, one call per line.
    fn calls(&self) -> Vec<String> {
        fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

#[test]
fn leave_is_refused_before_the_task_has_landed() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let orca = FakeOrca::install(env.tmp.path(), env.root(), &path);

    let err = env
        .leave("T-001", &path, Some(orca.search_path()))
        .unwrap_err();

    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string().contains("T-001 has not landed yet"),
        "{err}"
    );
    assert!(
        err.fixes().iter().any(|fix| fix == "phase land T-001"),
        "{:?}",
        err.fixes()
    );
    // Nothing was touched: Orca was not called, the worktree stays and no leave is recorded.
    assert!(orca.calls().is_empty(), "{:?}", orca.calls());
    assert!(path.is_dir());
    let state = env.store.read_unlocked().unwrap();
    assert!(state.land_for("T-001").is_none());
}

#[test]
fn leave_after_the_land_records_left_at_and_removes_the_worktree_through_orca() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let orca = FakeOrca::install(env.tmp.path(), env.root(), &path);
    env.land("T-001", &path).unwrap();

    let report = env.leave("T-001", &path, Some(orca.search_path())).unwrap();

    assert_eq!(report.command, "leave");
    assert_eq!(report.data["task"].as_str(), Some("T-001"));
    assert_eq!(report.data["method"].as_str(), Some("orca"));
    assert_eq!(report.data["removed"].as_bool(), Some(true));

    // The fake removed the worktree folder, and Orca's --delete-branch removed t-001.
    assert!(!path.exists());
    assert_eq!(git_stdout(env.root(), &["branch", "--list", "t-001"]), "");

    // The land record says when the worktree left; the record itself is kept.
    let state = env.store.read_unlocked().unwrap();
    let land_record = state.land_for("T-001").expect("the land is still recorded");
    let left_at = land_record.left_at.as_deref().expect("left_at is set");
    chrono::DateTime::parse_from_rfc3339(left_at).expect("an RFC 3339 time");

    // The journal has one leave entry with the method, under the worker's agent name.
    let journal = fs::read_to_string(env.store.journal_path()).unwrap();
    let entry = journal
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|entry| entry["action"] == "leave")
        .expect("a leave journal entry");
    assert_eq!(entry["agent"], "phase-T-001-claude");
    assert_eq!(entry["details"]["task"], "T-001");
    assert_eq!(entry["details"]["method"], "orca");

    // Orca was asked for the worktree and then to remove it with its branch.
    let calls = orca.calls();
    assert!(
        calls.iter().any(|call| call.starts_with("worktree show ")),
        "{calls:?}"
    );
    let removal = calls
        .iter()
        .find(|call| call.starts_with("worktree rm "))
        .expect("orca worktree rm was called");
    assert!(removal.contains("--delete-branch"), "{removal}");
}

#[test]
fn leave_without_orca_removes_the_worktree_and_branch_with_git_from_the_main_checkout() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    env.land("T-001", &path).unwrap();

    let report = env
        .leave("T-001", env.root(), Some(env.no_orca.as_os_str()))
        .unwrap();

    assert_eq!(report.command, "leave");
    assert_eq!(report.data["task"].as_str(), Some("T-001"));
    assert_eq!(report.data["method"].as_str(), Some("git"));
    assert_eq!(report.data["removed"].as_bool(), Some(true));
    assert_eq!(report.human, "Left T-001: worktree and branch removed.");

    // git removed the worktree folder and its branch, and unregistered the worktree.
    assert!(!path.exists());
    assert_eq!(git_stdout(env.root(), &["branch", "--list", "t-001"]), "");
    let listed = git_stdout(env.root(), &["worktree", "list", "--porcelain"]);
    assert_eq!(
        listed
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count(),
        1,
        "only the main checkout is still listed: {listed}"
    );

    // The land record says when the worktree left; the record itself is kept.
    let state = env.store.read_unlocked().unwrap();
    let land_record = state.land_for("T-001").expect("the land is still recorded");
    let left_at = land_record.left_at.as_deref().expect("left_at is set");
    chrono::DateTime::parse_from_rfc3339(left_at).expect("an RFC 3339 time");

    // The journal has one leave entry with the git method, under the worker's agent name.
    let journal = fs::read_to_string(env.store.journal_path()).unwrap();
    let entry = journal
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|entry| entry["action"] == "leave")
        .expect("a leave journal entry");
    assert_eq!(entry["agent"], "phase-T-001-claude");
    assert_eq!(entry["details"]["task"], "T-001");
    assert_eq!(entry["details"]["method"], "git");
    assert!(entry["details"]["scheduled"].is_null(), "{entry}");
    assert!(entry["details"]["waited"].is_null(), "{entry}");
}

#[test]
fn leave_from_the_main_checkout_finishes_a_worktree_that_git_only_half_removed() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    env.land("T-001", &path).unwrap();

    // git lost the worktree: its .git file is gone and the main checkout pruned
    // the entry, but the folder with the worker's files is still there.
    fs::remove_file(path.join(".git")).unwrap();
    git(env.root(), &["worktree", "prune"]);
    assert!(path.join("t-001.txt").is_file());

    let report = env
        .leave("T-001", env.root(), Some(env.no_orca.as_os_str()))
        .unwrap();

    assert_eq!(report.data["task"].as_str(), Some("T-001"));
    assert_eq!(report.data["method"].as_str(), Some("git"));
    assert_eq!(report.data["removed"].as_bool(), Some(true));
    assert!(!path.exists(), "the folder is removed");
    assert_eq!(git_stdout(env.root(), &["branch", "--list", "t-001"]), "");

    // The task counts as left, which is what phase status reports.
    let state = env.store.read_unlocked().unwrap();
    let land_record = state.land_for("T-001").expect("the land is still recorded");
    assert!(land_record.left_at.is_some(), "left_at is set");
}

#[test]
fn leave_deletes_the_branch_when_the_folder_and_the_registration_are_already_gone() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    env.land("T-001", &path).unwrap();

    fs::remove_dir_all(&path).unwrap();
    git(env.root(), &["worktree", "prune"]);

    let report = env
        .leave("T-001", env.root(), Some(env.no_orca.as_os_str()))
        .unwrap();

    assert_eq!(report.data["removed"].as_bool(), Some(true));
    assert!(!path.exists());
    assert_eq!(git_stdout(env.root(), &["branch", "--list", "t-001"]), "");
    let state = env.store.read_unlocked().unwrap();
    let land_record = state.land_for("T-001").expect("the land is still recorded");
    assert!(land_record.left_at.is_some(), "left_at is set");
}

#[test]
fn a_second_leave_after_a_successful_one_reports_already_left_and_changes_nothing() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    env.land("T-001", &path).unwrap();
    env.leave("T-001", env.root(), Some(env.no_orca.as_os_str()))
        .unwrap();
    let journal_before = fs::read_to_string(env.store.journal_path()).unwrap();

    let report = env
        .leave("T-001", env.root(), Some(env.no_orca.as_os_str()))
        .unwrap();

    assert_eq!(report.command, "leave");
    assert_eq!(report.data["task"].as_str(), Some("T-001"));
    assert_eq!(report.data["already_left"].as_bool(), Some(true));
    assert_eq!(report.human, "T-001 already left.");
    let journal_after = fs::read_to_string(env.store.journal_path()).unwrap();
    assert_eq!(journal_before, journal_after, "no journal entry is written");
}

#[test]
fn a_branch_with_no_commits_lands_as_an_empty_commit_under_the_workers_agent() {
    let env = TestRepo::new();
    let path = env.add_empty_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    // Another task lands on main while this no-change task has no commits of its own (#18).
    env.commit_on_main("other.txt", "other work\n", "T-002: other work");
    let main_before = env.main_sha();

    let landed = env.land("T-001", &path).unwrap();

    let landed_sha = git_stdout(&path, &["rev-parse", "HEAD"]);
    assert_ne!(landed_sha, main_before);
    assert_eq!(env.main_sha(), landed_sha);
    assert_eq!(
        git_stdout(
            env.root(),
            &["rev-list", "--count", &format!("{main_before}..main")]
        ),
        "1"
    );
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

    let calls = env.todo_calls();
    assert!(
        calls.iter().any(|call| call.starts_with("done T-001 ")
            && call.contains("--dry-run")
            && call.contains(&format!("--commit {landed_sha}"))
            && call.contains("--agent phase-T-001-claude")),
        "{calls:?}"
    );
    assert!(
        calls.iter().any(|call| call.starts_with("done T-001 ")
            && !call.contains("--dry-run")
            && call.contains(&format!("--commit {landed_sha}"))
            && call.contains("--agent phase-T-001-claude")),
        "{calls:?}"
    );
    let state = env.store.read_unlocked().unwrap();
    assert_eq!(
        state.land_for("T-001").map(|land| land.sha.as_str()),
        Some(landed_sha.as_str())
    );
}

#[test]
fn a_branch_with_no_commits_whose_target_moved_between_rounds_adds_only_one_empty_commit() {
    let env = TestRepo::new();
    let path = env.add_empty_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    env.set_land_check(MOVE_MAIN_ONCE);

    let landed = env.land("T-001", &path).unwrap();

    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    assert_eq!(
        git_stdout(env.root(), &["log", "--format=%s", "-n", "3", "main"]),
        "T-001: no repository change (landed by phase land)\nmain-moved\ninitial commit"
    );
    assert!(
        landed.human.contains("no repository change"),
        "{}",
        landed.human
    );
}
