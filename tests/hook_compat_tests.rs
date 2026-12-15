use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use phase::config::{AgentSpec, CompiledConfig, Effort, PhaseConfig, Runner, load_config};
use phase::guard::parse::{
    EditContent, HookAction, HookInput, parse_hook_action, parse_hook_input,
};
use phase::state::{CycleState, PhaseKind};
use serde_json::{Value, json};

fn example_config_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("docs")
        .join("musicdownloader-example.toml")
}

fn spec(runner: Runner, model: &str, effort: Effort) -> AgentSpec {
    AgentSpec {
        runner,
        model: model.to_owned(),
        effort: Some(effort),
    }
}

// ---- docs/musicdownloader-example.toml ----

#[test]
fn musicdownloader_example_parses_with_phase_config_and_compiled_config() {
    let path = example_config_path();
    let text = fs::read_to_string(&path).expect("docs/musicdownloader-example.toml should exist");
    let origin = path.display().to_string();

    let raw = PhaseConfig::from_toml(&text, &origin)
        .expect("musicdownloader-example.toml must parse and validate as PhaseConfig");
    assert_eq!(raw.presets, vec!["python", "flutter"]);
    assert_eq!(raw.target_branch, "main");
    assert_eq!(raw.test_cmd.as_deref(), Some("uv run music-dl dev check"));
    assert_eq!(
        raw.build_cmd.as_deref(),
        Some("uv run music-dl dev build-all")
    );
    assert_eq!(raw.live_check_cmd, "uv run music-dl dev live-report");
    assert!(
        !raw.live_check_cmd.trim().is_empty(),
        "live_check_cmd must be non-empty (DEC-018)"
    );
    assert_eq!(
        raw.unmerged_cmd.as_deref(),
        Some("uv run music-dl dev merge-worktrees --audit")
    );
    assert!(raw.agents.enforce);

    let compiled = CompiledConfig::from_toml(&text, &origin)
        .expect("musicdownloader-example.toml must compile with CompiledConfig");
    let loaded = load_config(&path).expect("load_config must load musicdownloader-example.toml");
    assert_eq!(compiled.raw, raw);
    assert_eq!(loaded.raw, raw);

    // DEC-016 [agents] defaults for levels 1 to 4.
    assert_eq!(
        compiled.agents_for_level(1),
        &[spec(Runner::Claude, "claude-haiku-5-5", Effort::Xhigh)]
    );
    assert_eq!(
        compiled.agents_for_level(2),
        &[
            spec(Runner::Claude, "claude-sonnet-5-5", Effort::High),
            spec(Runner::Antigravity, "gemini-4-neon", Effort::Low),
        ]
    );
    assert_eq!(
        compiled.agents_for_level(3),
        &[
            spec(Runner::Claude, "claude-opus-5-5", Effort::High),
            spec(Runner::Antigravity, "gemini-4-neon", Effort::Medium),
        ]
    );
    assert_eq!(
        compiled.agents_for_level(4),
        &[
            spec(Runner::Claude, "claude-fable-5-2", Effort::High),
            spec(Runner::Antigravity, "gemini-4-neon", Effort::Xhigh),
        ]
    );
}

#[test]
fn musicdownloader_example_blocks_expected_commands_per_phase() {
    let compiled = load_config(&example_config_path())
        .expect("musicdownloader-example.toml must compile cleanly");

    // CODE blocks test runners, builds, and MusicDownloader dev check / dev build-all.
    for cmd in [
        "uv run music-dl dev check",
        "uv run music-dl dev build-all",
        "uv run pytest",
        "flutter test",
        "flutter build windows",
    ] {
        assert!(
            compiled.blocked_in_code_match(cmd).is_some(),
            "CODE should block `{cmd}`"
        );
    }

    // CODE allows static checks and git inspection.
    for cmd in ["uv run ruff check .", "flutter analyze", "git status"] {
        assert!(
            compiled.blocked_in_code_match(cmd).is_none(),
            "CODE should allow `{cmd}`"
        );
    }

    // TEST allows test runners and blocks release/app builds.
    for cmd in ["uv run music-dl dev check", "uv run pytest", "flutter test"] {
        assert!(
            compiled.blocked_in_test_match(cmd).is_none(),
            "TEST should allow `{cmd}`"
        );
    }
    for cmd in [
        "uv run music-dl dev build-all",
        "flutter build windows",
        "uv build",
    ] {
        assert!(
            compiled.blocked_in_test_match(cmd).is_some(),
            "TEST should block `{cmd}`"
        );
    }
}

// ---- Claude Code PreToolUse recorded payloads ----

#[test]
fn claude_code_bash_pretooluse_payload_parses() {
    let payload = r#"{
        "session_id": "cc-sess-01",
        "transcript_path": "C:\\Users\\dev\\.claude\\projects\\phase\\cc-sess-01.jsonl",
        "cwd": "C:\\Project\\phase",
        "permission_mode": "default",
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": {
            "command": "uv run music-dl dev check",
            "description": "Run MusicDownloader test suite"
        },
        "tool_use_id": "toolu_01Bash"
    }"#;

    assert_eq!(
        parse_hook_input(payload),
        HookInput {
            action: HookAction::ShellCommand {
                tool: "Bash".to_owned(),
                command: "uv run music-dl dev check".to_owned(),
            },
            cwd: Some("C:\\Project\\phase".to_owned()),
        }
    );
}

#[test]
fn claude_code_powershell_pretooluse_payload_parses() {
    let payload = r#"{
        "session_id": "cc-sess-02",
        "cwd": "C:\\Project\\phase",
        "hook_event_name": "PreToolUse",
        "tool_name": "PowerShell",
        "tool_input": {
            "command": "cargo test --all-targets",
            "description": "Run cargo test"
        },
        "tool_use_id": "toolu_02Pwsh"
    }"#;

    assert_eq!(
        parse_hook_input(payload),
        HookInput {
            action: HookAction::ShellCommand {
                tool: "PowerShell".to_owned(),
                command: "cargo test --all-targets".to_owned(),
            },
            cwd: Some("C:\\Project\\phase".to_owned()),
        }
    );
}

#[test]
fn claude_code_edit_tools_pretooluse_payloads_parse() {
    let edit_payload = r#"{
        "session_id": "cc-sess-03",
        "cwd": "C:\\Project\\phase",
        "hook_event_name": "PreToolUse",
        "tool_name": "Edit",
        "tool_input": {
            "file_path": "C:\\Project\\phase\\src\\lib.rs",
            "old_string": "pub mod old;",
            "new_string": "pub mod new;",
            "replace_all": false
        }
    }"#;
    assert_eq!(
        parse_hook_input(edit_payload),
        HookInput {
            action: HookAction::FileEdit {
                tool: "Edit".to_owned(),
                path: "C:\\Project\\phase\\src\\lib.rs".to_owned(),
                edit: EditContent::Replace {
                    old: "pub mod old;".to_owned(),
                    new: "pub mod new;".to_owned(),
                },
            },
            cwd: Some("C:\\Project\\phase".to_owned()),
        }
    );

    let write_payload = r#"{
        "session_id": "cc-sess-03",
        "cwd": "C:\\Project\\phase",
        "hook_event_name": "PreToolUse",
        "tool_name": "Write",
        "tool_input": {
            "file_path": "C:\\Project\\phase\\src\\fresh.rs",
            "content": "pub fn fresh() {}\n"
        }
    }"#;
    assert_eq!(
        parse_hook_action(write_payload),
        HookAction::FileEdit {
            tool: "Write".to_owned(),
            path: "C:\\Project\\phase\\src\\fresh.rs".to_owned(),
            edit: EditContent::Write {
                content: "pub fn fresh() {}\n".to_owned(),
            },
        }
    );

    let multi_edit_payload = r#"{
        "session_id": "cc-sess-03",
        "cwd": "C:\\Project\\phase",
        "hook_event_name": "PreToolUse",
        "tool_name": "MultiEdit",
        "tool_input": {
            "file_path": "C:\\Project\\phase\\phase.toml",
            "edits": [
                {"old_string": "enforce = true", "new_string": "enforce = false"},
                {"old_string": "block_edits_in_live_test = true", "new_string": "block_edits_in_live_test = false"}
            ]
        }
    }"#;
    assert_eq!(
        parse_hook_action(multi_edit_payload),
        HookAction::FileEdit {
            tool: "MultiEdit".to_owned(),
            path: "C:\\Project\\phase\\phase.toml".to_owned(),
            edit: EditContent::Replace {
                old: "enforce = true\nblock_edits_in_live_test = true".to_owned(),
                new: "enforce = false\nblock_edits_in_live_test = false".to_owned(),
            },
        }
    );

    let notebook_payload = r#"{
        "session_id": "cc-sess-03",
        "cwd": "C:\\Project\\phase",
        "hook_event_name": "PreToolUse",
        "tool_name": "NotebookEdit",
        "tool_input": {
            "notebook_path": "C:\\Project\\phase\\notes.ipynb",
            "cell_id": "cell-1",
            "edit_mode": "replace",
            "new_source": "print('hello')"
        }
    }"#;
    assert_eq!(
        parse_hook_action(notebook_payload),
        HookAction::FileEdit {
            tool: "NotebookEdit".to_owned(),
            path: "C:\\Project\\phase\\notes.ipynb".to_owned(),
            edit: EditContent::Write {
                content: "print('hello')".to_owned(),
            },
        }
    );
}

#[test]
fn claude_code_agent_and_task_pretooluse_payloads_parse() {
    let agent_payload = r#"{
        "session_id": "cc-sess-04",
        "cwd": "C:\\Project\\phase",
        "hook_event_name": "PreToolUse",
        "tool_name": "Agent",
        "tool_input": {
            "description": "Implement T-030",
            "prompt": "Work on task T-030 in this repository.",
            "subagent_type": "general-purpose",
            "model": "sonnet",
            "effort": "high"
        }
    }"#;
    assert_eq!(
        parse_hook_input(agent_payload),
        HookInput {
            action: HookAction::SpawnSubagent {
                tool: "Agent".to_owned(),
                prompt: "Work on task T-030 in this repository.".to_owned(),
                description: "Implement T-030".to_owned(),
                subagent_type: Some("general-purpose".to_owned()),
                model: Some("sonnet".to_owned()),
                effort: Some("high".to_owned()),
            },
            cwd: Some("C:\\Project\\phase".to_owned()),
        }
    );

    let task_payload = r#"{
        "session_id": "cc-sess-04",
        "cwd": "C:\\Project\\phase",
        "hook_event_name": "PreToolUse",
        "tool_name": "Task",
        "tool_input": {
            "description": "Explore codebase",
            "prompt": "Find all references to PhaseConfig.",
            "subagent_type": "Explore"
        }
    }"#;
    assert_eq!(
        parse_hook_action(task_payload),
        HookAction::SpawnSubagent {
            tool: "Task".to_owned(),
            prompt: "Find all references to PhaseConfig.".to_owned(),
            description: "Explore codebase".to_owned(),
            subagent_type: Some("Explore".to_owned()),
            model: None,
            effort: None,
        }
    );
}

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

fn git_in(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=tester",
            "-c",
            "user.email=tester@example.com",
        ])
        .args(args)
        .output()
        .expect("git should run");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn antigravity_guard_denies_blocked_command_in_code_with_strict_decision_deny() {
    let dir = tempfile::tempdir().expect("tempdir");
    let rust_toml = r#"
presets = ["rust"]
test_cmd = "cargo test"
build_cmd = "cargo build --release"
live_check_cmd = "cargo run -- --help"
"#;
    git_in(dir.path(), &["init", "-q", "-b", "main"]);
    fs::write(dir.path().join("phase.toml"), rust_toml).expect("write phase.toml");
    git_in(dir.path(), &["add", "-A"]);
    git_in(dir.path(), &["commit", "-q", "-m", "init"]);

    let phase_dir = dir.path().join(".git").join("phase");
    fs::create_dir_all(&phase_dir).expect("create .git/phase");
    fs::write(phase_dir.join("config.accepted.toml"), rust_toml)
        .expect("write config.accepted.toml");
    let state = CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    };
    fs::write(
        phase_dir.join("state.json"),
        serde_json::to_string_pretty(&state).expect("serialize state"),
    )
    .expect("write state.json");

    let cwd = dir.path().to_string_lossy().into_owned();
    let payload = json!({
        "conversationId": "c",
        "workspacePaths": [cwd],
        "hookEventName": "PreToolUse",
        "cwd": cwd,
        "toolCall": {
            "id": "t1",
            "name": "run_command",
            "args": {
                "CommandLine": "cargo test",
                "Cwd": cwd
            }
        },
        "stepIdx": 3
    });

    let mut child = Command::new(env!("CARGO_BIN_EXE_phase"))
        .args(["guard", "--harness", "antigravity"])
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn phase guard");
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(payload.to_string().as_bytes());
    }
    let output = child.wait_with_output().expect("wait for phase guard");
    assert_eq!(output.status.code(), Some(0));
    assert!(
        output.stderr.is_empty(),
        "unexpected stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let parsed: Value = serde_json::from_slice(&output.stdout).expect("valid JSON on stdout");
    let obj = parsed.as_object().expect("stdout JSON must be an object");
    assert_eq!(obj.len(), 2, "expected only decision and reason: {parsed}");
    assert_eq!(obj.get("decision"), Some(&json!("deny")));
    let reason = obj
        .get("reason")
        .and_then(Value::as_str)
        .expect("reason must be a string");
    assert!(
        !reason.is_empty(),
        "denial reason should not be empty: {parsed}"
    );
}
