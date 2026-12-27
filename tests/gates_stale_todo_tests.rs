//! Integration tests for deterministic transition gate validators in

#[path = "support/new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

#[path = "support/gates.rs"]
mod support;

use phase::gates::validate_advance;
use phase::git::Repo;
use phase::state::{CycleState, JournalEntry, PhaseKind, StampOutcome, StateStore};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use support::*;
use tempfile::TempDir;

struct RealGitFixture {
    _tmp: TempDir,
    main: PathBuf,
}

impl RealGitFixture {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let main = tmp.path().join("main");
        fs::create_dir_all(&main).unwrap();
        new_repo(&main, &[]);
        write_file(&main, "README.md", "readme\n");
        write_file(&main, "TODO.md", "- [ ] T-001 initial\n");
        write_file(&main, "src/lib.rs", "pub fn a() {}\n");
        write_file(
            &main,
            ".claude/settings.json",
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"phase guard"}]}]}}"#,
        );
        commit_all(&main, "initial");
        Self { _tmp: tmp, main }
    }

    fn repo(&self) -> Repo {
        Repo::discover(&self.main).unwrap()
    }

    fn write(&self, relative: &str, content: &str) {
        write_file(&self.main, relative, content);
    }

    fn commit(&self, message: &str) -> String {
        commit_all(&self.main, message)
    }

    fn persist_state(&self, state: &CycleState) -> CycleState {
        let repo = self.repo();
        let store = StateStore::from_repo(&repo);
        let desired = state.clone();
        store
            .mutate_locked_with_journal(
                JournalEntry::new("test", "set", json!({"phase": state.phase.as_str()})),
                |current| {
                    *current = desired;
                    Ok(())
                },
            )
            .unwrap();
        store.read_unlocked().unwrap()
    }
}

fn run_git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Phase Test",
            "-c",
            "user.email=phase@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn commit_all(dir: &Path, message: &str) -> String {
    run_git(dir, &["add", "-A"]);
    run_git(dir, &["commit", "-q", "-m", message]);
    run_git(dir, &["rev-parse", "HEAD"])
}

// ---------------------------------------------------------------------------
// TEST -> BUILD and BUILD -> LIVE_TEST with real git repo (DEC-019)
// ---------------------------------------------------------------------------

#[test]
fn test_and_build_gates_refuse_missing_and_failed_stamps() {
    let git = FakeGit::new();

    let no_test = git.persist_state(&CycleState {
        phase: PhaseKind::Test,
        test_stamp: None,
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &no_test,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.fixes().contains(&"phase run test".to_string()));

    let failed_test = git.persist_state(&CycleState {
        phase: PhaseKind::Test,
        test_stamp: Some(make_stamp(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            StampOutcome::Fail,
        )),
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &failed_test,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("failed"), "{err}");
    assert!(err.fixes().contains(&"phase run test".to_string()));

    let no_build = git.persist_state(&CycleState {
        phase: PhaseKind::Build,
        build_stamp: None,
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &no_build,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.fixes().contains(&"phase run build".to_string()));

    let failed_build = git.persist_state(&CycleState {
        phase: PhaseKind::Build,
        build_stamp: Some(make_stamp(
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            StampOutcome::Fail,
        )),
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &failed_build,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("failed"), "{err}");
    assert!(err.fixes().contains(&"phase run build".to_string()));
}

#[test]
fn stamp_stays_fresh_after_todo_commit_and_becomes_stale_after_source_commit() {
    let fixture = RealGitFixture::new();
    let repo = fixture.repo();
    let stamp_sha = repo.head_sha().unwrap();

    // Commit ONLY TODO.md (which is in default clean_ignore).
    fixture.write("TODO.md", "- [x] T-001 done\n");
    let _todo_sha = fixture.commit("chore: update TODO.md");

    let state = fixture.persist_state(&CycleState {
        phase: PhaseKind::Test,
        test_stamp: Some(make_stamp(&stamp_sha, StampOutcome::Pass)),
        ..CycleState::default()
    });
    assert_eq!(
        validate_advance(
            &state,
            &base_config(),
            &repo,
            &FakeTodo::default(),
            &FakeDossier::default()
        )
        .unwrap(),
        PhaseKind::Build
    );

    // Now commit a real source change: stamp must become stale.
    fixture.write("src/lib.rs", "pub fn a() -> u32 { 42 }\n");
    let _src_sha = fixture.commit("feat: change source");

    let err = assert_gate_refused(
        validate_advance(
            &state,
            &base_config(),
            &repo,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("stale"), "{err}");
    assert!(err.to_string().contains("src/lib.rs"), "{err}");
    assert!(err.fixes().contains(&"phase run test".to_string()));

    // Same freshness rule applies to BUILD -> LIVE_TEST.
    let build_state = fixture.persist_state(&CycleState {
        phase: PhaseKind::Build,
        build_stamp: Some(make_stamp(&stamp_sha, StampOutcome::Pass)),
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &build_state,
            &base_config(),
            &repo,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("stale"), "{err}");
    assert!(err.fixes().contains(&"phase run build".to_string()));
}

// ---------------------------------------------------------------------------
// LIVE_TEST -> DONE refusal reasons (DEC-018)
// ---------------------------------------------------------------------------

#[test]
fn live_test_to_done_refuses_missing_or_stale_stamp() {
    let mut git = FakeGit::new();
    let no_stamp = git.persist_state(&CycleState {
        phase: PhaseKind::LiveTest,
        live_stamp: None,
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &no_stamp,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.fixes().contains(&"phase run live-check".to_string()));

    let sha = "dddddddddddddddddddddddddddddddddddddddd";
    git.stale
        .insert(sha.to_string(), vec!["src/main.rs".to_string()]);
    let stale = git.persist_state(&CycleState {
        phase: PhaseKind::LiveTest,
        live_stamp: Some(make_stamp(sha, StampOutcome::Pass)),
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &stale,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("stale"), "{err}");
    assert!(err.fixes().contains(&"phase run live-check".to_string()));
}

#[test]
fn live_test_to_done_refuses_failed_live_run_without_new_todo_task() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::LiveTest,
        live_stamp: Some(make_stamp(
            "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
            StampOutcome::Fail,
        )),
        live_start_max_task_id: Some(40),
        ..CycleState::default()
    });

    // max_task_id == baseline -> refused.
    let todo = FakeTodo::default().with_max_id(40);
    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    assert!(err.to_string().contains("no new todo task"), "{err}");
    assert!(
        err.fixes().iter().any(|fix| fix.starts_with("todo add")),
        "{:?}",
        err.fixes()
    );

    // Missing live_start_max_task_id baseline -> also fails closed.
    let no_baseline = git.persist_state(&CycleState {
        phase: PhaseKind::LiveTest,
        live_stamp: Some(make_stamp(
            "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
            StampOutcome::Fail,
        )),
        live_start_max_task_id: None,
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &no_baseline,
            &base_config(),
            &git,
            &todo,
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("live_start_max_task_id"), "{err}");
}
