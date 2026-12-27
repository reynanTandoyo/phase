//! Integration tests for shared `CycleState` persistence and append-only audit

#[path = "support/state.rs"]
mod support;

use phase::integrity;
use phase::select::Stack;
use phase::select::mark::{StackCounts, TestSelection};
use phase::state::{
    CycleState, JournalEntry, LandRecord, PhaseKind, RunRecord, RunRecords, StampOutcome,
    StateStore, TestRule,
};
use phase::steps::{StepResult, StepStatus};
use serde_json::{Value, json};
use std::fs;
use support::*;
use tempfile::TempDir;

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
