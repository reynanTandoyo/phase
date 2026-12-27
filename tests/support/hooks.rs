//! Shared helpers of the `hooks_*` tests.

#![allow(dead_code)]

use phase::hookcheck::ANTIGRAVITY_USER_HOOKS_ENV;
use serde_json::Value;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use tempfile::TempDir;

pub const CLAUDE_FILE: &str = ".claude/settings.json";

/// Source of a fake tool that answers `where --json` as installed and initialized.
pub const FAKE_TOOL_SRC: &str =
    r#"fn main() { println!("{{\"ok\": true, \"data\": {{\"running_version\": \"1.8.0\"}}}}"); }"#;

/// A directory holding fake `todo` and `dossier` programs, built once per test
/// binary. Bare names only resolve to executables on Windows, so the fake is a
/// tiny program compiled with `rustc`.
pub fn fake_tools_dir() -> &'static Path {
    static DIR: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    let (_, path) = DIR.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("fake_tool.rs");
        fs::write(&source, FAKE_TOOL_SRC).unwrap();
        let bin = dir.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let exe = bin.join(format!("todo{}", std::env::consts::EXE_SUFFIX));
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let output = Command::new(rustc)
            .arg("--edition=2021")
            .arg("-o")
            .arg(&exe)
            .arg(&source)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "rustc could not build the fake tool: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let copy = bin.join(format!("dossier{}", std::env::consts::EXE_SUFFIX));
        fs::copy(&exe, copy).unwrap();
        (dir, bin)
    });
    path
}

/// `PATH` with the fake tools first and the real `PATH` after them, so git stays reachable.
pub fn path_with_fakes() -> OsString {
    let mut entries = vec![fake_tools_dir().to_path_buf()];
    if let Some(existing) = std::env::var_os("PATH") {
        entries.extend(std::env::split_paths(&existing));
    }
    std::env::join_paths(entries).unwrap()
}

/// A fresh git repository paired with an isolated per-test user-level hooks path.
pub struct TestRepo {
    pub _tmp: TempDir,
    pub repo: PathBuf,
    pub user_hooks: PathBuf,
}

impl TestRepo {
    pub fn path(&self) -> &Path {
        &self.repo
    }

    pub fn user_hooks(&self) -> &Path {
        &self.user_hooks
    }
}

/// A fresh git repository with its own isolated `PHASE_ANTIGRAVITY_USER_HOOKS` path.
pub fn repo() -> TestRepo {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let status = Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["init", "-q", "-b", "main"])
        .status()
        .unwrap();
    assert!(status.success());
    let user_hooks = tmp
        .path()
        .join("user-home")
        .join(".gemini")
        .join("config")
        .join("hooks.json");
    TestRepo {
        _tmp: tmp,
        repo,
        user_hooks,
    }
}

/// Runs `phase --json --dir <dir> <args>` with stdin attached to nothing and a
/// per-test `PHASE_ANTIGRAVITY_USER_HOOKS` path.
pub fn phase(env: &TestRepo, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_phase"))
        .arg("--json")
        .arg("--dir")
        .arg(env.path())
        .args(args)
        .env("PATH", path_with_fakes())
        .env(ANTIGRAVITY_USER_HOOKS_ENV, env.user_hooks())
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// The JSON envelope the command printed on stdout.
pub fn envelope(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "stdout is not JSON ({error}): {}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

pub fn write(dir: &Path, file: &str, value: &Value) {
    let path = dir.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
}

pub fn managed(list: &Value) -> Vec<&Value> {
    list.as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["_managed_by"] == "phase")
        .collect()
}
