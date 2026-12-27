//! Integration tests for `phase guard` (DEC-005, DEC-009, T-022): tool-call JSON

#[path = "support/guard_cmd.rs"]
mod support;

use phase::state::PhaseKind;
use serde_json::json;
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};
use support::*;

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
    let protect_reason = denied_reason(&guard(&bash(dir.path(), "cat .git/phase/state.json")));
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
