//! Shared helpers of the `dispatch_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use super::support2::*;
use phase::cli::{DispatchArgs, ModelArgs, Runner as CliRunner, StartArgs};
use phase::cmd::Report;
use phase::cmd::dispatch::{Dispatch, DispatchTodo, run_in};
use phase::cmd::init::render_config;
use phase::cmd::lifecycle::{self, Lifecycle};
use phase::error::{EXIT_REFUSED, PhaseError};
use phase::gates::TodoInspector;
use phase::git::Repo;
use phase::runner::RunOptions;
use phase::state::{CycleState, JournalEntry, StateStore};
use phase::todo_cli::TaskInfo;
use serde_json::json;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

pub const CLAUDE_HOOK: &str = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"phase guard"}]}]}}"#;

pub const BOTH_INSTALLED: &str = r#"{"ok":true,"result":{"agents":[{"id":"claude","name":"Claude"},{"id":"antigravity","name":"Antigravity"}]}}"#;

/// The worker lists of the test repository. They are its own, so these tests do
/// not change when the built-in models do (DEC-067).
pub const OWN_LISTS: &str = r#"
[agents.levels]
1 = [{ runner = "claude", model = "claude-haiku-5-5", effort = "high" }]
2 = [
  { runner = "claude", model = "claude-sonnet-5-6", effort = "high" },
  { runner = "antigravity", model = "gemini-4-neon", effort = "low" },
]
3 = [
  { runner = "claude", model = "claude-opus-5-6", effort = "high" },
  { runner = "antigravity", model = "gemini-4-neon", effort = "medium" },
]
4 = [
  { runner = "claude", model = "claude-fable-5-2", effort = "max" },
  { runner = "antigravity", model = "gemini-4-neon-xhigh" },
]
"#;

/// The phase.toml of `phase init` with a live check, so start accepts it, and
/// [`OWN_LISTS`].
pub fn default_phase_toml() -> String {
    let init = render_config(&[]).replace("live_check_cmd = \"\"", "live_check_cmd = \"echo ok\"");
    format!("{init}{OWN_LISTS}")
}

/// A git checkout on `main` with a committed phase.toml and the Claude guard hook.
pub struct Fixture {
    pub _tmp: TempDir,
    pub root: PathBuf,
}

impl Fixture {
    pub fn new() -> Self {
        Self::with_config(&default_phase_toml())
    }

    pub fn with_config(phase_toml: &str) -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        new_repo(&root, &[]);
        write_file(&root, "phase.toml", phase_toml);
        write_file(&root, ".claude/settings.json", CLAUDE_HOOK);
        write_file(&root, "TODO.md", "# tasks\n");
        write_file(&root, "src/lib.rs", "pub fn a() {}\n");
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "initial"]);
        Self { _tmp: tmp, root }
    }

    pub fn repo(&self) -> Repo {
        Repo::discover(&self.root).unwrap()
    }

    pub fn store(&self) -> StateStore {
        StateStore::from_repo(&self.repo())
    }

    pub fn state(&self) -> CycleState {
        self.store().read_unlocked().unwrap()
    }

    pub fn journal(&self) -> Vec<JournalEntry> {
        self.store().read_journal().unwrap()
    }

    /// Changes the state through the journaled path so integrity still verifies.
    pub fn edit_state(&self, edit: impl FnOnce(&mut CycleState)) {
        self.store()
            .mutate_locked_with_journal(JournalEntry::new("test", "edit", json!({})), |state| {
                edit(state);
                Ok(())
            })
            .unwrap();
    }

    /// Starts a cycle through `phase start` with an optional `--only` scope.
    pub fn start(&self, todo: &FakeTodo, only: &[&str]) {
        let args = StartArgs {
            only: only.iter().map(|id| (*id).to_string()).collect(),
            exclude: Vec::new(),
        };
        lifecycle::run_in(&Lifecycle::Start(&args), &self.repo(), todo).unwrap();
    }
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Phase Test",
            "-c",
            "user.email=phase@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

pub fn write_file(dir: &Path, relative: &str, content: &str) {
    let path = dir.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

/// A todo tracker with fixed tasks and briefs.
#[derive(Default)]
pub struct FakeTodo {
    pub tasks: RefCell<BTreeMap<String, TaskInfo>>,
}

impl FakeTodo {
    pub fn with(tasks: &[TaskInfo]) -> Self {
        let todo = Self::default();
        for task in tasks {
            todo.tasks
                .borrow_mut()
                .insert(task.id.to_ascii_uppercase(), task.clone());
        }
        todo
    }

    pub fn lookup(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        self.tasks
            .borrow()
            .get(&id.to_ascii_uppercase())
            .cloned()
            .ok_or_else(|| PhaseError::gate_refused(format!("task {id} not found in todo")))
    }
}

impl TodoInspector for FakeTodo {
    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        self.lookup(id)
    }

    fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        Ok(self
            .tasks
            .borrow()
            .values()
            .filter(|task| matches!(task.status.as_str(), "open" | "claimed" | "blocked"))
            .cloned()
            .collect())
    }

    fn max_task_id(&self) -> Result<u32, PhaseError> {
        Ok(0)
    }
}

impl DispatchTodo for FakeTodo {
    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        self.lookup(id)
    }

    fn brief(&self, id: &str) -> Result<String, PhaseError> {
        let task = self.lookup(id)?;
        Ok(format!(
            "{} · {}\nFiles you may change (files):\n- src/{}.rs\n",
            task.id,
            task.title,
            task.id.to_ascii_lowercase()
        ))
    }
}

pub fn task(id: &str, status: &str, level: Option<u8>) -> TaskInfo {
    TaskInfo {
        id: id.to_string(),
        title: format!("Task {id}"),
        status: status.to_string(),
        owner: None,
        done_by: None,
        difficulty: level,
        milestone: None,
        waiting_on: Vec::new(),
        ..Default::default()
    }
}

/// A fake `orca` first on `PATH` that records its arguments.
pub struct FakeOrca {
    pub _tmp: TempDir,
    pub dir: PathBuf,
    pub log: PathBuf,
}

impl FakeOrca {
    pub fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("bin");
        fs::create_dir_all(&dir).unwrap();
        let log = dir.join("orca.log");
        let orca = Self {
            _tmp: tmp,
            dir,
            log,
        };
        orca.write_script();
        orca.set_installed(BOTH_INSTALLED);
        orca
    }

    #[cfg(windows)]
    pub fn write_script(&self) {
        let dir = self.dir.display();
        let log = self.log.display();
        let lines = [
            "@echo off".to_string(),
            format!(">>\"{log}\" echo %*"),
            "if /I \"%~1\"==\"agent\" (".to_string(),
            format!("  type \"{dir}\\installed.json\""),
            "  exit /b 0".to_string(),
            ")".to_string(),
            "if /I \"%~1\"==\"worktree\" (".to_string(),
            "  >&2 echo not managed by orca".to_string(),
            "  exit /b 1".to_string(),
            ")".to_string(),
            "set \"AGENT=\"".to_string(),
            ":loop".to_string(),
            "if \"%~1\"==\"\" goto done".to_string(),
            "if \"%~1\"==\"--agent\" set \"AGENT=%~2\"".to_string(),
            "shift".to_string(),
            "goto loop".to_string(),
            ":done".to_string(),
            format!("if exist \"{dir}\\fail-%AGENT%\" ("),
            "  >&2 echo launch failed for %AGENT%".to_string(),
            "  exit /b 1".to_string(),
            ")".to_string(),
            format!("if exist \"{dir}\\on-launch.cmd\" call \"{dir}\\on-launch.cmd\""),
            "echo {\"ok\":true,\"result\":{\"dispatchId\":\"ctx_fake_%AGENT%\"}}".to_string(),
            "exit /b 0".to_string(),
        ];
        fs::write(self.dir.join("orca.cmd"), lines.join("\r\n") + "\r\n").unwrap();
    }

    #[cfg(not(windows))]
    pub fn write_script(&self) {
        use std::os::unix::fs::PermissionsExt;

        let dir = self.dir.display();
        let log = self.log.display();
        let script = format!(
            "#!/bin/sh\n\
             printf '%s\\n' \"$*\" >> '{log}'\n\
             if [ \"$1\" = agent ]; then cat '{dir}/installed.json'; exit 0; fi\n\
             if [ \"$1\" = worktree ]; then echo 'not managed by orca' >&2; exit 1; fi\n\
             agent=\n\
             while [ $# -gt 0 ]; do\n\
             \x20 if [ \"$1\" = --agent ]; then agent=$2; fi\n\
             \x20 shift\n\
             done\n\
             if [ -f '{dir}/fail-'\"$agent\" ]; then echo \"launch failed for $agent\" >&2; exit 1; fi\n\
             if [ -x '{dir}/on-launch.sh' ]; then '{dir}/on-launch.sh'; fi\n\
             printf '{{\"ok\":true,\"result\":{{\"dispatchId\":\"ctx_fake_%s\"}}}}\\n' \"$agent\"\n"
        );
        let path = self.dir.join("orca");
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// What `orca agent installed --json` prints.
    pub fn set_installed(&self, json: &str) {
        fs::write(self.dir.join("installed.json"), format!("{json}\n")).unwrap();
    }

    /// Makes every launch of `runner` exit 1.
    pub fn fail(&self, runner: &str) {
        fs::write(self.dir.join(format!("fail-{runner}")), "").unwrap();
    }

    /// Makes the next launch create a linked worktree at `folder` on `branch`,
    /// the way Orca creates a child worktree during `worker-start`.
    pub fn on_launch_add_worktree(&self, repo: &Path, folder: &Path, branch: &str) {
        #[cfg(windows)]
        {
            let script = format!(
                "@git -C \"{}\" worktree add -q -b \"{}\" \"{}\"\r\n",
                repo.display(),
                branch,
                folder.display()
            );
            fs::write(self.dir.join("on-launch.cmd"), script).unwrap();
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;

            let script = format!(
                "#!/bin/sh\ngit -C '{}' worktree add -q -b '{}' '{}'\n",
                repo.display(),
                branch,
                folder.display()
            );
            let path = self.dir.join("on-launch.sh");
            fs::write(&path, script).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    /// Every argument list the fake received, one per call.
    pub fn calls(&self) -> Vec<String> {
        fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect()
    }

    /// The calls that launched a worker.
    pub fn launches(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|call| call.contains("worker-start"))
            .collect()
    }

    /// Run options with this fake first on `PATH`.
    pub fn options(&self) -> RunOptions {
        let mut paths = vec![self.dir.clone()];
        if let Some(path) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&path));
        }
        let joined: OsString = std::env::join_paths(paths).unwrap();
        RunOptions::new().env("PATH", joined)
    }
}

pub fn dispatch(
    fx: &Fixture,
    todo: &FakeTodo,
    orca: &FakeOrca,
    id: &str,
    runner: Option<CliRunner>,
) -> Result<Report, PhaseError> {
    dispatch_with(fx, todo, orca, id, runner, false)
}

/// `phase dispatch <id>` with or without `--again`.
pub fn dispatch_with(
    fx: &Fixture,
    todo: &FakeTodo,
    orca: &FakeOrca,
    id: &str,
    runner: Option<CliRunner>,
    again: bool,
) -> Result<Report, PhaseError> {
    let args = DispatchArgs {
        id: id.to_string(),
        runner,
        again,
    };
    run_in(
        &Dispatch::Dispatch(&args),
        &fx.repo(),
        todo,
        &orca.options(),
    )
}

pub fn model(
    fx: &Fixture,
    todo: &FakeTodo,
    orca: &FakeOrca,
    id: &str,
) -> Result<Report, PhaseError> {
    let args = ModelArgs { id: id.to_string() };
    run_in(&Dispatch::Model(&args), &fx.repo(), todo, &orca.options())
}

pub fn refusal(result: Result<Report, PhaseError>) -> PhaseError {
    match result {
        Ok(report) => panic!("expected a refusal, got {}", report.human),
        Err(error) => error,
    }
}

pub fn assert_refused(error: &PhaseError, needle: &str) {
    assert_eq!(error.code(), "gate_refused", "{error}");
    assert_eq!(error.exit_code(), EXIT_REFUSED);
    assert!(error.to_string().contains(needle), "{error}");
}

pub fn journal_actions(fx: &Fixture) -> Vec<String> {
    fx.journal().into_iter().map(|entry| entry.action).collect()
}

// ---------------------------------------------------------------------------
// Worktree recording without a receipt
// ---------------------------------------------------------------------------

/// Adds a linked worktree beside the checkout on a new `branch`, the way a
/// custom launcher's `git worktree add -b` does.
pub fn add_worktree(fx: &Fixture, folder: &str, branch: &str) -> PathBuf {
    let path = fx._tmp.path().join(folder);
    git(
        &fx.root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            branch,
            path.to_str().unwrap(),
        ],
    );
    path
}

/// Records a landed `id` in the cycle state, as `phase land` does, with no
/// `left_at` yet, landed long enough ago for a dispatch to clean it up.
pub fn landed(fx: &Fixture, id: &str) {
    landed_at(fx, id, "2020-01-01T00:00:00+00:00");
}
