//! Tests for the owner-only gate of DEC-015: without a terminal on stdin an
//! owner-only action is refused with `OwnerRequired`, and the hint and the one
//! fix are the command the owner runs in their own terminal.
//!
//! The gate is called in a child copy of this test binary whose stdin is a
//! pipe, so the result does not depend on whether `cargo test` itself was
//! started from a terminal. The child only runs when `CHILD_ENV` is set.

#[path = "support/new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use phase::accepted;
use phase::cli::{RunArgs, RunTarget, RunTestArgs};
use phase::cmd::Ctx;
use phase::cmd::run::{WaveVerifier, run_with_verifier};
use phase::error::PhaseError;
use phase::git::Repo;
use phase::owner::require_owner;
use phase::state::{JournalEntry, PhaseKind, StateStore};
use phase::todo_cli::VerifyWaveOutcome;
use serde_json::json;
use tempfile::TempDir;

const CHILD_ENV: &str = "PHASE_OWNER_TEST_CHILD";
const RUN_ALL_CHILD_PHASE: &str = "PHASE_OWNER_TEST_RUN_ALL_PHASE";
const RUN_ALL_CHILD_ALONE: &str = "PHASE_OWNER_TEST_RUN_ALL_ALONE";
const RUN_ALL_CHILD_DIR: &str = "PHASE_OWNER_TEST_RUN_ALL_DIR";
const OWNER_COMMAND: &str = "phase off";

struct NoChecks;

impl WaveVerifier for NoChecks {
    fn verify_wave(
        &self,
        _agent: &str,
        _only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        Ok(VerifyWaveOutcome::Off)
    }

    fn retry_given_back(
        &self,
        _agent: &str,
        _only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        Ok(VerifyWaveOutcome::Off)
    }
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

fn setup_repo(phase: PhaseKind, test_cmd: &str) -> TempDir {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    new_repo(
        root,
        &[
            ("user.name", "Test User"),
            ("user.email", "test@example.com"),
        ],
    );
    let toml = format!("test_cmd = {test_cmd:?}\nlive_check_cmd = \"exit 0\"\n");
    fs::write(root.join("phase.toml"), &toml).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "initial commit"]);
    let repo = Repo::discover(root).unwrap();
    accepted::write_accepted_bytes(&repo, toml.as_bytes()).unwrap();
    let store = StateStore::from_repo(&repo);
    store
        .mutate_locked_with_journal(JournalEntry::new("test", "setup", json!({})), |state| {
            state.phase = phase;
            state.cycle_id = Some("cycle-1".to_owned());
            Ok(())
        })
        .unwrap();
    tmp
}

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

/// Runs only in the child process: calls `phase run test --all` with piped
/// stdin and stderr and prints the outcome markers on stdout.
#[test]
fn run_test_all_owner_probe() {
    let Ok(dir) = std::env::var(RUN_ALL_CHILD_DIR) else {
        return;
    };
    let alone = std::env::var(RUN_ALL_CHILD_ALONE).ok().as_deref() == Some("1");
    let _ = std::env::var(RUN_ALL_CHILD_PHASE);
    let args = RunArgs {
        target: RunTarget::Test(RunTestArgs { alone, all: true }),
        no_wait: false,
    };
    let ctx = Ctx {
        json: true,
        dir: dir.into(),
        quiet: true,
    };
    match run_with_verifier(&args, &ctx, &NoChecks) {
        Ok(report) => {
            println!("OWNER_OUTCOME=ok");
            println!("OWNER_ALL={}", report.data["all"]);
        }
        Err(error) => {
            println!("OWNER_OUTCOME=err");
            println!("OWNER_CODE={}", error.code());
            println!("OWNER_EXIT={}", error.exit_code());
            println!("OWNER_HINT={}", error.hint().unwrap_or(""));
            println!("OWNER_FIXES={}", error.fixes().join(" | "));
        }
    }
}

fn probe_run_test_all(dir: &Path, phase: &str, alone: bool) -> (String, String) {
    let exe = std::env::current_exe().unwrap();
    let output = Command::new(exe)
        .args([
            "--exact",
            "run_test_all_owner_probe",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(RUN_ALL_CHILD_DIR, dir)
        .env(RUN_ALL_CHILD_PHASE, phase)
        .env(RUN_ALL_CHILD_ALONE, if alone { "1" } else { "0" })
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

#[test]
fn run_test_all_without_a_terminal_is_refused_in_test_and_runs_nothing() {
    let cmd = "echo ran> ran.txt";
    let tmp = setup_repo(PhaseKind::Test, cmd);

    let (stdout, stderr) = probe_run_test_all(tmp.path(), "TEST", false);
    assert_eq!(
        field(&stdout, "OWNER_OUTCOME"),
        Some("err"),
        "stdout: {stdout}"
    );
    assert_eq!(field(&stdout, "OWNER_CODE"), Some("owner_required"));
    assert_eq!(field(&stdout, "OWNER_EXIT"), Some("1"));
    assert_eq!(field(&stdout, "OWNER_HINT"), Some("phase run test --all"));
    assert_eq!(field(&stdout, "OWNER_FIXES"), Some("phase run test --all"));
    assert!(
        !stderr.contains("yes-run-test-all"),
        "prompted without a terminal: {stderr}"
    );
    assert!(
        !tmp.path().join("ran.txt").exists(),
        "test_cmd must not run when owner check refuses"
    );
    let repo = Repo::discover(tmp.path()).unwrap();
    let store = StateStore::from_repo(&repo);
    assert!(store.read_unlocked().unwrap().test_stamp.is_none());
    assert!(
        !store
            .read_journal()
            .unwrap()
            .iter()
            .any(|entry| entry.action == "run_test")
    );

    // Combining `--all` and `--alone` names both flags in the owner command.
    let (stdout, _) = probe_run_test_all(tmp.path(), "TEST", true);
    assert_eq!(field(&stdout, "OWNER_CODE"), Some("owner_required"));
    assert_eq!(
        field(&stdout, "OWNER_FIXES"),
        Some("phase run test --all --alone")
    );
}

#[test]
fn run_test_all_without_a_terminal_is_allowed_in_done_and_off() {
    let cmd = if cfg!(windows) {
        "echo [%PHASE_TEST_ALL%]> ran.txt"
    } else {
        "printf '[%s]\n' \"$PHASE_TEST_ALL\" > ran.txt"
    };
    for (phase, label) in [(PhaseKind::Done, "DONE"), (PhaseKind::Off, "OFF")] {
        let tmp = setup_repo(phase, cmd);
        let (stdout, _) = probe_run_test_all(tmp.path(), label, true);
        assert_eq!(
            field(&stdout, "OWNER_OUTCOME"),
            Some("ok"),
            "{label}: {stdout}"
        );
        assert_eq!(field(&stdout, "OWNER_ALL"), Some("true"));
        let ran = fs::read_to_string(tmp.path().join("ran.txt")).unwrap();
        assert_eq!(ran.trim(), "[1]", "{label}");
    }
}
