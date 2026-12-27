//! Integration tests for deterministic transition gate validators in

#[path = "support/gates.rs"]
mod support;

use phase::error::EXIT_REFUSED;
use phase::gates::{GitInspector, next_phase, validate_advance};
use phase::state::{CycleState, PhaseKind, StampOutcome, StateStore};
use std::fs;
use support::*;

// ---------------------------------------------------------------------------
// Passing gates for all four phase boundaries
// ---------------------------------------------------------------------------

#[test]
fn next_phase_maps_all_six_variants() {
    assert_eq!(next_phase(PhaseKind::Off), None);
    assert_eq!(next_phase(PhaseKind::Code), Some(PhaseKind::Test));
    assert_eq!(next_phase(PhaseKind::Test), Some(PhaseKind::Build));
    assert_eq!(next_phase(PhaseKind::Build), Some(PhaseKind::LiveTest));
    assert_eq!(next_phase(PhaseKind::LiveTest), Some(PhaseKind::Done));
    assert_eq!(next_phase(PhaseKind::Done), None);
}

#[test]
fn code_to_test_passes_when_all_conditions_met() {
    let mut git = FakeGit::new();
    // Dirty files inside clean_ignore do not block CODE -> TEST.
    git.dirty = vec!["TODO.md".to_string(), "DOSSIER/notes.md".to_string()];

    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        dispatches: vec![make_dispatch("T-016", "phase-T-016-antigravity")],
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_task(make_task(
        "T-016",
        "done",
        Some("phase-T-016-antigravity"),
        None,
    ));

    let next =
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap();
    assert_eq!(next, PhaseKind::Test);
}

#[test]
fn test_to_build_passes_with_fresh_passing_stamp() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Test,
        test_stamp: Some(make_stamp(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            StampOutcome::Pass,
        )),
        ..CycleState::default()
    });

    let next = validate_advance(
        &state,
        &base_config(),
        &git,
        &FakeTodo::default(),
        &FakeDossier::default(),
    )
    .unwrap();
    assert_eq!(next, PhaseKind::Build);
}

#[test]
fn build_to_live_test_passes_with_fresh_passing_stamp() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Build,
        build_stamp: Some(make_stamp(
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            StampOutcome::Pass,
        )),
        ..CycleState::default()
    });

    let next = validate_advance(
        &state,
        &base_config(),
        &git,
        &FakeTodo::default(),
        &FakeDossier::default(),
    )
    .unwrap();
    assert_eq!(next, PhaseKind::LiveTest);
}

#[test]
fn live_test_to_done_passes_with_fresh_passing_stamp() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::LiveTest,
        live_stamp: Some(make_stamp(
            "cccccccccccccccccccccccccccccccccccccccc",
            StampOutcome::Pass,
        )),
        live_start_max_task_id: Some(40),
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_max_id(40);

    let next =
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap();
    assert_eq!(next, PhaseKind::Done);
}

#[test]
fn live_test_to_done_passes_with_failed_live_run_when_new_task_filed() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::LiveTest,
        live_stamp: Some(make_stamp(
            "cccccccccccccccccccccccccccccccccccccccc",
            StampOutcome::Fail,
        )),
        live_start_max_task_id: Some(40),
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_max_id(41);

    let next =
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap();
    assert_eq!(next, PhaseKind::Done);
}

#[test]
fn off_and_done_refuse_advance() {
    let git = FakeGit::new();
    let off = git.persist_state(&CycleState {
        phase: PhaseKind::Off,
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &off,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.fixes().contains(&"phase start".to_string()));

    let done = git.persist_state(&CycleState {
        phase: PhaseKind::Done,
        ..CycleState::default()
    });
    let err = assert_gate_refused(
        validate_advance(
            &done,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.fixes().contains(&"phase start".to_string()));
}

// ---------------------------------------------------------------------------
// Universal prerequisites: integrity & hooks (DEC-017)
// ---------------------------------------------------------------------------

#[test]
fn tampered_state_refuses_every_gate_with_phase_repair_fix() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Test,
        test_stamp: Some(make_stamp(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            StampOutcome::Pass,
        )),
        ..CycleState::default()
    });

    // Tamper with state.json directly without updating the journal hash chain.
    let store = StateStore::open(git.common_dir());
    let mut tampered = state.clone();
    tampered.cycle_id = Some("forged-cycle".to_string());
    fs::write(
        store.state_path(),
        serde_json::to_string_pretty(&tampered).unwrap(),
    )
    .unwrap();

    let err = validate_advance(
        &tampered,
        &base_config(),
        &git,
        &FakeTodo::default(),
        &FakeDossier::default(),
    )
    .unwrap_err();
    assert_eq!(
        err.code(),
        "integrity_error",
        "expected integrity_error, got {err:?}"
    );
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.to_string().contains("hash mismatch"), "{err}");
    assert!(
        err.fixes()
            .contains(&"phase repair --reason \"<why>\"".to_string())
    );
}

#[test]
fn tampered_journal_refuses_with_integrity_error_and_phase_repair_fix() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Test,
        test_stamp: Some(make_stamp(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            StampOutcome::Pass,
        )),
        ..CycleState::default()
    });

    // Tamper with journal.jsonl (valid JSON, broken hash chain).
    let store = StateStore::open(git.common_dir());
    let original = fs::read_to_string(store.journal_path()).unwrap();
    let tampered = original.replace("\"test\"", "\"forged\"");
    assert_ne!(tampered, original);
    fs::write(store.journal_path(), tampered).unwrap();

    let err = validate_advance(
        &state,
        &base_config(),
        &git,
        &FakeTodo::default(),
        &FakeDossier::default(),
    )
    .unwrap_err();
    assert_eq!(
        err.code(),
        "integrity_error",
        "expected integrity_error, got {err:?}"
    );
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.to_string().contains("hash mismatch"), "{err}");
    assert!(
        err.fixes()
            .contains(&"phase repair --reason \"<why>\"".to_string())
    );
}

#[test]
fn missing_claude_hook_refuses_with_hooks_install_fix() {
    let git = FakeGit::new();
    git.remove_claude_hook();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Test,
        test_stamp: Some(make_stamp(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            StampOutcome::Pass,
        )),
        ..CycleState::default()
    });

    let err = assert_gate_refused(
        validate_advance(
            &state,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("Claude Code"), "{err}");
    assert!(err.fixes().contains(&"phase hooks install".to_string()));
}
