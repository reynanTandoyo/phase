//! Integration tests for the lifecycle commands (`start`, `advance`, `back`,

#[path = "support/lifecycle.rs"]
mod support;

use phase::accepted;
use phase::config::{AgentSpec, CompiledConfig, PhaseConfig, Runner};
use phase::error::{EXIT_REFUSED, EXIT_USAGE};
use phase::gates::check_advance;
use phase::integrity;
use phase::state::{CycleOutcome, CycleState, PhaseKind, RunRecord, StampOutcome};
use serde_json::json;
use std::fs;
use support::*;

/// A configuration whose levels allow only Claude workers, so the gates do not
/// ask for the Antigravity hook the built-in list needs (DEC-067).
fn claude_only() -> PhaseConfig {
    let mut raw = PhaseConfig::default();
    for level in ["1", "2", "3"] {
        raw.agents.levels.insert(
            level.to_owned(),
            vec![AgentSpec {
                runner: Runner::Claude,
                model: "claude-test".to_owned(),
                effort: None,
            }],
        );
    }
    raw
}

fn base_config() -> CompiledConfig {
    CompiledConfig::compile(PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        ..claude_only()
    })
    .unwrap()
}

// ---------------------------------------------------------------------------
// start: scope freezing, open_at_start, accepted config
// ---------------------------------------------------------------------------

#[test]
fn start_freezes_scope_and_records_open_at_start() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", 2),
        task("T-002", "claimed", 3),
        task("T-003", "blocked", 1),
        task("T-004", "done", 2),
        task("T-005", "open", 2),
    ]);

    let report = start(&fx, &todo, &[], &["T-005"]).unwrap();

    let state = fx.state();
    assert_eq!(state.phase, PhaseKind::Code);
    assert!(state.cycle_id.is_some());
    assert!(state.started_at.is_some());
    assert!(state.scope_only.is_empty());
    assert_eq!(state.scope_exclude, ids(&["T-005"]));
    assert_eq!(state.open_at_start, ids(&["T-001", "T-002", "T-003"]));

    assert_eq!(report.command, "start");
    assert_eq!(report.data["phase"], "CODE");
    assert_eq!(report.data["scope"]["exclude"], json!(["T-005"]));
    assert_eq!(
        report.data["open_at_start"],
        json!(["T-001", "T-002", "T-003"])
    );

    let journal = fx.journal();
    let last = journal.last().unwrap();
    assert_eq!(last.action, "start");
    assert_eq!(last.agent, "orchestrator");
    assert_eq!(
        last.details["open_at_start"],
        json!(["T-001", "T-002", "T-003"])
    );
    assert!(last.hash.is_some());
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn start_with_only_records_only_matching_open_tasks() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", 2),
        task("T-002", "claimed", 3),
        task("T-003", "done", 1),
    ]);

    start(&fx, &todo, &["t-002", "T-003", "T-002"], &[]).unwrap();

    let state = fx.state();
    assert_eq!(state.scope_only, ids(&["t-002", "T-003"]));
    assert_eq!(state.open_at_start, ids(&["T-002"]));
}

#[test]
fn start_refuses_an_only_id_todo_does_not_know() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);

    let err = start(&fx, &todo, &["T-999"], &[]).unwrap_err();
    assert_refused(&err, "invalid_args");
    assert_eq!(err.exit_code(), EXIT_USAGE);
    assert!(err.to_string().contains("T-999"), "{err}");
    assert_eq!(fx.state().phase, PhaseKind::Off);
    assert!(fx.journal().is_empty());
}

#[test]
fn start_refuses_an_id_in_both_only_and_exclude() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);

    let err = start(&fx, &todo, &["T-001"], &["t-001"]).unwrap_err();
    assert_refused(&err, "invalid_args");
    assert_eq!(fx.state().phase, PhaseKind::Off);
}

#[test]
fn scope_stays_frozen_while_the_cycle_is_active() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2), task("T-002", "open", 2)]);
    start(&fx, &todo, &["T-001"], &[]).unwrap();
    let before = fx.state();
    let journal_len = fx.journal().len();

    for phase in [
        PhaseKind::Code,
        PhaseKind::Test,
        PhaseKind::Build,
        PhaseKind::LiveTest,
    ] {
        fx.edit_state(|state| state.phase = phase);
        let err = start(&fx, &todo, &["T-002"], &[]).unwrap_err();
        assert_refused(&err, "gate_refused");
        assert_eq!(err.exit_code(), EXIT_REFUSED);
        assert!(err.to_string().contains("already active"), "{err}");
        assert_eq!(fx.state().scope_only, before.scope_only);
    }
    // Only the test's own edits were journaled; the refused starts wrote nothing.
    assert_eq!(fx.journal().len(), journal_len + 4);
}

#[test]
fn start_after_done_begins_a_fresh_cycle() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &["T-001"], &[]).unwrap();
    fx.edit_state(|state| {
        state.phase = PhaseKind::Done;
        state.outcome = Some(CycleOutcome::Clean);
        state.test_stamp = Some(stamp(&"a".repeat(40), StampOutcome::Pass));
    });

    start(&fx, &todo, &[], &[]).unwrap();

    let state = fx.state();
    assert_eq!(state.phase, PhaseKind::Code);
    assert!(state.scope_only.is_empty());
    assert!(state.test_stamp.is_none());
    assert!(state.outcome.is_none());
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn start_accepts_phase_toml_the_first_time() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();

    let report = start(&fx, &todo, &[], &[]).unwrap();

    assert_eq!(report.data["config"]["first_accept"], true);
    let accepted_copy = fs::read_to_string(accepted::accepted_path(&fx.repo())).unwrap();
    assert_eq!(accepted_copy, PHASE_TOML);
}

#[test]
fn start_refuses_a_loosening_config_change_until_the_owner_accepts_it() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    fx.edit_state(|state| state.phase = PhaseKind::Done);
    fx.write("phase.toml", "live_check_cmd = \"echo weaker\"\n");
    fx.commit("loosen live check");

    let err = start(&fx, &todo, &[], &[]).unwrap_err();
    assert_refused(&err, "gate_refused");
    assert!(
        err.fixes()
            .iter()
            .any(|fix| fix == "phase config accept --reason \"<why>\"")
    );
    assert_eq!(fx.state().phase, PhaseKind::Done);
}

// ---------------------------------------------------------------------------
// advance: gates, open_at_start dispatch check, LIVE_TEST and DONE records
// ---------------------------------------------------------------------------

#[test]
fn start_records_the_head_as_start_sha_and_starts_with_no_runs() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    let head = fx.head();

    start(&fx, &todo, &[], &[]).unwrap();

    let state = fx.state();
    assert_eq!(state.start_sha.as_deref(), Some(head.as_str()));
    assert!(state.runs.is_empty());
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn a_fresh_cycle_records_its_own_start_sha_and_drops_the_old_runs() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &["T-001"], &[]).unwrap();
    let first_head = fx.head();
    fx.edit_state(|state| {
        state.phase = PhaseKind::Done;
        state.outcome = Some(CycleOutcome::Clean);
        state.runs.record_test(RunRecord {
            sha: first_head.clone(),
            at: "2026-12-16T09:00:00Z".to_string(),
            duration_ms: 1_500,
            exit_code: 0,
            outcome: StampOutcome::Pass,
            steps: Vec::new(),
            selection: None,
        });
    });
    fx.write("src/lib.rs", "pub fn a() -> u8 {\n    1\n}\n");
    let second_head = fx.commit("second change");

    start(&fx, &todo, &[], &[]).unwrap();

    let state = fx.state();
    assert_ne!(first_head, second_head);
    assert_eq!(state.start_sha.as_deref(), Some(second_head.as_str()));
    assert!(state.runs.is_empty());
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn advance_from_code_to_test_when_every_task_was_dispatched() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    fx.edit_state(|state| {
        state
            .dispatches
            .push(dispatch("T-001", "phase-T-001-claude"))
    });
    todo.finish("T-001", "phase-T-001-claude");

    let report = advance(&fx, &todo).unwrap();

    assert_eq!(report.data["from"], "CODE");
    assert_eq!(report.data["to"], "TEST");
    assert_eq!(fx.state().phase, PhaseKind::Test);
    let last = fx.journal().last().cloned().unwrap();
    assert_eq!(last.action, "advance");
    assert_eq!(last.details["to"], "TEST");
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn dispatch_gate_refuses_an_undispatched_task_finished_in_an_all_tasks_scope() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    assert!(fx.state().scope_only.is_empty());
    assert_eq!(fx.state().open_at_start, ids(&["T-001"]));

    // Finished outside `phase dispatch`; the fake reports no per-cycle
    // completions, so only open_at_start lets the gate see it.
    todo.finish("T-001", "rogue-agent");

    let err = advance(&fx, &todo).unwrap_err();
    assert_refused(&err, "gate_refused");
    let message = err.to_string();
    assert!(message.contains("T-001"), "{message}");
    assert!(
        message.contains("without a phase dispatch record"),
        "{message}"
    );
    assert!(
        err.fixes()
            .iter()
            .any(|fix| fix == "phase adopt T-001 --reason \"<why no worker was needed>\"")
    );
    assert_eq!(fx.state().phase, PhaseKind::Code);
}

#[test]
fn gates_look_up_open_at_start_tasks() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let mut finished = task("T-007", "done", 2);
    finished.done_by = Some("rogue-agent".to_string());
    let todo = FakeTodo::with(&[finished]);

    let without = CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    };
    let blockers = check_advance(
        &without,
        &base_config(),
        &repo,
        &todo,
        &FakeDossier::default(),
    )
    .unwrap();
    assert!(
        !blockers.iter().any(|b| b.reason.contains("T-007")),
        "{blockers:?}"
    );

    let with = CycleState {
        phase: PhaseKind::Code,
        open_at_start: ids(&["T-007"]),
        ..CycleState::default()
    };
    let blockers =
        check_advance(&with, &base_config(), &repo, &todo, &FakeDossier::default()).unwrap();
    let blocker = blockers
        .iter()
        .find(|b| b.reason.contains("T-007"))
        .unwrap_or_else(|| panic!("no T-007 blocker in {blockers:?}"));
    assert!(blocker.reason.contains("without a phase dispatch record"));
    assert_eq!(
        blocker.fix,
        "phase adopt T-007 --reason \"<why no worker was needed>\""
    );
}

#[test]
fn advance_is_refused_without_an_active_cycle() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();

    let err = advance(&fx, &todo).unwrap_err();
    assert_refused(&err, "gate_refused");
    assert_eq!(err.fixes(), ["phase start".to_string()]);

    start(&fx, &todo, &[], &[]).unwrap();
    fx.edit_state(|state| state.phase = PhaseKind::Done);
    let err = advance(&fx, &todo).unwrap_err();
    assert_refused(&err, "gate_refused");
    assert_eq!(err.fixes(), ["phase start".to_string()]);
}

#[test]
fn advance_refuses_without_a_test_stamp() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    fx.edit_state(|state| state.phase = PhaseKind::Test);
    let journal_len = fx.journal().len();

    let err = advance(&fx, &todo).unwrap_err();
    assert_refused(&err, "gate_refused");
    assert!(err.fixes().iter().any(|fix| fix == "phase run test"));
    assert_eq!(fx.state().phase, PhaseKind::Test);
    assert_eq!(fx.journal().len(), journal_len);
}

#[test]
fn entering_live_test_records_the_highest_task_id() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    todo.max_id.set(12);
    start(&fx, &todo, &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| {
        state.phase = PhaseKind::Build;
        state.test_stamp = Some(stamp(&head, StampOutcome::Pass));
        state.build_stamp = Some(stamp(&head, StampOutcome::Pass));
    });

    let report = advance(&fx, &todo).unwrap();

    assert_eq!(report.data["to"], "LIVE_TEST");
    assert_eq!(report.data["live_start_max_task_id"], 12);
    assert_eq!(report.data["waited_ms"], 0);
    assert_eq!(fx.journal().last().unwrap().details["waited_ms"], 0);
    let state = fx.state();
    assert_eq!(state.phase, PhaseKind::LiveTest);
    assert_eq!(state.live_start_max_task_id, Some(12));
}
