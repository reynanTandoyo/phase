#[path = "support/hookcheck.rs"]
mod support;

use phase::guard::parse::EditContent;
use phase::hookcheck::{
    is_user_level_installed, removes_user_level_guard, resolve_antigravity_user_hooks_path,
};
use serde_json::json;
use std::ffi::OsStr;
use std::fs;
use std::path::PathBuf;
use support::*;
use tempfile::TempDir;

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
