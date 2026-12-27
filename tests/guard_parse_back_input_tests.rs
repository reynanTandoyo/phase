#[path = "support/guard_parse.rs"]
mod support;

use phase::guard::parse::{
    EditContent, HookAction, HookInput, parse_hook_action, parse_hook_input,
};
use serde_json::json;
use support::*;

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
