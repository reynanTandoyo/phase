//! Integration tests for deterministic transition gate validators in

#[path = "support/gates.rs"]
mod support;

use phase::gates::{check_advance, validate_advance};
use phase::state::{CycleState, PhaseKind, StampOutcome};
use support::*;

// ---------------------------------------------------------------------------
// LIVE_TEST -> DONE: every task filed during LIVE_TEST has a finding (DEC-027)
// ---------------------------------------------------------------------------

/// A LIVE_TEST state with a fresh failed live-check and baseline T-040.
fn live_test_state_with_baseline(git: &FakeGit) -> CycleState {
    git.persist_state(&CycleState {
        phase: PhaseKind::LiveTest,
        live_stamp: Some(make_stamp(
            "abababababababababababababababababababab",
            StampOutcome::Fail,
        )),
        live_start_max_task_id: Some(40),
        ..CycleState::default()
    })
}

#[test]
fn live_test_to_done_refuses_task_filed_during_live_test_without_finding() {
    let git = FakeGit::new();
    let state = live_test_state_with_baseline(&git);
    let todo = FakeTodo::default()
        .with_task(make_task("T-041", "open", None, None))
        .with_max_id(41);
    let dossier = FakeDossier::default();

    let blockers = check_advance(&state, &base_config(), &git, &todo, &dossier).unwrap();
    assert_eq!(blockers.len(), 1, "{blockers:?}");
    assert_eq!(
        blockers[0].reason,
        "task T-041 (Task T-041) was filed during LIVE_TEST but has no dossier finding (DEC-027)"
    );
    assert_eq!(
        blockers[0].fix,
        "dossier found \"<what was seen>\" --task T-041 --topic <topic> --evidence \"<how it was seen>\""
    );
    assert_eq!(dossier.queried(), vec!["T-041".to_string()]);

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &dossier).unwrap_err(),
    );
    assert!(err.to_string().contains("DEC-027"), "{err}");
    assert!(
        err.fixes().contains(
            &"dossier found \"<what was seen>\" --task T-041 --topic <topic> --evidence \"<how it was seen>\""
                .to_string()
        ),
        "{:?}",
        err.fixes()
    );
}

#[test]
fn live_test_to_done_passes_when_every_filed_task_has_a_linked_finding() {
    let git = FakeGit::new();
    let state = live_test_state_with_baseline(&git);
    let todo = FakeTodo::default()
        .with_task(make_task("T-041", "open", None, None))
        .with_task(make_task("T-042", "blocked", None, None))
        .with_max_id(42);
    let dossier = FakeDossier::default()
        .with_finding("T-041", "FND-011")
        .with_finding("T-042", "FND-012");

    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &dossier).unwrap(),
        PhaseKind::Done
    );
    assert_eq!(
        dossier.queried(),
        vec!["T-041".to_string(), "T-042".to_string()]
    );

    // One of two filed tasks without a finding still blocks, naming only it.
    let partial = FakeDossier::default().with_finding("T-041", "FND-011");
    let blockers = check_advance(&state, &base_config(), &git, &todo, &partial).unwrap();
    assert_eq!(blockers.len(), 1, "{blockers:?}");
    assert!(
        blockers[0].reason.starts_with("task T-042 "),
        "{blockers:?}"
    );
}

#[test]
fn live_test_to_done_does_not_check_tasks_at_or_below_the_baseline() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::LiveTest,
        live_stamp: Some(make_stamp(
            "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd",
            StampOutcome::Pass,
        )),
        live_start_max_task_id: Some(40),
        ..CycleState::default()
    });
    let todo = FakeTodo::default()
        .with_task(make_task("T-039", "open", None, None))
        .with_task(make_task("T-040", "claimed", None, None))
        .with_max_id(40);
    // A failing dossier proves it is never queried.
    let dossier = FakeDossier::failing();

    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &dossier).unwrap(),
        PhaseKind::Done
    );
    assert!(dossier.queried().is_empty(), "{:?}", dossier.queried());

    // Without a recorded baseline nothing counts as filed during LIVE_TEST.
    let no_baseline = git.persist_state(&CycleState {
        live_start_max_task_id: None,
        ..state.clone()
    });
    let todo = todo.with_task(make_task("T-041", "open", None, None));
    assert_eq!(
        validate_advance(&no_baseline, &base_config(), &git, &todo, &dossier).unwrap(),
        PhaseKind::Done
    );
    assert!(dossier.queried().is_empty(), "{:?}", dossier.queried());
}

#[test]
fn live_test_to_done_fails_closed_when_the_dossier_query_fails() {
    let git = FakeGit::new();
    let state = live_test_state_with_baseline(&git);
    let todo = FakeTodo::default()
        .with_task(make_task("T-041", "open", None, None))
        .with_max_id(41);
    let dossier = FakeDossier::failing();

    let err = validate_advance(&state, &base_config(), &git, &todo, &dossier).unwrap_err();
    assert_eq!(err.code(), "command_failed", "{err:?}");
    assert!(err.to_string().contains("NO_DOSSIER"), "{err}");
    assert_eq!(dossier.queried(), vec!["T-041".to_string()]);
    assert!(check_advance(&state, &base_config(), &git, &todo, &dossier).is_err());
    assert_eq!(
        dossier.queried(),
        vec!["T-041".to_string(), "T-041".to_string()]
    );
}

// ---------------------------------------------------------------------------
// Multi-blocker aggregation
// ---------------------------------------------------------------------------

#[test]
fn validate_advance_collects_every_unmet_condition_and_fix_together() {
    let mut git = FakeGit::new();
    git.remove_claude_hook();
    git.branch = Some("wip".to_string());
    git.dirty = vec!["src/gates.rs".to_string()];

    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_task(make_task("T-050", "open", None, None));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let msg = err.to_string();
    assert!(msg.contains("Claude Code"), "{msg}");
    assert!(msg.contains("wip"), "{msg}");
    assert!(msg.contains("src/gates.rs"), "{msg}");
    assert!(msg.contains("T-050"), "{msg}");
    assert!(err.fixes().contains(&"phase hooks install".to_string()));
    assert!(err.fixes().contains(&"git checkout main".to_string()));
    assert!(err.fixes().contains(&"git status".to_string()));
    assert!(err.fixes().contains(&"phase dispatch T-050".to_string()));
}
