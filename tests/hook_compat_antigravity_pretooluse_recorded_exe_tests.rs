#[path = "support/new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use phase::state::{CycleState, PhaseKind};
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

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
    new_repo(dir.path(), &[]);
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
