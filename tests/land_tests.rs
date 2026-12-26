//! Integration tests for `phase land` (T-115, T-116, T-117, T-118, T-119, DEC-037),
//! `phase leave` through Orca (T-120), `phase leave` with git (T-121) and the
//! leave of a half-removed worktree (T-130).
//!
//! Every test uses a temporary repository. A land that resolves, rebases, passes
//! the land check and fast-forwards records the landed commit, runs `todo done`
//! and returns the land report. `todo` is a fake script, passed to the land as
//! the `TodoCli` program, so no test runs the real `todo`. `orca` is a fake
//! script too, found through the search path that `phase leave` is given. The
//! git removal tests give `phase leave` an empty search path, so no `orca` is found.

use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use phase::accepted;
use phase::cli::{LandArgs, LeaveArgs};
use phase::cmd::finish::same_path;
use phase::cmd::land::{
    CLEAN_MAIN_RETRY_INTERVAL, CLEAN_MAIN_WAIT_LIMIT, CleanMainWait, resolve,
    run_land_with_progress, run_land_with_todo, run_land_with_wait, run_leave_in,
    shared_land_check_target_dir, squash_message,
};
use phase::cmd::status;
use phase::cmd::{Ctx, Report};
use phase::error::{EXIT_REFUSED, PhaseError};
use phase::gates::{DossierInspector, TodoInspector, check_advance};
use phase::git::{Repo, normalize_path};
use phase::lock::FileLock;
use phase::queue::{LandCheckLine, LandLine, Queue, Request, Target};
use phase::state::{CycleState, DispatchRecord, JournalEntry, PhaseKind, StateStore};
use phase::todo_cli::{TaskInfo, TodoCli};
use serde_json::json;
use tempfile::TempDir;

/// The reply of a `todo done` that succeeds.
const DONE_OK: &str = r#"{"schema":"todo.done.v1","ok":true,"data":{"id":"T-001"},"warnings":[]}"#;

/// The reply of a `todo done` that refuses the task.
const DONE_REFUSED: &str = r#"{"schema":"todo.done.v1","ok":false,"error":{"code":"NOT_CLAIMED","message":"T-001 is not claimed by phase-T-001-claude","task":"T-001"},"warnings":[]}"#;

/// The reply of a `todo done --dry-run` that finds a changed file outside the task's files.
const DRY_RUN_OUT_OF_SCOPE: &str = r#"{"schema":"todo.done.v1","ok":false,"error":{"code":"OUT_OF_SCOPE","message":"T-001 changed files outside its files list: notes.txt","task":"T-001"},"warnings":[]}"#;

/// A land check that commits an empty commit to main the first time it runs and
/// does nothing after that. It runs after the rebase and before the
/// fast-forward, so main moves in between. The syntax works in both cmd and sh,
/// and the relative path reaches the main checkout from the task worktree.
const MOVE_MAIN_ONCE: &str = "git -C ../../repo rev-parse -q --verify refs/heads/moved || (git -C ../../repo branch moved && git -C ../../repo commit --allow-empty -q -m main-moved)";

struct TestRepo {
    tmp: TempDir,
    repo: Repo,
    store: StateStore,
    /// The fake `todo` script the land runs for `todo done` and its dry run.
    todo: PathBuf,
    /// The reply and exit code of the fake for the real `todo done`.
    done_reply: (String, i32),
    /// The reply and exit code of the fake for `todo done --dry-run`.
    dry_run_reply: (String, i32),
    /// An empty directory to use as the search path for `orca`: none is found.
    no_orca: PathBuf,
}

impl TestRepo {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-b", "main"]);
        git(&root, &["config", "user.name", "Test User"]);
        git(&root, &["config", "user.email", "test@example.com"]);
        // A global core.autocrlf=true would check files out with CRLF and
        // break the byte-for-byte content assertions.
        git(&root, &["config", "core.autocrlf", "false"]);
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
    fn set_todo_done_reply(&mut self, reply: &str, exit_code: i32) {
        self.done_reply = (reply.to_owned(), exit_code);
        self.reinstall_todo();
    }

    /// Makes the fake `todo` answer later `todo done --dry-run` calls with `reply` and `exit_code`.
    fn set_todo_dry_run_reply(&mut self, reply: &str, exit_code: i32) {
        self.dry_run_reply = (reply.to_owned(), exit_code);
        self.reinstall_todo();
    }

    fn reinstall_todo(&mut self) {
        self.todo = install_fake_todo(
            self.tmp.path(),
            (&self.done_reply.0, self.done_reply.1),
            (&self.dry_run_reply.0, self.dry_run_reply.1),
        );
    }

    /// The arguments of every call the fake `todo` received, one call per line.
    fn todo_calls(&self) -> Vec<String> {
        fs::read_to_string(self.tmp.path().join(TODO_ARGS_FILE))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// The working directory the fake `todo` ran in on its last call.
    fn todo_cwd(&self) -> PathBuf {
        let text = fs::read_to_string(self.tmp.path().join(TODO_CWD_FILE)).unwrap();
        PathBuf::from(text.trim())
    }

    fn root(&self) -> &Path {
        self.repo.root()
    }

    /// Rewrites the accepted phase.toml so that `land_check_cmd` is `land_check`.
    fn set_land_check(&self, land_check: &str) {
        accepted::write_accepted_bytes(&self.repo, accepted_toml(land_check).as_bytes()).unwrap();
    }

    /// Rewrites the accepted phase.toml with no `land_check_cmd` and no presets.
    fn clear_land_check(&self) {
        let toml = "target_branch = \"main\"\ntest_cmd = \"echo test\"\nbuild_cmd = \"echo build\"\nlive_check_cmd = \"echo live\"\nclean_cmd = \"echo clean\"\n";
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }

    /// Rewrites the accepted phase.toml with `presets = ["rust"]` and no
    /// owner-configured `land_check_cmd`, so the built-in Rust check applies.
    fn use_builtin_rust_land_check(&self) {
        let toml = "presets = [\"rust\"]\ntarget_branch = \"main\"\ntest_cmd = \"echo test\"\nbuild_cmd = \"echo build\"\nlive_check_cmd = \"echo live\"\nclean_cmd = \"echo clean\"\n";
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }

    /// Adds a linked worktree `<tmp>/worktrees/<name>` on a new branch
    /// `<name>` with no commits of its own, and returns its normalized path.
    fn add_empty_worktree(&self, name: &str) -> PathBuf {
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
    fn add_worktree(&self, name: &str) -> PathBuf {
        let path = self.add_empty_worktree(name);
        fs::write(path.join(format!("{name}.txt")), "work\n").unwrap();
        git(&path, &["add", "."]);
        git(&path, &["commit", "-m", &format!("{name}: work")]);
        path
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

    /// Runs `phase land <task>` from `dir`, with the fake `todo`.
    fn land(&self, task: &str, dir: &Path) -> Result<Report, PhaseError> {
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
    fn land_with_wait(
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
    fn land_with_progress(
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
    fn already_landed(&self, task: &str, commit: &str, dir: &Path) -> Result<Report, PhaseError> {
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
    fn land_check(&self, task: &str, dir: &Path) -> Result<Report, PhaseError> {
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
    fn leave(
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

/// The file the fake `todo` appends each call's arguments to.
const TODO_ARGS_FILE: &str = "todo_args.txt";
/// The file the fake `todo` writes its working directory to on every call.
const TODO_CWD_FILE: &str = "todo_cwd.txt";

/// Writes a fake `todo` script into `dir` and returns its path. The script
/// appends each call's arguments to `todo_args.txt` and writes its working
/// directory to `todo_cwd.txt`. `todo done --help` lists `--defer-verify`. A call
/// with `--dry-run` prints `dry_run.0` and exits with `dry_run.1`. Any other call
/// prints `done.0` and exits with `done.1`.
fn install_fake_todo(dir: &Path, done: (&str, i32), dry_run: (&str, i32)) -> PathBuf {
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

/// Writes a small check script that records `PHASE_TASK`, `PHASE_CHANGED_FILES`
/// and `PHASE_CHANGED_FILES_PATH` (one per line) into `out` and exits 0.
/// Returns the command string suitable for `land_check_cmd` in `phase.toml`.
fn install_env_dump_script(dir: &Path, out: &Path) -> String {
    #[cfg(windows)]
    {
        let script = dir.join("dump_env.cmd");
        let content = format!(
            "@echo off\r\n> \"{out}\" (\r\n  echo TASK=%PHASE_TASK%\r\n  echo FILES=%PHASE_CHANGED_FILES%\r\n  echo PATH=%PHASE_CHANGED_FILES_PATH%\r\n)\r\nexit /b 0\r\n",
            out = out.display()
        );
        fs::write(&script, content).unwrap();
        // Escape backslashes for TOML double-quoted string.
        script.display().to_string().replace('\\', "\\\\")
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("dump_env.sh");
        let content = format!(
            "#!/bin/sh\nprintf 'TASK=%s\\nFILES=%s\\nPATH=%s\\n' \"$PHASE_TASK\" \"$PHASE_CHANGED_FILES\" \"$PHASE_CHANGED_FILES_PATH\" > \"{out}\"\nexit 0\n",
            out = out.display()
        );
        fs::write(&script, content).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
        script.display().to_string()
    }
}

#[test]
fn land_check_receives_phase_task_and_changed_files() {
    let env = TestRepo::new();
    let dump = env.tmp.path().join("land-env.txt");
    let cmd = install_env_dump_script(env.tmp.path(), &dump);
    env.set_land_check(&cmd);

    let path = env.add_worktree("t-001");
    fs::write(path.join("extra.txt"), "extra\n").unwrap();
    git(&path, &["add", "extra.txt"]);
    git(&path, &["commit", "-m", "t-001: extra"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    env.land("T-001", &path).unwrap();

    let text = fs::read_to_string(&dump).unwrap();
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    assert_eq!(lines[0], "TASK=T-001", "{text}");
    assert_eq!(lines[1], "FILES=extra.txt t-001.txt", "{text}");
    let list_path = lines[2].strip_prefix("PATH=").unwrap();
    assert!(
        list_path.contains("land-changed-T-001.txt"),
        "expected task-named file, got {list_path}"
    );
    let file_content = fs::read_to_string(list_path).unwrap();
    assert_eq!(file_content, "extra.txt\nt-001.txt\n");
}

#[test]
fn land_check_flag_runs_without_moving_target_or_branch_and_sees_uncommitted_file() {
    let env = TestRepo::new();
    let dump = env.tmp.path().join("check-env.txt");
    let cmd = install_env_dump_script(env.tmp.path(), &dump);
    env.set_land_check(&cmd);

    let path = env.add_worktree("t-001");
    env.commit_on_main("other.txt", "main moved\n", "main: move ahead");
    // Uncommitted untracked file in the worktree.
    fs::write(path.join("wip.txt"), "draft\n").unwrap();
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    let main_before = env.main_sha();
    let head_before = git_stdout(&path, &["rev-parse", "HEAD"]);
    let journal_before = env.store.read_unlocked().unwrap().journal_head;

    let report = env.land_check("T-001", &path).unwrap();

    assert!(
        report.human.contains("land check passed"),
        "{}",
        report.human
    );
    assert_eq!(env.main_sha(), main_before);
    assert_eq!(git_stdout(&path, &["rev-parse", "HEAD"]), head_before);
    assert!(env.todo_calls().is_empty(), "{:?}", env.todo_calls());
    assert_eq!(
        env.store.read_unlocked().unwrap().journal_head,
        journal_before
    );

    let text = fs::read_to_string(&dump).unwrap();
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    assert_eq!(lines[0], "TASK=T-001", "{text}");
    assert_eq!(lines[1], "FILES=t-001.txt wip.txt", "{text}");
}

#[test]
fn land_check_flag_fails_with_exit_1_when_check_fails() {
    let env = TestRepo::new();
    env.set_land_check("exit 7");

    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let main_before = env.main_sha();

    let err = env.land_check("T-001", &path).unwrap_err();

    assert_eq!(err.code(), "command_failed");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.to_string().contains("exit 7"), "{err}");
    assert_eq!(env.main_sha(), main_before);
    assert!(env.todo_calls().is_empty(), "{:?}", env.todo_calls());
}

#[test]
fn land_check_flag_passes_with_no_check_configured() {
    let env = TestRepo::new();
    env.clear_land_check();

    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    let report = env.land_check("T-001", &path).unwrap();

    assert!(
        report.human.to_lowercase().contains("no land check"),
        "{}",
        report.human
    );
    assert_eq!(report.data["configured"], json!(false));
    assert_eq!(report.data["passed"], json!(true));
}

#[test]
fn three_waiting_lands_land_in_order_of_arrival_and_status_shows_them() {
    let env = TestRepo::new();
    // Not in the order of the task IDs, so the order can only come from arrival.
    let tasks = ["T-003", "T-001", "T-002"];
    let worktrees = tasks.map(|task| env.add_worktree(&task.to_lowercase()));
    let records = tasks
        .iter()
        .zip(&worktrees)
        .map(|(task, path)| record(task, path, &task.to_lowercase()))
        .collect();
    env.set_state(PhaseKind::Code, records);
    let line = LandLine::at(env.repo.phase_dir());
    let status = || status::run_in(&env.repo, &TodoCli::new(env.todo.as_os_str())).unwrap();
    assert!(!status().human.contains("Land: "));

    thread::scope(|scope| {
        let holder = line.acquire("T-009", |_| {}).unwrap();
        let mut lands = Vec::new();
        for (index, (task, path)) in tasks.iter().zip(&worktrees).enumerate() {
            let env = &env;
            lands.push(scope.spawn(move || env.land(task, path)));
            let start = Instant::now();
            while line.snapshot().waiting.len() != index + 1 {
                assert!(start.elapsed() < Duration::from_secs(120), "{task} waits");
                thread::sleep(Duration::from_millis(10));
            }
        }
        let report = status();
        assert!(
            report.human.contains("Land: T-009 for "),
            "{}",
            report.human
        );
        assert!(
            !report.human.contains("Land: T-009 since "),
            "{}",
            report.human
        );
        assert!(
            report.human.contains("; waiting: T-003, T-001, T-002"),
            "{}",
            report.human
        );
        assert_eq!(report.data["land"]["holder"]["task"], "T-009");
        assert!(report.data["land"]["holder"]["since"].is_string());
        assert_eq!(report.data["land"]["waiting"][0]["task"], "T-003");

        drop(holder);
        for land in lands {
            land.join().unwrap().unwrap();
        }
    });

    let state = env.store.read_unlocked().unwrap();
    let landed: Vec<_> = state.lands.iter().map(|l| l.task_id.as_str()).collect();
    assert_eq!(landed, tasks);
    assert!(!status().human.contains("Land: "));
}

#[test]
fn a_land_that_waited_checks_the_cycle_again() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let before = env.main_sha();
    let line = LandLine::at(env.repo.phase_dir());

    let err = thread::scope(|scope| {
        let holder = line.acquire("T-009", |_| {}).unwrap();
        let land = scope.spawn(|| env.land("T-001", &path));
        let start = Instant::now();
        while line.snapshot().waiting.is_empty() {
            assert!(start.elapsed() < Duration::from_secs(120), "T-001 waits");
            thread::sleep(Duration::from_millis(10));
        }
        // Long enough for the waiter to see that the lock is taken.
        thread::sleep(Duration::from_millis(500));
        env.set_state(PhaseKind::Test, vec![record("T-001", &path, "t-001")]);
        drop(holder);
        land.join().unwrap().unwrap_err()
    });

    assert!(err.to_string().contains("phase land runs in CODE"), "{err}");
    assert_eq!(env.main_sha(), before);
}

/// Formats a script path for a TOML double-quoted `land_check_cmd` string.
fn toml_cmd_path(path: &Path) -> String {
    #[cfg(windows)]
    {
        path.display().to_string().replace('\\', "\\\\")
    }
    #[cfg(not(windows))]
    {
        path.display().to_string()
    }
}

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

/// Writes a check script that appends one line to `log` on every run and exits 0.
fn install_count_script(dir: &Path, log: &Path) -> String {
    #[cfg(windows)]
    {
        let script = dir.join("count_check.cmd");
        let content = format!(
            "@echo off\r\n>> \"{log}\" echo run\r\nexit /b 0\r\n",
            log = log.display()
        );
        fs::write(&script, content).unwrap();
        toml_cmd_path(&script)
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("count_check.sh");
        let content = format!(
            "#!/bin/sh\nprintf 'run\\n' >> \"{log}\"\nexit 0\n",
            log = log.display()
        );
        fs::write(&script, content).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
        toml_cmd_path(&script)
    }
}

/// Writes a check script that succeeds on its first run (creating `log`) and
/// fails with exit 1 on every later run.
fn install_pass_once_then_fail_script(dir: &Path, log: &Path) -> String {
    #[cfg(windows)]
    {
        let script = dir.join("pass_once.cmd");
        let content = format!(
            "@echo off\r\nif exist \"{log}\" (\r\n  >> \"{log}\" echo fail\r\n  exit /b 1\r\n)\r\n>> \"{log}\" echo pass\r\nexit /b 0\r\n",
            log = log.display()
        );
        fs::write(&script, content).unwrap();
        toml_cmd_path(&script)
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("pass_once.sh");
        let content = format!(
            "#!/bin/sh\nif [ -f \"{log}\" ]; then\n  printf 'fail\\n' >> \"{log}\"\n  exit 1\nfi\nprintf 'pass\\n' >> \"{log}\"\nexit 0\n",
            log = log.display()
        );
        fs::write(&script, content).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
        toml_cmd_path(&script)
    }
}

/// Writes a check script that creates `started` and waits until `go` appears.
fn install_barrier_script(dir: &Path, started: &Path, go: &Path) -> String {
    #[cfg(windows)]
    {
        let script = dir.join("barrier_check.cmd");
        let content = format!(
            "@echo off\r\n> \"{started}\" echo started\r\n:wait\r\nif exist \"{go}\" exit /b 0\r\nping -n 2 127.0.0.1 >nul\r\ngoto wait\r\n",
            started = started.display(),
            go = go.display(),
        );
        fs::write(&script, content).unwrap();
        toml_cmd_path(&script)
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("barrier_check.sh");
        let content = format!(
            "#!/bin/sh\nprintf 'started\\n' > \"{started}\"\nwhile [ ! -f \"{go}\" ]; do\n  sleep 0.05\ndone\nexit 0\n",
            started = started.display(),
            go = go.display(),
        );
        fs::write(&script, content).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
        toml_cmd_path(&script)
    }
}

fn count_lines(path: &Path) -> usize {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count()
}

fn last_land_journal_entry(store: &StateStore) -> serde_json::Value {
    fs::read_to_string(store.journal_path())
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .rfind(|entry| entry["action"] == "land")
        .expect("a land journal entry")
}

/// Commits a minimal virtual Cargo workspace with one zero-dependency crate
/// `crates/app` on `main`.
fn setup_virtual_rust_workspace(env: &TestRepo, lib_rs: &str) {
    let root = env.root();
    fs::write(root.join(".gitignore"), "/target/\nCargo.lock\n").unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"crates/app\"]\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("crates/app/src")).unwrap();
    fs::write(
        root.join("crates/app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(root.join("crates/app/src/lib.rs"), lib_rs).unwrap();
    git(root, &["add", ".gitignore", "Cargo.toml", "crates/app"]);
    git(root, &["commit", "-m", "setup rust workspace"]);
}

#[test]
fn the_land_lock_is_free_while_the_first_check_runs() {
    let env = TestRepo::new();
    let started = env.tmp.path().join("check-started");
    let go = env.tmp.path().join("check-go");
    let cmd = install_barrier_script(env.tmp.path(), &started, &go);
    env.set_land_check(&cmd);

    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let line = LandLine::at(env.repo.phase_dir());

    let landed = thread::scope(|scope| {
        let land = scope.spawn(|| env.land("T-001", &path));
        let deadline = Instant::now();
        while !started.is_file() {
            assert!(
                deadline.elapsed() < Duration::from_secs(120),
                "first land check never started"
            );
            thread::sleep(Duration::from_millis(10));
        }

        // While T-001's first land check is running, the land lock is completely free.
        assert!(
            !line.snapshot().busy,
            "lock must be free during first check"
        );
        let holder = line
            .acquire("T-009", |wait| {
                panic!("acquiring the lock must not wait: {wait:?}")
            })
            .unwrap();
        drop(holder);

        fs::write(&go, "go\n").unwrap();
        land.join().unwrap().unwrap()
    });

    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    assert_eq!(landed.data["land_check"]["status"], "passed");
    assert_eq!(landed.data["land_check"]["runs"], 1);
    assert!(landed.data["land_check"]["reason"].is_null());
}

#[test]
fn a_target_that_moved_only_in_todo_md_causes_no_second_check() {
    let env = TestRepo::new();
    let log = env.tmp.path().join("runs.log");
    let cmd = install_count_script(env.tmp.path(), &log);
    env.set_land_check(&cmd);

    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let line = LandLine::at(env.repo.phase_dir());

    let landed = thread::scope(|scope| {
        let holder = line.acquire("T-009", |_| {}).unwrap();
        let land = scope.spawn(|| env.land("T-001", &path));
        let deadline = Instant::now();
        while line.snapshot().waiting.is_empty() {
            assert!(deadline.elapsed() < Duration::from_secs(120), "T-001 waits");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(count_lines(&log), 1, "first check ran before joining line");

        env.commit_on_main("TODO.md", "- T-009 done\n", "T-009: update TODO");
        drop(holder);
        land.join().unwrap().unwrap()
    });

    assert_eq!(count_lines(&log), 1, "TODO.md move must not repeat check");
    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    assert!(env.root().join("TODO.md").is_file());
    assert!(env.root().join("t-001.txt").is_file());

    assert_eq!(landed.data["land_check"]["status"], "reused");
    assert_eq!(landed.data["land_check"]["runs"], 1);
    let reason = landed.data["land_check"]["reason"]
        .as_str()
        .expect("skip reason in JSON");
    assert!(reason.contains("TODO.md"), "{reason}");
    assert!(reason.contains("clean_ignore"), "{reason}");

    let entry = last_land_journal_entry(&env.store);
    assert_eq!(entry["details"]["land_check"]["status"], "reused");
    assert_eq!(entry["details"]["land_check"]["runs"], 1);
    assert_eq!(entry["details"]["land_check"]["reason"], reason);
}

#[test]
fn a_target_that_moved_in_a_rs_file_repeats_the_check() {
    let env = TestRepo::new();
    let log = env.tmp.path().join("runs.log");
    let cmd = install_count_script(env.tmp.path(), &log);
    env.set_land_check(&cmd);

    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let line = LandLine::at(env.repo.phase_dir());

    let landed = thread::scope(|scope| {
        let holder = line.acquire("T-009", |_| {}).unwrap();
        let land = scope.spawn(|| env.land("T-001", &path));
        let deadline = Instant::now();
        while line.snapshot().waiting.is_empty() {
            assert!(deadline.elapsed() < Duration::from_secs(120), "T-001 waits");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(count_lines(&log), 1);

        fs::create_dir_all(env.root().join("src")).unwrap();
        env.commit_on_main("src/other.rs", "pub fn other() {}\n", "T-009: add other");
        drop(holder);
        land.join().unwrap().unwrap()
    });

    assert_eq!(count_lines(&log), 2, "a .rs move must repeat the check");
    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));

    assert_eq!(landed.data["land_check"]["status"], "repeated");
    assert_eq!(landed.data["land_check"]["runs"], 2);
    let reason = landed.data["land_check"]["reason"]
        .as_str()
        .expect("repeat reason in JSON");
    assert!(reason.contains("src/other.rs"), "{reason}");

    let entry = last_land_journal_entry(&env.store);
    assert_eq!(entry["details"]["land_check"]["status"], "repeated");
    assert_eq!(entry["details"]["land_check"]["runs"], 2);
    assert_eq!(entry["details"]["land_check"]["reason"], reason);
}

#[test]
fn a_docs_only_branch_outside_the_packages_skips_the_builtin_rust_check() {
    let env = TestRepo::new();
    // Broken Rust source proves `cargo check --all-targets` would fail if it ran.
    setup_virtual_rust_workspace(&env, "this is intentionally broken rust syntax;\n");
    env.use_builtin_rust_land_check();

    let path = env.add_empty_worktree("t-001");
    fs::create_dir_all(path.join("docs")).unwrap();
    fs::write(path.join("docs/guide.md"), "# Guide\n").unwrap();
    git(&path, &["add", "docs/guide.md"]);
    git(&path, &["commit", "-m", "T-001: docs only"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    let landed = env.land("T-001", &path).unwrap();

    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    assert!(env.root().join("docs/guide.md").is_file());
    assert_eq!(landed.data["land_check"]["status"], "skipped");
    assert_eq!(landed.data["land_check"]["runs"], 0);
    let reason = landed.data["land_check"]["reason"]
        .as_str()
        .expect("skip reason in JSON");
    assert!(reason.contains("docs/guide.md"), "{reason}");
    assert!(reason.contains("Cargo package"), "{reason}");

    let entry = last_land_journal_entry(&env.store);
    assert_eq!(entry["details"]["land_check"]["status"], "skipped");
    assert_eq!(entry["details"]["land_check"]["runs"], 0);
    assert_eq!(entry["details"]["land_check"]["reason"], reason);
}

#[test]
fn the_builtin_rust_check_runs_only_for_the_outside_file_that_a_rust_file_names() {
    let env = TestRepo::new();
    fs::create_dir_all(env.root().join("ui/src")).unwrap();
    env.commit_on_main("ui/src/a.json", "{}\n", "add a.json");
    setup_virtual_rust_workspace(
        &env,
        "pub const A: &str = include_str!(\"../../../ui/src/a.json\");\n",
    );
    env.use_builtin_rust_land_check();

    let wt1 = env.add_empty_worktree("t-001");
    fs::write(wt1.join("ui/src/b.svelte"), "<p>b</p>\n").unwrap();
    git(&wt1, &["add", "ui/src/b.svelte"]);
    git(&wt1, &["commit", "-m", "T-001: b.svelte"]);
    let wt2 = env.add_empty_worktree("t-002");
    fs::write(wt2.join("ui/src/a.json"), "{\"a\": 1}\n").unwrap();
    git(&wt2, &["add", "ui/src/a.json"]);
    git(&wt2, &["commit", "-m", "T-002: a.json"]);
    env.set_state(
        PhaseKind::Code,
        vec![
            record("T-001", &wt1, "t-001"),
            record("T-002", &wt2, "t-002"),
        ],
    );

    let skipped = env.land("T-001", &wt1).unwrap();
    assert_eq!(skipped.data["land_check"]["status"], "skipped");
    assert!(skipped.data["land_check"].get("referenced").is_none());

    let checked = env.land("T-002", &wt2).unwrap();
    assert_eq!(checked.data["land_check"]["status"], "passed");
    assert_eq!(checked.data["land_check"]["runs"], 1);
    let expected = serde_json::json!([
        { "path": "ui/src/a.json", "named_by": "crates/app/src/lib.rs" }
    ]);
    assert_eq!(checked.data["land_check"]["referenced"], expected);
    let entry = last_land_journal_entry(&env.store);
    assert_eq!(entry["details"]["land_check"]["referenced"], expected);
}

#[test]
fn owner_configured_land_check_never_skips_docs_branch_and_repeats_outside_clean_ignore() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    let log = env.tmp.path().join("runs.log");
    let cmd = install_count_script(env.tmp.path(), &log);
    // Explicitly configured land_check_cmd (DEC-063) even with a Rust workspace.
    let toml = format!(
        "presets = [\"rust\"]\ntarget_branch = \"main\"\nland_check_cmd = \"{cmd}\"\ntest_cmd = \"echo test\"\nbuild_cmd = \"echo build\"\nlive_check_cmd = \"echo live\"\nclean_cmd = \"echo clean\"\n"
    );
    accepted::write_accepted_bytes(&env.repo, toml.as_bytes()).unwrap();

    let path = env.add_empty_worktree("t-001");
    fs::create_dir_all(path.join("docs")).unwrap();
    fs::write(path.join("docs/guide.md"), "# Guide\n").unwrap();
    git(&path, &["add", "docs/guide.md"]);
    git(&path, &["commit", "-m", "T-001: docs only"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let line = LandLine::at(env.repo.phase_dir());

    let landed = thread::scope(|scope| {
        let holder = line.acquire("T-009", |_| {}).unwrap();
        let land = scope.spawn(|| env.land("T-001", &path));
        let deadline = Instant::now();
        while line.snapshot().waiting.is_empty() {
            assert!(deadline.elapsed() < Duration::from_secs(120), "T-001 waits");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            count_lines(&log),
            1,
            "configured land_check_cmd must run on the branch itself"
        );

        fs::create_dir_all(env.root().join("docs")).unwrap();
        env.commit_on_main("docs/other.md", "other\n", "T-009: other doc");
        drop(holder);
        land.join().unwrap().unwrap()
    });

    assert_eq!(
        count_lines(&log),
        2,
        "configured land_check_cmd must repeat whenever target moves outside clean_ignore"
    );
    assert_eq!(landed.data["land_check"]["status"], "repeated");
    assert_eq!(landed.data["land_check"]["runs"], 2);
}

#[test]
fn a_failing_second_check_lands_nothing() {
    let env = TestRepo::new();
    let log = env.tmp.path().join("runs.log");
    let cmd = install_pass_once_then_fail_script(env.tmp.path(), &log);
    env.set_land_check(&cmd);

    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let line = LandLine::at(env.repo.phase_dir());

    let (err, main_after_move) = thread::scope(|scope| {
        let holder = line.acquire("T-009", |_| {}).unwrap();
        let land = scope.spawn(|| env.land("T-001", &path));
        let deadline = Instant::now();
        while line.snapshot().waiting.is_empty() {
            assert!(deadline.elapsed() < Duration::from_secs(120), "T-001 waits");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(count_lines(&log), 1, "first check passed before lock");

        fs::create_dir_all(env.root().join("src")).unwrap();
        env.commit_on_main("src/break.rs", "pub fn broken() {}\n", "T-009: move main");
        let moved_sha = env.main_sha();
        drop(holder);
        (land.join().unwrap().unwrap_err(), moved_sha)
    });

    assert_eq!(count_lines(&log), 2, "second check ran under lock");
    assert_eq!(err.code(), "command_failed");
    assert!(err.to_string().contains("nothing was merged"), "{err}");
    assert_eq!(
        env.main_sha(),
        main_after_move,
        "target must not move on failing second check"
    );
    assert!(
        env.store
            .read_unlocked()
            .unwrap()
            .land_for("T-001")
            .is_none(),
        "no land may be recorded"
    );
    assert!(env.todo_calls().is_empty(), "{:?}", env.todo_calls());
}

#[test]
fn builtin_rust_check_reuses_outside_packages_and_catches_breaking_rs_move() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn helper() -> i32 { 1 }\n");
    env.use_builtin_rust_land_check();

    // T-001 edits Rust code; main moves only in docs/notes.md -> built-in check is reused.
    let wt1 = env.add_empty_worktree("t-001");
    fs::create_dir_all(wt1.join("crates/app/tests")).unwrap();
    fs::write(
        wt1.join("crates/app/tests/use_helper.rs"),
        "#[test]\nfn calls_helper() { assert_eq!(app::helper(), 1); }\n",
    )
    .unwrap();
    git(&wt1, &["add", "crates/app/tests/use_helper.rs"]);
    git(&wt1, &["commit", "-m", "T-001: test helper"]);

    // T-002 also calls helper(); main will rename helper() in crates/app/src/lib.rs
    // while T-002 waits, so the repeated built-in cargo check fails and lands nothing.
    let wt2 = env.add_empty_worktree("t-002");
    fs::create_dir_all(wt2.join("crates/app/tests")).unwrap();
    fs::write(
        wt2.join("crates/app/tests/use_helper_two.rs"),
        "#[test]\nfn calls_helper_two() { assert_eq!(app::helper(), 1); }\n",
    )
    .unwrap();
    git(&wt2, &["add", "crates/app/tests/use_helper_two.rs"]);
    git(&wt2, &["commit", "-m", "T-002: second helper caller"]);

    env.set_state(
        PhaseKind::Code,
        vec![
            record("T-001", &wt1, "t-001"),
            record("T-002", &wt2, "t-002"),
        ],
    );
    let line = LandLine::at(env.repo.phase_dir());

    let landed = thread::scope(|scope| {
        let holder = line.acquire("T-009", |_| {}).unwrap();
        let land = scope.spawn(|| env.land("T-001", &wt1));
        let deadline = Instant::now();
        while line.snapshot().waiting.is_empty() {
            assert!(deadline.elapsed() < Duration::from_secs(60), "T-001 waits");
            thread::sleep(Duration::from_millis(20));
        }
        fs::create_dir_all(env.root().join("docs")).unwrap();
        env.commit_on_main("docs/notes.md", "notes\n", "T-009: docs only");
        drop(holder);
        land.join().unwrap().unwrap()
    });
    assert_eq!(landed.data["land_check"]["status"], "reused");
    assert_eq!(landed.data["land_check"]["runs"], 1);
    assert!(
        landed.data["land_check"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("docs/notes.md")
    );

    let (err, main_after_break) = thread::scope(|scope| {
        let holder = line.acquire("T-009", |_| {}).unwrap();
        let land = scope.spawn(|| env.land("T-002", &wt2));
        let deadline = Instant::now();
        while line.snapshot().waiting.is_empty() {
            assert!(deadline.elapsed() < Duration::from_secs(60), "T-002 waits");
            thread::sleep(Duration::from_millis(20));
        }
        env.commit_on_main(
            "crates/app/src/lib.rs",
            "pub fn helper_v2() -> i32 { 2 }\n",
            "T-009: rename helper",
        );
        let sha = env.main_sha();
        drop(holder);
        (land.join().unwrap().unwrap_err(), sha)
    });

    assert_eq!(err.code(), "command_failed");
    assert!(err.to_string().contains("nothing was merged"), "{err}");
    assert_eq!(env.main_sha(), main_after_break);
    assert!(
        env.store
            .read_unlocked()
            .unwrap()
            .land_for("T-002")
            .is_none()
    );
}

/// Environment variable telling `land_priority_helper` where to write its
/// Windows priority class.
const PRIORITY_OUT_ENV: &str = "PHASE_LAND_TEST_PRIORITY_OUT";

/// Stands in for `todo` and `dossier` in real-binary `phase land` tests: both
/// are ready, and `todo done` succeeds.
const FAKE_TODO_BIN: &str = r##"
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help") {
        println!("usage: todo done [--defer-verify]");
        return;
    }
    if args.first().is_some_and(|arg| arg == "where") {
        println!(r#"{{"ok":true,"data":{{"running_version":"1.8.0"}}}}"#);
        return;
    }
    let done = r#"{"schema":"todo.done.v1","ok":true,"data":{"id":"T-001"},"warnings":[]}"#;
    println!("{done}");
}
"##;

/// Builds a tiny cached `todo` and `dossier` into `CARGO_TARGET_TMPDIR` so real-binary
/// `phase land` runs find them on `PATH` on every platform without needing `.cmd`
/// resolution.
fn fake_todo_bin_dir() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let bin = Path::new(env!("CARGO_TARGET_TMPDIR")).join("land_fake_todo");
        let source = bin.join("fake_todo.rs");
        let tool = |name| bin.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        let (todo, dossier) = (tool("todo"), tool("dossier"));
        // The source is written last, so it vouches for both programs.
        let is_built = fs::read_to_string(&source).is_ok_and(|text| text == FAKE_TODO_BIN)
            && todo.exists()
            && dossier.exists();
        if !is_built {
            fs::create_dir_all(&bin).unwrap();
            let work = TempDir::new().unwrap();
            let new_source = work.path().join("fake_todo.rs");
            fs::write(&new_source, FAKE_TODO_BIN).unwrap();
            let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
            let output = Command::new(rustc)
                .arg("--edition=2021")
                .arg("-o")
                .arg(&todo)
                .arg(&new_source)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            fs::copy(&todo, &dossier).unwrap();
            fs::copy(&new_source, &source).unwrap();
        }
        bin
    })
}

/// Not a test by itself: invoked as `land_check_cmd` to record its own priority
/// class to `PRIORITY_OUT_ENV`.
#[test]
fn land_priority_helper() {
    let Some(out) = std::env::var_os(PRIORITY_OUT_ENV) else {
        return;
    };
    fs::write(out, current_priority_class().to_string()).unwrap();
}

#[cfg(windows)]
fn current_priority_class() -> u32 {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetPriorityClass};
    // SAFETY: the pseudo handle of the current process is always valid.
    unsafe { GetPriorityClass(GetCurrentProcess()) }
}

#[cfg(not(windows))]
fn current_priority_class() -> u32 {
    0
}

fn run_phase_land_binary(
    dir: &Path,
    queue_dir: &Path,
    priority_out: &Path,
    args: &[&str],
) -> std::process::Output {
    let mut paths = vec![fake_todo_bin_dir().to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let mut command = Command::new(env!("CARGO_BIN_EXE_phase"));
    command
        .env("PATH", std::env::join_paths(paths).unwrap())
        .args(args)
        .arg("--dir")
        .arg(dir)
        .env("PHASE_QUEUE_DIR", queue_dir)
        .env_remove("PHASE_QUEUE_TOKEN")
        .env(PRIORITY_OUT_ENV, priority_out)
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::NORMAL_PRIORITY_CLASS;
        // `phase run test` runs this suite at below-normal priority; start
        // `phase` at normal priority so lowering is proven.
        command.creation_flags(NORMAL_PRIORITY_CLASS);
    }
    command.output().unwrap()
}

#[test]
fn land_check_runs_at_below_normal_priority_outside_the_machine_queue() {
    let env = TestRepo::new();
    let exe = std::env::current_exe().unwrap();
    let cmd = format!(
        "\\\"{}\\\" --exact land_priority_helper --nocapture",
        toml_cmd_path(&exe)
    );
    env.set_land_check(&cmd);

    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    // Hold the machine-wide Compute lane: land checks stay outside the queue
    // because CODE never waits (DEC-074).
    let queue_dir = TempDir::new().unwrap();
    let _compute = Queue::at(queue_dir.path())
        .acquire(
            &Request {
                target: Target::Test,
                repo_root: env.root().to_path_buf(),
                expected_ms: None,
                alone: false,
                expected_peak_bytes: None,
            },
            false,
            |_| {},
        )
        .unwrap();

    let check_out = env.tmp.path().join("priority-check.txt");
    let output = run_phase_land_binary(
        &path,
        queue_dir.path(),
        &check_out,
        &["land", "T-001", "--check"],
    );
    assert!(
        output.status.success(),
        "phase land --check failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let check_class: u32 = fs::read_to_string(&check_out)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    let land_out = env.tmp.path().join("priority-land.txt");
    let output = run_phase_land_binary(&path, queue_dir.path(), &land_out, &["land", "T-001"]);
    assert!(
        output.status.success(),
        "phase land failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let land_class: u32 = fs::read_to_string(&land_out)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));

    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS;
        assert_eq!(check_class, BELOW_NORMAL_PRIORITY_CLASS);
        assert_eq!(land_class, BELOW_NORMAL_PRIORITY_CLASS);
    }
    #[cfg(not(windows))]
    {
        assert_eq!(check_class, 0);
        assert_eq!(land_class, 0);
    }
}

/// Environment variable telling `fake_cargo_helper` where to append enter/leave events.
const FAKE_CARGO_LOG_ENV: &str = "PHASE_LAND_TEST_FAKE_CARGO_LOG";
/// Optional folder holding `<task>.wait` / `<task>.started` / `<task>.go` barrier files.
const FAKE_CARGO_BARRIER_DIR_ENV: &str = "PHASE_LAND_TEST_FAKE_CARGO_BARRIER_DIR";
/// Sentinel logged by `fake_cargo_helper` when `CARGO_TARGET_DIR` is unset or empty.
const UNSET_TARGET_DIR: &str = "<unset>";

/// Not a test by itself: invoked by a fake `cargo` wrapper on `PATH` to record
/// `CARGO_TARGET_DIR` and optionally pause on a barrier file.
#[test]
fn fake_cargo_helper() {
    let Some(log_path) = std::env::var_os(FAKE_CARGO_LOG_ENV) else {
        return;
    };
    let log_path = PathBuf::from(log_path);
    let task = std::env::var("PHASE_TASK").unwrap_or_else(|_| "<unknown>".to_owned());
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .filter(|value| !value.is_empty())
        .map_or_else(
            || UNSET_TARGET_DIR.to_owned(),
            |value| value.to_string_lossy().into_owned(),
        );

    append_cargo_event(&log_path, "enter", &task, &target_dir);

    if let Some(barrier_dir) = std::env::var_os(FAKE_CARGO_BARRIER_DIR_ENV) {
        let barrier_dir = PathBuf::from(barrier_dir);
        fs::write(barrier_dir.join(format!("{task}.started")), "started\n").unwrap();
        if barrier_dir.join(format!("{task}.wait")).is_file() {
            let go = barrier_dir.join(format!("{task}.go"));
            let deadline = Instant::now();
            while !go.is_file() {
                assert!(
                    deadline.elapsed() < Duration::from_secs(120),
                    "fake_cargo_helper timed out waiting for {}",
                    go.display()
                );
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    append_cargo_event(&log_path, "leave", &task, &target_dir);
}

fn append_cargo_event(log_path: &Path, kind: &str, task: &str, target_dir: &str) {
    let mut lock_os = log_path.as_os_str().to_os_string();
    lock_os.push(".lock");
    let _lock = FileLock::acquire(PathBuf::from(lock_os)).unwrap();
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
        .unwrap();
    writeln!(file, "{kind}\t{task}\t{target_dir}").unwrap();
}

fn parse_cargo_events(log_path: &Path) -> Vec<(String, String, String)> {
    fs::read_to_string(log_path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let mut parts = line.splitn(3, '\t');
            (
                parts.next().unwrap().to_owned(),
                parts.next().unwrap().to_owned(),
                parts.next().unwrap().to_owned(),
            )
        })
        .collect()
}

/// Installs a fake `cargo` wrapper in `dir/fake-cargo` that invokes
/// `fake_cargo_helper` in this test binary.
fn install_fake_cargo(dir: &Path) -> PathBuf {
    let bin_dir = dir.join("fake-cargo");
    fs::create_dir_all(&bin_dir).unwrap();
    let exe = std::env::current_exe().unwrap();
    #[cfg(windows)]
    {
        let script = bin_dir.join("cargo.cmd");
        let content = format!(
            "@echo off\r\n\"{}\" --exact fake_cargo_helper --nocapture\r\nexit /b %errorlevel%\r\n",
            exe.display()
        );
        fs::write(&script, content).unwrap();
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = bin_dir.join("cargo");
        let content = format!(
            "#!/bin/sh\nexec \"{}\" --exact fake_cargo_helper --nocapture\n",
            exe.display()
        );
        fs::write(&script, content).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin_dir
}

/// Runs the real `phase` binary with a fake `cargo` ahead of real `cargo` on
/// `PATH`, and `CARGO_TARGET_DIR` either removed (`None`) or set (`Some`).
fn run_phase_land_with_fake_cargo(
    dir: &Path,
    fake_cargo_dir: &Path,
    log_path: &Path,
    barrier_dir: Option<&Path>,
    cargo_target_dir: Option<&Path>,
    args: &[&str],
) -> std::process::Output {
    let mut paths = vec![
        fake_cargo_dir.to_path_buf(),
        fake_todo_bin_dir().to_path_buf(),
    ];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let mut command = Command::new(env!("CARGO_BIN_EXE_phase"));
    command
        .env("PATH", std::env::join_paths(paths).unwrap())
        .args(args)
        .arg("--dir")
        .arg(dir)
        .env(FAKE_CARGO_LOG_ENV, log_path)
        .env_remove("PHASE_QUEUE_TOKEN")
        .stdin(Stdio::null());
    match barrier_dir {
        Some(dir) => {
            command.env(FAKE_CARGO_BARRIER_DIR_ENV, dir);
        }
        None => {
            command.env_remove(FAKE_CARGO_BARRIER_DIR_ENV);
        }
    }
    match cargo_target_dir {
        Some(dir) => {
            command.env("CARGO_TARGET_DIR", dir);
        }
        None => {
            command.env_remove("CARGO_TARGET_DIR");
        }
    }
    command.output().unwrap()
}

/// Adds a fresh linked worktree without a `target/` folder that edits a Rust
/// source file inside `crates/app/src/`.
fn add_rust_worktree(env: &TestRepo, name: &str, file: &str) -> PathBuf {
    let path = env.add_empty_worktree(name);
    let rel = format!("crates/app/src/{file}");
    fs::write(path.join(&rel), "pub fn added() -> i32 { 1 }\n").unwrap();
    git(&path, &["add", &rel]);
    git(&path, &["commit", "-m", &format!("{name}: add {file}")]);
    path
}

#[test]
fn fresh_worktrees_share_cargo_target_dir_and_check_one_after_the_other() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    env.use_builtin_rust_land_check();

    let wt1 = add_rust_worktree(&env, "t-001", "one.rs");
    let wt2 = add_rust_worktree(&env, "t-002", "two.rs");
    assert!(!wt1.join("target").exists());
    assert!(!wt2.join("target").exists());
    env.set_state(
        PhaseKind::Code,
        vec![
            record("T-001", &wt1, "t-001"),
            record("T-002", &wt2, "t-002"),
        ],
    );

    let fake_cargo = install_fake_cargo(env.tmp.path());
    let log = env.tmp.path().join("cargo-events.log");
    let barrier = env.tmp.path().join("barrier");
    fs::create_dir_all(&barrier).unwrap();
    fs::write(barrier.join("T-001.wait"), "wait\n").unwrap();
    let check_line = LandCheckLine::at(env.repo.phase_dir());

    let (out1, out2) = thread::scope(|scope| {
        let t1 = scope.spawn(|| {
            run_phase_land_with_fake_cargo(
                &wt1,
                &fake_cargo,
                &log,
                Some(&barrier),
                None,
                &["land", "T-001"],
            )
        });
        let deadline = Instant::now();
        while !barrier.join("T-001.started").is_file() {
            assert!(
                deadline.elapsed() < Duration::from_secs(120),
                "T-001 never started fake cargo"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            check_line
                .snapshot()
                .holder
                .as_ref()
                .map(|h| h.task.as_str()),
            Some("T-001")
        );

        let t2 = scope.spawn(|| {
            run_phase_land_with_fake_cargo(
                &wt2,
                &fake_cargo,
                &log,
                Some(&barrier),
                None,
                &["land", "T-002"],
            )
        });
        let deadline = Instant::now();
        while !check_line
            .snapshot()
            .waiting
            .iter()
            .any(|entry| entry.task == "T-002")
        {
            assert!(
                deadline.elapsed() < Duration::from_secs(120),
                "T-002 never joined land-check line"
            );
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(300));
        assert!(
            !barrier.join("T-002.started").exists(),
            "T-002 must wait until T-001 finishes its check"
        );

        fs::write(barrier.join("T-001.go"), "go\n").unwrap();
        (t1.join().unwrap(), t2.join().unwrap())
    });

    assert!(
        out1.status.success(),
        "T-001 failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out1.stdout),
        String::from_utf8_lossy(&out1.stderr)
    );
    assert!(
        out2.status.success(),
        "T-002 failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out2.stdout),
        String::from_utf8_lossy(&out2.stderr)
    );

    let events = parse_cargo_events(&log);
    assert!(events.len() >= 4, "{events:?}");
    let (pairs, remainder) = events.as_chunks::<2>();
    assert!(remainder.is_empty(), "{events:?}");
    let expected_dir = shared_land_check_target_dir(env.root());
    for [enter, leave] in pairs {
        assert_eq!(enter.0, "enter", "{events:?}");
        assert_eq!(leave.0, "leave", "{events:?}");
        assert_eq!(enter.1, leave.1, "{events:?}");
        assert_eq!(enter.2, leave.2, "{events:?}");
        assert!(
            same_path(Path::new(&enter.2), &expected_dir),
            "expected {}, got {} in {events:?}",
            expected_dir.display(),
            enter.2
        );
    }
    assert_eq!(events[0].1, "T-001", "{events:?}");
    assert_eq!(events[2].1, "T-002", "{events:?}");
    assert_eq!(events[0].2, events[2].2, "{events:?}");

    let stderr2 = String::from_utf8_lossy(&out2.stderr);
    assert!(
        stderr2.contains("waiting for the land check, held by T-001 (pid "),
        "{stderr2}"
    );
    assert!(stderr2.contains("; 1 ahead of you"), "{stderr2}");
    assert!(!check_line.snapshot().busy);
    assert!(check_line.snapshot().waiting.is_empty());
}

#[test]
fn worktree_with_own_target_folder_does_not_wait_and_gets_no_cargo_target_dir() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    env.use_builtin_rust_land_check();

    let wt = add_rust_worktree(&env, "t-001", "one.rs");
    fs::create_dir_all(wt.join("target")).unwrap();
    env.set_state(PhaseKind::Code, vec![record("T-001", &wt, "t-001")]);

    let fake_cargo = install_fake_cargo(env.tmp.path());
    let log = env.tmp.path().join("cargo-events.log");
    let _check_holder = LandCheckLine::at(env.repo.phase_dir())
        .acquire("T-009", |_| {})
        .unwrap();

    let out =
        run_phase_land_with_fake_cargo(&wt, &fake_cargo, &log, None, None, &["land", "T-001"]);
    assert!(
        out.status.success(),
        "phase land failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let events = parse_cargo_events(&log);
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[0].2, UNSET_TARGET_DIR, "{events:?}");
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains("waiting for the land check"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn existing_cargo_target_dir_is_kept_and_does_not_wait() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    env.use_builtin_rust_land_check();

    let wt = add_rust_worktree(&env, "t-001", "one.rs");
    assert!(!wt.join("target").exists());
    env.set_state(PhaseKind::Code, vec![record("T-001", &wt, "t-001")]);

    let fake_cargo = install_fake_cargo(env.tmp.path());
    let log = env.tmp.path().join("cargo-events.log");
    let custom_target = env.tmp.path().join("custom-target");
    let _check_holder = LandCheckLine::at(env.repo.phase_dir())
        .acquire("T-009", |_| {})
        .unwrap();

    let out = run_phase_land_with_fake_cargo(
        &wt,
        &fake_cargo,
        &log,
        None,
        Some(&custom_target),
        &["land", "T-001"],
    );
    assert!(
        out.status.success(),
        "phase land failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let events = parse_cargo_events(&log);
    assert_eq!(events.len(), 2, "{events:?}");
    assert!(
        same_path(Path::new(&events[0].2), &custom_target),
        "expected {}, got {}",
        custom_target.display(),
        events[0].2
    );
}

#[test]
fn owner_land_check_cmd_gets_no_cargo_target_dir_and_does_not_wait() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    let toml = "presets = [\"rust\"]\ntarget_branch = \"main\"\nland_check_cmd = \"cargo check --all-targets\"\ntest_cmd = \"echo test\"\nbuild_cmd = \"echo build\"\nlive_check_cmd = \"echo live\"\nclean_cmd = \"echo clean\"\n";
    accepted::write_accepted_bytes(&env.repo, toml.as_bytes()).unwrap();

    let wt = add_rust_worktree(&env, "t-001", "one.rs");
    assert!(!wt.join("target").exists());
    env.set_state(PhaseKind::Code, vec![record("T-001", &wt, "t-001")]);

    let fake_cargo = install_fake_cargo(env.tmp.path());
    let log = env.tmp.path().join("cargo-events.log");
    let _check_holder = LandCheckLine::at(env.repo.phase_dir())
        .acquire("T-009", |_| {})
        .unwrap();

    let out =
        run_phase_land_with_fake_cargo(&wt, &fake_cargo, &log, None, None, &["land", "T-001"]);
    assert!(
        out.status.success(),
        "phase land failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let events = parse_cargo_events(&log);
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[0].2, UNSET_TARGET_DIR, "{events:?}");
}

#[test]
fn shared_target_folder_is_not_used_when_git_does_not_ignore_it() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    env.use_builtin_rust_land_check();
    env.commit_on_main(".gitignore", "Cargo.lock\n", "stop ignoring target");
    // Isolate from any user-level global excludes file so git really does not ignore target.
    let empty_excludes = env.tmp.path().join("empty-excludes");
    fs::write(&empty_excludes, "").unwrap();
    git(
        env.root(),
        &[
            "config",
            "core.excludesFile",
            empty_excludes.to_str().unwrap(),
        ],
    );

    let wt = add_rust_worktree(&env, "t-001", "one.rs");
    assert!(!wt.join("target").exists());
    env.set_state(PhaseKind::Code, vec![record("T-001", &wt, "t-001")]);

    let fake_cargo = install_fake_cargo(env.tmp.path());
    let log = env.tmp.path().join("cargo-events.log");
    let _check_holder = LandCheckLine::at(env.repo.phase_dir())
        .acquire("T-009", |_| {})
        .unwrap();

    let out =
        run_phase_land_with_fake_cargo(&wt, &fake_cargo, &log, None, None, &["land", "T-001"]);
    assert!(
        out.status.success(),
        "phase land failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let events = parse_cargo_events(&log);
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[0].2, UNSET_TARGET_DIR, "{events:?}");
}

#[test]
fn under_lock_rust_check_uses_shared_target_dir_without_joining_land_check_line() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    env.use_builtin_rust_land_check();

    let wt = add_rust_worktree(&env, "t-001", "one.rs");
    assert!(!wt.join("target").exists());
    env.set_state(PhaseKind::Code, vec![record("T-001", &wt, "t-001")]);

    let fake_cargo = install_fake_cargo(env.tmp.path());
    let log = env.tmp.path().join("cargo-events.log");
    let land_line = LandLine::at(env.repo.phase_dir());
    let check_line = LandCheckLine::at(env.repo.phase_dir());

    let out = thread::scope(|scope| {
        let land_holder = land_line.acquire("T-009", |_| {}).unwrap();
        let t1 = scope.spawn(|| {
            run_phase_land_with_fake_cargo(&wt, &fake_cargo, &log, None, None, &["land", "T-001"])
        });
        let deadline = Instant::now();
        while !land_line
            .snapshot()
            .waiting
            .iter()
            .any(|entry| entry.task == "T-001")
        {
            assert!(
                deadline.elapsed() < Duration::from_secs(120),
                "T-001 never joined land line"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !check_line.snapshot().busy,
            "pre-lock check must have released land-check line"
        );

        // Hold the land-check line while forcing T-001 to repeat its check under the land lock.
        let check_holder = check_line
            .acquire("T-008", |wait| panic!("unexpected wait: {wait:?}"))
            .unwrap();
        env.commit_on_main(
            "crates/app/src/other.rs",
            "pub fn other() -> i32 { 2 }\n",
            "T-009: add other.rs",
        );
        drop(land_holder);

        let out = t1.join().unwrap();
        assert_eq!(
            check_line
                .snapshot()
                .holder
                .as_ref()
                .map(|h| h.task.as_str()),
            Some("T-008")
        );
        assert!(check_line.snapshot().waiting.is_empty());
        drop(check_holder);
        out
    });

    assert!(
        out.status.success(),
        "phase land failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let events = parse_cargo_events(&log);
    assert_eq!(events.len(), 4, "{events:?}");
    let (pairs, remainder) = events.as_chunks::<2>();
    assert!(remainder.is_empty(), "{events:?}");
    let expected_dir = shared_land_check_target_dir(env.root());
    for [enter, leave] in pairs {
        assert_eq!(enter.0, "enter", "{events:?}");
        assert_eq!(leave.0, "leave", "{events:?}");
        assert!(
            same_path(Path::new(&enter.2), &expected_dir),
            "expected {}, got {}",
            expected_dir.display(),
            enter.2
        );
    }
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains("waiting for the land check"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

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

/// A dispatch record of T-001 that names neither a branch nor a folder.
fn record_without_branch(path: &Path) -> DispatchRecord {
    let mut bare = record("T-001", path, "unused");
    bare.branch = None;
    bare.worktree_path = None;
    bare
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

fn wait_for_land_reason(line: &LandLine, expected: &str) {
    let deadline = Instant::now();
    while line
        .snapshot()
        .holder
        .and_then(|holder| holder.reason)
        .as_deref()
        != Some(expected)
    {
        assert!(
            deadline.elapsed() < Duration::from_secs(120),
            "timed out waiting for land reason `{expected}`, got {:?}",
            line.snapshot()
        );
        thread::sleep(Duration::from_millis(10));
    }
}

/// Runs git in `dir`, retrying when another thread's `git merge --ff-only`
/// briefly holds `.git/index.lock`.
fn git_retry_busy(dir: &Path, args: &[&str]) {
    for attempt in 0..30 {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        if output.status.success() {
            return;
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("index.lock") && attempt + 1 < 30 {
            thread::sleep(Duration::from_millis(20));
            continue;
        }
        panic!("git {args:?} failed: {stderr}");
    }
}

#[test]
fn a_dirty_file_committed_during_the_wait_lets_the_land_finish_and_status_shows_the_reason() {
    let env = TestRepo::new();
    env.commit_on_main(
        "app.txt",
        "line 1\nline 2\nline 3\nline 4\nline 5\n",
        "setup multi-line app",
    );
    let log = env.tmp.path().join("runs.log");
    let cmd = install_count_script(env.tmp.path(), &log);
    env.set_land_check(&cmd);

    let path = env.add_empty_worktree("t-001");
    fs::write(
        path.join("app.txt"),
        "branch 1\nline 2\nline 3\nline 4\nline 5\n",
    )
    .unwrap();
    git(&path, &["commit", "-am", "T-001: edit line 1"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    // Uncommitted non-conflicting change on main in the same file.
    fs::write(
        env.root().join("app.txt"),
        "line 1\nline 2\nline 3\nline 4\nmain 5\n",
    )
    .unwrap();

    let line = LandLine::at(env.repo.phase_dir());
    let wait = CleanMainWait {
        retry_interval: Duration::from_millis(80),
        wait_limit: Duration::from_secs(10),
    };

    let (landed, progress) = thread::scope(|scope| {
        let land = scope.spawn(|| env.land_with_progress("T-001", &path, wait));
        wait_for_land_reason(&line, "waits for a clean main checkout (app.txt)");

        let report = status::run_in(&env.repo, &TodoCli::new(env.todo.as_os_str())).unwrap();
        assert!(
            report
                .human
                .contains("Land: T-001 waits for a clean main checkout (app.txt)"),
            "{}",
            report.human
        );
        assert_eq!(
            report.data["land"]["holder"]["reason"],
            "waits for a clean main checkout (app.txt)"
        );

        git_retry_busy(env.root(), &["add", "app.txt"]);
        git_retry_busy(env.root(), &["commit", "-m", "main: edit line 5"]);

        let (result, lines) = land.join().unwrap();
        (result.unwrap(), lines)
    });

    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    assert_eq!(
        fs::read_to_string(env.root().join("app.txt")).unwrap(),
        "branch 1\nline 2\nline 3\nline 4\nmain 5\n"
    );
    // Target moved in app.txt (outside clean_ignore), so DEC-070 repeats the check.
    assert_eq!(count_lines(&log), 2);
    assert_eq!(landed.data["land_check"]["status"], "repeated");
    assert_eq!(landed.data["land_check"]["runs"], 2);

    // Pre-check warning named app.txt before the first check ran.
    let warn_pos = progress
        .iter()
        .position(|line| line.contains("uncommitted changes") && line.contains("app.txt"))
        .unwrap_or_else(|| panic!("missing pre-check warning: {progress:?}"));
    let check_pos = progress
        .iter()
        .position(|line| line.starts_with("Running land check"))
        .unwrap_or_else(|| panic!("missing check line: {progress:?}"));
    assert!(warn_pos < check_pos, "{progress:?}");

    // Cache file is deleted after the land, and status no longer shows Land:.
    assert!(
        !env.repo
            .phase_dir()
            .join("run")
            .join("land-check-T-001.json")
            .exists()
    );
    let after = status::run_in(&env.repo, &TodoCli::new(env.todo.as_os_str())).unwrap();
    assert!(!after.human.contains("Land: "), "{}", after.human);
}

#[test]
fn a_dirty_clean_ignore_file_committed_during_wait_reuses_the_land_check() {
    let env = TestRepo::new();
    env.commit_on_main(
        "TODO.md",
        "line 1\nline 2\nline 3\nline 4\nline 5\n",
        "setup TODO.md",
    );
    let log = env.tmp.path().join("runs.log");
    let cmd = install_count_script(env.tmp.path(), &log);
    env.set_land_check(&cmd);

    let path = env.add_empty_worktree("t-001");
    fs::write(
        path.join("TODO.md"),
        "branch 1\nline 2\nline 3\nline 4\nline 5\n",
    )
    .unwrap();
    git(&path, &["commit", "-am", "T-001: edit TODO"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    fs::write(
        env.root().join("TODO.md"),
        "line 1\nline 2\nline 3\nline 4\nmain 5\n",
    )
    .unwrap();

    let line = LandLine::at(env.repo.phase_dir());
    let wait = CleanMainWait {
        retry_interval: Duration::from_millis(80),
        wait_limit: Duration::from_secs(10),
    };

    let landed = thread::scope(|scope| {
        let land = scope.spawn(|| env.land_with_wait("T-001", &path, wait));
        wait_for_land_reason(&line, "waits for a clean main checkout (TODO.md)");

        git_retry_busy(env.root(), &["add", "TODO.md"]);
        git_retry_busy(env.root(), &["commit", "-m", "main: edit TODO"]);

        land.join().unwrap().unwrap()
    });

    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    // Only TODO.md (in clean_ignore) moved, so DEC-070 keeps the previous pass.
    assert_eq!(count_lines(&log), 1);
    assert_eq!(landed.data["land_check"]["status"], "reused");
    assert_eq!(landed.data["land_check"]["runs"], 1);
    assert!(
        !env.repo
            .phase_dir()
            .join("run")
            .join("land-check-T-001.json")
            .exists()
    );
}

#[test]
fn dirty_main_wait_prints_files_once_and_again_when_they_change() {
    let env = TestRepo::new();
    env.commit_on_main("a.txt", "a0\n", "add a");
    env.commit_on_main("b.txt", "b0\n", "add b");

    let path = env.add_empty_worktree("t-001");
    fs::write(path.join("a.txt"), "a1\n").unwrap();
    fs::write(path.join("b.txt"), "b1\n").unwrap();
    git(&path, &["commit", "-am", "T-001: edit a and b"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    fs::write(env.root().join("a.txt"), "local a\n").unwrap();
    fs::write(env.root().join("b.txt"), "local b\n").unwrap();

    let line = LandLine::at(env.repo.phase_dir());
    let wait = CleanMainWait {
        retry_interval: Duration::from_millis(80),
        wait_limit: Duration::from_secs(10),
    };

    let (landed, progress) = thread::scope(|scope| {
        let land = scope.spawn(|| env.land_with_progress("T-001", &path, wait));
        wait_for_land_reason(&line, "waits for a clean main checkout (a.txt, b.txt)");
        // Let several retries pass with the same dirty files.
        thread::sleep(Duration::from_millis(200));

        git_retry_busy(env.root(), &["checkout", "--", "b.txt"]);
        wait_for_land_reason(&line, "waits for a clean main checkout (a.txt)");
        let report = status::run_in(&env.repo, &TodoCli::new(env.todo.as_os_str())).unwrap();
        assert!(
            report
                .human
                .contains("Land: T-001 waits for a clean main checkout (a.txt)"),
            "{}",
            report.human
        );

        git_retry_busy(env.root(), &["checkout", "--", "a.txt"]);
        let (result, lines) = land.join().unwrap();
        (result.unwrap(), lines)
    });

    assert_eq!(landed.data["task"], "T-001");
    let wait_lines: Vec<&str> = progress
        .iter()
        .map(String::as_str)
        .filter(|line| line.starts_with("Waiting for a clean main checkout"))
        .collect();
    assert_eq!(
        wait_lines,
        vec![
            "Waiting for a clean main checkout (a.txt, b.txt)...",
            "Waiting for a clean main checkout (a.txt)...",
        ]
    );
}

#[test]
fn dirty_main_timeout_refuses_naming_the_file_and_second_land_skips_the_check() {
    let env = TestRepo::new();
    let log = env.tmp.path().join("runs.log");
    let cmd = install_count_script(env.tmp.path(), &log);
    env.set_land_check(&cmd);

    let path = env.add_empty_worktree("t-001");
    fs::write(path.join("app.txt"), "branch edit\n").unwrap();
    git(&path, &["commit", "-am", "T-001: edit app"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    fs::write(env.root().join("app.txt"), "local edit\n").unwrap();

    let wait = CleanMainWait {
        retry_interval: Duration::from_millis(20),
        wait_limit: Duration::from_millis(80),
    };
    let (first, progress) = env.land_with_progress("T-001", &path, wait);
    let err = first.unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string()
            .contains("the main checkout has uncommitted changes in files this task changes:"),
        "{err}"
    );
    assert!(err.to_string().contains("app.txt"), "{err}");
    assert_eq!(count_lines(&log), 1);

    // Waiting message was printed only once during the retries.
    let wait_lines: Vec<&str> = progress
        .iter()
        .map(String::as_str)
        .filter(|line| line.starts_with("Waiting for a clean main checkout"))
        .collect();
    assert_eq!(
        wait_lines,
        vec!["Waiting for a clean main checkout (app.txt)..."]
    );

    // The passed check is saved in run/land-check-T-001.json.
    let cache_path = env
        .repo
        .phase_dir()
        .join("run")
        .join("land-check-T-001.json");
    assert!(cache_path.is_file(), "{}", cache_path.display());
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&cache_path).unwrap()).unwrap();
    assert_eq!(saved["source"], "configured");
    assert_eq!(saved["target_commit"], env.main_sha());
    assert_eq!(
        saved["head_commit"],
        git_stdout(&path, &["rev-parse", "HEAD"])
    );

    // Clean the main checkout and run phase land again: check must not run again.
    git(env.root(), &["checkout", "--", "app.txt"]);
    let landed = env.land("T-001", &path).unwrap();

    assert_eq!(count_lines(&log), 1, "second land must not re-run check");
    assert_eq!(landed.data["land_check"]["status"], "reused");
    assert_eq!(landed.data["land_check"]["runs"], 0);
    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    assert!(!cache_path.exists(), "cache file is deleted after land");
}

#[test]
fn second_land_with_changed_head_runs_the_check_again() {
    let env = TestRepo::new();
    let log = env.tmp.path().join("runs.log");
    let cmd = install_count_script(env.tmp.path(), &log);
    env.set_land_check(&cmd);

    let path = env.add_empty_worktree("t-001");
    fs::write(path.join("app.txt"), "branch edit\n").unwrap();
    git(&path, &["commit", "-am", "T-001: edit app"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    fs::write(env.root().join("app.txt"), "local edit\n").unwrap();

    let wait = CleanMainWait {
        retry_interval: Duration::from_millis(20),
        wait_limit: Duration::from_millis(60),
    };
    env.land_with_wait("T-001", &path, wait).unwrap_err();
    assert_eq!(count_lines(&log), 1);
    let cache_path = env
        .repo
        .phase_dir()
        .join("run")
        .join("land-check-T-001.json");
    assert!(cache_path.is_file());

    // Clean main and add a new commit on the branch so HEAD changes.
    git(env.root(), &["checkout", "--", "app.txt"]);
    fs::write(path.join("more.txt"), "more\n").unwrap();
    git(&path, &["add", "more.txt"]);
    git(&path, &["commit", "-m", "T-001: more work"]);

    let landed = env.land("T-001", &path).unwrap();

    assert_eq!(count_lines(&log), 2, "changed head must run check again");
    assert_eq!(landed.data["land_check"]["status"], "passed");
    assert_eq!(landed.data["land_check"]["runs"], 1);
    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    assert!(!cache_path.exists(), "cache file is deleted after land");
}

#[test]
fn second_land_applies_moved_target_rules_to_saved_check() {
    let env = TestRepo::new();
    let log = env.tmp.path().join("runs.log");
    let cmd = install_count_script(env.tmp.path(), &log);
    env.set_land_check(&cmd);

    let wt1 = env.add_empty_worktree("t-001");
    fs::write(wt1.join("app.txt"), "branch 1\n").unwrap();
    git(&wt1, &["commit", "-am", "T-001: edit app"]);

    let wt2 = env.add_empty_worktree("t-002");
    fs::write(wt2.join("other.txt"), "branch 2\n").unwrap();
    git(&wt2, &["add", "other.txt"]);
    git(&wt2, &["commit", "-m", "T-002: add other"]);

    env.set_state(
        PhaseKind::Code,
        vec![
            record("T-001", &wt1, "t-001"),
            record("T-002", &wt2, "t-002"),
        ],
    );

    let short_wait = CleanMainWait {
        retry_interval: Duration::from_millis(20),
        wait_limit: Duration::from_millis(50),
    };

    // Part 1: T-001 fails on dirty app.txt; then main moves only in TODO.md (clean_ignore).
    fs::write(env.root().join("app.txt"), "local edit\n").unwrap();
    env.land_with_wait("T-001", &wt1, short_wait).unwrap_err();
    assert_eq!(count_lines(&log), 1);

    git(env.root(), &["checkout", "--", "app.txt"]);
    env.commit_on_main("TODO.md", "- note\n", "main: update TODO");

    let landed1 = env.land("T-001", &wt1).unwrap();
    assert_eq!(
        count_lines(&log),
        1,
        "TODO.md move between lands must keep saved check"
    );
    assert_eq!(landed1.data["land_check"]["status"], "reused");
    assert_eq!(landed1.data["land_check"]["runs"], 0);
    assert!(
        !env.repo
            .phase_dir()
            .join("run")
            .join("land-check-T-001.json")
            .exists()
    );

    // Part 2: T-002 fails on dirty untracked other.txt; then main moves in src/a.rs (non-ignored).
    fs::write(env.root().join("other.txt"), "local other\n").unwrap();
    env.land_with_wait("T-002", &wt2, short_wait).unwrap_err();
    assert_eq!(count_lines(&log), 2);

    fs::remove_file(env.root().join("other.txt")).unwrap();
    fs::create_dir_all(env.root().join("src")).unwrap();
    env.commit_on_main("src/a.rs", "pub fn a() {}\n", "main: add src/a.rs");

    let landed2 = env.land("T-002", &wt2).unwrap();
    assert_eq!(
        count_lines(&log),
        3,
        "non-ignored target move between lands must repeat check"
    );
    assert_eq!(landed2.data["land_check"]["status"], "repeated");
    assert_eq!(landed2.data["land_check"]["runs"], 1);
    assert!(
        !env.repo
            .phase_dir()
            .join("run")
            .join("land-check-T-002.json")
            .exists()
    );
}
