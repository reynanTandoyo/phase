//! Integration tests for `phase guard` (DEC-005, DEC-009, T-022): tool-call JSON

#[path = "support/guard_cmd.rs"]
mod support;

use phase::state::{PhaseKind, Stamp, StampOutcome};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use support::*;
use tempfile::TempDir;

/// A config that blocks nothing: no presets, no extra patterns and no configured
/// test or build command (a configured one is always blocked in CODE).
const LOOSE_TOML: &str = r#"
live_check_cmd = "cargo run -- --help"
live_edit_allowlist = ["README.md"]
"#;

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
