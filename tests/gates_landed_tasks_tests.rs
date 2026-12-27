//! Integration tests for deterministic transition gate validators in

#[path = "support/gates.rs"]
mod support;

use phase::gates::{is_in_scope, validate_advance};
use phase::state::{CycleState, DispatchRecord, LandRecord, PhaseKind};
use support::*;

/// Persists a CODE state with the given dispatch records and, when `land_at` is
/// given, one land record of T-016 at that time (GitHub #20, DEC-057).
fn code_state_with_land(
    git: &FakeGit,
    dispatches: Vec<DispatchRecord>,
    land_at: Option<&str>,
) -> CycleState {
    git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        dispatches,
        lands: land_at
            .map(|at| LandRecord {
                task_id: "T-016".to_string(),
                sha: "0123456789abcdef0123456789abcdef01234567".to_string(),
                at: at.to_string(),
                left_at: None,
            })
            .into_iter()
            .collect(),
        ..CycleState::default()
    })
}

#[test]
fn code_to_test_refuses_dispatched_task_with_missing_done_by() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        dispatches: vec![make_dispatch("T-016", "phase-T-016-antigravity")],
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_task(make_task("T-016", "done", None, None));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    assert!(
        err.to_string().contains("without a recorded agent"),
        "{err}"
    );
    assert_names_already_landed(&err);
}

#[test]
fn a_task_landed_by_its_worker_and_closed_again_by_phase_passes_the_code_gate() {
    let git = FakeGit::new();
    let state = code_state_with_land(
        &git,
        vec![make_dispatch("T-016", "phase-T-016-claude")],
        Some("2026-12-16T00:00:00Z"),
    );
    let todo = FakeTodo::default().with_task(make_task("T-016", "done", Some("phase"), None));

    let next =
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap();
    assert_eq!(next, PhaseKind::Test);
}

#[test]
fn a_task_landed_by_its_worker_and_closed_again_by_the_orchestrator_passes_the_code_gate() {
    let git = FakeGit::new();
    let state = code_state_with_land(
        &git,
        vec![make_dispatch("T-016", "phase-T-016-claude")],
        Some("2026-12-16T00:00:00Z"),
    );
    let todo =
        FakeTodo::default().with_task(make_task("T-016", "done", Some("orchestrator"), None));

    let next =
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap();
    assert_eq!(next, PhaseKind::Test);
}

#[test]
fn a_land_at_the_dispatch_instant_still_passes_the_code_gate() {
    let git = FakeGit::new();
    let state = code_state_with_land(
        &git,
        vec![make_dispatch("T-016", "phase-T-016-claude")],
        Some("2026-12-15T00:00:00Z"),
    );
    let todo = FakeTodo::default().with_task(make_task("T-016", "done", Some("phase"), None));

    let next =
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap();
    assert_eq!(next, PhaseKind::Test);
}

#[test]
fn a_task_finished_by_phase_without_a_land_is_still_refused() {
    let git = FakeGit::new();
    let state = code_state_with_land(
        &git,
        vec![make_dispatch("T-016", "phase-T-016-claude")],
        None,
    );
    let todo = FakeTodo::default().with_task(make_task("T-016", "done", Some("phase"), None));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let msg = err.to_string();
    assert!(
        msg.contains("T-016") && msg.contains("was finished by `phase`"),
        "{msg}"
    );
    assert_names_already_landed(&err);
}

#[test]
fn a_land_older_than_a_later_dispatch_again_is_still_refused() {
    let git = FakeGit::new();
    let mut again = make_dispatch("T-016", "phase-T-016-claude");
    again.at = "2026-12-17T00:00:00Z".to_string();
    let state = code_state_with_land(
        &git,
        vec![make_dispatch("T-016", "phase-T-016-claude"), again],
        Some("2026-12-16T00:00:00Z"),
    );
    let todo = FakeTodo::default().with_task(make_task("T-016", "done", Some("phase"), None));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let msg = err.to_string();
    assert!(
        msg.contains("T-016") && msg.contains("was finished by `phase`"),
        "{msg}"
    );
    assert_names_already_landed(&err);
}

#[test]
fn scope_only_milestone_covers_tasks_at_any_depth() {
    let state = CycleState {
        scope_only: vec!["M".to_string()],
        ..CycleState::default()
    };

    // T-101 sits under sub-milestone S, which sits under M.
    let mut nested = make_task("T-101", "open", None, Some("S"));
    nested.ancestors = vec!["S".to_string(), "M".to_string()];
    assert!(is_in_scope(&nested, &state));

    // The entry is matched case-insensitively.
    let lowercase = CycleState {
        scope_only: vec!["m".to_string()],
        ..CycleState::default()
    };
    assert!(is_in_scope(&nested, &lowercase));

    // T-102 sits under another milestone tree that does not include M.
    let mut elsewhere = make_task("T-102", "open", None, Some("S2"));
    elsewhere.ancestors = vec!["S2".to_string(), "M2".to_string()];
    assert!(!is_in_scope(&elsewhere, &state));
}

#[test]
fn scope_exclude_milestone_leaves_out_tasks_at_any_depth() {
    let state = CycleState {
        scope_exclude: vec!["M".to_string()],
        ..CycleState::default()
    };

    let mut nested = make_task("T-101", "open", None, Some("S"));
    nested.ancestors = vec!["S".to_string(), "M".to_string()];
    assert!(!is_in_scope(&nested, &state));

    let mut elsewhere = make_task("T-102", "open", None, Some("S2"));
    elsewhere.ancestors = vec!["S2".to_string(), "M2".to_string()];
    assert!(is_in_scope(&elsewhere, &state));
}

#[test]
fn code_to_test_skips_milestones_but_still_refuses_undispatched_tasks() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        scope_only: vec!["M18".to_string()],
        ..CycleState::default()
    });

    // Sub-milestone S1 and its parent M18 were closed during CODE. Neither
    // is dispatched, so neither may block CODE -> TEST.
    let mut milestone = make_task("M18", "done", None, None);
    milestone.is_milestone = true;
    let mut sub_milestone = make_task("S1", "done", None, Some("M18"));
    sub_milestone.is_milestone = true;
    sub_milestone.ancestors = vec!["M18".to_string()];
    let todo = FakeTodo::default()
        .with_finished_this_cycle(milestone)
        .with_finished_this_cycle(sub_milestone);
    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );

    // An in-scope milestone that is still claimed does not block either.
    let mut open_milestone = make_task("S2", "claimed", None, Some("M18"));
    open_milestone.is_milestone = true;
    open_milestone.ancestors = vec!["M18".to_string()];
    let todo = todo.with_task(open_milestone);
    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );

    // A done in-scope task without a dispatch record still refuses, and the
    // fix names the task, never a milestone.
    let mut task = make_task("T-200", "done", Some("manual-agent"), Some("S1"));
    task.ancestors = vec!["S1".to_string(), "M18".to_string()];
    let todo = todo.with_finished_this_cycle(task);
    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let msg = err.to_string();
    assert!(
        msg.contains("T-200") && msg.contains("without a phase dispatch record"),
        "{msg}"
    );
    assert!(
        err.fixes()
            .contains(&"phase adopt T-200 --reason \"<why no worker was needed>\"".to_string()),
        "{:?}",
        err.fixes()
    );
    assert!(!msg.contains("S1") && !msg.contains("M18"), "{msg}");
    assert!(
        !err.fixes()
            .iter()
            .any(|fix| fix.contains("S1") || fix.contains("M18")),
        "{:?}",
        err.fixes()
    );
}
