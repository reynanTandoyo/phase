//! Tests of the rule that a cycle runs its tests through `phase test-changed`

#[path = "support/test_rule.rs"]
mod support;

use phase::select::mark::LastAudit;
use phase::state::{JournalEntry, PhaseKind, StateStore};
use serde_json::json;
use support::*;

/// Appends `count` finished cycles to the journal starting on `start_day` of January 2026.
fn append_finished_cycles(store: &StateStore, start_day: u32, count: u32) {
    for index in 0..count {
        let day = start_day + index;
        let id = format!("c-{day:02}");
        let start = JournalEntry {
            at: format!("2026-01-{day:02}T10:00:00Z"),
            agent: "orchestrator".to_owned(),
            action: "start".to_owned(),
            details: json!({"phase": "CODE", "cycle_id": id}),
            prev_hash: None,
            state_hash: None,
            hash: None,
        };
        let end = JournalEntry {
            at: format!("2026-01-{day:02}T11:00:00Z"),
            agent: "orchestrator".to_owned(),
            action: "advance".to_owned(),
            details: json!({"from": "LIVE_TEST", "to": "DONE", "outcome": "clean"}),
            prev_hash: None,
            state_hash: None,
            hash: None,
        };
        store.append_journal(&start).unwrap();
        store.append_journal(&end).unwrap();
    }
}

#[test]
fn status_shows_last_audit_and_hints_after_ten_cycles_in_done_and_off() {
    let fx = Fixture::new(&[JS], &toml("phase test-changed", ""));
    fx.accept(&toml("phase test-changed", ""));
    fx.set_state(|state| state.phase = PhaseKind::Done);

    // Neither audit nor hint at 0 cycles.
    let initial = status_report(&fx, false);
    assert!(!initial.human.contains("Last audit:"), "{}", initial.human);
    assert!(!initial.human.contains("hint:"), "{}", initial.human);
    assert!(initial.data.get("last_audit").is_none(), "{}", initial.data);
    assert!(initial.data.get("audit_hint").is_none(), "{}", initial.data);

    // 9 finished cycles without an audit: still no hint.
    append_finished_cycles(&fx.store, 1, 9);
    for (phase, full) in [
        (PhaseKind::Done, false),
        (PhaseKind::Done, true),
        (PhaseKind::Off, false),
    ] {
        fx.set_state(|state| state.phase = phase);
        let report = status_report(&fx, full);
        assert!(
            report.data.get("audit_hint").is_none(),
            "9 cycles must not hint ({phase}, full={full}): {}",
            report.human
        );
        assert!(!report.human.contains("--audit"), "{}", report.human);
    }

    // 10 finished cycles without an audit: hint in DONE and OFF (short and full), none in active cycle.
    append_finished_cycles(&fx.store, 10, 1);
    for (phase, full) in [
        (PhaseKind::Done, false),
        (PhaseKind::Done, true),
        (PhaseKind::Off, false),
        (PhaseKind::Off, true),
    ] {
        fx.set_state(|state| state.phase = phase);
        let report = status_report(&fx, full);
        assert_contains(
            &report.human,
            &[
                "hint: 10 cycles finished without an audit; run `phase test-changed --audit` in DONE",
            ],
        );
        assert!(
            report.data["audit_hint"]
                .as_str()
                .is_some_and(|text| text.contains("phase test-changed --audit")),
            "{}",
            report.data
        );
    }
    for active in [
        PhaseKind::Code,
        PhaseKind::Test,
        PhaseKind::Build,
        PhaseKind::LiveTest,
    ] {
        fx.set_state(|state| state.phase = active);
        let report = status_report(&fx, false);
        assert!(
            report.data.get("audit_hint").is_none(),
            "active cycle {active} must not hint: {}",
            report.human
        );
        assert!(!report.human.contains("--audit"), "{}", report.human);
    }

    // Record an audit after cycle 10 -> 0 cycles since, last audit shown, hint gone.
    let audit = LastAudit {
        at: "2026-01-10T12:00:00Z".to_owned(),
        commit: "1234567890abcdef".to_owned(),
        units: 161,
        missed: vec!["python:api:tests/test_b.py".to_owned()],
    };
    audit.save(fx.store.phase_dir()).unwrap();

    fx.set_state(|state| state.phase = PhaseKind::Done);
    let right_after = status_report(&fx, false);
    assert_contains(
        &right_after.human,
        &[
            "Last audit: 2026-01-10 12:00 UTC at 12345678 (161 units, 1 missed: python:api:tests/test_b.py; 0 cycles since)",
        ],
    );
    assert_eq!(right_after.data["last_audit"]["units"], 161);
    assert_eq!(right_after.data["last_audit"]["cycles_since"], 0);
    assert_eq!(
        right_after.data["last_audit"]["missed"],
        json!(["python:api:tests/test_b.py"])
    );
    assert!(right_after.data.get("audit_hint").is_none());

    // 9 cycles after the audit: Last audit shows 9 cycles since, still no hint.
    append_finished_cycles(&fx.store, 11, 9);
    let nine_after = status_report(&fx, false);
    assert_contains(&nine_after.human, &["9 cycles since"]);
    assert_eq!(nine_after.data["last_audit"]["cycles_since"], 9);
    assert!(nine_after.data.get("audit_hint").is_none());

    // 10th cycle after the audit: hint returns in DONE and OFF, stays hidden in CODE.
    append_finished_cycles(&fx.store, 20, 1);
    let clean_audit = LastAudit {
        missed: Vec::new(),
        ..audit
    };
    clean_audit.save(fx.store.phase_dir()).unwrap();

    for (phase, full) in [
        (PhaseKind::Done, false),
        (PhaseKind::Done, true),
        (PhaseKind::Off, false),
    ] {
        fx.set_state(|state| state.phase = phase);
        let report = status_report(&fx, full);
        assert_contains(
            &report.human,
            &[
                "Last audit: 2026-01-10 12:00 UTC at 12345678 (161 units, 0 missed; 10 cycles since)",
                "hint: 10 cycles finished since the last audit; run `phase test-changed --audit` in DONE",
            ],
        );
        assert_eq!(report.data["last_audit"]["cycles_since"], 10);
        assert!(report.data["audit_hint"].is_string());
    }

    fx.set_state(|state| state.phase = PhaseKind::Code);
    let active_after = status_report(&fx, false);
    assert_contains(&active_after.human, &["Last audit: 2026-01-10 12:00 UTC"]);
    assert!(active_after.data.get("audit_hint").is_none());
    assert!(
        !active_after.human.contains("hint:"),
        "{}",
        active_after.human
    );
}

#[test]
fn status_shows_no_audit_hint_when_project_does_not_use_selection() {
    let off_toml = toml("cargo test", "[test_select]\nenforce = false\n");
    let fx = Fixture::new(&[NO_TESTS], &off_toml);
    fx.accept(&off_toml);
    append_finished_cycles(&fx.store, 1, 12);

    for phase in [PhaseKind::Done, PhaseKind::Off] {
        fx.set_state(|state| state.phase = phase);
        let report = status_report(&fx, false);
        assert!(
            report.data.get("audit_hint").is_none(),
            "{phase}: {}",
            report.human
        );
        assert!(!report.human.contains("--audit"), "{}", report.human);
    }
}
