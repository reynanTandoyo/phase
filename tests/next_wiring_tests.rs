//! Integration tests for the next-step wiring (T-043; DEC-015).
//!
//! Each test runs the real `phase` binary in a temporary git checkout with
//! `PATH` set to a directory that holds fake `todo` and `dossier` executables
//! first, so no real `todo` or `dossier` is needed. The fakes are compiled with
//! `rustc` as in `prereq_tests.rs`, because a bare program name only resolves to
//! an executable on Windows. A fake prints `<fixtures>/<arguments joined by _>.json`
//! (without `--json`), so `list --json` reads `list.json` and `show T-001 --json`
//! reads `show_T-001.json`. A missing fixture is a NOT_FOUND answer.

#[path = "support/new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use std::env;
use std::error::Error;
use std::fs;
use std::iter;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use phase::error::EXIT_REFUSED;
use serde_json::{Value, json};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

/// The fake tool: prints the fixture named after its arguments, or a NOT_FOUND
/// envelope with exit 1 when the fixture is missing.
const FAKE_TOOL: &str = r#"
use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let dir = PathBuf::from(env::var_os("PHASE_FAKE_DIR").unwrap_or_default());
    // `--json` and `--fields <list>` (todo 1.4+, asked for by phase) do not
    // change which fixture answers.
    let mut args: Vec<String> = Vec::new();
    let mut raw = env::args().skip(1);
    while let Some(arg) = raw.next() {
        if arg == "--fields" {
            raw.next();
        } else if arg != "--json" {
            args.push(arg);
        }
    }
    match fs::read_to_string(dir.join(format!("{}.json", args.join("_")))) {
        Ok(text) => print!("{text}"),
        Err(_) => {
            println!("{{\"ok\": false, \"error\": {{\"code\": \"NOT_FOUND\", \"message\": \"no fixture\"}}}}");
            std::process::exit(1);
        }
    }
}
"#;

/// The phase.toml every sandbox commits (as in `lifecycle_tests.rs`).
/// Only Claude workers, so the gates need no Antigravity hook (DEC-067).
const PHASE_TOML: &str = r#"live_check_cmd = "echo ok"
agents.levels.1 = [{ runner = "claude", model = "claude-test" }]
agents.levels.2 = [{ runner = "claude", model = "claude-test" }]
agents.levels.3 = [{ runner = "claude", model = "claude-test" }]
"#;

/// The Claude guard hook the gates require (as in `lifecycle_tests.rs`).
const CLAUDE_HOOK: &str = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"phase guard"}]}]}}"#;

/// `todo where --json` and `dossier where --json`: both tools are ready.
const WHERE_READY: &str = r#"{"ok": true, "data": {"running_version": "1.8.0"}}"#;

/// `todo list --json` with one open task, T-001.
const LIST_ONE_OPEN: &str = r#"{"ok": true, "data": {"tasks": [{"id": "T-001", "title": "First task", "status": "open", "difficulty": 2}]}}"#;

/// `todo show T-001 --json` for the same open task.
const SHOW_T001: &str = r#"{"ok": true, "data": {"id": "T-001", "title": "First task", "status": "open", "difficulty": 2}}"#;

/// A temporary checkout on `main`, the fake tools and their fixtures.
struct Sandbox {
    _root: TempDir,
    repo: PathBuf,
    bin: PathBuf,
    fixtures: PathBuf,
}

impl Sandbox {
    /// A checkout with a committed phase.toml and Claude guard hook, and fake
    /// tools that report ready with no tasks.
    fn new() -> Result<Self, Box<dyn Error>> {
        let root = TempDir::new()?;
        let sandbox = Self {
            repo: root.path().join("repo"),
            bin: root.path().join("bin"),
            fixtures: root.path().join("fixtures"),
            _root: root,
        };
        fs::create_dir_all(&sandbox.repo)?;
        fs::create_dir_all(&sandbox.bin)?;
        fs::create_dir_all(&sandbox.fixtures)?;
        sandbox.install_fake_tools()?;
        sandbox.fixture("where", WHERE_READY)?;

        new_repo(&sandbox.repo, &[]);
        write_file(&sandbox.repo, "phase.toml", PHASE_TOML)?;
        write_file(&sandbox.repo, ".claude/settings.json", CLAUDE_HOOK)?;
        git(&sandbox.repo, &["add", "-A"])?;
        git(&sandbox.repo, &["commit", "-q", "-m", "initial"])?;
        Ok(sandbox)
    }

    /// Compiles the fake tool once as `todo` and copies it to `dossier`.
    fn install_fake_tools(&self) -> Result<(), Box<dyn Error>> {
        let work = TempDir::new()?;
        let source = work.path().join("fake_tool.rs");
        fs::write(&source, FAKE_TOOL)?;
        let todo = self.bin.join(format!("todo{}", env::consts::EXE_SUFFIX));
        let rustc = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let output = Command::new(rustc)
            .arg("--edition=2021")
            .arg("-o")
            .arg(&todo)
            .arg(&source)
            .output()?;
        if !output.status.success() {
            return Err(format!(
                "cannot compile the fake tool: {}",
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
        fs::copy(
            &todo,
            self.bin.join(format!("dossier{}", env::consts::EXE_SUFFIX)),
        )?;
        Ok(())
    }

    /// Writes the answer the fake tools give for `name` (`list`, `show_T-001`, ...).
    fn fixture(&self, name: &str, body: &str) -> Result<(), Box<dyn Error>> {
        fs::write(self.fixtures.join(format!("{name}.json")), body)?;
        Ok(())
    }

    /// Runs `phase --json --dir <repo> <args>` with the fake tools first on `PATH`.
    fn phase(&self, args: &[&str]) -> Result<Output, Box<dyn Error>> {
        let inherited = env::var_os("PATH").unwrap_or_default();
        let path =
            env::join_paths(iter::once(self.bin.clone()).chain(env::split_paths(&inherited)))?;
        Ok(Command::new(env!("CARGO_BIN_EXE_phase"))
            .arg("--json")
            .arg("--dir")
            .arg(&self.repo)
            .args(args)
            .env("PATH", path)
            .env("PHASE_FAKE_DIR", &self.fixtures)
            .stdin(Stdio::null())
            .output()?)
    }
}

fn git(dir: &Path, args: &[&str]) -> Result<(), Box<dyn Error>> {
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
        .output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into())
    }
}

fn write_file(dir: &Path, relative: &str, content: &str) -> Result<(), Box<dyn Error>> {
    let path = dir.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content)?;
    Ok(())
}

/// Fails with both streams in the message when `output` did not succeed.
fn assert_ok(output: &Output) {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The JSON envelope a command printed on stdout.
fn envelope(output: &Output) -> Result<Value, Box<dyn Error>> {
    Ok(serde_json::from_slice(&output.stdout)?)
}

#[test]
fn status_outside_a_cycle_names_phase_start() -> TestResult {
    let sandbox = Sandbox::new()?;
    let output = sandbox.phase(&["status"])?;
    assert_ok(&output);
    let answer = envelope(&output)?;
    assert_eq!(answer["ok"], true);
    assert_eq!(answer["next"], json!(["phase start"]));
    Ok(())
}

#[test]
fn status_in_code_names_the_dispatch_for_each_ready_task() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.fixture("list", LIST_ONE_OPEN)?;
    // phase also lists every task to find each one's parent milestones.
    sandbox.fixture("list_--status_all", LIST_ONE_OPEN)?;
    sandbox.fixture("show_T-001", SHOW_T001)?;
    assert_ok(&sandbox.phase(&["start"])?);

    let output = sandbox.phase(&["status"])?;
    assert_ok(&output);
    let answer = envelope(&output)?;
    assert_eq!(answer["next"], json!(["phase dispatch T-001"]));
    Ok(())
}

#[test]
fn refused_advance_carries_its_fix_commands_in_the_json_error() -> TestResult {
    let sandbox = Sandbox::new()?;

    // Outside a cycle the only fix is `phase start`.
    let outside = sandbox.phase(&["advance"])?;
    assert_eq!(outside.status.code(), Some(EXIT_REFUSED));
    let answer = envelope(&outside)?;
    assert_eq!(answer["ok"], false);
    assert_eq!(answer["error"]["code"], "gate_refused");
    assert_eq!(answer["error"]["fixes"], json!(["phase start"]));
    assert_eq!(answer["next"], json!(["phase start"]));

    // In CODE with an open in-scope task the refusal names its dispatch.
    sandbox.fixture("list", LIST_ONE_OPEN)?;
    // phase also lists every task to find each one's parent milestones.
    sandbox.fixture("list_--status_all", LIST_ONE_OPEN)?;
    sandbox.fixture("show_T-001", SHOW_T001)?;
    assert_ok(&sandbox.phase(&["start"])?);
    let refused = sandbox.phase(&["advance"])?;
    assert_eq!(refused.status.code(), Some(EXIT_REFUSED));
    let answer = envelope(&refused)?;
    assert_eq!(answer["ok"], false);
    assert_eq!(answer["error"]["code"], "gate_refused");
    assert_eq!(answer["error"]["fixes"], json!(["phase dispatch T-001"]));
    assert_eq!(answer["next"], json!(["phase dispatch T-001"]));
    Ok(())
}
