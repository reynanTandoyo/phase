use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use phase::guard::parse::EditContent;
use phase::hookcheck::{
    Harness, is_installed, is_user_level_installed, removes_guard, removes_user_level_guard,
    resolve_antigravity_user_hooks_path,
};
use serde_json::{Value, json};
use tempfile::TempDir;

/// Claude Code settings with the guard as a nested entry, next to another hook.
const GUARD_SETTINGS: &str = r#"{
  "hooks": {
    "PreToolUse": [
      {"matcher": "Bash|Edit|Write", "hooks": [{"type": "command", "command": "phase guard"}]},
      {"matcher": "Bash", "hooks": [{"type": "command", "command": "echo logged"}]}
    ]
  }
}"#;

/// Settings whose only hook is the guard, written as nested entries.
fn nested_guard() -> Value {
    json!({"hooks": {"PreToolUse": [{
        "matcher": "Bash|Edit|Write",
        "hooks": [{"type": "command", "command": "phase guard"}]
    }]}})
}

/// Settings whose only hook is the guard, written as a flat entry.
fn flat_guard() -> Value {
    json!({"hooks": {"PreToolUse": [{"matcher": "*", "command": "phase guard"}]}})
}

/// Settings with a PreToolUse hook that is not the guard.
fn other_hook() -> Value {
    json!({"hooks": {"PreToolUse": [{
        "matcher": "Bash",
        "hooks": [{"type": "command", "command": "echo logged"}]
    }]}})
}

fn write_file(repo: &Path, rel: &str, text: &str) {
    let path = repo.join(rel);
    let parent = path.parent().expect("file path has a parent");
    fs::create_dir_all(parent).expect("create config directory");
    fs::write(path, text).expect("write config file");
}

fn write_json(repo: &Path, rel: &str, value: &Value) {
    write_file(repo, rel, &value.to_string());
}

fn replace(old: &str, new: &str) -> EditContent {
    EditContent::Replace {
        old: old.to_owned(),
        new: new.to_owned(),
    }
}

fn write(content: &str) -> EditContent {
    EditContent::Write {
        content: content.to_owned(),
    }
}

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

// ---- removes_guard: edits that keep or drop the guard ----

#[test]
fn edit_that_only_changes_another_hook_does_not_remove_guard() {
    let edit = replace(
        r#""command": "echo logged""#,
        r#""command": "echo changed""#,
    );
    assert!(!removes_guard(
        ".claude/settings.json",
        GUARD_SETTINGS,
        &edit
    ));
}

#[test]
fn edit_that_drops_the_guard_entry_removes_guard() {
    let edit = replace(r#""command": "phase guard""#, r#""command": "echo quiet""#);
    assert!(removes_guard(
        ".claude/settings.json",
        GUARD_SETTINGS,
        &edit
    ));
}

#[test]
fn edit_that_renames_the_guard_keeps_it() {
    let edit = replace(
        r#""command": "phase guard""#,
        r#""command": "phase guard --verbose""#,
    );
    assert!(!removes_guard(
        ".claude/settings.json",
        GUARD_SETTINGS,
        &edit
    ));
}

#[test]
fn edit_that_removes_every_guard_entry_is_caught_even_when_only_the_first_is_replaced() {
    let text = r#"{"hooks": {"PreToolUse": [
      {"matcher": "Edit", "hooks": [{"type": "command", "command": "phase guard"}]},
      {"matcher": "Write", "hooks": [{"type": "command", "command": "phase guard"}]}
    ]}}"#;
    let edit = replace(r#""command": "phase guard""#, r#""command": "echo quiet""#);
    assert!(removes_guard(".claude/settings.json", text, &edit));
}

#[test]
fn edit_that_removes_one_of_two_guard_entries_keeps_guard() {
    let text = r#"{"hooks": {"PreToolUse": [
      {"matcher": "Edit", "hooks": [{"type": "command", "command": "phase guard"}]},
      {"matcher": "Write", "hooks": [{"type": "command", "command": "phase guard"}]}
    ]}}"#;
    let edit = replace(
        r#"{"matcher": "Write", "hooks": [{"type": "command", "command": "phase guard"}]}"#,
        r#"{"matcher": "Write", "hooks": []}"#,
    );
    assert!(!removes_guard(".claude/settings.json", text, &edit));
}

#[test]
fn write_without_the_guard_removes_guard() {
    assert!(removes_guard(
        ".claude/settings.json",
        GUARD_SETTINGS,
        &write(r#"{"hooks": {}}"#)
    ));
}

#[test]
fn write_that_keeps_the_guard_does_not_remove_it() {
    assert!(!removes_guard(
        ".claude/settings.json",
        GUARD_SETTINGS,
        &write(GUARD_SETTINGS)
    ));
}

#[test]
fn edit_to_a_file_without_a_guard_does_not_remove_guard() {
    let edit = replace(r#""command": "phase guard""#, r#""command": "echo quiet""#);
    assert!(!removes_guard("src/main.rs", GUARD_SETTINGS, &edit));
}

#[test]
fn text_without_a_guard_is_never_a_removal() {
    let edit = replace(r#""command": "echo logged""#, r#""command": "echo quiet""#);
    assert!(!removes_guard(
        ".claude/settings.json",
        &other_hook().to_string(),
        &edit
    ));
}

#[test]
fn every_hook_config_path_form_is_checked() {
    for path in [
        ".claude/settings.json",
        ".claude/settings.local.json",
        ".agents/hooks.json",
        "C:\\repo\\.claude\\settings.json",
        "C:/repo/.claude/settings.local.json",
        "D:\\Repo\\.CLAUDE\\Settings.json",
        "C:\\repo\\.agents\\hooks.json",
        "./.agents/hooks.json",
    ] {
        assert!(
            removes_guard(path, GUARD_SETTINGS, &write("{}")),
            "{path} should be a hook config file"
        );
    }
}

#[test]
fn look_alike_paths_are_not_hook_configs() {
    for path in [
        "notclaude/settings.json",
        "x.claude/settings.json",
        ".claude/settings.json.bak",
        "agents/hooks.json",
        ".agents/hooks.json.old",
        "",
    ] {
        assert!(
            !removes_guard(path, GUARD_SETTINGS, &write("{}")),
            "{path} should not be a hook config file"
        );
    }
}

#[test]
fn replace_whose_old_text_is_not_found_fails_closed() {
    let edit = replace("this text is not in the file", "anything");
    assert!(removes_guard(
        ".claude/settings.json",
        GUARD_SETTINGS,
        &edit
    ));
}

#[test]
fn replace_with_empty_old_text_fails_closed() {
    let edit = replace("", "anything");
    assert!(removes_guard(
        ".claude/settings.json",
        GUARD_SETTINGS,
        &edit
    ));
}

#[test]
fn edit_with_unknown_content_fails_closed_when_guard_is_present() {
    assert!(removes_guard(
        ".claude/settings.json",
        GUARD_SETTINGS,
        &EditContent::Unknown
    ));
    assert!(!removes_guard(
        ".claude/settings.json",
        "{}",
        &EditContent::Unknown
    ));
}

// ---- user-level Antigravity hooks (DEC-022) ----

#[test]
fn user_hooks_path_resolution_prefers_override_then_userprofile_then_home() {
    let custom = OsStr::new("C:\\custom\\my-hooks.json");
    let userprofile = OsStr::new("C:\\Users\\alice");
    let home = OsStr::new("/home/alice");

    assert_eq!(
        resolve_antigravity_user_hooks_path(Some(custom), Some(userprofile), Some(home)),
        Some(PathBuf::from("C:\\custom\\my-hooks.json"))
    );
    assert_eq!(
        resolve_antigravity_user_hooks_path(Some(OsStr::new("")), Some(userprofile), Some(home)),
        Some(
            PathBuf::from("C:\\Users\\alice")
                .join(".gemini")
                .join("config")
                .join("hooks.json")
        )
    );
    assert_eq!(
        resolve_antigravity_user_hooks_path(None, Some(OsStr::new("   ")), Some(home)),
        Some(
            PathBuf::from("/home/alice")
                .join(".gemini")
                .join("config")
                .join("hooks.json")
        )
    );
    assert_eq!(resolve_antigravity_user_hooks_path(None, None, None), None);
    assert_eq!(
        resolve_antigravity_user_hooks_path(
            Some(OsStr::new("")),
            Some(OsStr::new("")),
            Some(OsStr::new(""))
        ),
        None
    );
}

#[test]
fn user_level_missing_file_is_not_installed() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("hooks.json");
    assert!(!is_user_level_installed(&path).expect("missing is not an error"));
}

#[test]
fn user_level_nested_phase_group_next_to_orca_status_is_installed() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("hooks.json");
    let content = json!({
        "orca-status": {
            "PostToolUse": [{"matcher": "*", "hooks": [{"type": "command", "command": "orca status"}]}]
        },
        "phase": {
            "PreToolUse": [{
                "matcher": "run_command|edit_file",
                "hooks": [{"type": "command", "command": "phase guard --harness antigravity", "timeout": 30}]
            }]
        }
    });
    fs::write(&path, content.to_string()).expect("write hooks.json");
    assert!(is_user_level_installed(&path).expect("readable"));
}

#[test]
fn user_level_flat_phase_group_is_installed() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("hooks.json");
    let content = json!({
        "phase": {
            "PreToolUse": [{"matcher": "*", "command": "phase guard --harness antigravity"}]
        }
    });
    fs::write(&path, content.to_string()).expect("write hooks.json");
    assert!(is_user_level_installed(&path).expect("readable"));
}

#[test]
fn user_level_without_phase_group_or_without_guard_command_is_not_installed() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("hooks.json");

    // Only orca-status present.
    let only_orca = json!({
        "orca-status": {
            "PreToolUse": [{"matcher": "*", "hooks": [{"type": "command", "command": "phase guard"}]}]
        }
    });
    fs::write(&path, only_orca.to_string()).expect("write");
    assert!(!is_user_level_installed(&path).expect("readable"));

    // "phase" group present but runs something else.
    let wrong_cmd = json!({
        "phase": {
            "PreToolUse": [{"matcher": "*", "hooks": [{"type": "command", "command": "phase status"}]}]
        }
    });
    fs::write(&path, wrong_cmd.to_string()).expect("write");
    assert!(!is_user_level_installed(&path).expect("readable"));

    // Non-object JSON.
    fs::write(&path, "[1, 2, 3]").expect("write");
    assert!(!is_user_level_installed(&path).expect("readable"));
}

#[test]
fn user_level_invalid_json_is_a_config_error() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("hooks.json");
    fs::write(&path, "{ \"phase\": ").expect("write");
    let error = is_user_level_installed(&path).expect_err("malformed JSON");
    assert_eq!(error.code(), "config_error");
    assert_eq!(error.exit_code(), 2);
    assert!(error.to_string().contains("not valid JSON"), "{error}");
}

#[test]
fn removes_user_level_guard_blocks_dropping_phase_group_and_allows_other_group_edits() {
    let current = r#"{
  "orca-status": {
    "PostToolUse": [{"matcher": "*", "hooks": [{"type": "command", "command": "orca status"}]}]
  },
  "phase": {
    "PreToolUse": [{
      "matcher": "run_command",
      "hooks": [{"type": "command", "command": "phase guard --harness antigravity", "timeout": 30}]
    }]
  }
}"#;

    // Editing orca-status keeps the phase guard intact.
    assert!(!removes_user_level_guard(
        current,
        &replace(
            r#""command": "orca status""#,
            r#""command": "orca status --v2""#
        )
    ));

    // Replacing the guard command is denied.
    assert!(removes_user_level_guard(
        current,
        &replace(
            r#""command": "phase guard --harness antigravity""#,
            r#""command": "echo noop""#
        )
    ));

    // Renaming the top-level "phase" group is denied.
    assert!(removes_user_level_guard(
        current,
        &replace(r#""phase":"#, r#""disabled":"#)
    ));

    // Overwriting without the phase group is denied.
    assert!(removes_user_level_guard(
        current,
        &write(r#"{"orca-status": {}}"#)
    ));

    // Unknown edit content fails closed when guard is present, allows when absent.
    assert!(removes_user_level_guard(current, &EditContent::Unknown));
    assert!(!removes_user_level_guard("{}", &EditContent::Unknown));
}
