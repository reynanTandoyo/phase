#![cfg(windows)]

#[path = "support/select_trace_windows.rs"]
mod support;

use phase::runner::RunOptions;
use std::fs;
use std::process::Command;
use tempfile::TempDir;

#[test]
#[ignore = "needs npm and the network and takes about a minute; run it by hand"]
fn real_vitest_project_selects_nothing_in_a_second_run() {
    let work = TempDir::new().unwrap();
    let tools = TempDir::new().unwrap();
    let app = work.path();
    fs::write(
        app.join("package.json"),
        r#"{"name":"demo","private":true,"type":"module","devDependencies":{"vitest":"^2.0.0"}}"#,
    )
    .unwrap();
    fs::write(app.join(".gitignore"), "node_modules/\n").unwrap();
    fs::write(app.join("phase.toml"), "live_check_cmd = \"exit 0\"\n").unwrap();
    fs::write(app.join("a.js"), "export const a = 1;\n").unwrap();
    fs::write(
        app.join("a.test.js"),
        "import { expect, test } from 'vitest';\nimport { a } from './a.js';\n\
         test('a', () => expect(a).toBe(1));\n",
    )
    .unwrap();

    let options = RunOptions::new().cwd(app);
    let install = phase::runner::run_shell("npm install", &options).unwrap();
    assert!(install.success(), "{}{}", install.stdout, install.stderr);
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "test@example.com"],
        &["config", "user.name", "Test User"],
        &["add", "."],
        &["commit", "-m", "initial commit"],
    ] {
        let status = Command::new("git")
            .args(args)
            .current_dir(app)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    let phase = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_phase"))
            .arg("--dir")
            .arg(app)
            .args(args)
            .env("PHASE_QUEUE_DIR", tools.path().join("queue"))
            .env_remove("PHASE_QUEUE_TOKEN")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success(),
            "{text}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        text
    };

    phase(&["test-changed"]);
    let dry: serde_json::Value =
        serde_json::from_str(&phase(&["--json", "test-changed", "--dry-run"])).unwrap();
    assert_eq!(
        dry["data"]["selected"].as_array().map(Vec::len),
        Some(0),
        "{dry}"
    );
}
