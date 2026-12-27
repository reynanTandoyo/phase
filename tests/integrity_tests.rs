//! Integration tests for hash-chained state/journal integrity and `phase repair` (DEC-017).

use std::fs;

use phase::error::PhaseError;
use phase::integrity::{diagnose, repair, repair_store, verify};
use phase::state::{JournalEntry, PhaseKind, StateStore};
use serde_json::json;
use tempfile::TempDir;

fn seed_three_step_chain(store: &StateStore) {
    store
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "start", json!({"phase": "CODE"})),
            |state| {
                state.phase = PhaseKind::Code;
                state.cycle_id = Some("cyc-001".to_string());
                Ok(())
            },
        )
        .expect("step 1 should succeed");

    store
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "advance", json!({"phase": "TEST"})),
            |state| {
                state.phase = PhaseKind::Test;
                Ok(())
            },
        )
        .expect("step 2 should succeed");

    store
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "advance", json!({"phase": "BUILD"})),
            |state| {
                state.phase = PhaseKind::Build;
                Ok(())
            },
        )
        .expect("step 3 should succeed");
}

#[test]
fn empty_store_verifies() {
    let tmp = TempDir::new().expect("temp dir");
    let store = StateStore::open(tmp.path());

    verify(&store).expect("empty untouched store should verify");
    assert!(diagnose(&store).expect("diagnose").is_empty());
}

#[test]
fn untouched_chain_verifies_and_links_hashes() {
    let tmp = TempDir::new().expect("temp dir");
    let store = StateStore::open(tmp.path());
    seed_three_step_chain(&store);

    verify(&store).expect("untouched hash chain should verify");

    let entries = store.read_journal().expect("read journal");
    assert_eq!(entries.len(), 3);
    assert!(entries[0].prev_hash.is_none());
    assert_eq!(entries[1].prev_hash, entries[0].hash);
    assert_eq!(entries[2].prev_hash, entries[1].hash);

    let state = store.read_unlocked().expect("read state");
    assert_eq!(state.journal_head, entries[2].hash);
}

#[test]
fn editing_state_json_is_detected_while_read_unlocked_still_reads() {
    let tmp = TempDir::new().expect("temp dir");
    let store = StateStore::open(tmp.path());
    seed_three_step_chain(&store);

    // Tamper with state.json by changing phase from BUILD to DONE.
    let raw = fs::read_to_string(store.state_path()).expect("read state.json");
    let tampered = raw.replace("\"BUILD\"", "\"DONE\"");
    assert_ne!(raw, tampered);
    fs::write(store.state_path(), tampered).expect("write tampered state.json");

    // Guard path (`read_unlocked`) must NOT fail on hash mismatch.
    let state = store
        .read_unlocked()
        .expect("read_unlocked must not call verify");
    assert_eq!(state.phase, PhaseKind::Done);

    // Gate path (`verify`) must refuse with IntegrityError.
    let err = verify(&store).expect_err("tampered state.json must fail verify");
    assert!(matches!(err, PhaseError::IntegrityError { .. }));
}

#[test]
fn editing_journal_line_is_detected() {
    let tmp = TempDir::new().expect("temp dir");
    let store = StateStore::open(tmp.path());
    seed_three_step_chain(&store);

    let raw = fs::read_to_string(store.journal_path()).expect("read journal");
    let tampered = raw.replacen("\"orchestrator\"", "\"rogue-agent\"", 1);
    assert_ne!(raw, tampered);
    fs::write(store.journal_path(), tampered).expect("write tampered journal");

    let err = verify(&store).expect_err("edited journal line must fail verify");
    assert!(matches!(err, PhaseError::IntegrityError { .. }));
}

#[test]
fn deleting_journal_line_is_detected() {
    let tmp = TempDir::new().expect("temp dir");
    let store = StateStore::open(tmp.path());
    seed_three_step_chain(&store);

    let raw = fs::read_to_string(store.journal_path()).expect("read journal");
    let lines: Vec<&str> = raw.lines().collect();
    assert_eq!(lines.len(), 3);

    // Delete the middle line.
    let truncated = format!("{}\n{}\n", lines[0], lines[2]);
    fs::write(store.journal_path(), truncated).expect("write truncated journal");

    let err = verify(&store).expect_err("deleted journal line must fail verify");
    assert!(matches!(err, PhaseError::IntegrityError { .. }));
}

#[test]
fn reordering_journal_lines_is_detected() {
    let tmp = TempDir::new().expect("temp dir");
    let store = StateStore::open(tmp.path());
    seed_three_step_chain(&store);

    let raw = fs::read_to_string(store.journal_path()).expect("read journal");
    let lines: Vec<&str> = raw.lines().collect();
    assert_eq!(lines.len(), 3);

    // Swap lines 0 and 1.
    let reordered = format!("{}\n{}\n{}\n", lines[1], lines[0], lines[2]);
    fs::write(store.journal_path(), reordered).expect("write reordered journal");

    let err = verify(&store).expect_err("reordered journal lines must fail verify");
    assert!(matches!(err, PhaseError::IntegrityError { .. }));
}

#[test]
fn repair_restores_verification_and_is_journaled() {
    let tmp = TempDir::new().expect("temp dir");
    let store = StateStore::open(tmp.path());
    seed_three_step_chain(&store);

    // Tamper with state.json.
    let raw = fs::read_to_string(store.state_path()).expect("read state.json");
    fs::write(store.state_path(), raw.replace("\"BUILD\"", "\"CODE\""))
        .expect("write tampered state");

    assert!(verify(&store).is_err());

    let report = repair_store(&store, "owner").expect("repair_store should succeed");
    assert!(
        !report.mismatches.is_empty(),
        "repair should report detected mismatches"
    );
    assert_eq!(report.entries_rebuilt, 3);

    // Verification now passes.
    verify(&store).expect("repaired store should verify");

    // The repair itself is recorded as the final journal entry.
    let entries = store.read_journal().expect("read journal");
    assert_eq!(entries.len(), 4);
    let last = entries.last().expect("repair entry");
    assert_eq!(last.agent, "owner");
    assert_eq!(last.action, "repair");
    assert_eq!(last.hash.as_deref(), Some(report.new_head.as_str()));

    let state = store.read_unlocked().expect("read state");
    assert_eq!(
        state.journal_head.as_deref(),
        Some(report.new_head.as_str())
    );
}

#[test]
fn repair_needs_a_reason_without_a_terminal() {
    let tmp = TempDir::new().expect("temp dir");
    let store = StateStore::open(tmp.path());

    // Under cargo test stdin/stderr are not interactive terminals.
    let err = repair(&store, tmp.path(), None).expect_err("repair without a reason");
    assert!(matches!(err, PhaseError::InvalidArgs { .. }));
    assert_eq!(err.fixes(), ["phase repair --reason \"<why>\""]);

    let (_, permit) = repair(&store, tmp.path(), Some("broken chain")).expect("repair");
    assert_eq!(permit.actor, "orchestrator");
    let journal = store.read_journal().expect("read the journal");
    let entry = journal.last().expect("repair entry");
    assert_eq!(entry.agent, "orchestrator");
    assert_eq!(entry.details["reason"], "broken chain");
}

/// `phase finish` journals the cycle times as decimal numbers. Read back even
/// one bit different, they would change the entry's hash (T-268).
#[test]
fn decimal_numbers_still_verify_after_reading_back() {
    let tmp = TempDir::new().expect("temp dir");
    let store = StateStore::open(tmp.path());
    // Sums of milliseconds, as in the cycle times.
    let mut total = 0.0;
    let seconds: Vec<f64> = (1..2000_u32)
        .map(|step| {
            total += f64::from(step * 7919 % 100_003) / 1000.0;
            total
        })
        .collect();
    let entry = JournalEntry::new("tester", "finish", json!({ "seconds": seconds }));
    store
        .mutate_locked_with_journal(entry, |_| Ok(()))
        .expect("journal the numbers");
    let journal = store.read_journal().expect("read the journal");
    assert_eq!(journal[0].details, json!({ "seconds": seconds }));
    verify(&store).expect("the numbers verify");
}
