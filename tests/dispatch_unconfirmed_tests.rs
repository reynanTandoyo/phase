//! What `phase dispatch` keeps of a worker that it recorded before the launch
//! (T-461, GitHub #82).

#[path = "support/dispatch_1.rs"]
mod support1;
#[path = "support/dispatch_2.rs"]
mod support2;

use chrono::{Duration, Utc};
use phase::cmd::status;
use phase::error::PhaseError;
use phase::gates::DossierInspector;
use phase::integrity;
use phase::state::{CycleState, DispatchRecord, JournalEntry, PhaseKind};
use serde_json::{Value, json};
use std::fs;
use support1::*;

struct EmptyDossier;

impl DossierInspector for EmptyDossier {
    fn findings_for_task(&self, _id: &str) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }
}

#[test]
fn failed_launch_removes_the_unconfirmed_record() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    orca.fail("claude");
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-001", None));
    assert_refused(&error, "no worker could be started for T-001");

    assert!(fx.state().dispatches.is_empty());
    let actions = journal_actions(&fx);
    assert!(
        actions.iter().any(|a| a == "dispatch_started"),
        "{actions:?}"
    );
    assert!(
        actions.iter().any(|a| a == "dispatch_fallback"),
        "{actions:?}"
    );
    assert!(!actions.iter().any(|a| a == "dispatch"), "{actions:?}");
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn failed_primary_launch_leaves_only_the_fallback_record() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    orca.fail("claude");
    let todo = FakeTodo::with(&[task("T-002", "open", Some(2))]);
    fx.start(&todo, &[]);

    let report = dispatch(&fx, &todo, &orca, "T-002", None).unwrap();
    assert_eq!(report.data["record"]["runner"], "antigravity");

    let state = fx.state();
    assert_eq!(state.dispatches.len(), 1);
    assert_eq!(state.dispatches[0].runner, "antigravity");
    assert!(!state.dispatches[0].unconfirmed);
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn good_launch_replaces_unconfirmed_record_with_one_complete_record() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    let wt = fx._tmp.path().join("t-001");
    orca.on_launch_add_worktree(&fx.root, &wt, "user/t-001");

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let state = fx.state();
    assert_eq!(state.dispatches.len(), 1);
    let record = &state.dispatches[0];
    assert!(!record.unconfirmed);
    assert_eq!(record.branch.as_deref(), Some("user/t-001"));
    assert_eq!(
        record
            .worktree_path
            .as_deref()
            .map(|p| fs::canonicalize(p).unwrap()),
        Some(fs::canonicalize(&wt).unwrap())
    );

    let journal = fx.journal();
    let started = journal
        .iter()
        .find(|entry| entry.action == "dispatch_started")
        .expect("dispatch_started journal entry");
    assert_eq!(started.details["record"]["unconfirmed"], json!(true));
    assert_eq!(started.details["record"]["at"], json!(record.at));
    assert_eq!(journal.last().unwrap().action, "dispatch");
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn status_shows_retry_fix_for_open_unconfirmed_record_older_than_five_minutes() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    let six_min_ago = (Utc::now() - Duration::minutes(6)).to_rfc3339();
    fx.edit_state(|state| {
        state.dispatches.push(DispatchRecord {
            task_id: "T-001".to_owned(),
            level: 1,
            runner: "claude".to_owned(),
            model: "claude-haiku-5-5".to_owned(),
            effort: "high".to_owned(),
            agent_name: "phase-T-001-claude".to_owned(),
            at: six_min_ago.clone(),
            fallback_reason: None,
            worktree_path: None,
            branch: None,
            unconfirmed: true,
        });
    });

    let report = status::run_in_with_dossier(&fx.repo(), &todo, &EmptyDossier, false).unwrap();
    assert!(
        report
            .human
            .contains("start not confirmed: claude claude-haiku-5-5 as phase-T-001-claude"),
        "{}",
        report.human
    );
    assert!(
        report.human.contains("phase dispatch T-001 --again"),
        "{}",
        report.human
    );
    assert!(
        report
            .next
            .iter()
            .any(|cmd| cmd == "phase dispatch T-001 --again"),
        "{:?}",
        report.next
    );

    // Once claimed, the retry fix is no longer suggested.
    let claimed = FakeTodo::with(&[task("T-001", "claimed", Some(1))]);
    let claimed_report =
        status::run_in_with_dossier(&fx.repo(), &claimed, &EmptyDossier, false).unwrap();
    assert!(
        claimed_report
            .human
            .contains("start not confirmed: claude claude-haiku-5-5 as phase-T-001-claude"),
        "{}",
        claimed_report.human
    );
    assert!(
        !claimed_report
            .human
            .contains("phase dispatch T-001 --again"),
        "{}",
        claimed_report.human
    );
    assert!(
        !claimed_report
            .next
            .iter()
            .any(|cmd| cmd == "phase dispatch T-001 --again"),
        "{:?}",
        claimed_report.next
    );
}

#[test]
fn state_without_unconfirmed_field_reads_as_before_and_keeps_its_hash() {
    let fx = Fixture::new();
    let old_record_json = json!({
        "task_id": "T-001",
        "level": 1,
        "runner": "claude",
        "model": "claude-haiku-5-5",
        "effort": "high",
        "agent_name": "phase-T-001-claude",
        "at": "2026-12-20T10:00:00Z",
        "worktree_path": "/wt/t-001",
        "branch": "t-001"
    });
    let old_state_json = json!({
        "version": 1,
        "phase": "CODE",
        "cycle_id": "cycle-old",
        "started_at": "2026-12-20T09:55:00Z",
        "scope_only": [],
        "scope_exclude": [],
        "deferred": [],
        "dispatches": [old_record_json],
    });

    // Deserialize an older state written before `unconfirmed` existed.
    let parsed: CycleState = serde_json::from_value(old_state_json.clone()).unwrap();
    assert_eq!(parsed.phase, PhaseKind::Code);
    assert_eq!(parsed.dispatches.len(), 1);
    assert!(!parsed.dispatches[0].unconfirmed);

    // Re-serializing omits `unconfirmed` when false, so the canonical JSON and
    // hash match the older state byte-for-byte.
    let reserialized: Value = serde_json::to_value(&parsed).unwrap();
    assert!(
        reserialized["dispatches"][0].get("unconfirmed").is_none(),
        "expected unconfirmed to be omitted: {reserialized}"
    );
    assert_eq!(reserialized, old_state_json);

    // Build a chained journal entry using the hash of the older state and verify
    // `integrity::verify` accepts it without any mismatch.
    let store = fx.store();
    let state_hash = integrity::hash_state(&parsed).unwrap();
    let mut entry = JournalEntry::new("orchestrator", "dispatch", json!({}));
    let entry_hash = integrity::hash_entry(None, &entry).unwrap();
    entry.state_hash = Some(state_hash);
    entry.hash = Some(entry_hash.clone());

    let mut disk_state = old_state_json;
    disk_state["journal_head"] = Value::String(entry_hash);

    fs::create_dir_all(store.phase_dir()).unwrap();
    fs::write(
        store.journal_path(),
        format!("{}\n", serde_json::to_string(&entry).unwrap()),
    )
    .unwrap();
    fs::write(
        store.state_path(),
        format!("{}\n", serde_json::to_string_pretty(&disk_state).unwrap()),
    )
    .unwrap();

    integrity::verify(&store).unwrap();
}
