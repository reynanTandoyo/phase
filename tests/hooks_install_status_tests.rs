//! Integration tests for `phase hooks install|uninstall|status` (DEC-007),

#[path = "support/hooks.rs"]
mod support;

use phase::cmd::hooks::uninstall_user_level_at;
use phase::hookcheck::{
    ANTIGRAVITY_USER_HOOKS_ENV, Harness, is_installed, is_user_level_installed,
};
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use support::*;

const ANTIGRAVITY_FILE: &str = ".agents/hooks.json";

/// Runs `phase --json --dir <dir> <args>` with `input` piped to stdin and a
/// per-test `PHASE_ANTIGRAVITY_USER_HOOKS` path.
fn phase_with_stdin(env: &TestRepo, args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_phase"))
        .arg("--json")
        .arg("--dir")
        .arg(env.path())
        .args(args)
        .env("PATH", path_with_fakes())
        .env(ANTIGRAVITY_USER_HOOKS_ENV, env.user_hooks())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(mut stdin) = child.stdin.take() {
        // The child may exit before reading; a closed pipe is fine here.
        let _ = stdin.write_all(input.as_bytes());
    }
    child.wait_with_output().unwrap()
}

fn read(dir: &Path, file: &str) -> String {
    fs::read_to_string(dir.join(file)).unwrap()
}

fn read_json(dir: &Path, file: &str) -> Value {
    serde_json::from_str(&read(dir, file)).unwrap()
}

/// Settings with a todo guard hook, a dossier session hook and an unrelated key.
fn todo_and_dossier_settings() -> Value {
    json!({
        "model": "opus",
        "hooks": {
            "PreToolUse": [
                {"matcher": "Bash", "hooks": [{"type": "command", "command": "todo guard"}]},
                {"matcher": "Edit|Write", "hooks": [{"type": "command", "command": "echo user hook"}]}
            ],
            "SessionStart": [
                {"hooks": [{"type": "command", "command": "dossier status"}]}
            ],
            "Stop": [
                {"hooks": [{"type": "command", "command": "echo done"}]}
            ]
        }
    })
}

#[test]
fn install_writes_the_claude_and_antigravity_configs() {
    let dir = repo();
    let output = phase(&dir, &["hooks", "install"]);
    assert!(output.status.success(), "{output:?}");
    let reply = envelope(&output);
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["command"], "hooks install");
    assert_eq!(reply["data"]["harnesses"].as_array().unwrap().len(), 3);

    let claude = read_json(dir.path(), CLAUDE_FILE);
    let pre = managed(&claude["hooks"]["PreToolUse"]);
    assert_eq!(pre.len(), 1);
    assert_eq!(pre[0]["hooks"][0]["command"], "phase guard");
    let matcher = pre[0]["matcher"].as_str().unwrap();
    for tool in [
        "Bash",
        "PowerShell",
        "Edit",
        "Write",
        "MultiEdit",
        "NotebookEdit",
        "Agent",
        "Task",
    ] {
        assert!(matcher.split('|').any(|name| name == tool), "{matcher}");
    }
    let start = managed(&claude["hooks"]["SessionStart"]);
    assert_eq!(start.len(), 1);
    assert_eq!(start[0]["hooks"][0]["command"], "phase status");

    let antigravity = read_json(dir.path(), ANTIGRAVITY_FILE);
    let pre = managed(&antigravity["hooks"]["PreToolUse"]);
    assert_eq!(pre.len(), 1);
    assert_eq!(
        pre[0]["hooks"][0]["command"],
        "phase guard --harness antigravity"
    );
    assert_eq!(managed(&antigravity["hooks"]["SessionStart"]).len(), 1);

    let user_level: Value =
        serde_json::from_str(&fs::read_to_string(dir.user_hooks()).unwrap()).unwrap();
    let user_phase = &user_level["phase"];
    assert!(user_phase.get("SessionStart").is_none());
    let user_pre = &user_phase["PreToolUse"][0];
    assert_eq!(user_pre["matcher"], pre[0]["matcher"]);
    assert_eq!(
        user_pre["hooks"][0]["command"],
        "phase guard --harness antigravity"
    );
    assert_eq!(user_pre["hooks"][0]["timeout"], 30);

    assert!(is_installed(dir.path(), Harness::Claude).unwrap());
    assert!(is_installed(dir.path(), Harness::Antigravity).unwrap());
    assert!(is_user_level_installed(dir.user_hooks()).unwrap());
}

#[test]
fn install_is_idempotent() {
    let dir = repo();
    assert!(phase(&dir, &["hooks", "install"]).status.success());
    let claude = read(dir.path(), CLAUDE_FILE);
    let antigravity = read(dir.path(), ANTIGRAVITY_FILE);
    let user_hooks = fs::read_to_string(dir.user_hooks()).unwrap();

    let output = phase(&dir, &["hooks", "install"]);
    assert!(output.status.success(), "{output:?}");
    let reply = envelope(&output);
    for harness in reply["data"]["harnesses"].as_array().unwrap() {
        assert_eq!(harness["changed"], false, "{harness}");
    }
    assert_eq!(read(dir.path(), CLAUDE_FILE), claude);
    assert_eq!(read(dir.path(), ANTIGRAVITY_FILE), antigravity);
    assert_eq!(fs::read_to_string(dir.user_hooks()).unwrap(), user_hooks);
    let parsed = read_json(dir.path(), CLAUDE_FILE);
    assert_eq!(managed(&parsed["hooks"]["PreToolUse"]).len(), 1);
    assert_eq!(managed(&parsed["hooks"]["SessionStart"]).len(), 1);
}

#[test]
fn install_keeps_existing_todo_dossier_and_user_hooks() {
    let dir = repo();
    let original = todo_and_dossier_settings();
    write(dir.path(), CLAUDE_FILE, &original);

    let output = phase(&dir, &["hooks", "install", "--harness", "claude"]);
    assert!(output.status.success(), "{output:?}");

    let merged = read_json(dir.path(), CLAUDE_FILE);
    assert_eq!(merged["model"], "opus");
    assert_eq!(merged["hooks"]["Stop"], original["hooks"]["Stop"]);
    let pre = merged["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(pre[0], original["hooks"]["PreToolUse"][0]);
    assert_eq!(pre[1], original["hooks"]["PreToolUse"][1]);
    assert_eq!(managed(&merged["hooks"]["PreToolUse"]).len(), 1);
    let start = merged["hooks"]["SessionStart"].as_array().unwrap();
    assert_eq!(start[0], original["hooks"]["SessionStart"][0]);
    assert_eq!(managed(&merged["hooks"]["SessionStart"]).len(), 1);

    // Installing again must not duplicate anything.
    assert!(
        phase(&dir, &["hooks", "install", "--harness", "claude"])
            .status
            .success()
    );
    assert_eq!(read_json(dir.path(), CLAUDE_FILE), merged);
}

#[test]
fn install_for_one_harness_leaves_the_other_file_alone() {
    let dir = repo();
    let output = phase(&dir, &["hooks", "install", "--harness", "claude"]);
    assert!(output.status.success(), "{output:?}");
    assert!(dir.path().join(CLAUDE_FILE).exists());
    assert!(!dir.path().join(ANTIGRAVITY_FILE).exists());
    assert!(!dir.user_hooks().exists());

    let output = phase(&dir, &["hooks", "install", "--harness", "antigravity"]);
    assert!(output.status.success(), "{output:?}");
    assert!(dir.path().join(ANTIGRAVITY_FILE).exists());
    assert!(dir.user_hooks().exists());
    assert!(is_user_level_installed(dir.user_hooks()).unwrap());
}

#[test]
fn install_refuses_a_file_that_is_not_json_and_leaves_it_alone() {
    let dir = repo();
    let path = dir.path().join(CLAUDE_FILE);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "{ \"hooks\": oops").unwrap();

    let output = phase(&dir, &["hooks", "install", "--harness", "claude"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let reply = envelope(&output);
    assert_eq!(reply["ok"], false);
    assert_eq!(reply["error"]["code"], "config_error");
    assert_eq!(fs::read_to_string(&path).unwrap(), "{ \"hooks\": oops");
}

#[test]
fn uninstall_refuses_when_stdin_is_piped() {
    let dir = repo();
    assert!(phase(&dir, &["hooks", "install"]).status.success());
    let claude = read(dir.path(), CLAUDE_FILE);
    let antigravity = read(dir.path(), ANTIGRAVITY_FILE);
    let user_hooks = fs::read_to_string(dir.user_hooks()).unwrap();

    // Even a piped confirmation word must not count: only a terminal does.
    let output = phase_with_stdin(&dir, &["hooks", "uninstall"], "yes-hooks-uninstall\n");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let reply = envelope(&output);
    assert_eq!(reply["ok"], false);
    assert_eq!(reply["error"]["code"], "owner_required");
    assert!(
        reply["error"]["hint"]
            .as_str()
            .unwrap()
            .starts_with("phase hooks uninstall"),
        "{reply}"
    );

    let output = phase(&dir, &["hooks", "uninstall", "--harness", "claude"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(envelope(&output)["error"]["code"], "owner_required");

    assert_eq!(read(dir.path(), CLAUDE_FILE), claude);
    assert_eq!(read(dir.path(), ANTIGRAVITY_FILE), antigravity);
    assert_eq!(fs::read_to_string(dir.user_hooks()).unwrap(), user_hooks);
    assert!(is_installed(dir.path(), Harness::Claude).unwrap());
    assert!(is_user_level_installed(dir.user_hooks()).unwrap());
}

#[test]
fn status_reports_not_installed_then_installed() {
    let dir = repo();
    let output = phase(&dir, &["hooks", "status"]);
    assert!(output.status.success(), "{output:?}");
    let reply = envelope(&output);
    assert_eq!(reply["command"], "hooks status");
    let harnesses = reply["data"]["harnesses"].as_array().unwrap();
    assert_eq!(harnesses.len(), 3);
    for harness in harnesses {
        assert_eq!(harness["installed"], false, "{harness}");
        assert_eq!(harness["managed"], false, "{harness}");
    }
    let next: Vec<&str> = reply["next"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap())
        .collect();
    assert_eq!(
        next,
        [
            "phase hooks install --harness claude",
            "phase hooks install --harness antigravity"
        ]
    );

    assert!(phase(&dir, &["hooks", "install"]).status.success());
    let reply = envelope(&phase(&dir, &["hooks", "status"]));
    let harnesses = reply["data"]["harnesses"].as_array().unwrap();
    assert_eq!(harnesses.len(), 3);
    for harness in harnesses {
        assert_eq!(harness["installed"], true, "{harness}");
        assert_eq!(harness["managed"], true, "{harness}");
    }
    assert!(reply["next"].as_array().unwrap().is_empty());
}

#[test]
fn status_for_one_harness_ignores_the_other() {
    let dir = repo();
    assert!(
        phase(&dir, &["hooks", "install", "--harness", "claude"])
            .status
            .success()
    );
    let reply = envelope(&phase(&dir, &["hooks", "status", "--harness", "claude"]));
    let harnesses = reply["data"]["harnesses"].as_array().unwrap();
    assert_eq!(harnesses.len(), 1);
    assert_eq!(harnesses[0]["harness"], "claude");
    assert_eq!(harnesses[0]["installed"], true);

    let reply = envelope(&phase(
        &dir,
        &["hooks", "status", "--harness", "antigravity"],
    ));
    let ag = reply["data"]["harnesses"].as_array().unwrap();
    assert_eq!(ag.len(), 2);
    assert_eq!(ag[0]["installed"], false);
    assert_eq!(ag[1]["installed"], false);
}

#[test]
fn status_reports_an_unmanaged_guard_as_installed_but_not_managed() {
    let dir = repo();
    write(
        dir.path(),
        CLAUDE_FILE,
        &json!({"hooks": {"PreToolUse": [
            {"matcher": "Bash", "hooks": [{"type": "command", "command": "phase guard"}]}
        ]}}),
    );
    let reply = envelope(&phase(&dir, &["hooks", "status", "--harness", "claude"]));
    assert_eq!(reply["data"]["harnesses"][0]["installed"], true);
    assert_eq!(reply["data"]["harnesses"][0]["managed"], false);
}

#[test]
fn status_fails_on_a_config_that_is_not_json() {
    let dir = repo();
    let path = dir.path().join(CLAUDE_FILE);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "not json").unwrap();
    let output = phase(&dir, &["hooks", "status", "--harness", "claude"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert_eq!(envelope(&output)["error"]["code"], "config_error");
}

#[test]
fn user_level_antigravity_install_preserves_orca_status_is_idempotent_and_uninstall_removes_only_phase()
 {
    let dir = repo();
    let orca_status = json!({
        "PostToolUse": [{
            "matcher": "*",
            "hooks": [{"type": "command", "command": "orca status-hook"}]
        }]
    });
    fs::create_dir_all(dir.user_hooks().parent().unwrap()).unwrap();
    fs::write(
        dir.user_hooks(),
        serde_json::to_string_pretty(&json!({ "orca-status": orca_status })).unwrap(),
    )
    .unwrap();

    // First install adds "phase" and preserves "orca-status".
    let output = phase(&dir, &["hooks", "install", "--harness", "antigravity"]);
    assert!(output.status.success(), "{output:?}");
    let reply = envelope(&output);
    let harnesses = reply["data"]["harnesses"].as_array().unwrap();
    assert_eq!(harnesses.len(), 2);
    assert_eq!(harnesses[0]["changed"], true);
    assert_eq!(harnesses[1]["changed"], true);

    let after_install: Value =
        serde_json::from_str(&fs::read_to_string(dir.user_hooks()).unwrap()).unwrap();
    assert_eq!(after_install["orca-status"], orca_status);
    assert!(after_install["phase"].get("SessionStart").is_none());
    assert_eq!(
        after_install["phase"]["PreToolUse"][0]["hooks"][0]["command"],
        "phase guard --harness antigravity"
    );
    assert_eq!(
        after_install["phase"]["PreToolUse"][0]["hooks"][0]["timeout"],
        30
    );

    // Second install is idempotent.
    let output = phase(&dir, &["hooks", "install", "--harness", "antigravity"]);
    assert!(output.status.success(), "{output:?}");
    let reply = envelope(&output);
    for entry in reply["data"]["harnesses"].as_array().unwrap() {
        assert_eq!(entry["changed"], false, "{entry}");
    }

    // Uninstall removes only "phase", leaving "orca-status" untouched.
    assert!(uninstall_user_level_at(dir.user_hooks()).unwrap());
    let after_uninstall: Value =
        serde_json::from_str(&fs::read_to_string(dir.user_hooks()).unwrap()).unwrap();
    assert_eq!(after_uninstall, json!({ "orca-status": orca_status }));
    assert!(!uninstall_user_level_at(dir.user_hooks()).unwrap());
    assert!(!is_user_level_installed(dir.user_hooks()).unwrap());
}

#[test]
fn antigravity_hooks_refuses_when_user_hooks_path_cannot_be_resolved() {
    let dir = repo();
    let output = Command::new(env!("CARGO_BIN_EXE_phase"))
        .arg("--json")
        .arg("--dir")
        .arg(dir.path())
        .args(["hooks", "install", "--harness", "antigravity"])
        .env("PATH", path_with_fakes())
        .env_remove(ANTIGRAVITY_USER_HOOKS_ENV)
        .env_remove("USERPROFILE")
        .env_remove("HOME")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let reply = envelope(&output);
    assert_eq!(reply["ok"], false);
    assert_eq!(reply["error"]["code"], "config_error");
}
