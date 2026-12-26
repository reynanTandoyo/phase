//! Integration tests for `phase guard` (DEC-005, DEC-009, T-022): tool-call JSON
//! is piped into the compiled binary, against temporary git repositories that
//! hold a frozen accepted config and a cycle state in every phase.
//!
//! Checked here: a block is exit 0 with the deny JSON on stdout, an allow is
//! exit 0 with nothing on stdout, the protection rules run in OFF and DONE, the
//! working `phase.toml` counts only once accepted, and every internal failure
//! fails open with exit 0 and a one-line warning on stderr. The guard never
//! returns the DEC-006 exit codes 1, 2 or 3.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use phase::state::{CycleState, PhaseKind, Stamp, StampOutcome};
use serde_json::{Value, json};
use tempfile::TempDir;

/// The accepted config of most tests: Rust blocks, one live-test allowlist entry.
const RUST_TOML: &str = r#"
presets = ["rust"]
test_cmd = "cargo test"
build_cmd = "cargo build --release"
live_check_cmd = "cargo run -- --help"
live_edit_allowlist = ["README.md"]
"#;

/// A config that blocks nothing: no presets, no extra patterns and no configured
/// test or build command (a configured one is always blocked in CODE).
const LOOSE_TOML: &str = r#"
live_check_cmd = "cargo run -- --help"
live_edit_allowlist = ["README.md"]
"#;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

fn git(dir: &Path, args: &[&str]) -> String {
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
fn repo(working_toml: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    fs::write(dir.path().join("phase.toml"), working_toml).unwrap();
    fs::write(dir.path().join("README.md"), "readme\n").unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").unwrap();
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    dir
}

fn phase_dir(dir: &Path) -> std::path::PathBuf {
    let path = dir.join(".git").join("phase");
    fs::create_dir_all(&path).unwrap();
    path
}

fn accept(dir: &Path, toml: &str) {
    fs::write(phase_dir(dir).join("config.accepted.toml"), toml).unwrap();
}

fn write_state(dir: &Path, state: &CycleState) {
    fs::write(
        phase_dir(dir).join("state.json"),
        serde_json::to_string_pretty(state).unwrap(),
    )
    .unwrap();
}

fn state_in(phase: PhaseKind) -> CycleState {
    CycleState {
        phase,
        ..CycleState::default()
    }
}

/// A repository in `phase` whose accepted config is `RUST_TOML`.
fn cycle(phase: PhaseKind) -> TempDir {
    let dir = repo(RUST_TOML);
    accept(dir.path(), RUST_TOML);
    write_state(dir.path(), &state_in(phase));
    dir
}

/// A repository in BUILD with a test stamp of `outcome` taken at HEAD.
fn build_with_stamp(outcome: Option<StampOutcome>) -> TempDir {
    let dir = repo(RUST_TOML);
    accept(dir.path(), RUST_TOML);
    let sha = git(dir.path(), &["rev-parse", "HEAD"]);
    let mut state = state_in(PhaseKind::Build);
    state.test_stamp = outcome.map(|outcome| Stamp {
        sha: sha.clone(),
        at: "2026-12-15T10:00:00+00:00".to_owned(),
        command: "cargo test".to_owned(),
        exit_code: i32::from(outcome == StampOutcome::Fail),
        outcome,
    });
    write_state(dir.path(), &state);
    dir
}

// ---------------------------------------------------------------------------
// Running the guard
// ---------------------------------------------------------------------------

/// Pipes `input` into `phase guard <args>`. The process runs outside every
/// repository, so only the `cwd` in the payload can find the repository.
fn guard_with(args: &[&str], input: &str) -> Output {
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

fn guard(input: &str) -> Output {
    guard_with(&["--harness", "claude"], input)
}

fn describe(output: &Output) -> String {
    format!(
        "stdout: {} / stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn bash(cwd: &Path, command: &str) -> String {
    json!({
        "tool_name": "Bash",
        "tool_input": { "command": command },
        "cwd": text(cwd),
    })
    .to_string()
}

fn edit(cwd: &Path, file: &str) -> String {
    json!({
        "tool_name": "Edit",
        "tool_input": { "file_path": file, "old_string": "a", "new_string": "b" },
        "cwd": text(cwd),
    })
    .to_string()
}

/// Asserts a silent allow: exit 0, nothing on stdout.
fn assert_allowed(output: &Output) {
    assert_eq!(output.status.code(), Some(0), "{}", describe(output));
    assert!(output.stdout.is_empty(), "{}", describe(output));
}

/// Asserts a Claude Code denial and returns its reason.
fn denied_reason(output: &Output) -> String {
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
fn assert_fail_open(output: &Output) {
    assert_eq!(output.status.code(), Some(0), "{}", describe(output));
    assert!(output.stdout.is_empty(), "{}", describe(output));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr.trim().lines().count(), 1, "{}", describe(output));
    assert!(stderr.starts_with("phase guard:"), "{}", describe(output));
}

// ---------------------------------------------------------------------------
// Per-phase rules
// ---------------------------------------------------------------------------

#[test]
fn code_denies_a_test_run_with_the_deny_json() {
    let dir = cycle(PhaseKind::Code);
    let output = guard(&bash(dir.path(), "cargo test --all"));
    let reason = denied_reason(&output);
    assert!(reason.starts_with("phase guard:"), "{reason}");
    assert!(reason.contains("CODE"), "{reason}");
    assert!(reason.contains("phase advance"), "{reason}");
    assert!(output.stderr.is_empty(), "{}", describe(&output));
}

#[test]
fn code_allows_static_checks_and_edits() {
    let dir = cycle(PhaseKind::Code);
    for command in ["cargo check --all-targets", "cargo clippy", "git status"] {
        assert_allowed(&guard(&bash(dir.path(), command)));
    }
    let file = text(&dir.path().join("src/main.rs"));
    assert_allowed(&guard(&edit(dir.path(), &file)));
}

#[test]
fn code_denies_todo_done_unless_the_check_is_deferred() {
    let dir = cycle(PhaseKind::Code);
    let output = guard(&bash(dir.path(), "todo done T-1"));
    let reason = denied_reason(&output);
    assert!(reason.contains("DEC-029"), "{reason}");
    assert!(reason.contains("--defer-verify"), "{reason}");
    assert_allowed(&guard(&bash(dir.path(), "todo done T-1 --defer-verify")));
}

#[test]
fn test_phase_allows_tests_and_denies_a_release_build() {
    let dir = cycle(PhaseKind::Test);
    assert_allowed(&guard(&bash(dir.path(), "cargo test --test state_tests")));
    let reason = denied_reason(&guard(&bash(dir.path(), "cargo build --release")));
    assert!(reason.contains("TEST"), "{reason}");
}

#[test]
fn test_phase_denies_a_whole_suite_test_run_by_default() {
    // test_scope defaults to "changed" (DEC-041).
    let dir = cycle(PhaseKind::Test);
    let reason = denied_reason(&guard(&bash(dir.path(), "cargo test")));
    assert!(reason.contains("whole-suite"), "{reason}");
}

#[test]
fn build_denies_a_release_build_without_a_test_stamp() {
    let dir = build_with_stamp(None);
    let reason = denied_reason(&guard(&bash(dir.path(), "cargo build --release")));
    assert!(reason.contains("BUILD"), "{reason}");
}

#[test]
fn build_denies_a_release_build_after_a_failed_test_run() {
    let dir = build_with_stamp(Some(StampOutcome::Fail));
    denied_reason(&guard(&bash(dir.path(), "cargo build --release")));
}

#[test]
fn build_allows_a_release_build_with_a_fresh_passing_stamp() {
    let dir = build_with_stamp(Some(StampOutcome::Pass));
    assert_allowed(&guard(&bash(dir.path(), "cargo build --release")));
}

#[test]
fn build_allows_a_quoted_or_exe_release_build_with_a_fresh_passing_stamp() {
    // The program name is judged where the command starts, so quoting it or
    // giving it a `.exe` suffix does not hide the build from the stamp check.
    let dir = build_with_stamp(Some(StampOutcome::Pass));
    for command in ["\"cargo\" build --release", "cargo.exe build --release"] {
        assert_allowed(&guard(&bash(dir.path(), command)));
    }
}

#[test]
fn build_denies_a_quoted_or_exe_release_build_without_a_stamp() {
    let dir = build_with_stamp(None);
    for command in ["\"cargo\" build --release", "cargo.exe build --release"] {
        let reason = denied_reason(&guard(&bash(dir.path(), command)));
        assert!(reason.contains("BUILD"), "{reason}");
    }
}

#[test]
fn build_denies_a_release_build_once_the_work_tree_is_dirty() {
    let dir = build_with_stamp(Some(StampOutcome::Pass));
    fs::write(
        dir.path().join("src/main.rs"),
        "fn main() { /* edited */ }\n",
    )
    .unwrap();
    let reason = denied_reason(&guard(&bash(dir.path(), "cargo build --release")));
    assert!(reason.contains("stale"), "{reason}");
}

#[test]
fn live_test_denies_a_source_edit_and_allows_an_allowlisted_one() {
    let dir = cycle(PhaseKind::LiveTest);
    let source = text(&dir.path().join("src/main.rs"));
    let reason = denied_reason(&guard(&edit(dir.path(), &source)));
    assert!(reason.contains("LIVE_TEST"), "{reason}");

    let readme = text(&dir.path().join("README.md"));
    assert_allowed(&guard(&edit(dir.path(), &readme)));
}

#[test]
fn live_test_resolves_relative_edit_paths_against_the_payload_cwd() {
    let dir = cycle(PhaseKind::LiveTest);
    let src = dir.path().join("src");
    // `src/../README.md` is the allowlisted file, `main.rs` is src/main.rs.
    assert_allowed(&guard(&edit(&src, "../README.md")));
    denied_reason(&guard(&edit(&src, "main.rs")));
    // From the root, `README.md` is allowlisted and `src/main.rs` is not.
    assert_allowed(&guard(&edit(dir.path(), "README.md")));
    denied_reason(&guard(&edit(dir.path(), "src/main.rs")));
    // A path that climbs out of the repository is never allowlisted.
    denied_reason(&guard(&edit(&src, "../../README.md")));
}

/// A Claude Code `Write` call for `file`, run in `cwd`.
fn write(cwd: &Path, file: &str) -> String {
    json!({
        "tool_name": "Write",
        "tool_input": { "file_path": file, "content": "note\n" },
        "cwd": text(cwd),
    })
    .to_string()
}

#[test]
fn live_test_allows_a_write_to_a_file_outside_the_repository() {
    let dir = cycle(PhaseKind::LiveTest);
    let scratch = tempfile::tempdir().unwrap();
    let note = text(&scratch.path().join("notes.md"));
    assert_allowed(&guard(&write(dir.path(), &note)));
    // A folder that does not exist yet is outside the repository too.
    let script = text(&scratch.path().join("helpers/check.ps1"));
    assert_allowed(&guard(&write(dir.path(), &script)));
}

#[test]
fn live_test_denies_a_write_to_a_source_file_of_the_repository() {
    let dir = cycle(PhaseKind::LiveTest);
    let source = text(&dir.path().join("src/x.rs"));
    let reason = denied_reason(&guard(&write(dir.path(), &source)));
    assert!(reason.contains("LIVE_TEST"), "{reason}");
    // A new folder inside the repository is still inside it.
    let nested = text(&dir.path().join("src/new/x.rs"));
    denied_reason(&guard(&write(dir.path(), &nested)));
    // A relative path that climbs out of the repository is judged as before,
    // even when it names a sibling folder outside it.
    let scratch = tempfile::tempdir().unwrap();
    let sibling = scratch.path().file_name().unwrap().to_string_lossy();
    let climbing = format!("../{sibling}/x.rs");
    denied_reason(&guard(&write(dir.path(), &climbing)));
}

#[test]
fn live_test_denies_a_write_to_a_source_file_of_a_linked_worktree() {
    let dir = cycle(PhaseKind::LiveTest);
    let holder = tempfile::tempdir().unwrap();
    let worktree = holder.path().join("wt");
    git(
        dir.path(),
        &["worktree", "add", "-q", "-b", "wt", &text(&worktree)],
    );
    // From the main checkout, the linked worktree is still this repository.
    let in_worktree = text(&worktree.join("src/x.rs"));
    let reason = denied_reason(&guard(&write(dir.path(), &in_worktree)));
    assert!(reason.contains("LIVE_TEST"), "{reason}");
    // From the linked worktree, so is the main checkout.
    let in_main = text(&dir.path().join("src/x.rs"));
    denied_reason(&guard(&write(&worktree, &in_main)));
    denied_reason(&guard(&write(&worktree, &in_worktree)));
}

#[test]
fn live_test_still_allows_todo_md_with_the_default_allowlist() {
    let toml = r#"
presets = ["rust"]
live_check_cmd = "cargo run -- --help"
"#;
    let dir = repo(toml);
    accept(dir.path(), toml);
    write_state(dir.path(), &state_in(PhaseKind::LiveTest));
    let todo = text(&dir.path().join("TODO.md"));
    assert_allowed(&guard(&write(dir.path(), &todo)));
    assert_allowed(&guard(&write(dir.path(), "TODO.md")));
    denied_reason(&guard(&write(
        dir.path(),
        &text(&dir.path().join("src/x.rs")),
    )));
}

#[test]
fn live_test_does_not_block_shell_commands_or_other_tools() {
    let dir = cycle(PhaseKind::LiveTest);
    assert_allowed(&guard(&bash(dir.path(), "cargo run -- --help")));
    let read = json!({
        "tool_name": "Read",
        "tool_input": { "file_path": text(&dir.path().join("src/main.rs")) },
        "cwd": text(dir.path()),
    });
    assert_allowed(&guard(&read.to_string()));
}

#[test]
fn a_tool_the_guard_does_not_judge_is_allowed_without_a_repository() {
    // No repository at the cwd: an unknown tool is allowed before any lookup,
    // without even a warning.
    let elsewhere = tempfile::tempdir().unwrap();
    let read = json!({
        "tool_name": "Read",
        "tool_input": { "file_path": "x" },
        "cwd": text(elsewhere.path()),
    });
    assert_allowed(&guard(&read.to_string()));
}

// ---------------------------------------------------------------------------
// OFF and DONE: protection rules only
// ---------------------------------------------------------------------------

#[test]
fn off_and_done_allow_what_the_phase_rules_would_block() {
    for phase in [PhaseKind::Off, PhaseKind::Done] {
        let dir = cycle(phase);
        assert_allowed(&guard(&bash(dir.path(), "cargo test")));
        assert_allowed(&guard(&bash(dir.path(), "cargo build --release")));
        let source = text(&dir.path().join("src/main.rs"));
        assert_allowed(&guard(&edit(dir.path(), &source)));
    }
}

#[test]
fn protection_rules_still_run_in_off_and_done() {
    for phase in [PhaseKind::Off, PhaseKind::Done] {
        let dir = cycle(phase);

        let owner_only = denied_reason(&guard(&bash(dir.path(), "phase off")));
        assert!(owner_only.contains("phase off"), "{owner_only}");

        let state = text(&dir.path().join(".git/phase/state.json"));
        denied_reason(&guard(&edit(dir.path(), &state)));
        denied_reason(&guard(&bash(dir.path(), "cat .git/phase/state.json")));

        // Look-alikes stay allowed.
        assert_allowed(&guard(&bash(dir.path(), "phase status")));
    }
}

#[test]
fn a_direct_worker_start_is_denied_only_for_a_task_of_the_running_cycle() {
    let spawn = |dir: &Path, prompt: &str| {
        let input = json!({
            "tool_name": "Agent",
            "tool_input": { "prompt": prompt, "description": "worker" },
            "cwd": text(dir),
        });
        guard(&input.to_string())
    };
    for phase in [PhaseKind::Off, PhaseKind::Code, PhaseKind::Done] {
        let dir = cycle(phase);
        let mut state = state_in(phase);
        state.open_at_start = vec!["T-022".to_string()];
        state.start_max_task_id = Some(30);
        write_state(dir.path(), &state);

        let order = spawn(dir.path(), "Implement task T-022 now");
        if phase == PhaseKind::Code {
            let reason = denied_reason(&order);
            assert!(reason.contains("phase dispatch T-022"), "{reason}");
        } else {
            assert_allowed(&order);
        }
        // A task closed before the cycle, and a mere mention.
        assert_allowed(&spawn(dir.path(), "Implement task T-021 now"));
        assert_allowed(&spawn(dir.path(), "Look for bugs, see T-022"));
    }
}

#[test]
fn phase_toml_is_editable_between_cycles_and_frozen_during_one() {
    let off = cycle(PhaseKind::Off);
    let toml = text(&off.path().join("phase.toml"));
    assert_allowed(&guard(&edit(off.path(), &toml)));

    for phase in [
        PhaseKind::Code,
        PhaseKind::Test,
        PhaseKind::Build,
        PhaseKind::LiveTest,
    ] {
        let dir = cycle(phase);
        let toml = text(&dir.path().join("phase.toml"));
        let reason = denied_reason(&guard(&edit(dir.path(), &toml)));
        assert!(reason.contains("phase.toml"), "{reason}");
    }
}

#[test]
fn protection_rules_run_before_the_phase_rules() {
    // In CODE both rules object to this command; the protection refusal wins.
    let dir = cycle(PhaseKind::Code);
    let reason = denied_reason(&guard(&bash(dir.path(), "phase off && cargo test")));
    assert!(reason.contains("phase off"), "{reason}");
}

// ---------------------------------------------------------------------------
// The accepted config, not the working one
// ---------------------------------------------------------------------------

#[test]
fn a_loosened_working_phase_toml_is_ignored_until_accepted() {
    // The accepted config blocks `cargo test` in CODE; the working file no
    // longer does. The guard keeps using the accepted copy.
    let dir = repo(LOOSE_TOML);
    accept(dir.path(), RUST_TOML);
    write_state(dir.path(), &state_in(PhaseKind::Code));
    denied_reason(&guard(&bash(dir.path(), "cargo test")));
}

#[test]
fn a_stricter_working_phase_toml_is_ignored_until_accepted() {
    // The working file blocks `cargo test`; the accepted copy does not.
    let dir = repo(RUST_TOML);
    accept(dir.path(), LOOSE_TOML);
    write_state(dir.path(), &state_in(PhaseKind::Code));
    assert_allowed(&guard(&bash(dir.path(), "cargo test")));
}

#[test]
fn deleting_the_working_phase_toml_changes_nothing() {
    let dir = cycle(PhaseKind::Code);
    fs::remove_file(dir.path().join("phase.toml")).unwrap();
    denied_reason(&guard(&bash(dir.path(), "cargo test")));
}

// ---------------------------------------------------------------------------
// Harnesses
// ---------------------------------------------------------------------------

#[test]
fn claude_is_the_default_harness() {
    let dir = cycle(PhaseKind::Code);
    let output = guard_with(&[], &bash(dir.path(), "cargo test"));
    let answer: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(answer["hookSpecificOutput"]["permissionDecision"], "deny");
    assert!(answer.get("decision").is_none(), "{answer}");
}

#[test]
fn antigravity_gets_a_deny_on_stdout_with_exit_zero() {
    let dir = cycle(PhaseKind::Code);
    // The documented Antigravity hook contract (FND-004): toolCall.name/args in,
    // exactly {"decision":"deny","reason":...} out.
    let payload = json!({
        "conversationId": "c",
        "workspacePaths": [text(dir.path())],
        "hookEventName": "PreToolUse",
        "cwd": text(dir.path()),
        "toolCall": {
            "id": "t1",
            "name": "run_command",
            "args": { "CommandLine": "cargo test", "Cwd": text(dir.path()) },
        },
        "stepIdx": 3,
    })
    .to_string();
    let output = guard_with(&["--harness", "antigravity"], &payload);
    let answer: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("stdout is not JSON ({error}): {}", describe(&output)));
    let object = answer.as_object().unwrap();
    assert_eq!(object.len(), 2, "{answer}");
    assert_eq!(answer["decision"], "deny", "{answer}");
    let reason = answer["reason"].as_str().unwrap_or_default();
    assert!(reason.contains("CODE"), "{answer}");
}

#[test]
fn antigravity_allows_with_no_output() {
    let dir = cycle(PhaseKind::Code);
    let payload = json!({
        "tool_name": "run_command",
        "tool_input": { "CommandLine": "cargo check" },
        "cwd": text(dir.path()),
    })
    .to_string();
    assert_allowed(&guard_with(&["--harness", "antigravity"], &payload));
}

// ---------------------------------------------------------------------------
// Fail open
// ---------------------------------------------------------------------------

#[test]
fn no_accepted_config_fails_open_with_a_warning() {
    // A cycle state in CODE, but `phase start` never accepted a config.
    let dir = repo(RUST_TOML);
    write_state(dir.path(), &state_in(PhaseKind::Code));
    assert_fail_open(&guard(&bash(dir.path(), "cargo test")));
}

#[test]
fn a_broken_accepted_config_fails_open() {
    let dir = repo(RUST_TOML);
    accept(dir.path(), "this is [not valid toml");
    write_state(dir.path(), &state_in(PhaseKind::Code));
    assert_fail_open(&guard(&bash(dir.path(), "cargo test")));
}

#[test]
fn an_accepted_config_that_fails_validation_fails_open() {
    // `live_check_cmd` is required, so this parses but does not validate.
    let dir = repo(RUST_TOML);
    accept(dir.path(), "presets = [\"rust\"]\n");
    write_state(dir.path(), &state_in(PhaseKind::Code));
    assert_fail_open(&guard(&bash(dir.path(), "cargo test")));
}

#[test]
fn a_corrupt_state_file_fails_open() {
    let dir = repo(RUST_TOML);
    accept(dir.path(), RUST_TOML);
    fs::write(
        phase_dir(dir.path()).join("state.json"),
        "{ this is not json",
    )
    .unwrap();
    assert_fail_open(&guard(&bash(dir.path(), "cargo test")));
    // The guard does not repair or rewrite what it could not read.
    let kept = fs::read_to_string(dir.path().join(".git/phase/state.json")).unwrap();
    assert_eq!(kept, "{ this is not json");
}

#[test]
fn a_missing_state_file_means_off_and_allows() {
    let dir = repo(RUST_TOML);
    accept(dir.path(), RUST_TOML);
    assert_allowed(&guard(&bash(dir.path(), "cargo test")));
}

#[test]
fn malformed_stdin_fails_open() {
    for input in [
        "",
        "   \n",
        "not json at all",
        "[1, 2, 3]",
        "{\"cwd\": \"x\"}",
        "{",
    ] {
        assert_fail_open(&guard(input));
    }
}

#[test]
fn a_cwd_outside_any_git_repository_fails_open() {
    let elsewhere = tempfile::tempdir().unwrap();
    assert_fail_open(&guard(&bash(elsewhere.path(), "cargo test")));
}

#[test]
fn a_missing_cwd_directory_fails_open() {
    let elsewhere = tempfile::tempdir().unwrap();
    let missing = elsewhere.path().join("does-not-exist");
    assert_fail_open(&guard(&bash(&missing, "cargo test")));
}

#[test]
fn a_hook_command_run_without_a_payload_cwd_uses_the_dir_flag() {
    // The harness always sends `cwd`; without it the global `--dir` is used.
    let dir = cycle(PhaseKind::Code);
    let payload = json!({
        "tool_name": "Bash",
        "tool_input": { "command": "cargo test" },
    })
    .to_string();
    let mut child = Command::new(env!("CARGO_BIN_EXE_phase"))
        .arg("--dir")
        .arg(dir.path())
        .args(["guard", "--harness", "claude"])
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(payload.as_bytes());
    }
    let output = child.wait_with_output().unwrap();
    denied_reason(&output);
}

// ---------------------------------------------------------------------------
// The guard changes nothing
// ---------------------------------------------------------------------------

#[test]
fn the_guard_never_changes_state_or_journal() {
    let dir = cycle(PhaseKind::Code);
    let before = fs::read(dir.path().join(".git/phase/state.json")).unwrap();
    denied_reason(&guard(&bash(dir.path(), "cargo test")));
    assert_allowed(&guard(&bash(dir.path(), "cargo check")));
    let after = fs::read(dir.path().join(".git/phase/state.json")).unwrap();
    assert_eq!(before, after);
    assert!(!dir.path().join(".git/phase/journal.jsonl").exists());
    assert!(!dir.path().join(".git/phase/state.lock").exists());
}

// ---------------------------------------------------------------------------
// Short refusals, "Nothing in this command was run.", and phase-advance hint (T-309)
// ---------------------------------------------------------------------------

#[test]
fn shell_denial_says_nothing_ran_and_keeps_long_heredoc_under_700_chars() {
    let dir = cycle(PhaseKind::Code);
    let body = (1..=40)
        .map(|i| format!("line {i}: long commit message line that should not appear in the denial"))
        .collect::<Vec<_>>()
        .join("\n");
    let command = format!("git commit -m \"$(cat <<'EOF'\n{body}\nEOF\n)\" && cargo test --all");
    let reason = denied_reason(&guard(&bash(dir.path(), &command)));
    assert!(
        reason.contains("Nothing in this command was run."),
        "{reason}"
    );
    assert!(reason.contains("`cargo test --all`"), "{reason}");
    assert!(
        reason.contains(r"blocked_in_code `\bcargo\s+test"),
        "{reason}"
    );
    assert!(!reason.contains("line 1:"), "{reason}");
    assert!(
        reason.chars().count() < 700,
        "denial too long ({} chars): {reason}",
        reason.chars().count()
    );

    // Protection-rule shell refusals also say nothing ran.
    let protect_reason = denied_reason(&guard(&bash(dir.path(), "phase off")));
    assert!(
        protect_reason.contains("Nothing in this command was run."),
        "{protect_reason}"
    );
}

#[test]
fn edit_and_subagent_denials_omit_nothing_in_this_command_was_run() {
    let live = cycle(PhaseKind::LiveTest);
    let source = text(&live.path().join("src/main.rs"));
    let edit_reason = denied_reason(&guard(&edit(live.path(), &source)));
    assert!(
        !edit_reason.contains("Nothing in this command was run."),
        "{edit_reason}"
    );

    let code = cycle(PhaseKind::Code);
    let toml = text(&code.path().join("phase.toml"));
    let toml_reason = denied_reason(&guard(&edit(code.path(), &toml)));
    assert!(
        !toml_reason.contains("Nothing in this command was run."),
        "{toml_reason}"
    );

    let mut state = state_in(PhaseKind::Code);
    state.open_at_start = vec!["T-022".to_string()];
    state.start_max_task_id = Some(30);
    write_state(code.path(), &state);
    let spawn = json!({
        "tool_name": "Agent",
        "tool_input": { "prompt": "Implement task T-022 now", "description": "worker" },
        "cwd": text(code.path()),
    });
    let subagent_reason = denied_reason(&guard(&spawn.to_string()));
    assert!(
        !subagent_reason.contains("Nothing in this command was run."),
        "{subagent_reason}"
    );
}

#[test]
fn chained_phase_advance_and_cargo_test_gives_the_advance_hint() {
    let dir = cycle(PhaseKind::Code);
    let reason = denied_reason(&guard(&bash(
        dir.path(),
        "git commit -m \"done\" && phase advance && cargo test",
    )));
    assert!(
        reason.contains("Nothing in this command was run."),
        "{reason}"
    );
    assert!(
        reason.contains(
            "Instead: run phase advance in its own command first. The command is judged by the phase before it."
        ),
        "{reason}"
    );
}
