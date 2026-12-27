//! Shared helpers of the `git_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
pub use new_repo::new_repo;

use phase::git::Repo;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

/// Runs git in `dir` with a fixed identity and returns trimmed stdout.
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

pub fn write(dir: &Path, relative: &str, content: &str) {
    let path = dir.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

/// Stages everything, commits it and returns the new HEAD SHA.
pub fn commit_all(dir: &Path, message: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
    git(dir, &["rev-parse", "HEAD"])
}

pub fn ignore() -> Vec<String> {
    ["TODO.md", "TODO-archive.md", "DOSSIER/"]
        .iter()
        .map(|entry| (*entry).to_string())
        .collect()
}

/// A temporary repository with one commit; linked worktrees are siblings of `main`.
pub struct Fixture {
    pub tmp: TempDir,
    pub main: PathBuf,
}

impl Fixture {
    pub fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let main = tmp.path().join("main");
        fs::create_dir_all(&main).unwrap();
        // Rebases create commits, and `git()` passes its identity only to its
        // own calls, so the fixture carries one of its own and no machine settings.
        new_repo(
            &main,
            &[
                ("user.name", "Phase Test"),
                ("user.email", "phase@example.invalid"),
                ("commit.gpgsign", "false"),
                ("core.autocrlf", "false"),
            ],
        );
        write(&main, "README.md", "readme\n");
        write(&main, "TODO.md", "todo\n");
        write(&main, "DOSSIER/decisions/DEC-001.md", "decision\n");
        write(&main, "src/lib.rs", "pub fn a() {}\n");
        commit_all(&main, "initial");
        Self { tmp, main }
    }

    pub fn repo(&self) -> Repo {
        Repo::discover(&self.main).unwrap()
    }

    /// Adds a linked worktree `name` on a new branch and returns its path.
    pub fn add_worktree(&self, name: &str, branch: &str) -> PathBuf {
        let path = self.tmp.path().join(name);
        let path_text = path.to_str().unwrap();
        git(
            &self.main,
            &["worktree", "add", "-q", "-b", branch, path_text],
        );
        path
    }

    /// Creates an empty bare repository and adds it to the main checkout as `origin`.
    pub fn add_origin(&self) -> PathBuf {
        let origin = self.tmp.path().join("origin.git");
        let origin_text = origin.to_str().unwrap();
        git(self.tmp.path(), &["init", "-q", "--bare", origin_text]);
        git(&self.main, &["remote", "add", "origin", origin_text]);
        origin
    }
}
