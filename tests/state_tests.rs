//! Integration tests for shared `CycleState` persistence and append-only audit
//! journal in `<git-common-dir>/phase/`.

use std::fs;
use std::path::Path;
use std::process::Command;

use phase::error::PhaseError;
use phase::git::Repo;
use phase::state::{
    CycleOutcome, CycleState, Deferral, DispatchRecord, JournalEntry, LandRecord, PhaseKind,
    STATE_VERSION, Stamp, StampOutcome, StateStore,
};
use serde_json::json;
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_PREFIX")
        .status()
        .expect("git command should start");
    assert!(
        status.success(),
        "git {:?} failed in {}",
        args,
        dir.display()
    );
}

fn init_temp_repo() -> TempDir {
    let dir = TempDir::new().expect("temp dir should be created");
    git(dir.path(), &["init", "-b", "main"]);
    git(dir.path(), &["config", "user.name", "Phase Test"]);
    git(dir.path(), &["config", "user.email", "phase@example.com"]);
    fs::write(dir.path().join("README.md"), "# test\n").expect("write README");
    git(dir.path(), &["add", "README.md"]);
    git(dir.path(), &["commit", "-m", "initial commit"]);
    dir
}

#[test]
fn read_unlocked_returns_default_off_when_missing() {
    let tmp = TempDir::new().expect("temp dir");
    let store = StateStore::open(tmp.path());

    let state = store
        .read_unlocked()
        .expect("missing state file should return default");
    assert_eq!(state, CycleState::default());
    assert_eq!(state.version, STATE_VERSION);
    assert_eq!(state.phase, PhaseKind::Off);
    assert!(state.cycle_id.is_none());
    assert!(state.scope_only.is_empty());
    assert!(state.dispatches.is_empty());
}

#[test]
fn round_trip_full_cycle_state() {
    let tmp = TempDir::new().expect("temp dir");
    let store = StateStore::open(tmp.path());

    let expected = CycleState {
        version: STATE_VERSION,
        phase: PhaseKind::Done,
        cycle_id: Some("cyc-2026-001".to_string()),
        started_at: Some("2026-12-15T00:00:00Z".to_string()),
        scope_only: vec!["T-010".to_string()],
        scope_exclude: vec!["T-099".to_string()],
        open_at_start: vec!["T-010".to_string()],
        start_max_task_id: Some(12),
        deferred: vec![Deferral {
            task_id: "T-014".to_string(),
            reason: "blocked on external API".to_string(),
            at: "2026-12-15T00:10:00Z".to_string(),
            by: Some("orchestrator".to_string()),
        }],
        dispatches: vec![DispatchRecord {
            task_id: "T-013".to_string(),
            level: 2,
            runner: "antigravity".to_string(),
            model: "gemini-4-neon".to_string(),
            effort: "low".to_string(),
            agent_name: "phase-T-013-antigravity".to_string(),
            at: "2026-12-15T00:15:00Z".to_string(),
            fallback_reason: None,
            worktree_path: None,
            branch: None,
        }],
        lands: Vec::new(),
        test_stamp: Some(Stamp {
            sha: "a".repeat(40),
            at: "2026-12-15T00:20:00Z".to_string(),
            command: "cargo test".to_string(),
            exit_code: 0,
            outcome: StampOutcome::Pass,
        }),
        build_stamp: Some(Stamp {
            sha: "a".repeat(40),
            at: "2026-12-15T00:25:00Z".to_string(),
            command: "cargo build --release".to_string(),
            exit_code: 0,
            outcome: StampOutcome::Pass,
        }),
        live_stamp: Some(Stamp {
            sha: "a".repeat(40),
            at: "2026-12-15T00:30:00Z".to_string(),
            command: "phase --version".to_string(),
            exit_code: 1,
            outcome: StampOutcome::Fail,
        }),
        live_start_max_task_id: Some(37),
        outcome: Some(CycleOutcome::BugsFiled),
        journal_head: Some("deadbeef".to_string()),
    };

    store
        .mutate_locked_with_journal(
            JournalEntry::new("test", "round_trip", json!({})),
            |state| {
                *state = expected.clone();
                Ok(())
            },
        )
        .expect("mutate_locked_with_journal should succeed");

    let loaded = store.read_unlocked().expect("read_unlocked should succeed");
    assert!(loaded.journal_head.is_some());
    let mut expected_with_head = expected;
    expected_with_head.journal_head = loaded.journal_head.clone();
    assert_eq!(loaded, expected_with_head);
}

#[test]
fn mutate_locked_does_not_persist_when_closure_returns_err() {
    let tmp = TempDir::new().expect("temp dir");
    let store = StateStore::open(tmp.path());

    store
        .mutate_locked_with_journal(JournalEntry::new("test", "start", json!({})), |state| {
            state.phase = PhaseKind::Code;
            Ok(())
        })
        .expect("initial write");

    let err = store
        .mutate_locked_with_journal(JournalEntry::new("test", "advance", json!({})), |state| {
            state.phase = PhaseKind::Test;
            Err::<(), PhaseError>(PhaseError::gate_refused("open tasks remain"))
        })
        .expect_err("closure error should propagate");
    assert!(matches!(err, PhaseError::GateRefused { .. }));

    let loaded = store.read_unlocked().expect("read_unlocked");
    assert_eq!(loaded.phase, PhaseKind::Code);
}

#[test]
fn append_journal_writes_jsonl_and_preserves_order() {
    let tmp = TempDir::new().expect("temp dir");
    let store = StateStore::open(tmp.path());

    assert!(store.read_journal().expect("empty journal").is_empty());

    let e1 = JournalEntry::new("orchestrator", "start", json!({"phase": "CODE"}));
    assert!(e1.prev_hash.is_none());
    assert!(e1.state_hash.is_none());
    assert!(e1.hash.is_none());

    let e2 = JournalEntry {
        at: "2026-12-15T01:00:00Z".to_string(),
        agent: "phase-T-013-antigravity".to_string(),
        action: "dispatch".to_string(),
        details: json!({"task_id": "T-013", "runner": "antigravity"}),
        prev_hash: None,
        state_hash: None,
        hash: None,
    };

    store.append_journal(&e1).expect("append e1");
    store.append_journal(&e2).expect("append e2");

    let raw = fs::read_to_string(store.journal_path()).expect("read raw jsonl");
    let lines: Vec<&str> = raw.lines().collect();
    assert_eq!(
        lines.len(),
        2,
        "journal should contain exactly two JSONL lines"
    );

    let entries = store.read_journal().expect("read_journal");
    assert_eq!(entries, vec![e1, e2]);
}

#[test]
fn corrupt_state_file_returns_integrity_error() {
    let tmp = TempDir::new().expect("temp dir");
    let store = StateStore::open(tmp.path());
    fs::create_dir_all(store.phase_dir()).expect("create phase dir");
    fs::write(store.state_path(), "{ not valid json").expect("write corrupt state");

    let err = store
        .read_unlocked()
        .expect_err("corrupt JSON should return IntegrityError");
    assert!(matches!(err, PhaseError::IntegrityError { .. }));
}

#[test]
fn shared_visibility_between_main_repo_and_linked_worktree() {
    let main_dir = init_temp_repo();
    let wt_parent = TempDir::new().expect("worktree parent dir");
    let wt_path = wt_parent.path().join("linked-wt");
    let wt_path_str = wt_path.to_str().expect("utf-8 worktree path");

    git(
        main_dir.path(),
        &["worktree", "add", "-b", "feature/t-013", wt_path_str],
    );

    let main_repo = Repo::discover(main_dir.path()).expect("discover main repo");
    let wt_repo = Repo::discover(&wt_path).expect("discover linked worktree");

    let main_store = StateStore::from_repo(&main_repo);
    let wt_store = StateStore::from_repo(&wt_repo);

    assert_eq!(main_store.state_path(), wt_store.state_path());
    assert_eq!(main_store.journal_path(), wt_store.journal_path());

    // Mutate from main repo and observe from linked worktree.
    main_store
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "start", json!({"to": "CODE"})),
            |state| {
                state.phase = PhaseKind::Code;
                state.cycle_id = Some("cyc-shared-1".to_string());
                Ok(())
            },
        )
        .expect("mutate from main");

    let observed_in_wt = wt_store.read_unlocked().expect("read from worktree");
    assert_eq!(observed_in_wt.phase, PhaseKind::Code);
    assert_eq!(observed_in_wt.cycle_id.as_deref(), Some("cyc-shared-1"));

    // Mutate state and journal from linked worktree and observe from main repo.
    wt_store
        .mutate_locked_with_journal(
            JournalEntry::new("worker-wt", "advance", json!({"to": "TEST"})),
            |state| {
                state.phase = PhaseKind::Test;
                Ok(())
            },
        )
        .expect("mutate from worktree");

    let observed_in_main = main_store.read_unlocked().expect("read from main");
    assert_eq!(observed_in_main.phase, PhaseKind::Test);

    let journal_in_main = main_store.read_journal().expect("read journal from main");
    assert_eq!(journal_in_main.len(), 2);
    assert_eq!(journal_in_main[1].agent, "worker-wt");
    assert_eq!(journal_in_main[1].action, "advance");
}

#[test]
fn state_without_lands_round_trips_and_omits_lands_key() {
    let tmp = TempDir::new().expect("temp dir");
    let store = StateStore::open(tmp.path());

    store
        .mutate_locked_with_journal(JournalEntry::new("test", "start", json!({})), |state| {
            state.phase = PhaseKind::Code;
            state.cycle_id = Some("cyc-no-lands".to_string());
            Ok(())
        })
        .expect("write state without lands");

    let raw = fs::read_to_string(store.state_path()).expect("read state.json");
    assert!(
        !raw.contains("\"lands\""),
        "a state without land records must not serialize the lands key"
    );

    let loaded = store.read_unlocked().expect("read_unlocked");
    assert!(loaded.lands.is_empty());
    assert!(loaded.land_for("T-112").is_none());

    let state = CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    };
    let text = serde_json::to_string(&state).expect("serialize state");
    assert!(!text.contains("\"lands\""));
    let back: CycleState = serde_json::from_str(&text).expect("deserialize state");
    assert_eq!(back, state);

    let value = serde_json::to_value(CycleState::default()).expect("serialize default state");
    assert!(value.get("lands").is_none());
}

#[test]
fn land_record_without_left_at_omits_the_key() {
    let record = LandRecord {
        task_id: "T-112".to_string(),
        sha: "c".repeat(40),
        at: "2026-12-16T10:00:00Z".to_string(),
        left_at: None,
    };
    let value = serde_json::to_value(&record).expect("serialize land record");
    assert!(value.get("left_at").is_none());
    assert_eq!(value.get("task_id"), Some(&json!("T-112")));

    let back: LandRecord = serde_json::from_value(value).expect("deserialize land record");
    assert_eq!(back, record);
}

#[test]
fn land_for_returns_last_record_for_task_ignoring_case() {
    let first_sha = "a".repeat(40);
    let second_sha = "b".repeat(40);
    let mut state = CycleState::default();
    state.lands.push(LandRecord {
        task_id: "T-112".to_string(),
        sha: first_sha.clone(),
        at: "2026-12-16T10:00:00Z".to_string(),
        left_at: None,
    });
    state.lands.push(LandRecord {
        task_id: "T-113".to_string(),
        sha: "d".repeat(40),
        at: "2026-12-16T10:30:00Z".to_string(),
        left_at: None,
    });
    state.lands.push(LandRecord {
        task_id: "T-112".to_string(),
        sha: second_sha.clone(),
        at: "2026-12-16T11:00:00Z".to_string(),
        left_at: None,
    });

    let found = state.land_for("T-112").expect("T-112 has landed");
    assert_eq!(found.sha, second_sha);
    assert_eq!(found.at, "2026-12-16T11:00:00Z");

    let lower = state.land_for("t-112").expect("lookup ignores case");
    assert_eq!(lower.sha, second_sha);

    assert!(state.land_for("T-999").is_none());

    let record = state
        .land_for_mut("T-112")
        .expect("mutable lookup finds the last record");
    record.left_at = Some("2026-12-16T12:00:00Z".to_string());

    assert_eq!(
        state
            .land_for("T-112")
            .and_then(|land| land.left_at.as_deref()),
        Some("2026-12-16T12:00:00Z")
    );
    assert_eq!(state.lands[0].sha, first_sha);
    assert!(state.lands[0].left_at.is_none());
    assert!(state.land_for_mut("T-999").is_none());
}

#[test]
fn land_record_left_at_round_trips_through_store() {
    let tmp = TempDir::new().expect("temp dir");
    let store = StateStore::open(tmp.path());
    let sha = "c".repeat(40);

    store
        .mutate_locked_with_journal(
            JournalEntry::new("phase-T-112-claude", "land", json!({"task_id": "T-112"})),
            |state| {
                state.lands.push(LandRecord {
                    task_id: "T-112".to_string(),
                    sha: sha.clone(),
                    at: "2026-12-16T10:00:00Z".to_string(),
                    left_at: None,
                });
                Ok(())
            },
        )
        .expect("record land");

    store
        .mutate_locked_with_journal(
            JournalEntry::new("phase-T-112-claude", "leave", json!({"task_id": "T-112"})),
            |state| {
                let record = state
                    .land_for_mut("T-112")
                    .expect("T-112 landed before it left");
                record.left_at = Some("2026-12-16T12:00:00Z".to_string());
                Ok(())
            },
        )
        .expect("record leave");

    let raw = fs::read_to_string(store.state_path()).expect("read state.json");
    assert!(raw.contains("\"left_at\": \"2026-12-16T12:00:00Z\""));

    let loaded = store.read_unlocked().expect("read_unlocked");
    assert_eq!(loaded.lands.len(), 1);
    let land = loaded.land_for("T-112").expect("T-112 is recorded");
    assert_eq!(land.sha, sha);
    assert_eq!(land.at, "2026-12-16T10:00:00Z");
    assert_eq!(land.left_at.as_deref(), Some("2026-12-16T12:00:00Z"));
}

#[test]
fn is_created_in_cycle_compares_the_task_number_with_the_start_maximum() {
    let state = CycleState {
        start_max_task_id: Some(10),
        ..CycleState::default()
    };
    assert!(!state.is_created_in_cycle("T-009"));
    assert!(!state.is_created_in_cycle("T-010"));
    assert!(state.is_created_in_cycle("T-011"));
    assert!(state.is_created_in_cycle("t-100"));
}

#[test]
fn is_created_in_cycle_is_false_without_a_start_maximum_or_a_number() {
    let none = CycleState::default();
    assert!(!none.is_created_in_cycle("T-999"));

    let state = CycleState {
        start_max_task_id: Some(0),
        ..CycleState::default()
    };
    assert!(state.is_created_in_cycle("T-001"));
    assert!(!state.is_created_in_cycle("M22"));
    assert!(!state.is_created_in_cycle("T-"));
    assert!(!state.is_created_in_cycle("T-1x"));
    assert!(!state.is_created_in_cycle(""));
}

#[test]
fn start_max_task_id_is_not_serialized_when_none() {
    let json = serde_json::to_string(&CycleState::default()).expect("serialize");
    assert!(!json.contains("start_max_task_id"), "{json}");

    let older: CycleState =
        serde_json::from_str(&json).expect("a state without the field still loads");
    assert_eq!(older.start_max_task_id, None);

    let with = CycleState {
        start_max_task_id: Some(5),
        ..CycleState::default()
    };
    let json = serde_json::to_string(&with).expect("serialize");
    assert!(json.contains("\"start_max_task_id\":5"), "{json}");
}
