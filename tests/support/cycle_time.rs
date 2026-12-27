//! Shared helpers of the `cycle_time_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use phase::cmd::Report;
use phase::error::PhaseError;
use phase::gates::{DossierInspector, TodoInspector};
use phase::git::Repo;
use phase::output;
use phase::state::{Stamp, StampOutcome, StateStore};
use phase::todo_cli::TaskInfo;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

/// Only Claude workers, so the gates need no Antigravity hook (DEC-067).
pub const PHASE_TOML: &str = r#"live_check_cmd = "echo ok"
agents.levels.1 = [{ runner = "claude", model = "claude-test" }]
agents.levels.2 = [{ runner = "claude", model = "claude-test" }]
agents.levels.3 = [{ runner = "claude", model = "claude-test" }]
"#;

pub const CLAUDE_HOOK: &str = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"phase guard"}]}]}}"#;

pub struct Fixture {
    pub _tmp: TempDir,
    pub root: PathBuf,
}

impl Fixture {
    pub fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        new_repo(&root, &[]);
        write_file(&root, "phase.toml", PHASE_TOML);
        write_file(&root, ".claude/settings.json", CLAUDE_HOOK);
        write_file(&root, "TODO.md", "# tasks\n");
        write_file(&root, "src/lib.rs", "pub fn a() {}\n");
        commit_all(&root, "initial");
        Self { _tmp: tmp, root }
    }

    pub fn repo(&self) -> Repo {
        Repo::discover(&self.root).unwrap()
    }

    pub fn store(&self) -> StateStore {
        StateStore::from_repo(&self.repo())
    }

    pub fn head(&self) -> String {
        git(&self.root, &["rev-parse", "HEAD"])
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
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

pub fn write_file(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

pub fn commit_all(root: &Path, message: &str) -> String {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", message]);
    git(root, &["rev-parse", "HEAD"])
}

#[derive(Default)]
pub struct EmptyTodo;

impl TodoInspector for EmptyTodo {
    fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        Ok(Vec::new())
    }

    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        Err(PhaseError::gate_refused(format!("unknown task {id}")))
    }

    fn max_task_id(&self) -> Result<u32, PhaseError> {
        Ok(0)
    }

    fn pending_deferred_checks(&self) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }
}

#[derive(Default)]
pub struct EmptyDossier;

impl DossierInspector for EmptyDossier {
    fn findings_for_task(&self, _task_id: &str) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }
}

pub fn json_envelope(report: &Report) -> Value {
    let mut buf: Vec<u8> = Vec::new();
    output::write_ok(
        &mut buf,
        true,
        &report.command,
        report.data.clone(),
        &report.human,
        &report.next,
    )
    .unwrap();
    serde_json::from_slice(&buf).unwrap()
}

pub fn stamp(sha: &str, cmd: &str) -> Stamp {
    Stamp {
        sha: sha.to_owned(),
        at: chrono::Utc::now().to_rfc3339(),
        command: cmd.to_owned(),
        exit_code: 0,
        outcome: StampOutcome::Pass,
    }
}
