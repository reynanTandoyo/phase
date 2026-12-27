//! Shared helpers of the `cache_size_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use phase::error::PhaseError;
use phase::gates::TodoInspector;
use phase::git::Repo;
use phase::state::{JournalEntry, PhaseKind, StateStore};
use phase::todo_cli::TaskInfo;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;
// --- T-063: a recent measurement is reused instead of walking every time ---

// --- T-323: Cargo folders below the root, and the measurement of phase finish ---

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

pub struct TestRepo {
    pub _tmp: TempDir,
    pub repo: Repo,
    pub store: StateStore,
}

impl TestRepo {
    pub fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("main-repo");
        fs::create_dir_all(&root).unwrap();

        new_repo(
            &root,
            &[
                ("user.name", "Test User"),
                ("user.email", "test@example.com"),
            ],
        );

        fs::write(root.join("app.txt"), "initial\n").unwrap();
        git(&root, &["add", "app.txt"]);
        git(&root, &["commit", "-m", "initial commit"]);

        let repo = Repo::discover(&root).unwrap();
        let store = StateStore::from_repo(&repo);
        Self {
            _tmp: tmp,
            repo,
            store,
        }
    }

    pub fn add_worktree(&self, name: &str) -> PathBuf {
        let path = self._tmp.path().join(name);
        git(
            self.repo.root(),
            &[
                "worktree",
                "add",
                "-b",
                name,
                path.to_str().unwrap(),
                "HEAD",
            ],
        );
        path
    }

    pub fn write_config(&self, toml: &str) {
        fs::write(self.repo.root().join("phase.toml"), toml).unwrap();
    }

    pub fn set_phase(&self, phase: PhaseKind) {
        let entry = JournalEntry::new("test", "setup", json!({}));
        self.store
            .mutate_locked_with_journal(entry, |state| {
                state.phase = phase;
                Ok(())
            })
            .unwrap();
    }
}

pub fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

pub const RUST_CONFIG: &str = "presets = [\"rust\"]\nlive_check_cmd = \"echo ok\"\n";

pub fn cache_file(fixture: &TestRepo) -> PathBuf {
    fixture.repo.phase_dir().join("build-cache.json")
}

/// Writes (or rewrites in place) `<checkout>/target/debug/<name>` with `len` bytes.
pub fn write_cache_file(checkout: &Path, name: &str, len: usize) {
    let dir = checkout.join("target").join("debug");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(name), vec![0u8; len]).unwrap();
}
