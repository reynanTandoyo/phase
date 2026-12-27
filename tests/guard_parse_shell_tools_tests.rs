#[path = "support/guard_parse.rs"]
mod support;

use phase::guard::parse::HookAction;
use serde_json::json;
use support::*;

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
