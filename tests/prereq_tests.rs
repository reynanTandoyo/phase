//! Integration tests for the DEC-012 prerequisite check.
//!
//! Each test runs the real `phase` binary with `PATH` set to the fake `todo`
//! and `dossier` directory followed by the directory of the real `git`. The
//! check spawns the fakes by bare name exactly as it does in production. Bare
//! names only resolve to executables on Windows, so each fake is a tiny program
//! compiled with `rustc` into that directory. The fakes answer `where --json`
//! with a fixed result chosen by the test. `git` stays reachable because
//! `phase status` runs git once the check passes.

use std::env;
use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::{Command as Process, Output, Stdio};

use serde_json::Value;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

/// How a fake tool answers `where --json`.
#[derive(Debug, Clone, Copy)]
enum Answer {
    /// Exit 0 with `"ok": true` and `running_version` 1.8.0: installed, initialized, new enough.
    Ready,
    /// Exit 0 with `"ok": true` and the given `running_version`.
    Version(&'static str),
    /// Exit 0 with `"ok": true` and no `running_version`.
    NoVersion,
    /// Exit 1 with `"ok": false`: installed but not initialized.
    NotInitialized,
    /// Exit 0 with `"ok": false`: the exit status alone does not make a tool ready.
    OkFalse,
}

impl Answer {
    /// The JSON a fake tool prints for this answer, and its exit code.
    fn reply(self) -> (String, i32) {
        match self {
            Self::Ready => (version_reply("1.8.0"), 0),
            Self::Version(version) => (version_reply(version), 0),
            Self::NoVersion => (r#"{"ok": true, "data": {}}"#.to_owned(), 0),
            Self::NotInitialized => (r#"{"ok": false}"#.to_owned(), 1),
            Self::OkFalse => (r#"{"ok": false}"#.to_owned(), 0),
        }
    }

    /// The Rust source of a fake tool that gives this answer.
    fn source(self) -> String {
        let (reply, code) = self.reply();
        format!("fn main() {{ println!(\"{{}}\", r#\"{reply}\"#); std::process::exit({code}); }}")
    }
}

/// The `where --json` reply of a ready tool that runs `version`.
fn version_reply(version: &str) -> String {
    format!(r#"{{"ok": true, "data": {{"running_version": "{version}"}}}}"#)
}

/// The directory of the `git` found on the real `PATH`.
fn git_dir() -> Result<PathBuf, Box<dyn Error>> {
    let path = env::var_os("PATH").ok_or("PATH is not set")?;
    let exe = format!("git{}", env::consts::EXE_SUFFIX);
    env::split_paths(&path)
        .find(|dir| dir.join(&exe).is_file())
        .ok_or_else(|| "git is not on the real PATH".into())
}

/// A repository directory plus the `PATH` the test runs `phase` with: the
/// fake tools first, then the directory of the real `git`.
struct Sandbox {
    repo: TempDir,
    bin: TempDir,
    path: OsString,
}

impl Sandbox {
    /// Builds a sandbox where each tool is either on `PATH` with the given
    /// answer, or missing when `None`.
    fn new(todo: Option<Answer>, dossier: Option<Answer>) -> Result<Self, Box<dyn Error>> {
        let bin = TempDir::new()?;
        let path = env::join_paths([bin.path().to_path_buf(), git_dir()?])?;
        let sandbox = Self {
            repo: TempDir::new()?,
            bin,
            path,
        };
        if let Some(answer) = todo {
            sandbox.install("todo", answer)?;
        }
        if let Some(answer) = dossier {
            sandbox.install("dossier", answer)?;
        }
        Ok(sandbox)
    }

    /// Compiles a fake tool called `name` into the `PATH` directory.
    fn install(&self, name: &str, answer: Answer) -> Result<(), Box<dyn Error>> {
        let work = TempDir::new()?;
        let source = work.path().join(format!("{name}.rs"));
        fs::write(&source, answer.source())?;
        let exe = self
            .bin
            .path()
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let output = Process::new(rustc)
            .arg("--edition=2021")
            .arg("-o")
            .arg(&exe)
            .arg(&source)
            .stdin(Stdio::null())
            .output()?;
        if !output.status.success() {
            return Err(format!(
                "rustc could not build the fake {name}: {}",
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
        Ok(())
    }

    /// Runs `phase --json --dir <repo> <args>` with the sandbox `PATH`.
    fn phase(&self, args: &[&str]) -> io::Result<Output> {
        self.phase_with_json(true, args)
    }

    /// Runs `phase [--json] --dir <repo> <args>` with the sandbox `PATH`.
    fn phase_with_json(&self, json: bool, args: &[&str]) -> io::Result<Output> {
        let mut command = Process::new(env!("CARGO_BIN_EXE_phase"));
        if json {
            command.arg("--json");
        }
        command
            .arg("--dir")
            .arg(self.repo.path())
            .args(args)
            .env("PATH", &self.path)
            .stdin(Stdio::null())
            .output()
    }
}

/// Parses the `--json` envelope a failed or successful run printed.
fn parse_envelope(output: &Output) -> Result<Value, Box<dyn Error>> {
    Ok(serde_json::from_slice(&output.stdout)?)
}

/// The string at `error.<field>` in an envelope, or an empty string.
fn error_text(envelope: &Value, field: &str) -> String {
    envelope["error"][field]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// The `error.fixes` list in an envelope.
fn error_fixes(envelope: &Value) -> Vec<String> {
    envelope["error"]["fixes"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Whether the run printed the `prereq_missing` code anywhere.
fn mentions_prereq_missing(output: &Output) -> bool {
    String::from_utf8_lossy(&output.stdout).contains("prereq_missing")
        || String::from_utf8_lossy(&output.stderr).contains("prereq_missing")
}

// ---------------------------------------------------------------- both ready

#[test]
fn both_tools_ready_lets_the_command_run() -> TestResult {
    let sandbox = Sandbox::new(Some(Answer::Ready), Some(Answer::Ready))?;
    let output = sandbox.phase(&["status"])?;
    let envelope = parse_envelope(&output)?;
    assert_ne!(
        error_text(&envelope, "code"),
        "prereq_missing",
        "{envelope}"
    );
    assert_ne!(output.status.code(), Some(2), "{envelope}");
    Ok(())
}

// ------------------------------------------------------------- todo version

#[test]
fn todo_1_8_0_passes_the_version_check() -> TestResult {
    let sandbox = Sandbox::new(Some(Answer::Version("1.8.0")), Some(Answer::Ready))?;
    let output = sandbox.phase(&["status"])?;
    let envelope = parse_envelope(&output)?;
    assert_ne!(
        error_text(&envelope, "code"),
        "prereq_missing",
        "{envelope}"
    );
    assert_ne!(output.status.code(), Some(2), "{envelope}");
    Ok(())
}

#[test]
fn todo_1_7_0_is_refused_naming_both_versions() -> TestResult {
    let sandbox = Sandbox::new(Some(Answer::Version("1.7.0")), Some(Answer::Ready))?;
    let output = sandbox.phase(&["status"])?;
    assert_eq!(output.status.code(), Some(2));
    let envelope = parse_envelope(&output)?;
    assert_eq!(
        error_text(&envelope, "code"),
        "prereq_missing",
        "{envelope}"
    );
    let message = error_text(&envelope, "message");
    assert!(message.contains("1.8.0"), "{envelope}");
    assert!(message.contains("1.7.0"), "{envelope}");
    assert!(
        error_text(&envelope, "hint").contains("update todo"),
        "{envelope}"
    );
    assert!(error_fixes(&envelope).is_empty(), "{envelope}");
    Ok(())
}

#[test]
fn todo_without_running_version_is_refused() -> TestResult {
    let sandbox = Sandbox::new(Some(Answer::NoVersion), Some(Answer::Ready))?;
    let output = sandbox.phase(&["status"])?;
    assert_eq!(output.status.code(), Some(2));
    let envelope = parse_envelope(&output)?;
    assert_eq!(
        error_text(&envelope, "code"),
        "prereq_missing",
        "{envelope}"
    );
    assert!(
        error_text(&envelope, "message").contains("reports no version"),
        "{envelope}"
    );
    Ok(())
}

// --------------------------------------------------------- one tool missing

#[test]
fn todo_missing_from_path_refuses_with_an_install_hint() -> TestResult {
    let sandbox = Sandbox::new(None, Some(Answer::Ready))?;
    let output = sandbox.phase(&["status"])?;
    assert_eq!(output.status.code(), Some(2));
    let envelope = parse_envelope(&output)?;
    assert_eq!(
        error_text(&envelope, "code"),
        "prereq_missing",
        "{envelope}"
    );
    assert!(
        error_text(&envelope, "message").contains("todo"),
        "{envelope}"
    );
    assert!(
        error_text(&envelope, "hint").contains("install todo"),
        "{envelope}"
    );
    assert!(error_fixes(&envelope).is_empty(), "{envelope}");
    Ok(())
}

#[test]
fn dossier_missing_from_path_refuses_with_an_install_hint() -> TestResult {
    let sandbox = Sandbox::new(Some(Answer::Ready), None)?;
    let output = sandbox.phase(&["status"])?;
    assert_eq!(output.status.code(), Some(2));
    let envelope = parse_envelope(&output)?;
    assert_eq!(
        error_text(&envelope, "code"),
        "prereq_missing",
        "{envelope}"
    );
    assert!(
        error_text(&envelope, "hint").contains("install dossier"),
        "{envelope}"
    );
    assert!(error_fixes(&envelope).is_empty(), "{envelope}");
    Ok(())
}

#[test]
fn todo_not_initialized_refuses_with_todo_init() -> TestResult {
    let sandbox = Sandbox::new(Some(Answer::NotInitialized), Some(Answer::Ready))?;
    let output = sandbox.phase(&["status"])?;
    assert_eq!(output.status.code(), Some(2));
    let envelope = parse_envelope(&output)?;
    assert_eq!(
        error_text(&envelope, "code"),
        "prereq_missing",
        "{envelope}"
    );
    assert_eq!(error_fixes(&envelope), ["todo init"], "{envelope}");
    Ok(())
}

#[test]
fn dossier_not_initialized_refuses_with_dossier_init() -> TestResult {
    let sandbox = Sandbox::new(Some(Answer::Ready), Some(Answer::NotInitialized))?;
    let output = sandbox.phase(&["status"])?;
    assert_eq!(output.status.code(), Some(2));
    let envelope = parse_envelope(&output)?;
    assert_eq!(
        error_text(&envelope, "code"),
        "prereq_missing",
        "{envelope}"
    );
    assert_eq!(
        error_fixes(&envelope),
        ["dossier init --code <CODE>"],
        "{envelope}"
    );
    Ok(())
}

// ----------------------------------------------------------- both not ready

#[test]
fn both_uninitialized_list_both_fixes_in_order() -> TestResult {
    let sandbox = Sandbox::new(Some(Answer::NotInitialized), Some(Answer::NotInitialized))?;
    let output = sandbox.phase(&["status"])?;
    assert_eq!(output.status.code(), Some(2));
    let envelope = parse_envelope(&output)?;
    assert_eq!(
        error_fixes(&envelope),
        ["todo init", "dossier init --code <CODE>"],
        "{envelope}"
    );
    Ok(())
}

#[test]
fn both_missing_from_path_give_both_install_hints() -> TestResult {
    let sandbox = Sandbox::new(None, None)?;
    let output = sandbox.phase(&["status"])?;
    assert_eq!(output.status.code(), Some(2));
    let envelope = parse_envelope(&output)?;
    assert_eq!(
        error_text(&envelope, "code"),
        "prereq_missing",
        "{envelope}"
    );
    let hint = error_text(&envelope, "hint");
    assert!(hint.contains("install todo"), "{envelope}");
    assert!(hint.contains("install dossier"), "{envelope}");
    assert!(error_fixes(&envelope).is_empty(), "{envelope}");
    Ok(())
}

#[test]
fn exit_zero_with_ok_false_is_not_ready() -> TestResult {
    let sandbox = Sandbox::new(Some(Answer::OkFalse), Some(Answer::Ready))?;
    let output = sandbox.phase(&["status"])?;
    assert_eq!(output.status.code(), Some(2));
    let envelope = parse_envelope(&output)?;
    assert_eq!(
        error_text(&envelope, "code"),
        "prereq_missing",
        "{envelope}"
    );
    assert_eq!(error_fixes(&envelope), ["todo init"], "{envelope}");
    Ok(())
}

// ------------------------------------------------------------ skipped commands

#[test]
fn version_skips_the_check_without_tools() -> TestResult {
    let sandbox = Sandbox::new(None, None)?;
    let output = sandbox.phase_with_json(false, &["version"])?;
    assert_eq!(output.status.code(), Some(0));
    assert!(!mentions_prereq_missing(&output));
    Ok(())
}

#[test]
fn guard_skips_the_check_without_tools() -> TestResult {
    let sandbox = Sandbox::new(None, None)?;
    let output = sandbox.phase(&["guard"])?;
    assert_ne!(output.status.code(), Some(2));
    assert!(!mentions_prereq_missing(&output));
    Ok(())
}

#[test]
fn help_and_completions_skip_the_check_without_tools() -> TestResult {
    let sandbox = Sandbox::new(None, None)?;
    for args in [&["help"][..], &["completions", "bash"][..]] {
        let output = sandbox.phase_with_json(false, args)?;
        assert!(!mentions_prereq_missing(&output), "{args:?}");
        assert_ne!(output.status.code(), Some(2), "{args:?}");
    }
    Ok(())
}
