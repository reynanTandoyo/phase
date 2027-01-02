//! Integration tests for `phase baseline` (T-172, GitHub #5).

#[path = "support/new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use std::fs;
use std::path::Path;
use std::process::Command;

use phase::accepted;
use phase::cli::{BaselineAcceptArgs, BaselineAction, BaselineArgs};
use phase::cmd::Ctx;
use phase::cmd::baseline::{BASELINE_WORKTREE_NAME, OWNER_ACCEPT_COMMAND, run};
use phase::error::PhaseError;
use phase::git::Repo;
use phase::state::{Baseline, JournalEntry, PhaseKind, StateStore};
use serde_json::json;
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn init_repo(test_cmd: &str) -> (TempDir, Repo, String) {
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path();

    new_repo(
        root,
        &[
            ("user.email", "test@example.com"),
            ("user.name", "Test User"),
        ],
    );

    let phase_toml = format!(
        "target_branch = \"main\"\ntest_cmd = {test_cmd:?}\nbuild_cmd = \"echo ok\"\nlive_check_cmd = \"echo ok\"\n"
    );
    fs::write(root.join("phase.toml"), phase_toml).expect("write phase.toml");
    fs::write(root.join("marker.txt"), "start\n").expect("write marker");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial commit"]);

    let repo = Repo::discover(root).expect("discover repo");
    let start_sha = repo.head_sha().expect("head sha");
    accepted::accept_for_start(&repo).expect("accept phase.toml");

    (dir, repo, start_sha)
}

fn set_cycle_state(repo: &Repo, phase: PhaseKind, start_sha: Option<&str>) {
    let store = StateStore::from_repo(repo);
    let entry = JournalEntry::new("test", "setup", json!({ "phase": phase }));
    store
        .mutate_locked_with_journal(entry, |state| {
            state.phase = phase;
            state.start_sha = start_sha.map(str::to_owned);
            Ok(())
        })
        .expect("set state");
}

fn ctx_for(repo: &Repo) -> Ctx {
    Ctx {
        json: true,
        dir: repo.root().to_path_buf(),
        quiet: true,
    }
}

fn record_args() -> BaselineArgs {
    BaselineArgs {
        action: None,
        no_wait: false,
        priority: None,
    }
}

#[test]
fn baseline_records_failing_steps_and_removes_worktree() {
    let (_dir, repo, start_sha) =
        init_repo("echo PHASE-STEP unit ok 0.5 && echo PHASE-STEP api failed 1.2");
    set_cycle_state(&repo, PhaseKind::Code, Some(&start_sha));

    let report = run(&record_args(), &ctx_for(&repo)).expect("baseline record");
    assert_eq!(report.command, "baseline");
    assert!(report.human.contains("api"), "human: {}", report.human);
    assert!(
        report
            .next
            .iter()
            .any(|cmd| cmd == "phase baseline accept --reason \"<why>\""),
        "next: {:?}",
        report.next
    );
    assert!(
        report.next.iter().any(|cmd| cmd.starts_with("todo add ")),
        "next: {:?}",
        report.next
    );

    let store = StateStore::from_repo(&repo);
    let state = store.read_unlocked().expect("read state");
    let baseline = state.baseline.expect("baseline recorded");
    assert_eq!(baseline.sha, start_sha);
    assert_eq!(baseline.failed_steps, vec!["api"]);
    assert_eq!(baseline.step_count, 2);
    assert!(baseline.accepted_at.is_none());

    let journal = store.read_journal().expect("read journal");
    let last = journal.last().expect("journal entry");
    assert_eq!(last.action, "baseline_record");
    assert_eq!(last.details["sha"], start_sha);
    assert_eq!(last.details["failed_steps"], json!(["api"]));
    assert_eq!(last.details["waited_ms"], 0);
    assert_eq!(report.data["waited_ms"], 0);

    let worktree = store.phase_dir().join(BASELINE_WORKTREE_NAME);
    assert!(
        !worktree.exists(),
        "baseline worktree was left behind at {}",
        worktree.display()
    );
}

#[test]
fn baseline_records_empty_when_no_steps_fail() {
    let (_dir, repo, start_sha) =
        init_repo("echo PHASE-STEP unit ok 0.2 && echo PHASE-STEP lint skipped 0.0");
    set_cycle_state(&repo, PhaseKind::Test, Some(&start_sha));

    let report = run(&record_args(), &ctx_for(&repo)).expect("baseline record");
    assert!(report.human.contains("0 failed"), "human: {}", report.human);

    let store = StateStore::from_repo(&repo);
    let baseline = store
        .read_unlocked()
        .expect("read state")
        .baseline
        .expect("baseline recorded");
    assert!(baseline.failed_steps.is_empty());
    assert_eq!(baseline.step_count, 2);
    assert!(baseline.accepted_at.is_none());
}

#[test]
fn baseline_replaces_earlier_accepted_baseline_as_proposed() {
    let (_dir, repo, start_sha) = init_repo("echo PHASE-STEP integration failed 2.0");
    set_cycle_state(&repo, PhaseKind::Code, Some(&start_sha));

    let store = StateStore::from_repo(&repo);
    store
        .mutate_locked_with_journal(
            JournalEntry::new("owner", "baseline_accept", json!({})),
            |state| {
                state.baseline = Some(Baseline {
                    sha: start_sha.clone(),
                    at: "2026-01-01T00:00:00Z".to_owned(),
                    failed_steps: vec!["old_step".to_owned()],
                    step_count: 1,
                    duration_ms: 10,
                    accepted_at: Some("2026-01-01T00:01:00Z".to_owned()),
                });
                Ok(())
            },
        )
        .expect("seed accepted baseline");

    run(&record_args(), &ctx_for(&repo)).expect("re-record baseline");

    let baseline = store
        .read_unlocked()
        .expect("read state")
        .baseline
        .expect("baseline recorded");
    assert_eq!(baseline.failed_steps, vec!["integration"]);
    assert!(
        baseline.accepted_at.is_none(),
        "re-recording must clear accepted_at"
    );
}

#[test]
fn baseline_refuses_when_test_cmd_reports_no_steps_and_cleans_up_worktree() {
    let (_dir, repo, start_sha) = init_repo("echo no step lines here");
    set_cycle_state(&repo, PhaseKind::Code, Some(&start_sha));

    let err = run(&record_args(), &ctx_for(&repo)).expect_err("should refuse");
    assert_eq!(err.code(), "config_error");
    assert!(
        err.to_string()
            .contains("test_cmd reports no steps, so a baseline cannot name the failures; print PHASE-STEP lines (README)"),
        "unexpected error: {err}"
    );

    let store = StateStore::from_repo(&repo);
    let state = store.read_unlocked().expect("read state");
    assert!(state.baseline.is_none());

    let worktree = store.phase_dir().join(BASELINE_WORKTREE_NAME);
    assert!(
        !worktree.exists(),
        "baseline worktree was left behind after error at {}",
        worktree.display()
    );
}

#[test]
fn baseline_refuses_in_build_phase() {
    let (_dir, repo, start_sha) = init_repo("echo PHASE-STEP unit ok 0.1");
    set_cycle_state(&repo, PhaseKind::Build, Some(&start_sha));

    let err = run(&record_args(), &ctx_for(&repo)).expect_err("should refuse in BUILD");
    assert_eq!(err.code(), "gate_refused");
    assert!(err.to_string().contains("BUILD"), "unexpected error: {err}");
}

#[test]
fn baseline_accept_is_refused_without_a_terminal_and_keeps_the_proposal() {
    let (_dir, repo, start_sha) = init_repo("echo PHASE-STEP api failed 1.2");
    set_cycle_state(&repo, PhaseKind::Code, Some(&start_sha));
    run(&record_args(), &ctx_for(&repo)).expect("baseline record");

    let args = BaselineArgs {
        action: Some(BaselineAction::Accept(BaselineAcceptArgs { reason: None })),
        no_wait: false,
        priority: None,
    };
    let err = run(&args, &ctx_for(&repo)).expect_err("accept without a terminal must refuse");
    assert!(
        matches!(err, PhaseError::InvalidArgs { .. }),
        "unexpected error: {err}"
    );
    assert_eq!(err.code(), "invalid_args");
    assert_eq!(
        err.fixes(),
        [format!("{OWNER_ACCEPT_COMMAND} --reason \"<why>\"")]
    );

    let store = StateStore::from_repo(&repo);
    let baseline = store
        .read_unlocked()
        .expect("read state")
        .baseline
        .expect("proposed baseline");
    assert_eq!(baseline.failed_steps, vec!["api"]);
    assert!(
        baseline.accepted_at.is_none(),
        "a refused accept must not set accepted_at"
    );
    let journal = store.read_journal().expect("read journal");
    assert!(
        journal
            .iter()
            .all(|entry| entry.action != "baseline_accept"),
        "a refused accept must not be journaled"
    );
}

#[test]
fn baseline_accept_with_a_reason_needs_no_terminal_and_records_it() {
    let (_dir, repo, start_sha) = init_repo("echo PHASE-STEP api failed 1.2");
    set_cycle_state(&repo, PhaseKind::Code, Some(&start_sha));
    run(&record_args(), &ctx_for(&repo)).expect("baseline record");

    let args = BaselineArgs {
        action: Some(BaselineAction::Accept(BaselineAcceptArgs {
            reason: Some("known failure".to_owned()),
        })),
        no_wait: false,
        priority: None,
    };
    let report = run(&args, &ctx_for(&repo)).expect("accept with a reason");
    assert!(report.human.contains("Reason: known failure"));

    let journal = StateStore::from_repo(&repo)
        .read_journal()
        .expect("read journal");
    let entry = journal.last().expect("accept entry");
    assert_eq!(entry.action, "baseline_accept");
    assert_eq!(entry.agent, "orchestrator");
    assert_eq!(entry.details["reason"], "known failure");
}
