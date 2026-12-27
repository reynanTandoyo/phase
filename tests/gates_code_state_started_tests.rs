//! Integration tests for deterministic transition gate validators in

#[path = "support/gates.rs"]
mod support;

use phase::gates::validate_advance;
use phase::state::{Adoption, CycleState, PhaseKind};
use support::*;

// ---------------------------------------------------------------------------
// Tasks created after phase start (T-256)
// ---------------------------------------------------------------------------

/// A CODE state started when T-256 was the highest task, scoped to milestone `M34`.
fn created_after_start_state(git: &FakeGit, scope_only: &[&str], adopted: &[&str]) -> CycleState {
    git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        scope_only: scope_only.iter().map(|s| (*s).to_string()).collect(),
        start_max_task_id: Some(256),
        adopted: adopted
            .iter()
            .map(|id| Adoption {
                task_id: (*id).to_string(),
                title: format!("Task {id}"),
                phase: PhaseKind::Code,
                reason: "done by hand".to_string(),
                at: "2026-12-18T00:00:00Z".to_string(),
            })
            .collect(),
        ..CycleState::default()
    })
}

#[test]
fn a_task_created_after_start_and_closed_by_hand_is_refused() {
    let git = FakeGit::new();
    let state = created_after_start_state(&git, &["M34"], &[]);
    // T-258 is a gap in the numbers: todo reports it missing and it is ignored.
    let todo = FakeTodo::default()
        .with_task(make_task(
            "T-257",
            "done",
            Some("orchestrator"),
            Some("M34"),
        ))
        .with_max_id(258);

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let msg = err.to_string();
    assert!(
        msg.contains("T-257") && msg.contains("finished without a phase dispatch record"),
        "{msg}"
    );
    assert!(!msg.contains("T-258"), "{msg}");
    assert!(
        err.fixes()
            .contains(&"phase adopt T-257 --reason \"<why no worker was needed>\"".to_string()),
        "{:?}",
        err.fixes()
    );
}

#[test]
fn an_adopted_task_created_after_start_passes() {
    let git = FakeGit::new();
    let state = created_after_start_state(&git, &["M34"], &["T-257"]);
    let todo = FakeTodo::default()
        .with_task(make_task(
            "T-257",
            "done",
            Some("orchestrator"),
            Some("M34"),
        ))
        .with_max_id(257);

    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );
}

#[test]
fn a_milestone_created_after_start_passes() {
    let git = FakeGit::new();
    let state = created_after_start_state(&git, &["M34"], &[]);
    let mut milestone = make_task("T-257", "done", None, Some("M34"));
    milestone.is_milestone = true;
    let todo = FakeTodo::default().with_task(milestone).with_max_id(257);

    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );
}

#[test]
fn a_task_created_after_start_outside_scope_only_passes() {
    let git = FakeGit::new();
    let state = created_after_start_state(&git, &["M34"], &[]);
    let todo = FakeTodo::default()
        .with_task(make_task(
            "T-257",
            "done",
            Some("orchestrator"),
            Some("M99"),
        ))
        .with_max_id(257);

    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );
}

#[test]
fn without_start_max_task_id_created_tasks_are_not_looked_up() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        scope_only: vec!["M34".to_string()],
        start_max_task_id: None,
        ..CycleState::default()
    });
    let todo = FakeTodo::default()
        .with_task(make_task(
            "T-257",
            "done",
            Some("orchestrator"),
            Some("M34"),
        ))
        .with_max_id(257);

    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );
}

#[test]
fn a_max_task_id_error_skips_the_created_task_lookup_and_keeps_other_blockers() {
    let git = FakeGit::new();
    let state = created_after_start_state(&git, &["M34", "T-017"], &[]);
    let mut todo = FakeTodo::default()
        .with_task(make_task(
            "T-257",
            "done",
            Some("orchestrator"),
            Some("M34"),
        ))
        .with_task(make_task("T-017", "done", Some("rogue-agent"), None))
        .with_max_id(257);
    todo.max_id_fails = true;

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let msg = err.to_string();
    assert!(
        msg.contains("T-017") && msg.contains("without a phase dispatch record"),
        "{msg}"
    );
    assert!(!msg.contains("T-257"), "{msg}");
}

#[test]
fn only_the_highest_500_created_task_ids_are_looked_up() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        start_max_task_id: Some(0),
        ..CycleState::default()
    });
    // 600 tasks were created: T-101 is the lowest ID looked up, T-100 is not.
    let todo = FakeTodo::default()
        .with_task(make_task("T-100", "done", Some("orchestrator"), None))
        .with_task(make_task("T-101", "done", Some("orchestrator"), None))
        .with_max_id(600);

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let msg = err.to_string();
    assert!(msg.contains("T-101"), "{msg}");
    assert!(!msg.contains("T-100"), "{msg}");
}
