#[path = "support/hookcheck.rs"]
mod support;

use phase::guard::parse::EditContent;
use phase::hookcheck::removes_guard;
use support::*;

/// Claude Code settings with the guard as a nested entry, next to another hook.
const GUARD_SETTINGS: &str = r#"{
  "hooks": {
    "PreToolUse": [
      {"matcher": "Bash|Edit|Write", "hooks": [{"type": "command", "command": "phase guard"}]},
      {"matcher": "Bash", "hooks": [{"type": "command", "command": "echo logged"}]}
    ]
  }
}"#;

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
