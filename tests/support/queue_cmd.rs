//! Shared helpers of the `queue_cmd_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use chrono::{DateTime, Utc};
use phase::git::Repo;
use phase::queue::{Entry, LaneSnapshot, Target};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use tempfile::TempDir;

pub type TestResult = Result<(), Box<dyn Error>>;

pub fn entry(
    project: &str,
    repo_root: &str,
    target: Target,
    since: DateTime<Utc>,
    expected_ms: Option<u64>,
) -> Entry {
    Entry {
        pid: 4242,
        repo_root: PathBuf::from(repo_root),
        project: project.to_owned(),
        target,
        since: since.to_rfc3339(),
        expected_ms,
        alone: false,
        expected_peak_bytes: None,
        priority: Some(5),
    }
}

/// A lane in which one command runs, known or not.
pub fn busy_lane(holder: Option<Entry>, waiting: Vec<Entry>) -> LaneSnapshot {
    LaneSnapshot {
        busy: true,
        holders: holder.iter().cloned().collect(),
        holder,
        progress: Vec::new(),
        claim: None,
        waiting,
        reason: None,
    }
}

pub fn git(dir: &Path, args: &[&str]) -> TestResult {
    let output = Process::new("git").arg("-C").arg(dir).args(args).output()?;
    assert!(output.status.success(), "git {args:?}: {output:?}");
    Ok(())
}

pub fn temp_repo() -> Result<(TempDir, Repo), Box<dyn Error>> {
    let dir = TempDir::new()?;
    let root = dir.path().join("my-app");
    fs::create_dir(&root)?;
    new_repo(
        &root,
        &[
            ("user.email", "test@example.com"),
            ("user.name", "Test User"),
        ],
    );
    fs::write(root.join("README.md"), "hello\n")?;
    git(&root, &["add", "."])?;
    git(&root, &["commit", "-m", "init"])?;
    let repo = Repo::discover(&root)?;
    Ok((dir, repo))
}

pub const NO_SCREEN: &str = "this repository does not have the screen";

pub const NO_SCREEN_ADVICE: &str =
    "; do not test by hand; phase run live-check takes the screen when it is free";
