//! Tests for the gate of DEC-015: each former owner-only command works without
//! a terminal when it has a reason, is refused without one, and is refused in
//! the worktree of a dispatched task.

#[path = "support/hooks.rs"]
mod hooks;
#[path = "support/new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use phase::accepted;
use phase::git::Repo;
use phase::state::{Baseline, DispatchRecord, JournalEntry, PhaseKind, StateStore};
use serde_json::{Value, json};
use tempfile::TempDir;

/// Every gated command, without its reason.
const COMMANDS: &[&[&str]] = &[
    &["off"],
    &["set", "code", "--force"],
    &["repair"],
    &["config", "accept"],
    &["baseline", "accept"],
    &["hooks", "uninstall"],
    &["queue", "free-screen"],
    &["run", "test", "--all"],
];

struct Fixture {
    tmp: TempDir,
    root: PathBuf,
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

/// A repository in TEST with an accepted phase.toml and a proposed baseline.
fn fixture() -> Fixture {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("repo");
    fs::create_dir(&root).unwrap();
    new_repo(
        &root,
        &[
            ("user.name", "Test User"),
            ("user.email", "test@example.com"),
        ],
    );
    let toml = "test_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\n";
    fs::write(root.join("phase.toml"), toml).unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "initial commit"]);
    let repo = Repo::discover(&root).unwrap();
    accepted::write_accepted_bytes(&repo, toml.as_bytes()).unwrap();
    StateStore::from_repo(&repo)
        .mutate_locked_with_journal(JournalEntry::new("test", "setup", json!({})), |state| {
            state.phase = PhaseKind::Test;
            state.cycle_id = Some("cycle-1".to_owned());
            state.baseline = Some(Baseline {
                sha: "0123456789".to_owned(),
                at: "2026-01-01T00:00:00Z".to_owned(),
                failed_steps: Vec::new(),
                step_count: 1,
                duration_ms: 1,
                accepted_at: None,
            });
            Ok(())
        })
        .unwrap();
    Fixture { tmp, root }
}

/// Runs the binary with no terminal on stdin, stdout or stderr, and with a
/// `todo` and a `dossier` that are ready.
fn phase(fx: &Fixture, dir: &Path, args: &[&str]) -> (Output, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_phase"))
        .arg("--json")
        .arg("--dir")
        .arg(dir)
        .args(args)
        .env("PATH", hooks::path_with_fakes())
        .env("PHASE_QUEUE_DIR", fx.tmp.path().join("queue"))
        .env(
            "PHASE_ANTIGRAVITY_USER_HOOKS",
            fx.tmp.path().join("user-hooks.json"),
        )
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{args:?}: {output:?}"));
    (output, value)
}

fn with_reason<'a>(command: &[&'a str]) -> Vec<&'a str> {
    let mut args = command.to_vec();
    args.extend(["--reason", "because"]);
    args
}

fn journal(dir: &Path) -> Vec<JournalEntry> {
    StateStore::from_repo(&Repo::discover(dir).unwrap())
        .read_journal()
        .unwrap()
}

#[test]
fn every_command_is_refused_without_a_reason_and_without_a_terminal() {
    for command in COMMANDS {
        let fx = fixture();
        let (output, reply) = phase(&fx, &fx.root, command);
        assert_eq!(output.status.code(), Some(2), "{command:?}: {reply}");
        assert_eq!(reply["error"]["code"], "invalid_args", "{command:?}");
        assert!(
            reply.to_string().contains("--reason"),
            "{command:?}: {reply}"
        );
        assert_eq!(journal(&fx.root).len(), 1, "{command:?}");
    }
}

#[test]
fn a_blank_reason_is_no_reason() {
    let fx = fixture();
    let (output, reply) = phase(&fx, &fx.root, &["off", "--reason", "  "]);
    assert_eq!(output.status.code(), Some(2), "{reply}");
}

#[test]
fn every_command_works_without_a_terminal_when_it_has_a_reason() {
    for command in COMMANDS {
        let fx = fixture();
        let (output, reply) = phase(&fx, &fx.root, &with_reason(command));
        assert_eq!(output.status.code(), Some(0), "{command:?}: {reply}");
        let entries = journal(&fx.root);
        let entry = entries.last().unwrap();
        assert!(entries.len() > 1, "{command:?}: nothing journaled");
        assert_eq!(entry.agent, "orchestrator", "{command:?}");
        assert_eq!(entry.details["reason"], "because", "{command:?}");
    }
}

#[test]
fn the_journal_of_config_accept_holds_the_reason_and_the_changes() {
    let fx = fixture();
    fs::write(
        fx.root.join("phase.toml"),
        "test_cmd = \"echo ok\"\nlive_check_cmd = \"exit 0\"\n",
    )
    .unwrap();
    let (output, reply) = phase(&fx, &fx.root, &with_reason(&["config", "accept"]));
    assert_eq!(output.status.code(), Some(0), "{reply}");
    let entries = journal(&fx.root);
    let entry = entries.last().unwrap();
    assert_eq!(entry.action, "config_accept");
    assert_eq!(entry.details["reason"], "because");
    assert_eq!(entry.details["changes"][0]["key"], "test_cmd");
}

#[test]
fn a_dispatched_task_worktree_is_refused_with_and_without_a_reason() {
    let fx = fixture();
    let worktree = fx.tmp.path().join("t-001");
    git(
        &fx.root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "t-001",
            worktree.to_str().unwrap(),
        ],
    );
    StateStore::from_repo(&Repo::discover(&fx.root).unwrap())
        .mutate_locked_with_journal(JournalEntry::new("test", "dispatch", json!({})), |state| {
            state.dispatches.push(DispatchRecord {
                task_id: "T-001".to_owned(),
                level: 1,
                runner: "claude".to_owned(),
                model: "model".to_owned(),
                effort: "low".to_owned(),
                agent_name: "phase-T-001-claude".to_owned(),
                at: "2026-01-01T00:00:00Z".to_owned(),
                fallback_reason: None,
                worktree_path: None,
                branch: None,
                unconfirmed: false,
            });
            Ok(())
        })
        .unwrap();

    for command in COMMANDS {
        for args in [command.to_vec(), with_reason(command)] {
            let (output, reply) = phase(&fx, &worktree, &args);
            assert_eq!(output.status.code(), Some(1), "{args:?}: {reply}");
            assert_eq!(reply["error"]["code"], "owner_required", "{args:?}");
        }
    }
    assert_eq!(journal(&fx.root).len(), 2);
}

#[test]
fn free_screen_with_a_reason_works_outside_a_repository() {
    let fx = fixture();
    let outside = fx.tmp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let (output, reply) = phase(&fx, &outside, &with_reason(&["queue", "free-screen"]));
    assert_eq!(output.status.code(), Some(0), "{reply}");
}
