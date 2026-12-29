//! Shared helpers of the `finish_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use phase::accepted;
use phase::cli::FinishArgs;
use phase::cmd::finish::run_in;
use phase::cmd::status;
use phase::cmd::{Ctx, Report};
use phase::error::PhaseError;
use phase::gates::TodoInspector;
use phase::git::{Repo, normalize_path};
use phase::state::{CycleState, DispatchRecord, JournalEntry, PhaseKind, StateStore};
use phase::todo_cli::TaskInfo;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

pub struct EmptyTodo;

impl TodoInspector for EmptyTodo {
    fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        Ok(Vec::new())
    }

    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        Err(PhaseError::gate_refused(format!("task {id} not found")))
    }

    fn max_task_id(&self) -> Result<u32, PhaseError> {
        Ok(0)
    }
}

/// The clean command: works in `cmd` and `sh` alike.
pub const CLEAN_CMD: &str = "echo cleaned> cleaned.txt";

pub struct TestRepo {
    pub tmp: TempDir,
    pub repo: Repo,
    pub store: StateStore,
    pub no_orca: PathBuf,
}

impl TestRepo {
    pub fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        new_repo(
            &root,
            &[
                ("user.name", "Test User"),
                ("user.email", "test@example.com"),
            ],
        );
        fs::write(root.join("app.txt"), "initial\n").unwrap();
        fs::write(root.join(".gitignore"), "target/\ncleaned.txt\n").unwrap();
        git(&root, &["add", "app.txt", ".gitignore"]);
        git(&root, &["commit", "-m", "initial commit"]);

        let no_orca = tmp.path().join("no-orca");
        fs::create_dir_all(&no_orca).unwrap();

        let repo = Repo::discover(&root).unwrap();
        let store = StateStore::from_repo(&repo);
        let toml = format!(
            "test_cmd = \"echo test\"\nbuild_cmd = \"echo build\"\nlive_check_cmd = \"echo live\"\nclean_cmd = \"{CLEAN_CMD}\"\n"
        );
        accepted::write_accepted_bytes(&repo, toml.as_bytes()).unwrap();
        Self {
            tmp,
            repo,
            store,
            no_orca,
        }
    }

    pub fn root(&self) -> &Path {
        self.repo.root()
    }

    /// Adds a linked worktree `<tmp>/worktrees/<name>` on a new branch
    /// `<name>` with one commit, and returns its normalized path.
    pub fn add_worktree(&self, name: &str) -> PathBuf {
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

    pub fn merge(&self, branch: &str) {
        git(self.root(), &["merge", "--no-ff", "-m", "merge", branch]);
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

    pub fn finish_report(&self, dry_run: bool) -> Result<Report, phase::error::PhaseError> {
        let ctx = Ctx {
            json: true,
            dir: self.root().to_path_buf(),
            quiet: true,
        };
        run_in(
            &FinishArgs { dry_run },
            &ctx,
            Some(self.no_orca.as_os_str()),
        )
    }

    pub fn finish(&self, dry_run: bool) -> Result<Value, phase::error::PhaseError> {
        self.finish_report(dry_run).map(|report| report.data)
    }

    pub fn branch_exists(&self, branch: &str) -> bool {
        Command::new("git")
            .arg("-C")
            .arg(self.root())
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("refs/heads/{branch}"))
            .output()
            .unwrap()
            .status
            .success()
    }

    pub fn cleaned(&self) -> bool {
        self.root().join("cleaned.txt").is_file()
    }

    pub fn set_config(&self, toml: &str) {
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }

    pub fn cache_file(&self) -> PathBuf {
        self.repo.phase_dir().join("build-cache.json")
    }

    pub fn status_report(&self) -> Report {
        status::run_in(&self.repo, &EmptyTodo).unwrap()
    }
}

/// Writes `<checkout>/target/debug/<name>` with `len` bytes.
pub fn write_target_file(checkout: &Path, profile: &str, name: &str, len: usize) {
    let dir = checkout.join("target").join(profile);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(name), vec![0u8; len]).unwrap();
}

/// A cross-platform clean command that deletes `relative` (using `/`
/// separators) and writes `cleaned.txt` so tests can verify both execution
/// and post-clean size.
pub fn remove_file_clean_cmd(relative: &str) -> String {
    #[cfg(windows)]
    {
        let native = relative.replace('/', "\\");
        format!("del /Q {native} && echo cleaned> cleaned.txt")
    }
    #[cfg(not(windows))]
    {
        format!("rm -f {relative} && echo cleaned> cleaned.txt")
    }
}

pub fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

pub fn record(task_id: &str, path: &Path, branch: &str) -> DispatchRecord {
    DispatchRecord {
        task_id: task_id.to_owned(),
        level: 2,
        runner: "claude".to_owned(),
        model: "claude-sonnet-5-5".to_owned(),
        effort: "high".to_owned(),
        agent_name: format!("phase-{task_id}-claude"),
        at: "2026-12-15T00:00:00Z".to_owned(),
        fallback_reason: None,
        worktree_path: Some(path.display().to_string()),
        branch: Some(branch.to_owned()),
        unconfirmed: false,
    }
}
