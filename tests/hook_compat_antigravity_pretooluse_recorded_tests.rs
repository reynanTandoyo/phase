use phase::guard::parse::{
    EditContent, HookAction, HookInput, parse_hook_action, parse_hook_input,
};

// ---- Antigravity PreToolUse recorded payloads ----

#[test]
fn antigravity_run_command_pretooluse_payloads_parse() {
    let payload = r#"{
        "conversationId": "ag-conv-01",
        "workspacePaths": ["C:\\Project\\MusicDownloader"],
        "hookEventName": "PreToolUse",
        "cwd": "C:\\Project\\MusicDownloader",
        "toolCall": {
            "id": "call_01",
            "name": "run_command",
            "args": {
                "CommandLine": "uv run music-dl dev build-all",
                "WaitMsBeforeAsync": 5000,
                "toolSummary": "Build MusicDownloader"
            }
        },
        "stepIdx": 2
    }"#;
    assert_eq!(
        parse_hook_input(payload),
        HookInput {
            action: HookAction::ShellCommand {
                tool: "run_command".to_owned(),
                command: "uv run music-dl dev build-all".to_owned(),
            },
            cwd: Some("C:\\Project\\MusicDownloader".to_owned()),
        }
    );

    let snake_tool_call = r#"{
        "hook_event_name": "PreToolUse",
        "workingDirectory": "C:\\Project\\MusicDownloader",
        "tool_call": {
            "id": "call_02",
            "name": "run_command",
            "args": {
                "commandLine": "cargo test"
            }
        }
    }"#;
    assert_eq!(
        parse_hook_input(snake_tool_call),
        HookInput {
            action: HookAction::ShellCommand {
                tool: "run_command".to_owned(),
                command: "cargo test".to_owned(),
            },
            cwd: Some("C:\\Project\\MusicDownloader".to_owned()),
        }
    );
}

#[test]
fn antigravity_edit_tools_pretooluse_payloads_parse() {
    let edit_file_payload = r#"{
        "hookEventName": "PreToolUse",
        "cwd": "C:\\Project\\MusicDownloader",
        "toolCall": {
            "id": "call_03",
            "name": "edit_file",
            "args": {
                "Path": "C:\\Project\\MusicDownloader\\src\\music_dl\\cli.py",
                "TargetContent": "DEBUG = True",
                "ReplacementContent": "DEBUG = False"
            }
        }
    }"#;
    assert_eq!(
        parse_hook_input(edit_file_payload),
        HookInput {
            action: HookAction::FileEdit {
                tool: "edit_file".to_owned(),
                path: "C:\\Project\\MusicDownloader\\src\\music_dl\\cli.py".to_owned(),
                edit: EditContent::Replace {
                    old: "DEBUG = True".to_owned(),
                    new: "DEBUG = False".to_owned(),
                },
            },
            cwd: Some("C:\\Project\\MusicDownloader".to_owned()),
        }
    );

    let write_file_payload = r#"{
        "hookEventName": "PreToolUse",
        "cwd": "C:\\Project\\MusicDownloader",
        "toolCall": {
            "id": "call_04",
            "name": "write_file",
            "args": {
                "Path": "C:\\Project\\MusicDownloader\\phase.toml",
                "Content": "presets = [\"python\"]\n",
                "Overwrite": true
            }
        }
    }"#;
    assert_eq!(
        parse_hook_action(write_file_payload),
        HookAction::FileEdit {
            tool: "write_file".to_owned(),
            path: "C:\\Project\\MusicDownloader\\phase.toml".to_owned(),
            edit: EditContent::Write {
                content: "presets = [\"python\"]\n".to_owned(),
            },
        }
    );

    let multi_replace_payload = r#"{
        "hookEventName": "PreToolUse",
        "cwd": "C:\\Project\\MusicDownloader",
        "toolCall": {
            "id": "call_05",
            "name": "multi_replace_file_content",
            "args": {
                "TargetFile": "C:\\Project\\MusicDownloader\\src\\music_dl\\app.py",
                "ReplacementChunks": [
                    {"TargetContent": "a = 1", "ReplacementContent": "a = 2"},
                    {"TargetContent": "b = 3", "ReplacementContent": "b = 4"}
                ]
            }
        }
    }"#;
    assert_eq!(
        parse_hook_action(multi_replace_payload),
        HookAction::FileEdit {
            tool: "multi_replace_file_content".to_owned(),
            path: "C:\\Project\\MusicDownloader\\src\\music_dl\\app.py".to_owned(),
            edit: EditContent::Replace {
                old: "a = 1\nb = 3".to_owned(),
                new: "a = 2\nb = 4".to_owned(),
            },
        }
    );

    let write_to_file_payload = r#"{
        "hookEventName": "PreToolUse",
        "cwd": "C:\\Project\\MusicDownloader",
        "toolCall": {
            "id": "call_06",
            "name": "write_to_file",
            "args": {
                "TargetFile": "C:\\Project\\MusicDownloader\\src\\music_dl\\new_mod.py",
                "CodeContent": "def run():\n    return 0\n"
            }
        }
    }"#;
    assert_eq!(
        parse_hook_action(write_to_file_payload),
        HookAction::FileEdit {
            tool: "write_to_file".to_owned(),
            path: "C:\\Project\\MusicDownloader\\src\\music_dl\\new_mod.py".to_owned(),
            edit: EditContent::Write {
                content: "def run():\n    return 0\n".to_owned(),
            },
        }
    );
}

#[test]
fn antigravity_subagent_and_readonly_pretooluse_payloads_parse() {
    let subagent_payload = r#"{
        "hookEventName": "PreToolUse",
        "workingDirectory": "C:\\Project\\MusicDownloader",
        "toolCall": {
            "id": "call_07",
            "name": "Agent",
            "args": {
                "description": "Work on T-030",
                "prompt": "Complete T-030",
                "subagentType": "self",
                "model": "gemini-4-neon",
                "reasoningEffort": "medium"
            }
        }
    }"#;
    assert_eq!(
        parse_hook_input(subagent_payload),
        HookInput {
            action: HookAction::SpawnSubagent {
                tool: "Agent".to_owned(),
                prompt: "Complete T-030".to_owned(),
                description: "Work on T-030".to_owned(),
                subagent_type: Some("self".to_owned()),
                model: Some("gemini-4-neon".to_owned()),
                effort: Some("medium".to_owned()),
            },
            cwd: Some("C:\\Project\\MusicDownloader".to_owned()),
        }
    );

    let read_file_payload = r#"{
        "hookEventName": "PreToolUse",
        "cwd": "C:\\Project\\MusicDownloader",
        "toolCall": {
            "id": "call_08",
            "name": "read_file",
            "args": {
                "Path": "C:\\Project\\MusicDownloader\\README.md"
            }
        }
    }"#;
    assert_eq!(
        parse_hook_input(read_file_payload),
        HookInput {
            action: HookAction::Other {
                tool: "read_file".to_owned(),
            },
            cwd: Some("C:\\Project\\MusicDownloader".to_owned()),
        }
    );
}
