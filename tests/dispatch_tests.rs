//! Integration tests for `phase dispatch` and `phase model` (T-042; DEC-016,
//! ASM-003).
//!
//! Every test runs against a real temporary git checkout with a cycle started
//! through `phase start`, a fake todo tracker ([`FakeTodo`]) and a fake `orca`
//! script placed first on `PATH` ([`FakeOrca`]). The script records every
//! argument list it receives, answers `orca agent installed --json` from a
//! file the test controls, and fails the launch of any runner the test marks.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use phase::cli::{DispatchArgs, ModelArgs, Runner as CliRunner, StartArgs};
use phase::cmd::Report;
use phase::cmd::dispatch::{Dispatch, DispatchTodo, agent_name, brief_path, run_in};
use phase::cmd::init::render_config;
use phase::cmd::lifecycle::{self, Lifecycle};
use phase::config::Runner;
use phase::error::{EXIT_REFUSED, EXIT_USAGE, PhaseError};
use phase::gates::TodoInspector;
use phase::git::{Repo, normalize_path};
use phase::integrity;
use phase::runner::RunOptions;
use phase::state::{CycleState, Deferral, JournalEntry, LandRecord, PhaseKind, StateStore};
use phase::todo_cli::TaskInfo;
use serde_json::{Value, json};
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

const CLAUDE_HOOK: &str = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"phase guard"}]}]}}"#;

const BOTH_INSTALLED: &str = r#"{"ok":true,"result":{"agents":[{"id":"claude","name":"Claude"},{"id":"antigravity","name":"Antigravity"}]}}"#;

/// The worker lists of the test repository. They are its own, so these tests do
/// not change when the built-in models do (DEC-067).
const OWN_LISTS: &str = r#"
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
fn default_phase_toml() -> String {
    let init = render_config(&[]).replace("live_check_cmd = \"\"", "live_check_cmd = \"echo ok\"");
    format!("{init}{OWN_LISTS}")
}

/// A git checkout on `main` with a committed phase.toml and the Claude guard hook.
struct Fixture {
    _tmp: TempDir,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        Self::with_config(&default_phase_toml())
    }

    fn with_config(phase_toml: &str) -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        write_file(&root, "phase.toml", phase_toml);
        write_file(&root, ".claude/settings.json", CLAUDE_HOOK);
        write_file(&root, "TODO.md", "# tasks\n");
        write_file(&root, "src/lib.rs", "pub fn a() {}\n");
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "initial"]);
        Self { _tmp: tmp, root }
    }

    fn repo(&self) -> Repo {
        Repo::discover(&self.root).unwrap()
    }

    fn store(&self) -> StateStore {
        StateStore::from_repo(&self.repo())
    }

    fn state(&self) -> CycleState {
        self.store().read_unlocked().unwrap()
    }

    fn journal(&self) -> Vec<JournalEntry> {
        self.store().read_journal().unwrap()
    }

    /// Changes the state through the journaled path so integrity still verifies.
    fn edit_state(&self, edit: impl FnOnce(&mut CycleState)) {
        self.store()
            .mutate_locked_with_journal(JournalEntry::new("test", "edit", json!({})), |state| {
                edit(state);
                Ok(())
            })
            .unwrap();
    }

    /// Starts a cycle through `phase start` with an optional `--only` scope.
    fn start(&self, todo: &FakeTodo, only: &[&str]) {
        let args = StartArgs {
            only: only.iter().map(|id| (*id).to_string()).collect(),
            exclude: Vec::new(),
        };
        lifecycle::run_in(&Lifecycle::Start(&args), &self.repo(), todo).unwrap();
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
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

fn write_file(dir: &Path, relative: &str, content: &str) {
    let path = dir.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

/// A todo tracker with fixed tasks and briefs.
#[derive(Default)]
struct FakeTodo {
    tasks: RefCell<BTreeMap<String, TaskInfo>>,
}

impl FakeTodo {
    fn with(tasks: &[TaskInfo]) -> Self {
        let todo = Self::default();
        for task in tasks {
            todo.tasks
                .borrow_mut()
                .insert(task.id.to_ascii_uppercase(), task.clone());
        }
        todo
    }

    fn lookup(&self, id: &str) -> Result<TaskInfo, PhaseError> {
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

fn task(id: &str, status: &str, level: Option<u8>) -> TaskInfo {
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
struct FakeOrca {
    _tmp: TempDir,
    dir: PathBuf,
    log: PathBuf,
}

impl FakeOrca {
    fn new() -> Self {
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
    fn write_script(&self) {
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
    fn write_script(&self) {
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
    fn set_installed(&self, json: &str) {
        fs::write(self.dir.join("installed.json"), format!("{json}\n")).unwrap();
    }

    /// Makes every launch of `runner` exit 1.
    fn fail(&self, runner: &str) {
        fs::write(self.dir.join(format!("fail-{runner}")), "").unwrap();
    }

    /// Makes the next launch create a linked worktree at `folder` on `branch`,
    /// the way Orca creates a child worktree during `worker-start`.
    fn on_launch_add_worktree(&self, repo: &Path, folder: &Path, branch: &str) {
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
    fn calls(&self) -> Vec<String> {
        fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect()
    }

    /// The calls that launched a worker.
    fn launches(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|call| call.contains("worker-start"))
            .collect()
    }

    /// Run options with this fake first on `PATH`.
    fn options(&self) -> RunOptions {
        let mut paths = vec![self.dir.clone()];
        if let Some(path) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&path));
        }
        let joined: OsString = std::env::join_paths(paths).unwrap();
        RunOptions::new().env("PATH", joined)
    }
}

fn dispatch(
    fx: &Fixture,
    todo: &FakeTodo,
    orca: &FakeOrca,
    id: &str,
    runner: Option<CliRunner>,
) -> Result<Report, PhaseError> {
    dispatch_with(fx, todo, orca, id, runner, false)
}

/// `phase dispatch <id>` with or without `--again`.
fn dispatch_with(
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

fn model(fx: &Fixture, todo: &FakeTodo, orca: &FakeOrca, id: &str) -> Result<Report, PhaseError> {
    let args = ModelArgs { id: id.to_string() };
    run_in(&Dispatch::Model(&args), &fx.repo(), todo, &orca.options())
}

fn refusal(result: Result<Report, PhaseError>) -> PhaseError {
    match result {
        Ok(report) => panic!("expected a refusal, got {}", report.human),
        Err(error) => error,
    }
}

fn assert_refused(error: &PhaseError, needle: &str) {
    assert_eq!(error.code(), "gate_refused", "{error}");
    assert_eq!(error.exit_code(), EXIT_REFUSED);
    assert!(error.to_string().contains(needle), "{error}");
}

fn journal_actions(fx: &Fixture) -> Vec<String> {
    fx.journal().into_iter().map(|entry| entry.action).collect()
}

// ---------------------------------------------------------------------------
// Launch arguments per level
// ---------------------------------------------------------------------------

#[test]
fn launch_arguments_follow_the_lists_for_every_level_and_runner() {
    let cases: [(u8, CliRunner, &str, &str, Option<&str>); 7] = [
        (
            1,
            CliRunner::Claude,
            "claude",
            "claude-haiku-5-5",
            Some("high"),
        ),
        (
            2,
            CliRunner::Claude,
            "claude",
            "claude-sonnet-5-6",
            Some("high"),
        ),
        (
            2,
            CliRunner::Antigravity,
            "antigravity",
            "gemini-4-neon",
            Some("low"),
        ),
        (
            3,
            CliRunner::Claude,
            "claude",
            "claude-opus-5-6",
            Some("high"),
        ),
        (
            3,
            CliRunner::Antigravity,
            "antigravity",
            "gemini-4-neon",
            Some("medium"),
        ),
        (
            4,
            CliRunner::Claude,
            "claude",
            "claude-fable-5-2",
            Some("max"),
        ),
        (
            4,
            CliRunner::Antigravity,
            "antigravity",
            "gemini-4-neon-xhigh",
            None,
        ),
    ];
    for (level, runner, agent, model_id, effort) in cases {
        let fx = Fixture::new();
        let orca = FakeOrca::new();
        let todo = FakeTodo::with(&[task("T-007", "open", Some(level))]);
        fx.start(&todo, &[]);

        let report = dispatch(&fx, &todo, &orca, "T-007", Some(runner)).unwrap();

        let launches = orca.launches();
        assert_eq!(launches.len(), 1, "level {level} {agent}: {launches:?}");
        let call = &launches[0];
        assert!(
            call.starts_with("orchestration worker-start"),
            "level {level} {agent}: {call}"
        );
        match effort {
            Some(effort) => {
                assert!(
                    call.contains(&format!(
                        "--agent {agent} --model {model_id} --effort {effort}"
                    )),
                    "level {level} {agent}: {call}"
                );
                assert_eq!(report.data["record"]["effort"], effort);
            }
            None => {
                assert!(
                    call.contains(&format!("--agent {agent} --model {model_id} --spec-file")),
                    "level {level} {agent}: {call}"
                );
                assert!(!call.contains("--effort"), "level {level} {agent}: {call}");
                assert_eq!(report.data["record"]["effort"], "default");
                assert!(
                    report
                        .human
                        .contains(&format!("{model_id} (model default effort)")),
                    "{}",
                    report.human
                );
            }
        }
        assert!(call.contains("--spec-file "), "{call}");
        assert!(call.contains("T-007.md"), "{call}");
        assert!(call.contains("T-007: Task T-007"), "{call}");
        assert!(call.contains("--worktree new-child"), "{call}");
        assert_eq!(
            launch_repo_path(call),
            Some(normalize_path(&fx.root)),
            "{call}"
        );
        assert!(call.contains("--name t-007"), "{call}");
        assert!(call.trim_end().ends_with("--json"), "{call}");

        assert_eq!(report.data["record"]["runner"], agent);
        assert_eq!(report.data["record"]["model"], model_id);
        assert_eq!(report.data["record"]["level"], level);
    }
}

#[test]
fn orca_installed_is_checked_before_the_launch() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let calls = orca.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[0].starts_with("agent installed"), "{calls:?}");
    assert!(
        calls[1].starts_with("orchestration worker-start"),
        "{calls:?}"
    );
}

#[test]
fn a_custom_launch_template_from_the_accepted_config_is_used() {
    let config = format!(
        "{}\n[runners.claude]\nlaunch = \"orca orchestration worker-start --agent {{runner}} --model {{model}} --effort {{effort}} --spec-file {{brief}} --name custom-{{id_lower}}\"\n",
        default_phase_toml()
    );
    let fx = Fixture::with_config(&config);
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    let report = dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let launches = orca.launches();
    assert_eq!(launches.len(), 1, "{launches:?}");
    assert!(launches[0].contains("--name custom-t-001"), "{launches:?}");
    assert!(!launches[0].contains("new-child"), "{launches:?}");
    assert!(
        report.data["launch"]
            .as_str()
            .unwrap()
            .contains("--name custom-t-001")
    );
}

/// The repository path a launch passes after `--repo path:`, unquoted and in
/// canonical form, or `None` when the launch passes no `--repo path:`.
fn launch_repo_path(call: &str) -> Option<PathBuf> {
    let rest = call.split_once("--repo path:")?.1;
    let value = rest.split(" --").next()?.trim().trim_matches('"');
    Some(normalize_path(Path::new(value)))
}

#[test]
fn dispatch_from_a_linked_worktree_starts_the_worker_in_the_main_checkout() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    let worktree = add_worktree(&fx, "t-001-wt", "t-001");

    let args = DispatchArgs {
        id: "T-001".to_string(),
        runner: None,
        again: false,
    };
    run_in(
        &Dispatch::Dispatch(&args),
        &Repo::discover(&worktree).unwrap(),
        &todo,
        &orca.options(),
    )
    .unwrap();

    let launches = orca.launches();
    assert_eq!(launches.len(), 1, "{launches:?}");
    assert_eq!(
        launch_repo_path(&launches[0]),
        Some(normalize_path(&fx.root)),
        "{launches:?}"
    );
}

// ---------------------------------------------------------------------------
// Worktree recording without a receipt
// ---------------------------------------------------------------------------

/// Adds a linked worktree beside the checkout on a new `branch`, the way a
/// custom launcher's `git worktree add -b` does.
fn add_worktree(fx: &Fixture, folder: &str, branch: &str) -> PathBuf {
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

/// The worktree path (canonicalized) and branch the only dispatch recorded.
fn recorded_worktree(fx: &Fixture) -> (Option<PathBuf>, Option<String>) {
    let state = fx.state();
    let record = &state.dispatches[0];
    (
        record
            .worktree_path
            .as_deref()
            .map(|path| fs::canonicalize(path).unwrap()),
        record.branch.clone(),
    )
}

#[test]
fn a_custom_launchers_worktree_is_recorded_by_its_branch_last_segment() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    let worktree = add_worktree(&fx, "wt-t-001", "feat/t-001");

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let (path, branch) = recorded_worktree(&fx);
    assert_eq!(path, Some(fs::canonicalize(&worktree).unwrap()));
    assert_eq!(branch.as_deref(), Some("feat/t-001"));
}

#[test]
fn the_branch_segment_match_ignores_case() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    let worktree = add_worktree(&fx, "wt-upper", "feat/T-001");

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let (path, branch) = recorded_worktree(&fx);
    assert_eq!(path, Some(fs::canonicalize(&worktree).unwrap()));
    assert_eq!(branch.as_deref(), Some("feat/T-001"));
}

#[test]
fn a_folder_name_match_wins_over_a_branch_match() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    add_worktree(&fx, "wt-by-branch", "feat/t-001");
    let by_folder = add_worktree(&fx, "t-001", "feat/other");

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let (path, branch) = recorded_worktree(&fx);
    assert_eq!(path, Some(fs::canonicalize(&by_folder).unwrap()));
    assert_eq!(branch.as_deref(), Some("feat/other"));
}

#[test]
fn near_miss_worktree_names_are_not_recorded() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    add_worktree(&fx, "wt-longer", "feat/t-0011");
    add_worktree(&fx, "wt-prefixed", "feat/xt-001");
    add_worktree(&fx, "wt-nested", "feat/t-001/extra");
    add_worktree(&fx, "t-001-extra", "feat/t-001-extra");

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    assert_eq!(recorded_worktree(&fx), (None, None));
}

#[test]
fn dispatch_again_without_a_receipt_records_the_numbered_second_worktree() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    let first = add_worktree(&fx, "t-001", "t-001");

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    // Orca creates `<id_lower>-2` on a second dispatch while the first worktree still exists (#21).
    let second = add_worktree(&fx, "t-001-2", "t-001-2");
    dispatch_with(&fx, &todo, &orca, "T-001", None, true).unwrap();

    let state = fx.state();
    assert_eq!(state.dispatches.len(), 2);
    assert_eq!(
        state.dispatches[0]
            .worktree_path
            .as_deref()
            .map(|path| fs::canonicalize(path).unwrap()),
        Some(fs::canonicalize(&first).unwrap())
    );
    assert_eq!(state.dispatches[0].branch.as_deref(), Some("t-001"));
    assert_eq!(
        state.dispatches[1]
            .worktree_path
            .as_deref()
            .map(|path| fs::canonicalize(path).unwrap()),
        Some(fs::canonicalize(&second).unwrap())
    );
    assert_eq!(state.dispatches[1].branch.as_deref(), Some("t-001-2"));
}

#[test]
fn dispatch_again_records_a_recreated_worktree_with_the_same_folder_name() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    let same_folder = fx._tmp.path().join("t-001");
    orca.on_launch_add_worktree(&fx.root, &same_folder, "user/t-001");
    let first_report = dispatch(&fx, &todo, &orca, "T-001", None).unwrap();
    assert!(first_report.data["warning"].is_null());
    assert!(
        !first_report.human.contains("warning:"),
        "{}",
        first_report.human
    );

    // Remove the first worktree and branch before dispatching again.
    git(
        &fx.root,
        &[
            "worktree",
            "remove",
            "--force",
            same_folder.to_str().unwrap(),
        ],
    );
    git(&fx.root, &["branch", "-D", "user/t-001"]);

    // Orca creates the same folder again during `dispatch --again`.
    orca.on_launch_add_worktree(&fx.root, &same_folder, "user/t-001-retry");
    let second_report = dispatch_with(&fx, &todo, &orca, "T-001", None, true).unwrap();

    let state = fx.state();
    assert_eq!(state.dispatches.len(), 2);
    assert_eq!(
        state.dispatches[1]
            .worktree_path
            .as_deref()
            .map(|path| fs::canonicalize(path).unwrap()),
        Some(fs::canonicalize(&same_folder).unwrap())
    );
    assert_eq!(
        state.dispatches[1].branch.as_deref(),
        Some("user/t-001-retry")
    );
    assert!(second_report.data["warning"].is_null());
    assert!(
        !second_report.human.contains("warning:"),
        "{}",
        second_report.human
    );
}

#[test]
fn dispatch_again_while_old_worktree_exists_records_the_new_numbered_worktree() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    let first = fx._tmp.path().join("t-001");
    orca.on_launch_add_worktree(&fx.root, &first, "user/t-001");
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    // The first worktree still exists; the second launch creates `<id>-2`.
    let second = fx._tmp.path().join("t-001-2");
    orca.on_launch_add_worktree(&fx.root, &second, "user/t-001-2");
    dispatch_with(&fx, &todo, &orca, "T-001", None, true).unwrap();

    let state = fx.state();
    assert_eq!(state.dispatches.len(), 2);
    assert_eq!(
        state.dispatches[0]
            .worktree_path
            .as_deref()
            .map(|path| fs::canonicalize(path).unwrap()),
        Some(fs::canonicalize(&first).unwrap())
    );
    assert_eq!(state.dispatches[0].branch.as_deref(), Some("user/t-001"));
    assert_eq!(
        state.dispatches[1]
            .worktree_path
            .as_deref()
            .map(|path| fs::canonicalize(path).unwrap()),
        Some(fs::canonicalize(&second).unwrap())
    );
    assert_eq!(state.dispatches[1].branch.as_deref(), Some("user/t-001-2"));
}

#[test]
fn a_worktree_that_appeared_during_launch_wins_over_a_preexisting_one() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    // A matching folder already exists before the launch.
    add_worktree(&fx, "t-001", "feat/old");
    // During launch, a new worktree appears matching by branch.
    let appeared = fx._tmp.path().join("wt-fresh");
    orca.on_launch_add_worktree(&fx.root, &appeared, "feat/t-001");

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let (path, branch) = recorded_worktree(&fx);
    assert_eq!(path, Some(fs::canonicalize(&appeared).unwrap()));
    assert_eq!(branch.as_deref(), Some("feat/t-001"));
}

#[test]
fn default_launcher_warns_when_no_worktree_is_found() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    let report = dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    assert_eq!(recorded_worktree(&fx), (None, None));
    assert!(
        report.human.contains("warning:"),
        "expected a warning in human report: {}",
        report.human
    );
    assert!(
        report.human.contains("phase land"),
        "expected `phase land` in warning: {}",
        report.human
    );
    let warning = report.data["warning"].as_str().unwrap_or_default();
    assert!(warning.contains("phase land"), "{warning}");
}

#[test]
fn custom_launcher_does_not_warn_when_no_worktree_is_found() {
    let config = format!(
        "{}\n[runners.claude]\nlaunch = \"echo launched {{runner}} {{id}}\"\n",
        default_phase_toml()
    );
    let fx = Fixture::with_config(&config);
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    let empty = TempDir::new().unwrap();
    let args = DispatchArgs {
        id: "T-001".to_string(),
        runner: None,
        again: false,
    };
    let options = RunOptions::new().env("PATH", empty.path().as_os_str());

    let report = run_in(&Dispatch::Dispatch(&args), &fx.repo(), &todo, &options).unwrap();

    assert_eq!(recorded_worktree(&fx), (None, None));
    assert!(report.data["warning"].is_null());
    assert!(!report.human.contains("warning:"), "{}", report.human);
}

// ---------------------------------------------------------------------------
// Balancing and fallback
// ---------------------------------------------------------------------------

#[test]
fn two_dispatches_of_one_level_are_balanced_across_runners() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", Some(3)),
        task("T-002", "open", Some(3)),
    ]);
    fx.start(&todo, &[]);

    let first = dispatch(&fx, &todo, &orca, "T-001", None).unwrap();
    let second = dispatch(&fx, &todo, &orca, "T-002", None).unwrap();

    assert_eq!(first.data["record"]["runner"], "claude");
    assert_eq!(second.data["record"]["runner"], "antigravity");
    let launches = orca.launches();
    assert_eq!(launches.len(), 2, "{launches:?}");
    assert!(
        launches[0].contains("--agent claude --model claude-opus-5-6 --effort high"),
        "{launches:?}"
    );
    assert!(
        launches[1].contains("--agent antigravity --model gemini-4-neon --effort medium"),
        "{launches:?}"
    );

    let runners: Vec<String> = fx
        .state()
        .dispatches
        .iter()
        .map(|record| record.runner.clone())
        .collect();
    assert_eq!(runners, vec!["claude", "antigravity"]);
}

#[test]
fn a_failed_launch_falls_back_to_the_next_runner_and_is_journaled() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    orca.fail("claude");
    let todo = FakeTodo::with(&[task("T-003", "open", Some(3))]);
    fx.start(&todo, &[]);

    let report = dispatch(&fx, &todo, &orca, "T-003", None).unwrap();

    let launches = orca.launches();
    assert_eq!(launches.len(), 2, "{launches:?}");
    assert!(launches[0].contains("--agent claude"), "{launches:?}");
    assert!(launches[1].contains("--agent antigravity"), "{launches:?}");

    let state = fx.state();
    assert_eq!(state.dispatches.len(), 1);
    let record = &state.dispatches[0];
    assert_eq!(record.runner, "antigravity");
    assert_eq!(record.agent_name, "phase-T-003-antigravity");
    let reason = record.fallback_reason.as_deref().unwrap_or_default();
    assert!(reason.contains("claude"), "{reason}");
    assert!(reason.contains("launch failed for claude"), "{reason}");

    let failed = report.data["failed_attempts"].as_array().unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0]["runner"], "claude");

    let journal = fx.journal();
    let fallback = journal
        .iter()
        .find(|entry| entry.action == "dispatch_fallback")
        .expect("a dispatch_fallback entry");
    assert_eq!(fallback.details["runner"], "claude");
    assert_eq!(fallback.details["next_runner"], "antigravity");
    assert!(
        fallback.details["error"]
            .as_str()
            .unwrap()
            .contains("launch failed for claude")
    );
    let actions = journal_actions(&fx);
    let fallback_at = actions.iter().position(|a| a == "dispatch_fallback");
    let dispatch_at = actions.iter().position(|a| a == "dispatch");
    assert!(fallback_at < dispatch_at, "{actions:?}");
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn a_runner_orca_does_not_list_falls_back_without_a_launch() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    orca.set_installed(r#"{"ok":true,"result":{"agents":[{"id":"claude","name":"Claude"}]}}"#);
    let todo = FakeTodo::with(&[task("T-002", "open", Some(2))]);
    fx.start(&todo, &[]);

    let report = dispatch(&fx, &todo, &orca, "T-002", Some(CliRunner::Antigravity)).unwrap();

    assert_eq!(report.data["record"]["runner"], "claude");
    let launches = orca.launches();
    assert_eq!(launches.len(), 1, "{launches:?}");
    assert!(launches[0].contains("--agent claude"), "{launches:?}");
    let reason = fx.state().dispatches[0]
        .fallback_reason
        .clone()
        .unwrap_or_default();
    assert!(reason.contains("antigravity"), "{reason}");
    assert!(reason.contains("orca agent installed"), "{reason}");
    assert!(journal_actions(&fx).contains(&"dispatch_fallback".to_string()));
}

#[test]
fn installed_runners_in_text_form_are_understood() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    orca.set_installed("claude               Claude\nantigravity          Antigravity");
    let todo = FakeTodo::with(&[task("T-002", "open", Some(2))]);
    fx.start(&todo, &[]);

    let report = dispatch(&fx, &todo, &orca, "T-002", Some(CliRunner::Antigravity)).unwrap();

    assert_eq!(report.data["record"]["runner"], "antigravity");
    assert!(
        report.data["failed_attempts"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn when_every_runner_fails_dispatch_refuses_listing_each_error() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    orca.fail("claude");
    orca.fail("antigravity");
    let todo = FakeTodo::with(&[task("T-004", "open", Some(4))]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-004", None));

    assert_refused(&error, "no worker could be started for T-004");
    let message = error.to_string();
    assert!(message.contains("claude claude-fable-5-2"), "{message}");
    assert!(
        message.contains("antigravity gemini-4-neon-xhigh"),
        "{message}"
    );
    assert!(message.contains("launch failed for claude"), "{message}");
    assert!(
        message.contains("launch failed for antigravity"),
        "{message}"
    );
    assert!(fx.state().dispatches.is_empty());
    let fallbacks = journal_actions(&fx)
        .into_iter()
        .filter(|action| action == "dispatch_fallback")
        .count();
    assert_eq!(fallbacks, 2);
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn without_orca_dispatch_refuses_with_an_install_hint() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    let empty = TempDir::new().unwrap();
    let args = DispatchArgs {
        id: "T-001".to_string(),
        runner: None,
        again: false,
    };
    let options = RunOptions::new().env("PATH", empty.path().as_os_str());

    let error = refusal(run_in(
        &Dispatch::Dispatch(&args),
        &fx.repo(),
        &todo,
        &options,
    ));

    assert_eq!(error.code(), "prereq_missing", "{error}");
    assert_eq!(error.exit_code(), EXIT_USAGE);
    assert!(error.to_string().contains("Orca"), "{error}");
    assert!(error.hint().unwrap_or_default().contains("install Orca"));
    assert!(fx.state().dispatches.is_empty());
}

#[test]
fn custom_launch_template_dispatches_without_orca_on_path() {
    let config = format!(
        "{}\n[runners.claude]\nlaunch = \"echo launched {{runner}} {{model}} {{id}}\"\n",
        default_phase_toml()
    );
    let fx = Fixture::with_config(&config);
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    let empty = TempDir::new().unwrap();
    let args = DispatchArgs {
        id: "T-001".to_string(),
        runner: None,
        again: false,
    };
    let options = RunOptions::new().env("PATH", empty.path().as_os_str());

    let report = run_in(&Dispatch::Dispatch(&args), &fx.repo(), &todo, &options).unwrap();

    assert_eq!(report.data["record"]["runner"], "claude");
    assert_eq!(report.data["record"]["model"], "claude-haiku-5-5");
    assert!(report.data["orca_dispatch_id"].is_null());
    assert!(!report.human.contains("Orca dispatch:"), "{}", report.human);
    assert_eq!(fx.state().dispatches.len(), 1);
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn mixed_launchers_without_orca_dispatch_to_the_custom_runner() {
    // Level 3 lists claude (default Orca template) and antigravity (custom
    // launch); with Orca off PATH the custom runner still starts (DEC-025).
    let config = format!(
        "{}\n[runners.antigravity]\nlaunch = \"echo launched antigravity {{id}}\"\n",
        default_phase_toml()
    );
    let fx = Fixture::with_config(&config);
    let todo = FakeTodo::with(&[task("T-003", "open", Some(3))]);
    fx.start(&todo, &[]);
    let empty = TempDir::new().unwrap();
    let args = DispatchArgs {
        id: "T-003".to_string(),
        runner: Some(CliRunner::Claude),
        again: false,
    };
    let options = RunOptions::new().env("PATH", empty.path().as_os_str());

    let report = run_in(&Dispatch::Dispatch(&args), &fx.repo(), &todo, &options).unwrap();

    assert_eq!(report.data["record"]["runner"], "antigravity");
    assert_eq!(
        report.data["record"]["agent_name"],
        "phase-T-003-antigravity"
    );
    assert!(report.data["orca_dispatch_id"].is_null());
    let failed = report.data["failed_attempts"].as_array().unwrap();
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0]["runner"], "claude");
    let err = failed[0]["error"].as_str().unwrap();
    assert!(err.contains("Orca is not available"), "{err}");
    assert!(err.contains("not found on PATH"), "{err}");

    let reason = fx.state().dispatches[0]
        .fallback_reason
        .clone()
        .unwrap_or_default();
    assert!(reason.contains("claude"), "{reason}");
    assert!(reason.contains("Orca is not available"), "{reason}");
    let journal = fx.journal();
    let fallback = journal
        .iter()
        .find(|entry| entry.action == "dispatch_fallback")
        .expect("a dispatch_fallback entry");
    assert_eq!(fallback.details["runner"], "claude");
    assert_eq!(fallback.details["next_runner"], "antigravity");
    let actions = journal_actions(&fx);
    let fallback_at = actions.iter().position(|a| a == "dispatch_fallback");
    let dispatch_at = actions.iter().position(|a| a == "dispatch");
    assert!(fallback_at < dispatch_at, "{actions:?}");
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn all_default_launchers_without_orca_keep_the_prereq_missing_refusal() {
    // Level 3 has two default-template runners: no custom launcher to fall
    // back to, so the Orca error is returned unchanged.
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-003", "open", Some(3))]);
    fx.start(&todo, &[]);
    let empty = TempDir::new().unwrap();
    let args = DispatchArgs {
        id: "T-003".to_string(),
        runner: None,
        again: false,
    };
    let options = RunOptions::new().env("PATH", empty.path().as_os_str());

    let error = refusal(run_in(
        &Dispatch::Dispatch(&args),
        &fx.repo(),
        &todo,
        &options,
    ));

    assert_eq!(error.code(), "prereq_missing", "{error}");
    assert_eq!(error.exit_code(), EXIT_USAGE);
    assert!(
        error.to_string().contains("Orca is not available"),
        "{error}"
    );
    assert!(error.hint().unwrap_or_default().contains("install Orca"));
    assert!(fx.state().dispatches.is_empty());
    assert!(!journal_actions(&fx).contains(&"dispatch_fallback".to_string()));
}

#[test]
fn custom_installed_check_exit_one_falls_back_without_orca() {
    let config = format!(
        "{}\n[runners.claude]\nlaunch = \"echo launched claude {{id}}\"\ninstalled_check = \"exit 1\"\n\n[runners.antigravity]\nlaunch = \"echo launched antigravity {{id}}\"\ninstalled_check = \"exit 0\"\n",
        default_phase_toml()
    );
    let fx = Fixture::with_config(&config);
    let todo = FakeTodo::with(&[task("T-003", "open", Some(3))]);
    fx.start(&todo, &[]);
    let empty = TempDir::new().unwrap();
    let args = DispatchArgs {
        id: "T-003".to_string(),
        runner: None,
        again: false,
    };
    let options = RunOptions::new().env("PATH", empty.path().as_os_str());

    let report = run_in(&Dispatch::Dispatch(&args), &fx.repo(), &todo, &options).unwrap();

    assert_eq!(report.data["record"]["runner"], "antigravity");
    assert_eq!(
        report.data["record"]["agent_name"],
        "phase-T-003-antigravity"
    );
    assert!(report.data["orca_dispatch_id"].is_null());
    let failed = report.data["failed_attempts"].as_array().unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0]["runner"], "claude");
    let err = failed[0]["error"].as_str().unwrap();
    assert!(err.contains("installed_check"), "{err}");
    assert!(err.contains("exited with code 1"), "{err}");

    let reason = fx.state().dispatches[0]
        .fallback_reason
        .clone()
        .unwrap_or_default();
    assert!(reason.contains("claude"), "{reason}");
    assert!(reason.contains("installed_check"), "{reason}");
    let actions = journal_actions(&fx);
    let fallback_at = actions.iter().position(|a| a == "dispatch_fallback");
    let dispatch_at = actions.iter().position(|a| a == "dispatch");
    assert!(fallback_at < dispatch_at, "{actions:?}");
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn custom_installed_check_failure_for_all_candidates_refuses_without_orca_hint() {
    let config = format!(
        "{}\n[runners.claude]\nlaunch = \"echo launched claude {{id}}\"\ninstalled_check = \"exit 1\"\n",
        default_phase_toml()
    );
    let fx = Fixture::with_config(&config);
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    let empty = TempDir::new().unwrap();
    let args = DispatchArgs {
        id: "T-001".to_string(),
        runner: None,
        again: false,
    };
    let options = RunOptions::new().env("PATH", empty.path().as_os_str());

    let error = refusal(run_in(
        &Dispatch::Dispatch(&args),
        &fx.repo(),
        &todo,
        &options,
    ));

    assert_refused(&error, "no worker could be started for T-001");
    assert!(error.to_string().contains("installed_check"), "{error}");
    assert!(!error.hint().unwrap_or_default().contains("orca"));
    assert!(fx.state().dispatches.is_empty());
}

// ---------------------------------------------------------------------------
// Refusals
// ---------------------------------------------------------------------------

#[test]
fn level_5_is_refused_without_calling_orca() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-005", "open", Some(5))]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-005", None));

    assert_refused(&error, "must be split");
    assert_eq!(error.hint(), Some("todo split T-005"));
    assert!(orca.calls().is_empty(), "{:?}", orca.calls());
    assert!(fx.state().dispatches.is_empty());
}

#[test]
fn a_task_without_a_level_is_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-006", "open", None)]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-006", None));

    assert_refused(&error, "no todo difficulty level");
    assert!(orca.calls().is_empty());
}

#[test]
fn a_milestone_is_refused_before_any_worker_is_chosen() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let mut milestone = task("T-010", "open", Some(1));
    milestone.title = "A milestone".to_string();
    milestone.is_milestone = true;
    let todo = FakeTodo::with(&[milestone]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-010", None));

    assert_refused(&error, "T-010 is a milestone; dispatch its tasks instead");
    assert_eq!(error.fixes(), ["todo list --milestone T-010".to_string()]);
    assert!(orca.calls().is_empty(), "{:?}", orca.calls());
    assert!(fx.state().dispatches.is_empty());
    assert!(!journal_actions(&fx).contains(&"dispatch".to_string()));
    assert!(!brief_path(&fx.repo(), "T-010").exists());
}

#[test]
fn a_deferred_task_is_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-008", "open", Some(2))]);
    fx.start(&todo, &[]);
    fx.edit_state(|state| {
        state.deferred.push(Deferral {
            task_id: "T-008".to_string(),
            reason: "blocked on a question".to_string(),
            at: "2026-12-15T00:00:00Z".to_string(),
            by: None,
        });
    });

    let error = refusal(dispatch(&fx, &todo, &orca, "T-008", None));

    assert_refused(&error, "deferred");
    assert!(orca.calls().is_empty());
    assert!(fx.state().dispatches.is_empty());
}

#[test]
fn a_claimed_task_is_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let mut claimed = task("T-009", "claimed", Some(2));
    claimed.owner = Some("someone-else".to_string());
    let todo = FakeTodo::with(&[claimed]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-009", None));

    assert_refused(&error, "already claimed by someone-else");
    assert!(orca.calls().is_empty());
}

#[test]
fn an_open_task_waiting_on_open_dependencies_is_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let mut waiting = task("T-012", "open", Some(2));
    waiting.waiting_on = vec!["T-011".to_string(), "T-010".to_string()];
    let todo = FakeTodo::with(&[
        task("T-010", "claimed", Some(2)),
        task("T-011", "open", Some(2)),
        waiting,
    ]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-012", None));

    assert_refused(&error, "T-012 waits for T-011, T-010");
    assert_eq!(
        error.hint(),
        Some("dispatch it after its dependencies are done")
    );
    assert_eq!(error.fixes(), ["todo show T-011".to_string()]);
    assert!(orca.calls().is_empty(), "{:?}", orca.calls());
    assert!(fx.state().dispatches.is_empty());
    assert!(!brief_path(&fx.repo(), "T-012").exists());
}

#[test]
fn a_done_task_is_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-010", "done", Some(2))]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-010", None));

    assert_refused(&error, "only open tasks can be dispatched");
}

#[test]
fn a_task_outside_the_cycle_scope_is_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", Some(1)),
        task("T-002", "open", Some(1)),
    ]);
    fx.start(&todo, &["T-001"]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-002", None));

    assert_refused(&error, "outside this cycle's scope");
    assert!(orca.calls().is_empty());
}

#[test]
fn a_runner_outside_the_level_is_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(
        &fx,
        &todo,
        &orca,
        "T-001",
        Some(CliRunner::Antigravity),
    ));

    assert_refused(&error, "runner antigravity is not allowed");
    assert!(orca.calls().is_empty());
}

#[test]
fn dispatch_is_refused_without_a_cycle() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-001", None));

    assert_refused(&error, "OFF");
    assert!(orca.calls().is_empty());
}

#[test]
fn dispatch_is_allowed_in_test_and_refused_in_build() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", Some(1)),
        task("T-002", "open", Some(1)),
    ]);
    fx.start(&todo, &[]);

    fx.edit_state(|state| state.phase = PhaseKind::Test);
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    fx.edit_state(|state| state.phase = PhaseKind::Build);
    let error = refusal(dispatch(&fx, &todo, &orca, "T-002", None));
    assert_refused(&error, "only in CODE and TEST");
    assert_eq!(orca.launches().len(), 1);
}

// ---------------------------------------------------------------------------
// A dispatched worker that has not claimed its task yet (T-191)
// ---------------------------------------------------------------------------

#[test]
fn a_second_dispatch_of_a_task_its_worker_has_not_claimed_is_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", Some(1)),
        task("T-002", "open", Some(1)),
    ]);
    fx.start(&todo, &[]);
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let error = refusal(dispatch(&fx, &todo, &orca, "T-001", None));

    assert_refused(&error, "T-001 was dispatched at ");
    assert!(
        error
            .to_string()
            .contains("as phase-T-001-claude and has not claimed it yet"),
        "{error}"
    );
    assert!(
        error
            .to_string()
            .contains("run phase dispatch T-001 --again if it stopped"),
        "{error}"
    );
    assert_eq!(error.fixes(), ["todo show T-001".to_string()]);
    assert_eq!(orca.launches().len(), 1, "{:?}", orca.calls());
    assert_eq!(fx.state().dispatches.len(), 1);

    // Another open task is not affected by the first worker.
    dispatch(&fx, &todo, &orca, "T-002", None).unwrap();
    assert_eq!(orca.launches().len(), 2, "{:?}", orca.calls());
}

#[test]
fn again_dispatches_a_task_whose_worker_stopped_before_claiming_it() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let report = dispatch_with(&fx, &todo, &orca, "T-001", None, true).unwrap();

    assert_eq!(orca.launches().len(), 2, "{:?}", orca.calls());
    let state = fx.state();
    assert_eq!(state.dispatches.len(), 2);
    assert_eq!(state.dispatches[1].task_id, "T-001");
    assert_eq!(state.dispatches[1].agent_name, "phase-T-001-claude");
    assert_eq!(report.data["record"]["task_id"], "T-001");
}

#[test]
fn a_task_whose_dispatched_worker_landed_it_is_not_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();
    landed(&fx, "T-001");

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    assert_eq!(orca.launches().len(), 2, "{:?}", orca.calls());
    assert_eq!(fx.state().dispatches.len(), 2);
}

// ---------------------------------------------------------------------------
// The record in state, the work order and the report
// ---------------------------------------------------------------------------

#[test]
fn a_dispatch_is_recorded_in_state_and_journal() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-002", "open", Some(2))]);
    fx.start(&todo, &[]);

    let report = dispatch(&fx, &todo, &orca, "T-002", None).unwrap();

    let state = fx.state();
    assert_eq!(state.dispatches.len(), 1);
    let record = &state.dispatches[0];
    assert_eq!(record.task_id, "T-002");
    assert_eq!(record.level, 2);
    assert_eq!(record.runner, "claude");
    assert_eq!(record.model, "claude-sonnet-5-6");
    assert_eq!(record.effort, "high");
    assert_eq!(record.agent_name, "phase-T-002-claude");
    assert_eq!(record.agent_name, agent_name("T-002", Runner::Claude));
    assert!(record.fallback_reason.is_none());
    assert!(chrono::DateTime::parse_from_rfc3339(&record.at).is_ok());

    let journal = fx.journal();
    let entry = journal.last().unwrap();
    assert_eq!(entry.action, "dispatch");
    assert_eq!(entry.agent, lifecycle::ORCHESTRATOR_ACTOR);
    assert_eq!(entry.details["record"]["task_id"], "T-002");
    assert_eq!(entry.details["orca_dispatch_id"], "ctx_fake_claude");
    assert_eq!(state.journal_head, entry.hash);
    integrity::verify(&fx.store()).unwrap();

    assert_eq!(report.command, "dispatch");
    assert_eq!(report.data["orca_dispatch_id"], "ctx_fake_claude");
    assert_eq!(report.data["record"]["agent_name"], "phase-T-002-claude");
    assert!(
        report.human.contains("phase-T-002-claude"),
        "{}",
        report.human
    );
    assert!(report.human.contains("ctx_fake_claude"), "{}", report.human);
    assert!(!report.next.is_empty());
}

/// Records a landed `id` in the cycle state, as `phase land` does, with no
/// `left_at` yet, landed long enough ago for a dispatch to clean it up.
fn landed(fx: &Fixture, id: &str) {
    landed_at(fx, id, "2020-01-01T00:00:00+00:00");
}

/// Records a landed `id` at the RFC 3339 time `at`, with no `left_at` yet.
fn landed_at(fx: &Fixture, id: &str, at: &str) {
    let id = id.to_string();
    let at = at.to_string();
    fx.edit_state(|state| {
        state.lands.push(LandRecord {
            task_id: id,
            sha: "0123456789abcdef0123456789abcdef01234567".to_string(),
            at,
            left_at: None,
        });
    });
}

#[test]
fn a_landed_tasks_worktree_is_removed_by_the_next_dispatch() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", Some(1)),
        task("T-002", "open", Some(1)),
    ]);
    fx.start(&todo, &[]);
    let worktree = add_worktree(&fx, "wt-t-001", "feat/t-001");
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();
    landed(&fx, "T-001");

    let report = dispatch(&fx, &todo, &orca, "T-002", None).unwrap();

    assert!(!worktree.exists(), "the landed worktree is still there");
    assert!(git(&fx.root, &["branch", "--list", "feat/t-001"]).is_empty());
    let state = fx.state();
    assert!(state.land_for("T-001").unwrap().left_at.is_some());
    assert_eq!(state.dispatches.len(), 2);
    let leave = fx
        .journal()
        .into_iter()
        .find(|entry| entry.action == "leave")
        .unwrap();
    assert_eq!(leave.details["task"], "T-001");
    assert_eq!(leave.details["method"], "git");
    assert_eq!(leave.details["by"], "dispatch");
    integrity::verify(&fx.store()).unwrap();
    assert!(
        report
            .human
            .contains("Cleaned up the worktree of T-001 (landed)."),
        "{}",
        report.human
    );
    assert_eq!(report.data["cleaned_up"][0], "T-001");
}

#[test]
fn a_task_that_landed_just_now_keeps_its_worktree_for_its_worker() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", Some(1)),
        task("T-002", "open", Some(1)),
    ]);
    fx.start(&todo, &[]);
    let worktree = add_worktree(&fx, "wt-t-001", "feat/t-001");
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();
    landed_at(&fx, "T-001", &chrono::Utc::now().to_rfc3339());

    let report = dispatch(&fx, &todo, &orca, "T-002", None).unwrap();

    assert!(
        worktree.exists(),
        "the worktree of a fresh land was removed"
    );
    assert!(fx.state().land_for("T-001").unwrap().left_at.is_none());
    assert!(
        report.data["cleaned_up"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
}

#[test]
fn landed_recently_uses_the_sweep_grace() {
    use phase::cmd::dispatch::{LAND_SWEEP_GRACE, landed_recently};
    let now = chrono::Utc::now();
    let fresh = (now - chrono::Duration::minutes(1)).to_rfc3339();
    let old = (now - LAND_SWEEP_GRACE - chrono::Duration::minutes(1)).to_rfc3339();
    assert!(landed_recently(&fresh, now));
    assert!(!landed_recently(&old, now));
    assert!(!landed_recently("not a time", now));
}

#[test]
fn a_dispatched_task_without_a_land_record_keeps_its_worktree() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", Some(1)),
        task("T-002", "open", Some(1)),
    ]);
    fx.start(&todo, &[]);
    let worktree = add_worktree(&fx, "wt-t-001", "feat/t-001");
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let report = dispatch(&fx, &todo, &orca, "T-002", None).unwrap();

    assert!(worktree.exists(), "an unlanded worktree was removed");
    let state = fx.state();
    assert!(state.lands.is_empty());
    assert!(!journal_actions(&fx).iter().any(|action| action == "leave"));
    assert!(!report.human.contains("Cleaned up"), "{}", report.human);
}

#[test]
fn the_work_order_holds_the_rules_the_agent_name_and_the_brief() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-002", "open", Some(2))]);
    fx.start(&todo, &[]);

    let report = dispatch(&fx, &todo, &orca, "T-002", None).unwrap();

    let path = brief_path(&fx.repo(), "T-002");
    assert!(path.ends_with(Path::new("phase").join("briefs").join("T-002.md")));
    assert!(path.starts_with(fx.repo().common_dir()));
    assert_eq!(report.data["brief"], path.display().to_string());
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("TODO_AGENT=phase-T-002-claude"), "{text}");
    assert!(
        text.contains("todo claim T-002 --agent phase-T-002-claude"),
        "{text}"
    );
    assert!(text.contains("never run tests"), "{text}");
    assert!(text.contains("phase land T-002 --note"), "{text}");
    assert!(text.contains("phase leave T-002"), "{text}");
    assert!(!text.contains("todo done T-002"), "{text}");
    assert!(!text.contains("--defer-verify"), "{text}");
    assert!(
        text.contains("never run `todo done` or `todo verify` yourself in CODE"),
        "{text}"
    );
    assert!(
        text.contains("report it with `todo stuck` and do not debug it"),
        "{text}"
    );
    assert!(text.contains("Files you may change (files):"), "{text}");
    assert!(text.contains("src/t-002.rs"), "{text}");
    let rules_at = text.find("Worker rules").unwrap();
    let brief_at = text.find("Files you may change").unwrap();
    assert!(rules_at < brief_at, "{text}");
}

#[test]
fn the_work_order_names_the_fallback_runner() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    orca.fail("claude");
    let todo = FakeTodo::with(&[task("T-003", "open", Some(3))]);
    fx.start(&todo, &[]);

    dispatch(&fx, &todo, &orca, "T-003", None).unwrap();

    let text = fs::read_to_string(brief_path(&fx.repo(), "T-003")).unwrap();
    assert!(
        text.contains("TODO_AGENT=phase-T-003-antigravity"),
        "{text}"
    );
    assert!(!text.contains("phase-T-003-claude"), "{text}");
}

// ---------------------------------------------------------------------------
// phase model
// ---------------------------------------------------------------------------

#[test]
fn model_previews_the_selection_without_launching_or_recording() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-003", "open", Some(3))]);
    fx.start(&todo, &[]);
    let journal_before = fx.journal().len();

    let report = model(&fx, &todo, &orca, "T-003").unwrap();

    assert_eq!(report.command, "model");
    assert_eq!(report.data["task_id"], "T-003");
    assert_eq!(report.data["level"], 3);
    assert_eq!(
        report.data["selected"],
        json!({
            "runner": "claude",
            "model": "claude-opus-5-6",
            "effort": "high",
            "agent_name": "phase-T-003-claude",
        })
    );
    let fallbacks = report.data["fallbacks"].as_array().unwrap();
    assert_eq!(fallbacks.len(), 1);
    assert_eq!(fallbacks[0]["runner"], "antigravity");
    assert_eq!(fallbacks[0]["model"], "gemini-4-neon");
    assert_eq!(fallbacks[0]["effort"], "medium");
    assert!(report.human.contains("claude-opus-5-6"), "{}", report.human);
    assert!(report.human.contains("gemini-4-neon"), "{}", report.human);
    assert_eq!(report.next, vec!["phase dispatch T-003".to_string()]);

    assert!(orca.calls().is_empty(), "{:?}", orca.calls());
    assert!(fx.state().dispatches.is_empty());
    assert_eq!(fx.journal().len(), journal_before);
    assert!(!brief_path(&fx.repo(), "T-003").exists());
}

#[test]
fn model_follows_this_cycles_usage() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", Some(3)),
        task("T-002", "open", Some(3)),
    ]);
    fx.start(&todo, &[]);
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let report = model(&fx, &todo, &orca, "T-002").unwrap();

    assert_eq!(report.data["selected"]["runner"], "antigravity");
    assert_eq!(report.data["fallbacks"][0]["runner"], "claude");
    assert_eq!(report.data["usage"], json!({"claude": 1}));
}

#[test]
fn model_works_without_a_cycle_from_the_working_config() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);

    let report = model(&fx, &todo, &orca, "T-001").unwrap();

    assert_eq!(report.data["selected"]["model"], "claude-haiku-5-5");
    assert_eq!(report.data["selected"]["effort"], "high");
    assert_eq!(report.data["fallbacks"], json!([]));
    assert!(orca.calls().is_empty());
}

#[test]
fn model_refuses_level_5() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-005", "open", Some(5))]);

    let error = refusal(model(&fx, &todo, &orca, "T-005"));

    assert_refused(&error, "must be split");
}

#[test]
fn model_data_serializes_as_json() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-004", "open", Some(4))]);

    let report = model(&fx, &todo, &orca, "T-004").unwrap();

    let keys: Vec<&str> = report
        .data
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    for key in [
        "task_id",
        "title",
        "level",
        "selected",
        "fallbacks",
        "usage",
    ] {
        assert!(keys.contains(&key), "{keys:?}");
    }
    assert!(matches!(report.data["usage"], Value::Object(_)));
    assert_eq!(report.data["fallbacks"][0]["model"], "gemini-4-neon-xhigh");
    assert_eq!(report.data["fallbacks"][0]["effort"], "default");
    assert!(
        report
            .human
            .contains("gemini-4-neon-xhigh (model default effort)"),
        "{}",
        report.human
    );
}
