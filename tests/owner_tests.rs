//! Tests for the owner-only gate of DEC-015: without a terminal on stdin an
//! owner-only action is refused with `OwnerRequired`, and the hint and the one
//! fix are the command the owner runs in their own terminal.
//!
//! The gate is called in a child copy of this test binary whose stdin is a
//! pipe, so the result does not depend on whether `cargo test` itself was
//! started from a terminal. The child only runs when `CHILD_ENV` is set.

use std::process::{Command, Stdio};

use phase::owner::require_owner;

const CHILD_ENV: &str = "PHASE_OWNER_TEST_CHILD";
const OWNER_COMMAND: &str = "phase off";

/// Runs only in the child process: calls the gate and reports the outcome on stdout.
#[test]
fn owner_gate_probe() {
    if std::env::var_os(CHILD_ENV).is_none() {
        return;
    }
    match require_owner("off", OWNER_COMMAND) {
        Ok(()) => println!("OWNER_OUTCOME=ok"),
        Err(error) => {
            println!("OWNER_OUTCOME=err");
            println!("OWNER_CODE={}", error.code());
            println!("OWNER_EXIT={}", error.exit_code());
            println!("OWNER_HINT={}", error.hint().unwrap_or(""));
            println!("OWNER_FIXES={}", error.fixes().join(" | "));
        }
    }
}

/// Runs the probe in a child process with piped stdin and returns its (stdout, stderr).
fn probe_with_piped_stdin() -> (String, String) {
    let exe = std::env::current_exe().unwrap();
    let output = Command::new(exe)
        .args([
            "--exact",
            "owner_gate_probe",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "probe child failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// The value of the `key=value` marker the child printed. libtest writes
/// `test owner_gate_probe ... ` without a newline, so the first marker can
/// share a line with it; the marker is found anywhere in the line.
fn field<'a>(stdout: &'a str, key: &str) -> Option<&'a str> {
    let marker = format!("{key}=");
    stdout.lines().find_map(|line| {
        line.find(&marker)
            .map(|at| line[at + marker.len()..].trim_end())
    })
}

#[test]
fn piped_stdin_refuses_with_owner_required_and_the_owner_command() {
    let (stdout, _) = probe_with_piped_stdin();
    assert_eq!(
        field(&stdout, "OWNER_OUTCOME"),
        Some("err"),
        "stdout: {stdout}"
    );
    assert_eq!(field(&stdout, "OWNER_CODE"), Some("owner_required"));
    assert_eq!(field(&stdout, "OWNER_EXIT"), Some("1"));
    assert_eq!(field(&stdout, "OWNER_HINT"), Some(OWNER_COMMAND));
}

#[test]
fn piped_stdin_refusal_lists_the_owner_command_as_the_only_fix() {
    let (stdout, _) = probe_with_piped_stdin();
    assert_eq!(
        field(&stdout, "OWNER_FIXES"),
        Some(OWNER_COMMAND),
        "stdout: {stdout}"
    );
}

#[test]
fn piped_stdin_never_shows_the_confirmation_prompt() {
    let (_, stderr) = probe_with_piped_stdin();
    assert!(
        !stderr.contains("yes-off"),
        "the gate prompted without a terminal: {stderr}"
    );
}

#[test]
fn queue_free_screen_without_a_terminal_is_refused_with_the_owner_command() {
    let dir = std::env::temp_dir();
    let output = Command::new(env!("CARGO_BIN_EXE_phase"))
        .args(["queue", "free-screen", "--json"])
        .current_dir(&dir)
        .env("PHASE_QUEUE_DIR", dir.join("phase-owner-test-no-queue"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("owner_required"), "{text}");
    assert!(text.contains("phase queue free-screen"), "{text}");
}
