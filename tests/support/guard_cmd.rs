//! Shared helpers of the `guard_cmd_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use phase::state::{CycleState, PhaseKind};
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use tempfile::TempDir;

/// The accepted config of most tests: Rust blocks, one live-test allowlist entry.
pub const RUST_TOML: &str = r#"
presets = ["rust"]
test_cmd = "cargo test"
build_cmd = "cargo build --release"
live_check_cmd = "cargo run -- --help"
live_edit_allowlist = ["README.md"]
"#;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=tester",
            "-c",
            "user.email=tester@example.com",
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

/// A repository with one commit, a working `phase.toml`, `README.md` and
/// `src/main.rs`. Nothing under `.git/phase/` exists yet.
pub fn repo(working_toml: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    new_repo(dir.path(), &[]);
    fs::write(dir.path().join("phase.toml"), working_toml).unwrap();
    fs::write(dir.path().join("README.md"), "readme\n").unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").unwrap();
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    dir
}

pub fn phase_dir(dir: &Path) -> std::path::PathBuf {
    let path = dir.join(".git").join("phase");
    fs::create_dir_all(&path).unwrap();
    path
}

pub fn accept(dir: &Path, toml: &str) {
    fs::write(phase_dir(dir).join("config.accepted.toml"), toml).unwrap();
}

pub fn write_state(dir: &Path, state: &CycleState) {
    fs::write(
        phase_dir(dir).join("state.json"),
        serde_json::to_string_pretty(state).unwrap(),
    )
    .unwrap();
}

pub fn state_in(phase: PhaseKind) -> CycleState {
    CycleState {
        phase,
        ..CycleState::default()
    }
}

/// A repository in `phase` whose accepted config is `RUST_TOML`.
pub fn cycle(phase: PhaseKind) -> TempDir {
    let dir = repo(RUST_TOML);
    accept(dir.path(), RUST_TOML);
    write_state(dir.path(), &state_in(phase));
    dir
}

// ---------------------------------------------------------------------------
// Running the guard
// ---------------------------------------------------------------------------

/// Pipes `input` into `phase guard <args>`. The process runs outside every
/// repository, so only the `cwd` in the payload can find the repository.
pub fn guard_with(args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_phase"))
        .arg("guard")
        .args(args)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(mut stdin) = child.stdin.take() {
        // The guard may answer before it reads everything; a closed pipe is fine.
        let _ = stdin.write_all(input.as_bytes());
    }
    let output = child.wait_with_output().unwrap();
    // The guard never exits 1, 2 or 3 (DEC-006 does not apply to it).
    assert_eq!(output.status.code(), Some(0), "{}", describe(&output));
    output
}

pub fn guard(input: &str) -> Output {
    guard_with(&["--harness", "claude"], input)
}

pub fn describe(output: &Output) -> String {
    format!(
        "stdout: {} / stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

pub fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub fn bash(cwd: &Path, command: &str) -> String {
    json!({
        "tool_name": "Bash",
        "tool_input": { "command": command },
        "cwd": text(cwd),
    })
    .to_string()
}

pub fn edit(cwd: &Path, file: &str) -> String {
    json!({
        "tool_name": "Edit",
        "tool_input": { "file_path": file, "old_string": "a", "new_string": "b" },
        "cwd": text(cwd),
    })
    .to_string()
}

/// Asserts a silent allow: exit 0, nothing on stdout.
pub fn assert_allowed(output: &Output) {
    assert_eq!(output.status.code(), Some(0), "{}", describe(output));
    assert!(output.stdout.is_empty(), "{}", describe(output));
}

/// Asserts a Claude Code denial and returns its reason.
pub fn denied_reason(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(0), "{}", describe(output));
    let answer: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("stdout is not JSON ({error}): {}", describe(output)));
    let specific = &answer["hookSpecificOutput"];
    assert_eq!(specific["hookEventName"], "PreToolUse", "{answer}");
    assert_eq!(specific["permissionDecision"], "deny", "{answer}");
    specific["permissionDecisionReason"]
        .as_str()
        .unwrap_or_else(|| panic!("no reason in {answer}"))
        .to_owned()
}

/// Asserts a fail-open answer: exit 0, nothing on stdout, one warning line.
pub fn assert_fail_open(output: &Output) {
    assert_eq!(output.status.code(), Some(0), "{}", describe(output));
    assert!(output.stdout.is_empty(), "{}", describe(output));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr.trim().lines().count(), 1, "{}", describe(output));
    assert!(stderr.starts_with("phase guard:"), "{}", describe(output));
}

/// A Claude Code `Write` call for `file`, run in `cwd`.
pub fn write(cwd: &Path, file: &str) -> String {
    json!({
        "tool_name": "Write",
        "tool_input": { "file_path": file, "content": "note\n" },
        "cwd": text(cwd),
    })
    .to_string()
}
