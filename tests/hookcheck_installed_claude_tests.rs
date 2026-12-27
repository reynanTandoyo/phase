#[path = "support/hookcheck.rs"]
mod support;

use phase::hookcheck::{Harness, is_installed};
use serde_json::json;
use support::*;
use tempfile::TempDir;

// ---- is_installed: Claude Code ----

#[test]
fn claude_nested_guard_is_installed() {
    let repo = TempDir::new().expect("temp dir");
    write_json(repo.path(), ".claude/settings.json", &nested_guard());
    assert!(is_installed(repo.path(), Harness::Claude).expect("readable"));
}

#[test]
fn claude_flat_guard_is_installed() {
    let repo = TempDir::new().expect("temp dir");
    write_json(repo.path(), ".claude/settings.json", &flat_guard());
    assert!(is_installed(repo.path(), Harness::Claude).expect("readable"));
}

#[test]
fn claude_guard_in_local_settings_is_installed() {
    let repo = TempDir::new().expect("temp dir");
    write_json(repo.path(), ".claude/settings.local.json", &nested_guard());
    assert!(is_installed(repo.path(), Harness::Claude).expect("readable"));
}

#[test]
fn claude_missing_files_are_not_installed() {
    let repo = TempDir::new().expect("temp dir");
    assert!(!is_installed(repo.path(), Harness::Claude).expect("missing is not an error"));
}

#[test]
fn claude_settings_with_only_another_hook_are_not_installed() {
    let repo = TempDir::new().expect("temp dir");
    write_json(repo.path(), ".claude/settings.json", &other_hook());
    assert!(!is_installed(repo.path(), Harness::Claude).expect("readable"));
}

#[test]
fn claude_ignores_the_antigravity_file() {
    let repo = TempDir::new().expect("temp dir");
    write_json(repo.path(), ".agents/hooks.json", &nested_guard());
    assert!(!is_installed(repo.path(), Harness::Claude).expect("readable"));
}

#[test]
fn claude_guard_command_by_path_with_flags_is_installed() {
    let repo = TempDir::new().expect("temp dir");
    let settings = json!({"hooks": {"PreToolUse": [{
        "matcher": "*",
        "hooks": [{"type": "command", "command": "C:\\tools\\phase.exe guard --json"}]
    }]}});
    write_json(repo.path(), ".claude/settings.json", &settings);
    assert!(is_installed(repo.path(), Harness::Claude).expect("readable"));
}

#[test]
fn guard_by_quoted_path_with_spaces_is_installed() {
    let repo = TempDir::new().expect("temp dir");
    let settings = json!({"hooks": {"PreToolUse": [{
        "matcher": "*",
        "hooks": [{"type": "command", "command": "\"C:\\Program Files\\phase\\phase.exe\" guard"}]
    }]}});
    write_json(repo.path(), ".claude/settings.json", &settings);
    assert!(is_installed(repo.path(), Harness::Claude).expect("readable"));
}

#[test]
fn guard_after_a_shell_separator_is_installed() {
    let repo = TempDir::new().expect("temp dir");
    let settings = json!({"hooks": {"PreToolUse": [{
        "matcher": "*",
        "hooks": [{"type": "command", "command": "cd repo && phase guard"}]
    }]}});
    write_json(repo.path(), ".claude/settings.json", &settings);
    assert!(is_installed(repo.path(), Harness::Claude).expect("readable"));
}

#[test]
fn other_phase_commands_are_not_the_guard() {
    let repo = TempDir::new().expect("temp dir");
    let settings = json!({"hooks": {"PreToolUse": [
        {"matcher": "*", "hooks": [{"type": "command", "command": "phase status"}]},
        {"matcher": "*", "hooks": [{"type": "command", "command": "phase guardian"}]},
        {"matcher": "*", "hooks": [{"type": "command", "command": "echo phase guard"}]}
    ]}});
    write_json(repo.path(), ".claude/settings.json", &settings);
    assert!(!is_installed(repo.path(), Harness::Claude).expect("readable"));
}

#[test]
fn guard_outside_pre_tool_use_is_not_installed() {
    let repo = TempDir::new().expect("temp dir");
    let settings = json!({
        "PreToolUse": [{"matcher": "*", "command": "phase guard"}],
        "hooks": {"PostToolUse": [{"matcher": "*", "command": "phase guard"}]}
    });
    write_json(repo.path(), ".claude/settings.json", &settings);
    assert!(!is_installed(repo.path(), Harness::Claude).expect("readable"));
}

#[test]
fn non_object_json_is_not_installed() {
    let repo = TempDir::new().expect("temp dir");
    write_file(repo.path(), ".claude/settings.json", "[1, 2, 3]");
    assert!(!is_installed(repo.path(), Harness::Claude).expect("readable"));
}

// ---- is_installed: Antigravity ----

#[test]
fn antigravity_nested_guard_is_installed() {
    let repo = TempDir::new().expect("temp dir");
    write_json(repo.path(), ".agents/hooks.json", &nested_guard());
    assert!(is_installed(repo.path(), Harness::Antigravity).expect("readable"));
}

#[test]
fn antigravity_flat_guard_is_installed() {
    let repo = TempDir::new().expect("temp dir");
    write_json(repo.path(), ".agents/hooks.json", &flat_guard());
    assert!(is_installed(repo.path(), Harness::Antigravity).expect("readable"));
}

#[test]
fn antigravity_missing_file_is_not_installed() {
    let repo = TempDir::new().expect("temp dir");
    assert!(!is_installed(repo.path(), Harness::Antigravity).expect("missing is not an error"));
}

#[test]
fn antigravity_ignores_claude_settings() {
    let repo = TempDir::new().expect("temp dir");
    write_json(repo.path(), ".claude/settings.json", &nested_guard());
    assert!(!is_installed(repo.path(), Harness::Antigravity).expect("readable"));
}

// ---- is_installed: malformed JSON ----

#[test]
fn malformed_claude_settings_is_a_config_error_with_the_parse_reason() {
    let repo = TempDir::new().expect("temp dir");
    write_file(repo.path(), ".claude/settings.json", "{ \"hooks\": ");
    let error = is_installed(repo.path(), Harness::Claude).expect_err("malformed JSON");
    assert_eq!(error.code(), "config_error");
    assert_eq!(error.exit_code(), 2);
    assert!(
        error.to_string().contains(".claude/settings.json"),
        "{error}"
    );
    assert!(error.to_string().contains("not valid JSON"), "{error}");
    assert!(error.hint().is_some());
}

#[test]
fn malformed_antigravity_file_is_a_config_error() {
    let repo = TempDir::new().expect("temp dir");
    write_file(repo.path(), ".agents/hooks.json", "not json at all");
    let error = is_installed(repo.path(), Harness::Antigravity).expect_err("malformed JSON");
    assert_eq!(error.code(), "config_error");
    assert!(error.to_string().contains(".agents/hooks.json"), "{error}");
}

#[test]
fn malformed_file_does_not_hide_a_guard_in_the_other_file() {
    let repo = TempDir::new().expect("temp dir");
    write_file(repo.path(), ".claude/settings.json", "{ broken");
    write_json(repo.path(), ".claude/settings.local.json", &nested_guard());
    assert!(is_installed(repo.path(), Harness::Claude).expect("guard is readable"));
}

#[test]
fn malformed_file_with_no_guard_elsewhere_is_an_error_not_installed() {
    let repo = TempDir::new().expect("temp dir");
    write_file(repo.path(), ".claude/settings.json", "{ broken");
    write_json(repo.path(), ".claude/settings.local.json", &other_hook());
    assert!(is_installed(repo.path(), Harness::Claude).is_err());
}
