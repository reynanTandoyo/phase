//! Integration tests for shared `CycleState` persistence and append-only audit
//! journal in `<git-common-dir>/phase/`.

use std::fs;
use std::path::Path;
use std::process::Command;

use phase::error::PhaseError;
use phase::git::Repo;
use phase::integrity;
use phase::select::Stack;
use phase::select::mark::{StackCounts, TestSelection};
use phase::state::{
    CycleOutcome, CycleState, Deferral, DispatchRecord, JournalEntry, LandRecord, PhaseKind,
    RunRecord, RunRecords, STATE_VERSION, Stamp, StampOutcome, StateStore, TestRule,
};
use phase::steps::{StepResult, StepStatus};
use serde_json::{Value, json};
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
        agent_levels: std::collections::BTreeMap::from([(4, phase::levels::builtin(4))]),
        test_rule: Some(TestRule {
            exceptions: vec![Stack::Js],
        }),
        deferred: vec![Deferral {
            task_id: "T-014".to_string(),
            reason: "blocked on external API".to_string(),
            at: "2026-12-15T00:10:00Z".to_string(),
            by: Some("orchestrator".to_string()),
        }],
        adopted: Vec::new(),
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
        start_sha: Some("b".repeat(40)),
        runs: RunRecords {
            test: Some(run_record(&"a".repeat(40), StampOutcome::Pass, 2_000)),
            ..RunRecords::default()
        },
        baseline: None,
        live_start_max_task_id: Some(37),
        outcome: Some(CycleOutcome::BugsFiled),
        after_cycle: RunRecords {
            build: Some(run_record(&"c".repeat(40), StampOutcome::Fail, 700)),
            ..RunRecords::default()
        },
        probes_used: 2,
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

fn run_record(sha: &str, outcome: StampOutcome, duration_ms: u64) -> RunRecord {
    RunRecord {
        sha: sha.to_string(),
        at: "2026-12-16T09:00:00Z".to_string(),
        duration_ms,
        exit_code: if outcome == StampOutcome::Pass { 0 } else { 1 },
        outcome,
        steps: Vec::new(),
        selection: None,
    }
}

#[test]
fn run_records_and_start_sha_round_trip_through_the_store() {
    let tmp = TempDir::new().expect("temp dir");
    let store = StateStore::open(tmp.path());
    let sha = "e".repeat(40);

    let mut latest_test = run_record(&sha, StampOutcome::Fail, 4_250);
    latest_test.steps = vec![
        StepResult {
            name: "fmt".to_string(),
            status: StepStatus::Ok,
            seconds: 0.25,
        },
        StepResult {
            name: "unit".to_string(),
            status: StepStatus::Failed,
            seconds: 3.5,
        },
    ];
    let mut runs = RunRecords::default();
    runs.record_test(run_record(&"d".repeat(40), StampOutcome::Pass, 1_000));
    runs.record_test(latest_test.clone());
    runs.record_build(run_record(&sha, StampOutcome::Pass, 9_000));
    runs.record_live_check(run_record(&sha, StampOutcome::Pass, 500));

    let expected = CycleState {
        phase: PhaseKind::Test,
        cycle_id: Some("cyc-runs-1".to_string()),
        start_sha: Some("f".repeat(40)),
        runs,
        ..CycleState::default()
    };
    store
        .mutate_locked_with_journal(JournalEntry::new("test", "record", json!({})), |state| {
            *state = expected.clone();
            Ok(())
        })
        .expect("write state with run records");

    let loaded = store.read_unlocked().expect("read_unlocked");
    assert_eq!(loaded.start_sha, expected.start_sha);
    assert_eq!(loaded.runs, expected.runs);
    assert_eq!(loaded.runs.test, Some(latest_test));
    assert_eq!(
        loaded
            .runs
            .previous_test
            .as_ref()
            .map(|run| run.duration_ms),
        Some(1_000)
    );

    let raw = fs::read_to_string(store.state_path()).expect("read state.json");
    assert!(raw.contains("\"start_sha\""), "{raw}");
    assert!(raw.contains("\"previous_test\""), "{raw}");
    assert!(raw.contains("\"duration_ms\": 4250"), "{raw}");
    assert!(raw.contains("\"seconds\": 3.5"), "{raw}");
}

#[test]
fn run_record_omits_steps_when_it_reported_none() {
    let value = serde_json::to_value(run_record(&"a".repeat(40), StampOutcome::Pass, 10))
        .expect("serialize run record");
    assert!(value.get("steps").is_none(), "{value}");
    assert_eq!(value.get("duration_ms"), Some(&json!(10)));
}

#[test]
fn start_sha_and_runs_are_not_serialized_when_unset() {
    let value = serde_json::to_value(CycleState::default()).expect("serialize default state");
    assert!(value.get("start_sha").is_none(), "{value}");
    assert!(value.get("runs").is_none(), "{value}");
    assert!(value.get("after_cycle").is_none(), "{value}");
    assert!(value.get("probes_used").is_none(), "{value}");
}

#[test]
fn state_written_before_run_records_loads_and_serializes_the_same() {
    // A state as the previous version wrote it: no start_sha and no runs key.
    let older_json = r#"{"version":1,"phase":"CODE","cycle_id":"cyc-old","started_at":"2026-12-15T00:00:00Z","scope_only":[],"scope_exclude":[],"deferred":[],"dispatches":[]}"#;
    let older: CycleState = serde_json::from_str(older_json).expect("older state still loads");

    assert_eq!(older.start_sha, None);
    assert!(older.runs.is_empty());
    assert!(older.after_cycle.is_empty());
    assert_eq!(older.probes_used, 0);
    assert_eq!(older.cycle_id.as_deref(), Some("cyc-old"));

    // The state hash is computed from this serialized form, so an older state
    // that serializes to the same JSON hashes the same as before.
    let original: Value = serde_json::from_str(older_json).expect("parse older JSON");
    let written = serde_json::to_value(&older).expect("serialize older state");
    assert_eq!(written, original);
    assert_eq!(
        integrity::hash_state(&older).expect("hash older state"),
        integrity::hash_state(&serde_json::from_value::<CycleState>(original).expect("reload"))
            .expect("hash reloaded state")
    );
}

#[test]
fn record_test_moves_the_current_run_to_previous_test() {
    let mut runs = RunRecords::default();
    assert!(runs.is_empty());

    let first = run_record(&"1".repeat(40), StampOutcome::Fail, 100);
    runs.record_test(first.clone());
    assert_eq!(runs.test.as_ref(), Some(&first));
    assert!(runs.previous_test.is_none());
    assert!(!runs.is_empty());

    let second = run_record(&"2".repeat(40), StampOutcome::Pass, 200);
    runs.record_test(second.clone());
    assert_eq!(runs.test.as_ref(), Some(&second));
    assert_eq!(runs.previous_test.as_ref(), Some(&first));

    let third = run_record(&"3".repeat(40), StampOutcome::Pass, 300);
    runs.record_test(third.clone());
    assert_eq!(runs.test.as_ref(), Some(&third));
    assert_eq!(runs.previous_test.as_ref(), Some(&second));
    assert!(runs.build.is_none());
    assert!(runs.live_check.is_none());
}

#[test]
fn record_build_and_live_check_replace_the_previous_run() {
    let mut runs = RunRecords::default();
    runs.record_build(run_record(&"4".repeat(40), StampOutcome::Fail, 10));
    let build = run_record(&"5".repeat(40), StampOutcome::Pass, 20);
    runs.record_build(build.clone());
    assert_eq!(runs.build.as_ref(), Some(&build));

    runs.record_live_check(run_record(&"6".repeat(40), StampOutcome::Pass, 30));
    runs.record_live_check(run_record(&"7".repeat(40), StampOutcome::Fail, 40));
    assert_eq!(
        runs.live_check.as_ref().map(|run| run.duration_ms),
        Some(40)
    );

    assert!(runs.test.is_none());
    assert!(runs.previous_test.is_none());
}

#[test]
fn a_run_record_keeps_its_selection_and_leaves_an_empty_one_out() {
    let mut record = run_record(&"8".repeat(40), StampOutcome::Pass, 10);
    let older = serde_json::to_value(&record).expect("serialize");
    assert!(older.get("selection").is_none(), "{older}");
    let loaded: RunRecord = serde_json::from_value(older).expect("a record without a selection");
    assert_eq!(loaded, record);

    let counts = StackCounts {
        units: 161,
        picked: 21,
        skipped: 140,
    };
    record.selection = Some(TestSelection {
        traced: true,
        stacks: [("rust".to_string(), counts)].into(),
        ..TestSelection::default()
    });
    let value = serde_json::to_value(&record).expect("serialize");
    assert_eq!(value["selection"]["stacks"]["rust"]["picked"], 21);
    let loaded: RunRecord = serde_json::from_value(value).expect("a record with a selection");
    assert_eq!(loaded, record);
    assert_eq!(
        loaded.selection.expect("selection").line(),
        "tests: 21 of 161 picked, 140 skipped"
    );
}

#[test]
fn the_test_rule_is_left_out_without_one_and_holds_only_in_a_running_cycle() {
    let mut state = CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    };
    let older = serde_json::to_value(&state).expect("serialize");
    assert!(older.get("test_rule").is_none(), "{older}");
    assert_eq!(state.active_test_rule(), None);

    let rule = TestRule {
        exceptions: vec![Stack::Dart],
    };
    state.test_rule = Some(rule.clone());
    let value = serde_json::to_value(&state).expect("serialize");
    assert_eq!(value["test_rule"], json!({ "exceptions": ["dart"] }));
    let loaded: CycleState = serde_json::from_value(value).expect("a state with a rule");
    assert_eq!(loaded, state);
    for (phase, active) in [
        (PhaseKind::Code, true),
        (PhaseKind::Test, true),
        (PhaseKind::Build, true),
        (PhaseKind::LiveTest, true),
        (PhaseKind::Done, false),
        (PhaseKind::Off, false),
    ] {
        state.phase = phase;
        assert_eq!(state.active_test_rule(), active.then_some(&rule), "{phase}");
    }

    state.test_rule = Some(TestRule::default());
    let value = serde_json::to_value(&state).expect("serialize");
    assert_eq!(value["test_rule"], json!({}));
}
