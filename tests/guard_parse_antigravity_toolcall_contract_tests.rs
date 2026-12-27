#[path = "support/guard_parse.rs"]
mod support;

use phase::guard::parse::{EditContent, HookAction, HookInput, parse_hook_input};
use serde_json::json;
use support::*;

// ---- Antigravity toolCall contract ----

#[test]
fn antigravity_tool_call_run_command_parses_with_root_cwd() {
    let payload = json!({
        "conversationId": "c",
        "workspacePaths": ["C:/w"],
        "hookEventName": "PreToolUse",
        "cwd": "C:/w",
        "toolCall": {
            "id": "t1",
            "name": "run_command",
            "args": {
                "CommandLine": "cargo test",
                "Cwd": "C:/w"
            }
        },
        "stepIdx": 3
    });
    assert_eq!(
        parse_hook_input(&payload.to_string()),
        HookInput {
            action: HookAction::ShellCommand {
                tool: s("run_command"),
                command: s("cargo test"),
            },
            cwd: Some(s("C:/w")),
        }
    );
}

#[test]
fn antigravity_tool_call_accepts_key_variants_and_json_string_args() {
    for key in ["toolCall", "tool_call", "ToolCall"] {
        let payload = json!({
            "cwd": "C:/w",
            key: {
                "name": "run_command",
                "args": "{\"CommandLine\": \"cargo build --release\"}"
            }
        });
        assert_eq!(
            parse_hook_input(&payload.to_string()),
            HookInput {
                action: HookAction::ShellCommand {
                    tool: s("run_command"),
                    command: s("cargo build --release"),
                },
                cwd: Some(s("C:/w")),
            },
            "key {key}"
        );
    }
}

#[test]
fn antigravity_tool_call_edit_tools_parse_target_file_and_content() {
    let edit_file = json!({
        "hookEventName": "PreToolUse",
        "cwd": "C:/w",
        "toolCall": {
            "id": "t2",
            "name": "edit_file",
            "args": {
                "TargetFile": "C:/w/phase.toml",
                "Target": "old",
                "Replacement": "new"
            }
        }
    });
    assert_eq!(
        parse_hook_input(&edit_file.to_string()),
        HookInput {
            action: HookAction::FileEdit {
                tool: s("edit_file"),
                path: s("C:/w/phase.toml"),
                edit: EditContent::Replace {
                    old: s("old"),
                    new: s("new"),
                },
            },
            cwd: Some(s("C:/w")),
        }
    );

    let write_to_file = json!({
        "hookEventName": "PreToolUse",
        "cwd": "C:/w",
        "toolCall": {
            "id": "t3",
            "name": "write_to_file",
            "args": {
                "TargetFile": "C:/w/src/new.rs",
                "CodeContent": "pub fn f() {}\n"
            }
        }
    });
    assert_eq!(
        parse_hook_input(&write_to_file.to_string()),
        HookInput {
            action: HookAction::FileEdit {
                tool: s("write_to_file"),
                path: s("C:/w/src/new.rs"),
                edit: EditContent::Write {
                    content: s("pub fn f() {}\n"),
                },
            },
            cwd: Some(s("C:/w")),
        }
    );

    let replace_file_content = json!({
        "hookEventName": "PreToolUse",
        "cwd": "C:/w",
        "toolCall": {
            "id": "t4",
            "name": "replace_file_content",
            "args": {
                "TargetFile": "C:/w/src/lib.rs",
                "TargetContent": "a",
                "ReplacementContent": "b"
            }
        }
    });
    assert_eq!(
        parse_hook_input(&replace_file_content.to_string()),
        HookInput {
            action: HookAction::FileEdit {
                tool: s("replace_file_content"),
                path: s("C:/w/src/lib.rs"),
                edit: EditContent::Replace {
                    old: s("a"),
                    new: s("b"),
                },
            },
            cwd: Some(s("C:/w")),
        }
    );
}
