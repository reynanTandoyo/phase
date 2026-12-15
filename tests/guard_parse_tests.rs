use phase::guard::parse::{
    EditContent, HookAction, HookInput, parse_hook_action, parse_hook_input,
};
use serde_json::json;

fn parse(value: serde_json::Value) -> HookAction {
    parse_hook_action(&value.to_string())
}

fn s(text: &str) -> String {
    text.to_owned()
}

fn other(tool: &str) -> HookAction {
    HookAction::Other { tool: s(tool) }
}

// ---- shell tools ----

#[test]
fn claude_bash_is_shell_command() {
    let action = parse(json!({
        "session_id": "abc",
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": {"command": "cargo test", "description": "run tests"}
    }));
    assert_eq!(
        action,
        HookAction::ShellCommand {
            tool: s("Bash"),
            command: s("cargo test")
        }
    );
}

#[test]
fn claude_powershell_is_shell_command() {
    let action = parse(json!({
        "tool_name": "PowerShell",
        "tool_input": {"command": "Get-ChildItem -Recurse"}
    }));
    assert_eq!(
        action,
        HookAction::ShellCommand {
            tool: s("PowerShell"),
            command: s("Get-ChildItem -Recurse")
        }
    );
}

#[test]
fn antigravity_run_command_reads_command_line() {
    let action = parse(json!({
        "tool_name": "run_command",
        "tool_input": {"CommandLine": "cargo build", "Cwd": "C:\\repo", "SafeToAutoRun": true}
    }));
    assert_eq!(
        action,
        HookAction::ShellCommand {
            tool: s("run_command"),
            command: s("cargo build")
        }
    );
}

#[test]
fn antigravity_run_command_accepts_case_variants() {
    for key in ["commandLine", "command_line", "COMMANDLINE", "CommandLine"] {
        let action = parse(json!({
            "tool_name": "run_command",
            "tool_input": {key: "git status"}
        }));
        assert_eq!(
            action,
            HookAction::ShellCommand {
                tool: s("run_command"),
                command: s("git status")
            },
            "key {key}"
        );
    }
}

#[test]
fn camel_case_envelope_and_tool_name_are_accepted() {
    let action = parse(json!({
        "toolName": "RunCommand",
        "toolInput": {"CommandLine": "ls"}
    }));
    assert_eq!(
        action,
        HookAction::ShellCommand {
            tool: s("RunCommand"),
            command: s("ls")
        }
    );
}

#[test]
fn shell_tool_without_command_has_empty_command() {
    let action = parse(json!({"tool_name": "Bash", "tool_input": {}}));
    assert_eq!(
        action,
        HookAction::ShellCommand {
            tool: s("Bash"),
            command: String::new()
        }
    );
}

#[test]
fn non_string_command_is_ignored() {
    let action = parse(json!({"tool_name": "Bash", "tool_input": {"command": 42}}));
    assert_eq!(
        action,
        HookAction::ShellCommand {
            tool: s("Bash"),
            command: String::new()
        }
    );
}

#[test]
fn tool_input_as_json_string_is_accepted() {
    let action = parse(json!({
        "tool_name": "run_command",
        "tool_input": "{\"CommandLine\": \"echo hi\"}"
    }));
    assert_eq!(
        action,
        HookAction::ShellCommand {
            tool: s("run_command"),
            command: s("echo hi")
        }
    );
}

// ---- file edit tools ----

#[test]
fn claude_edit_is_replace() {
    let action = parse(json!({
        "tool_name": "Edit",
        "tool_input": {
            "file_path": "src/main.rs",
            "old_string": "fn a()",
            "new_string": "fn b()",
            "replace_all": false
        }
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("Edit"),
            path: s("src/main.rs"),
            edit: EditContent::Replace {
                old: s("fn a()"),
                new: s("fn b()")
            }
        }
    );
}

#[test]
fn claude_write_is_write() {
    let action = parse(json!({
        "tool_name": "Write",
        "tool_input": {"file_path": "/repo/phase.toml", "content": "[phase]\n"}
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("Write"),
            path: s("/repo/phase.toml"),
            edit: EditContent::Write {
                content: s("[phase]\n")
            }
        }
    );
}

#[test]
fn claude_multi_edit_joins_fragments_in_order() {
    let action = parse(json!({
        "tool_name": "MultiEdit",
        "tool_input": {
            "file_path": ".claude/settings.json",
            "edits": [
                {"old_string": "one", "new_string": "uno"},
                {"old_string": "two", "new_string": "dos", "replace_all": true}
            ]
        }
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("MultiEdit"),
            path: s(".claude/settings.json"),
            edit: EditContent::Replace {
                old: s("one\ntwo"),
                new: s("uno\ndos")
            }
        }
    );
}

#[test]
fn multi_edit_without_usable_edits_is_unknown() {
    let action = parse(json!({
        "tool_name": "MultiEdit",
        "tool_input": {"file_path": "a.txt", "edits": [1, "x", {}]}
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("MultiEdit"),
            path: s("a.txt"),
            edit: EditContent::Unknown
        }
    );
}

#[test]
fn claude_notebook_edit_uses_notebook_path_and_new_source() {
    let action = parse(json!({
        "tool_name": "NotebookEdit",
        "tool_input": {
            "notebook_path": "/repo/a.ipynb",
            "cell_id": "c1",
            "new_source": "print(1)",
            "edit_mode": "replace"
        }
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("NotebookEdit"),
            path: s("/repo/a.ipynb"),
            edit: EditContent::Write {
                content: s("print(1)")
            }
        }
    );
}

#[test]
fn notebook_delete_without_source_is_unknown_edit() {
    let action = parse(json!({
        "tool_name": "NotebookEdit",
        "tool_input": {"notebook_path": "a.ipynb", "cell_id": "c1", "edit_mode": "delete"}
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("NotebookEdit"),
            path: s("a.ipynb"),
            edit: EditContent::Unknown
        }
    );
}

#[test]
fn antigravity_edit_file_uses_target_file_and_replace_fields() {
    let action = parse(json!({
        "tool_name": "edit_file",
        "tool_input": {
            "TargetFile": "C:\\repo\\.agents\\hooks.json",
            "TargetContent": "old text",
            "ReplacementContent": "new text"
        }
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("edit_file"),
            path: s("C:\\repo\\.agents\\hooks.json"),
            edit: EditContent::Replace {
                old: s("old text"),
                new: s("new text")
            }
        }
    );
}

#[test]
fn antigravity_edit_file_accepts_target_and_replacement() {
    let action = parse(json!({
        "tool_name": "edit_file",
        "tool_input": {
            "TargetFile": "C:\\repo\\src\\lib.rs",
            "Target": "old text",
            "Replacement": "new text"
        }
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("edit_file"),
            path: s("C:\\repo\\src\\lib.rs"),
            edit: EditContent::Replace {
                old: s("old text"),
                new: s("new text")
            }
        }
    );
}

#[test]
fn target_replacement_accept_case_variants_and_keep_target_file_as_path() {
    for (old_key, new_key) in [("target", "replacement"), ("TARGET", "Replacement")] {
        let action = parse(json!({
            "tool_name": "edit_file",
            "tool_input": {"TargetFile": "a.rs", old_key: "x", new_key: "y"}
        }));
        assert_eq!(
            action,
            HookAction::FileEdit {
                tool: s("edit_file"),
                path: s("a.rs"),
                edit: EditContent::Replace {
                    old: s("x"),
                    new: s("y")
                }
            },
            "keys {old_key}/{new_key}"
        );
    }
}

#[test]
fn target_replacement_work_inside_chunks() {
    let action = parse(json!({
        "tool_name": "multi_replace_file_content",
        "tool_input": {
            "TargetFile": "a.rs",
            "ReplacementChunks": [
                {"Target": "a", "Replacement": "b"},
                {"Target": "c", "Replacement": "d"}
            ]
        }
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("multi_replace_file_content"),
            path: s("a.rs"),
            edit: EditContent::Replace {
                old: s("a\nc"),
                new: s("b\nd")
            }
        }
    );
}

#[test]
fn antigravity_edit_file_accepts_snake_case_old_new() {
    let action = parse(json!({
        "tool_name": "edit_file",
        "tool_input": {"path": "a.rs", "old_string": "x", "new_string": "y"}
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("edit_file"),
            path: s("a.rs"),
            edit: EditContent::Replace {
                old: s("x"),
                new: s("y")
            }
        }
    );
}

#[test]
fn antigravity_write_file_uses_path_and_content() {
    let action = parse(json!({
        "tool_name": "write_file",
        "tool_input": {"Path": "src/new.rs", "Content": "fn main() {}"}
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("write_file"),
            path: s("src/new.rs"),
            edit: EditContent::Write {
                content: s("fn main() {}")
            }
        }
    );
}

#[test]
fn antigravity_write_to_file_reads_code_content() {
    let action = parse(json!({
        "tool_name": "write_to_file",
        "tool_input": {"TargetFile": "src/x.rs", "CodeContent": "let a = 1;"}
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("write_to_file"),
            path: s("src/x.rs"),
            edit: EditContent::Write {
                content: s("let a = 1;")
            }
        }
    );
}

#[test]
fn antigravity_multi_replace_reads_replacement_chunks() {
    let action = parse(json!({
        "tool_name": "multi_replace_file_content",
        "tool_input": {
            "TargetFile": "a.rs",
            "ReplacementChunks": [
                {"TargetContent": "a", "ReplacementContent": "b"},
                {"TargetContent": "c", "ReplacementContent": "d"}
            ]
        }
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("multi_replace_file_content"),
            path: s("a.rs"),
            edit: EditContent::Replace {
                old: s("a\nc"),
                new: s("b\nd")
            }
        }
    );
}

#[test]
fn edit_without_path_or_content_is_unknown_with_empty_path() {
    let action = parse(json!({"tool_name": "Write", "tool_input": {}}));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("Write"),
            path: String::new(),
            edit: EditContent::Unknown
        }
    );
}

#[test]
fn edit_with_only_new_string_is_replace_with_empty_old() {
    let action = parse(json!({
        "tool_name": "Edit",
        "tool_input": {"file_path": "a", "new_string": "z"}
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("Edit"),
            path: s("a"),
            edit: EditContent::Replace {
                old: String::new(),
                new: s("z")
            }
        }
    );
}

#[test]
fn file_path_wins_over_path_when_both_present() {
    let action = parse(json!({
        "tool_name": "Write",
        "tool_input": {"path": "second", "file_path": "first", "content": ""}
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("Write"),
            path: s("first"),
            edit: EditContent::Write {
                content: String::new()
            }
        }
    );
}

// ---- subagents ----

#[test]
fn claude_agent_is_spawn_subagent_with_all_fields() {
    let action = parse(json!({
        "tool_name": "Agent",
        "tool_input": {
            "description": "implement T-020",
            "prompt": "Work on T-020 and T-021",
            "subagent_type": "general-purpose",
            "model": "sonnet",
            "effort": "high"
        }
    }));
    assert_eq!(
        action,
        HookAction::SpawnSubagent {
            tool: s("Agent"),
            prompt: s("Work on T-020 and T-021"),
            description: s("implement T-020"),
            subagent_type: Some(s("general-purpose")),
            model: Some(s("sonnet")),
            effort: Some(s("high")),
        }
    );
}

#[test]
fn claude_task_is_spawn_subagent_with_optional_fields_missing() {
    let action = parse(json!({
        "tool_name": "Task",
        "tool_input": {"description": "search", "prompt": "find usages"}
    }));
    assert_eq!(
        action,
        HookAction::SpawnSubagent {
            tool: s("Task"),
            prompt: s("find usages"),
            description: s("search"),
            subagent_type: None,
            model: None,
            effort: None,
        }
    );
}

#[test]
fn subagent_without_input_has_empty_text_fields() {
    let action = parse(json!({"tool_name": "Agent"}));
    assert_eq!(
        action,
        HookAction::SpawnSubagent {
            tool: s("Agent"),
            prompt: String::new(),
            description: String::new(),
            subagent_type: None,
            model: None,
            effort: None,
        }
    );
}

#[test]
fn subagent_type_accepts_camel_case() {
    let action = parse(json!({
        "tool_name": "Agent",
        "tool_input": {"prompt": "p", "subagentType": "fork"}
    }));
    assert_eq!(
        action,
        HookAction::SpawnSubagent {
            tool: s("Agent"),
            prompt: s("p"),
            description: String::new(),
            subagent_type: Some(s("fork")),
            model: None,
            effort: None,
        }
    );
}

// ---- unknown tools and bad payloads ----

#[test]
fn unknown_tools_are_other() {
    for tool in [
        "Read",
        "Glob",
        "Grep",
        "WebFetch",
        "mcp__serena__find_symbol",
        "view_file",
    ] {
        let action = parse(json!({
            "tool_name": tool,
            "tool_input": {"file_path": "a.rs", "command": "rm -rf /"}
        }));
        assert_eq!(action, other(tool), "tool {tool}");
    }
}

#[test]
fn empty_and_whitespace_input_fall_back_to_other() {
    assert_eq!(parse_hook_action(""), other(""));
    assert_eq!(parse_hook_action("  \r\n\t "), other(""));
}

#[test]
fn invalid_json_falls_back_to_other() {
    assert_eq!(parse_hook_action("{not json"), other(""));
    assert_eq!(parse_hook_action("tool_name=Bash"), other(""));
}

#[test]
fn non_object_json_falls_back_to_other() {
    for text in ["null", "[]", "42", "\"Bash\"", "true"] {
        assert_eq!(parse_hook_action(text), other(""), "input {text}");
    }
}

#[test]
fn empty_object_and_missing_tool_name_fall_back_to_other() {
    assert_eq!(parse_hook_action("{}"), other(""));
    assert_eq!(parse(json!({"tool_input": {"command": "ls"}})), other(""));
}

#[test]
fn non_string_tool_name_falls_back_to_other() {
    assert_eq!(parse(json!({"tool_name": 7, "tool_input": {}})), other(""));
}

#[test]
fn non_object_tool_input_is_tolerated() {
    assert_eq!(
        parse(json!({"tool_name": "Bash", "tool_input": [1, 2]})),
        HookAction::ShellCommand {
            tool: s("Bash"),
            command: String::new()
        }
    );
    assert_eq!(
        parse(json!({"tool_name": "Write", "tool_input": "not json"})),
        HookAction::FileEdit {
            tool: s("Write"),
            path: String::new(),
            edit: EditContent::Unknown
        }
    );
}

// ---- hook input ----

#[test]
fn hook_input_carries_cwd() {
    let input = parse_hook_input(
        &json!({
            "cwd": "C:\\repo",
            "tool_name": "Bash",
            "tool_input": {"command": "ls"}
        })
        .to_string(),
    );
    assert_eq!(
        input,
        HookInput {
            action: HookAction::ShellCommand {
                tool: s("Bash"),
                command: s("ls")
            },
            cwd: Some(s("C:\\repo"))
        }
    );
}

#[test]
fn hook_input_without_cwd_or_on_bad_json_has_none() {
    let input = parse_hook_input(r#"{"tool_name":"Read","tool_input":{}}"#);
    assert_eq!(input.cwd, None);
    assert_eq!(input.action, other("Read"));
    let input = parse_hook_input("");
    assert_eq!(input.cwd, None);
    assert_eq!(input.action, other(""));
}

#[test]
fn tool_accessor_returns_original_tool_name() {
    assert_eq!(other("Read").tool(), "Read");
    let action = parse(json!({"tool_name": "run_command", "tool_input": {"CommandLine": "x"}}));
    assert_eq!(action.tool(), "run_command");
    assert_eq!(parse_hook_action("").tool(), "");
}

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
