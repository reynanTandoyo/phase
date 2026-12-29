//! Shared helpers of the `land_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use phase::accepted;
use phase::cli::{LandArgs, LeaveArgs};
use phase::cmd::land::{
    CleanMainWait, run_land_with_progress, run_land_with_todo, run_land_with_wait, run_leave_in,
};
use phase::cmd::{Ctx, Report};
use phase::error::PhaseError;
use phase::git::{Repo, normalize_path};
use phase::state::{CycleState, DispatchRecord, JournalEntry, PhaseKind, StateStore};
use serde_json::json;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

/// The reply of a `todo done` that succeeds.
pub const DONE_OK: &str =
    r#"{"schema":"todo.done.v1","ok":true,"data":{"id":"T-001"},"warnings":[]}"#;

/// A land check that commits an empty commit to main the first time it runs and
/// does nothing after that. It runs after the rebase and before the
/// fast-forward, so main moves in between. The syntax works in both cmd and sh,
/// and the relative path reaches the main checkout from the task worktree.
pub const MOVE_MAIN_ONCE: &str = "git -C ../../repo rev-parse -q --verify refs/heads/moved || (git -C ../../repo branch moved && git -C ../../repo commit --allow-empty -q -m main-moved)";

pub struct TestRepo {
    pub tmp: TempDir,
    pub repo: Repo,
    pub store: StateStore,
    /// The fake `todo` script the land runs for `todo done` and its dry run.
    pub todo: PathBuf,
    /// The reply and exit code of the fake for the real `todo done`.
    pub done_reply: (String, i32),
    /// The reply and exit code of the fake for `todo done --dry-run`.
    pub dry_run_reply: (String, i32),
    /// An empty directory to use as the search path for `orca`: none is found.
    pub no_orca: PathBuf,
}

impl TestRepo {
    pub fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        // A global core.autocrlf=true would check files out with CRLF and
        // break the byte-for-byte content assertions.
        new_repo(
            &root,
            &[
                ("user.name", "Test User"),
                ("user.email", "test@example.com"),
                ("core.autocrlf", "false"),
            ],
        );
        fs::write(root.join("app.txt"), "initial\n").unwrap();
        git(&root, &["add", "app.txt"]);
        git(&root, &["commit", "-m", "initial commit"]);

        let repo = Repo::discover(&root).unwrap();
        let store = StateStore::from_repo(&repo);
        accepted::write_accepted_bytes(&repo, accepted_toml("exit 0").as_bytes()).unwrap();
        let done_reply = (DONE_OK.to_owned(), 0);
        let dry_run_reply = (DONE_OK.to_owned(), 0);
        let todo = install_fake_todo(tmp.path(), (DONE_OK, 0), (DONE_OK, 0));
        let no_orca = tmp.path().join("no-orca");
        fs::create_dir_all(&no_orca).unwrap();
        Self {
            tmp,
            repo,
            store,
            todo,
            done_reply,
            dry_run_reply,
            no_orca,
        }
    }

    /// Makes the fake `todo` answer later `todo done` calls with `reply` and `exit_code`.
    pub fn set_todo_done_reply(&mut self, reply: &str, exit_code: i32) {
        self.done_reply = (reply.to_owned(), exit_code);
        self.reinstall_todo();
    }

    /// Makes the fake `todo` answer later `todo done --dry-run` calls with `reply` and `exit_code`.
    pub fn set_todo_dry_run_reply(&mut self, reply: &str, exit_code: i32) {
        self.dry_run_reply = (reply.to_owned(), exit_code);
        self.reinstall_todo();
    }

    pub fn reinstall_todo(&mut self) {
        self.todo = install_fake_todo(
            self.tmp.path(),
            (&self.done_reply.0, self.done_reply.1),
            (&self.dry_run_reply.0, self.dry_run_reply.1),
        );
    }

    /// The arguments of every call the fake `todo` received, one call per line.
    pub fn todo_calls(&self) -> Vec<String> {
        fs::read_to_string(self.tmp.path().join(TODO_ARGS_FILE))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// The working directory the fake `todo` ran in on its last call.
    pub fn todo_cwd(&self) -> PathBuf {
        let text = fs::read_to_string(self.tmp.path().join(TODO_CWD_FILE)).unwrap();
        PathBuf::from(text.trim())
    }

    pub fn root(&self) -> &Path {
        self.repo.root()
    }

    /// Rewrites the accepted phase.toml so that `land_check_cmd` is `land_check`.
    pub fn set_land_check(&self, land_check: &str) {
        accepted::write_accepted_bytes(&self.repo, accepted_toml(land_check).as_bytes()).unwrap();
    }

    /// Rewrites the accepted phase.toml with no `land_check_cmd` and no presets.
    pub fn clear_land_check(&self) {
        let toml = "target_branch = \"main\"\ntest_cmd = \"echo test\"\nbuild_cmd = \"echo build\"\nlive_check_cmd = \"echo live\"\nclean_cmd = \"echo clean\"\n";
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }

    /// Rewrites the accepted phase.toml with `presets = ["rust"]` and no
    /// owner-configured `land_check_cmd`, so the built-in Rust check applies.
    pub fn use_builtin_rust_land_check(&self) {
        let toml = "presets = [\"rust\"]\ntarget_branch = \"main\"\ntest_cmd = \"echo test\"\nbuild_cmd = \"echo build\"\nlive_check_cmd = \"echo live\"\nclean_cmd = \"echo clean\"\n";
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }

    /// Adds a linked worktree `<tmp>/worktrees/<name>` on a new branch
    /// `<name>` with no commits of its own, and returns its normalized path.
    pub fn add_empty_worktree(&self, name: &str) -> PathBuf {
        let path = self.tmp.path().join("worktrees").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        git(
            self.root(),
            &["worktree", "add", "-b", name, path.to_str().unwrap()],
        );
        normalize_path(&path)
    }

    /// Adds a linked worktree `<tmp>/worktrees/<name>` on a new branch
    /// `<name>` with one commit, and returns its normalized path.
    pub fn add_worktree(&self, name: &str) -> PathBuf {
        let path = self.add_empty_worktree(name);
        fs::write(path.join(format!("{name}.txt")), "work\n").unwrap();
        git(&path, &["add", "."]);
        git(&path, &["commit", "-m", &format!("{name}: work")]);
        path
    }

    /// Adds a bare `origin` next to the repository, pushes `main` to it and
    /// makes `main` track `origin/main`. Returns the bare repository path.
    pub fn with_origin(&self) -> PathBuf {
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
    pub fn set_origin_url(&self, url: &Path) {
        git(
            self.root(),
            &["remote", "set-url", "origin", url.to_str().unwrap()],
        );
    }

    pub fn set_state(&self, phase: PhaseKind, dispatches: Vec<DispatchRecord>) {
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
    pub fn commit_on_main(&self, file: &str, content: &str, message: &str) {
        fs::write(self.root().join(file), content).unwrap();
        git(self.root(), &["add", file]);
        git(self.root(), &["commit", "-m", message]);
    }

    /// The commit `main` points at in the main checkout.
    pub fn main_sha(&self) -> String {
        git_stdout(self.root(), &["rev-parse", "main"])
    }

    /// Runs `phase land <task>` from `dir`, with the fake `todo`.
    pub fn land(&self, task: &str, dir: &Path) -> Result<Report, PhaseError> {
        let ctx = Ctx {
            json: false,
            dir: dir.to_path_buf(),
            quiet: true,
        };
        run_land_with_todo(
            &LandArgs {
                task: task.to_owned(),
                note: None,
                check: false,
                already_landed: None,
            },
            &ctx,
            self.todo.as_os_str(),
        )
    }

    /// Runs `phase land <task>` with custom dirty-main wait timings.
    pub fn land_with_wait(
        &self,
        task: &str,
        dir: &Path,
        wait: CleanMainWait,
    ) -> Result<Report, PhaseError> {
        let ctx = Ctx {
            json: false,
            dir: dir.to_path_buf(),
            quiet: true,
        };
        run_land_with_wait(
            &LandArgs {
                task: task.to_owned(),
                note: None,
                check: false,
                already_landed: None,
            },
            &ctx,
            self.todo.as_os_str(),
            wait,
        )
    }

    /// Runs `phase land <task>` with custom wait timings and collects every
    /// echoed progress line.
    pub fn land_with_progress(
        &self,
        task: &str,
        dir: &Path,
        wait: CleanMainWait,
    ) -> (Result<Report, PhaseError>, Vec<String>) {
        let ctx = Ctx {
            json: false,
            dir: dir.to_path_buf(),
            quiet: true,
        };
        let mut lines = Vec::new();
        let result = run_land_with_progress(
            &LandArgs {
                task: task.to_owned(),
                note: None,
                check: false,
                already_landed: None,
            },
            &ctx,
            self.todo.as_os_str(),
            wait,
            |line| lines.push(line.to_owned()),
        );
        (result, lines)
    }

    /// Runs `phase land <task> --already-landed <commit>` from `dir`.
    pub fn already_landed(
        &self,
        task: &str,
        commit: &str,
        dir: &Path,
    ) -> Result<Report, PhaseError> {
        let ctx = Ctx {
            json: false,
            dir: dir.to_path_buf(),
            quiet: true,
        };
        run_land_with_todo(
            &LandArgs {
                task: task.to_owned(),
                note: None,
                check: false,
                already_landed: Some(commit.to_owned()),
            },
            &ctx,
            self.todo.as_os_str(),
        )
    }

    /// Runs `phase land <task> --check` from `dir`.
    pub fn land_check(&self, task: &str, dir: &Path) -> Result<Report, PhaseError> {
        let ctx = Ctx {
            json: false,
            dir: dir.to_path_buf(),
            quiet: true,
        };
        run_land_with_todo(
            &LandArgs {
                task: task.to_owned(),
                note: None,
                check: true,
                already_landed: None,
            },
            &ctx,
            self.todo.as_os_str(),
        )
    }

    /// Runs `phase leave <task>` from `dir`, with `search_path` as the search
    /// path that holds `orca` (`None`: Orca is not available).
    pub fn leave(
        &self,
        task: &str,
        dir: &Path,
        search_path: Option<&OsStr>,
    ) -> Result<Report, PhaseError> {
        let ctx = Ctx {
            json: false,
            dir: dir.to_path_buf(),
            quiet: true,
        };
        run_leave_in(
            &LeaveArgs {
                task: task.to_owned(),
                wait: false,
            },
            &ctx,
            search_path,
        )
    }
}

/// The file the fake `todo` appends each call's arguments to.
pub const TODO_ARGS_FILE: &str = "todo_args.txt";

/// The file the fake `todo` writes its working directory to on every call.
pub const TODO_CWD_FILE: &str = "todo_cwd.txt";

/// Writes a fake `todo` script into `dir` and returns its path. The script
/// appends each call's arguments to `todo_args.txt` and writes its working
/// directory to `todo_cwd.txt`. `todo done --help` lists `--defer-verify`. A call
/// with `--dry-run` prints `dry_run.0` and exits with `dry_run.1`. Any other call
/// prints `done.0` and exits with `done.1`.
pub fn install_fake_todo(dir: &Path, done: (&str, i32), dry_run: (&str, i32)) -> PathBuf {
    let args_log = dir.join(TODO_ARGS_FILE);
    let cwd_log = dir.join(TODO_CWD_FILE);
    let reply_file = dir.join("todo_reply.txt");
    let dry_run_file = dir.join("todo_dry_run_reply.txt");
    fs::write(&reply_file, done.0).unwrap();
    fs::write(&dry_run_file, dry_run.0).unwrap();

    #[cfg(windows)]
    let script = {
        let path = dir.join("fake_todo.cmd");
        let content = format!(
            "@echo off\r\necho %*>> \"{args}\"\r\ncd > \"{cwd}\"\r\necho %* | findstr /C:\"--help\" >nul\r\nif errorlevel 1 goto dry\r\necho usage: todo done [--defer-verify]\r\nexit /b 0\r\n:dry\r\necho %* | findstr /C:\"--dry-run\" >nul\r\nif errorlevel 1 goto reply\r\ntype \"{dry_run}\"\r\nexit /b {dry_code}\r\n:reply\r\ntype \"{reply}\"\r\nexit /b {code}\r\n",
            args = args_log.display(),
            cwd = cwd_log.display(),
            dry_run = dry_run_file.display(),
            dry_code = dry_run.1,
            reply = reply_file.display(),
            code = done.1,
        );
        fs::write(&path, content).unwrap();
        path
    };

    #[cfg(unix)]
    let script = {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("fake_todo.sh");
        let content = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"{args}\"\npwd > \"{cwd}\"\ncase \"$*\" in\n*--help*)\necho 'usage: todo done [--defer-verify]'\nexit 0\n;;\n*--dry-run*)\ncat \"{dry_run}\"\nexit {dry_code}\n;;\nesac\ncat \"{reply}\"\nexit {code}\n",
            args = args_log.display(),
            cwd = cwd_log.display(),
            dry_run = dry_run_file.display(),
            dry_code = dry_run.1,
            reply = reply_file.display(),
            code = done.1,
        );
        fs::write(&path, content).unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&path, perms).unwrap();
        path
    };

    script
}

/// The accepted phase.toml of the fixture, with `land_check_cmd` set to `land_check`.
pub fn accepted_toml(land_check: &str) -> String {
    format!(
        "target_branch = \"main\"\nland_check_cmd = \"{land_check}\"\ntest_cmd = \"echo test\"\nbuild_cmd = \"echo build\"\nlive_check_cmd = \"echo live\"\nclean_cmd = \"echo clean\"\n"
    )
}

pub fn git(dir: &Path, args: &[&str]) {
    git_stdout(dir, args);
}

/// Runs git in `dir` and returns its trimmed standard output.
pub fn git_stdout(dir: &Path, args: &[&str]) -> String {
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

pub fn record(task_id: &str, path: &Path, branch: &str) -> DispatchRecord {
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
        unconfirmed: false,
    }
}

/// Formats a script path for a TOML double-quoted `land_check_cmd` string.
pub fn toml_cmd_path(path: &Path) -> String {
    #[cfg(windows)]
    {
        path.display().to_string().replace('\\', "\\\\")
    }
    #[cfg(not(windows))]
    {
        path.display().to_string()
    }
}
