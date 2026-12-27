//! Integration tests for the lifecycle commands (`start`, `advance`, `back`,

#[path = "support/lifecycle.rs"]
mod support;

use phase::cli::{AdvanceArgs, BackArgs, LogArgs};
use phase::cmd::lifecycle::{Lifecycle, run_in_with_dossier};
use phase::cmd::{Report, status};
use phase::error::PhaseError;
use phase::integrity;
use phase::state::{CycleOutcome, PhaseKind, StampOutcome};
use serde_json::json;
use support::*;

fn advance_with(
    fx: &Fixture,
    todo: &FakeTodo,
    dossier: &FakeDossier,
) -> Result<Report, PhaseError> {
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        todo,
        dossier,
    )
}

fn back(fx: &Fixture, reason: Option<&str>) -> Result<Report, PhaseError> {
    let args = BackArgs {
        reason: reason.map(str::to_string),
    };
    run_in(&Lifecycle::Back(&args), &fx.repo(), &FakeTodo::default())
}

fn log(fx: &Fixture, limit: usize) -> Result<Report, PhaseError> {
    run_in(
        &Lifecycle::Log(&LogArgs {
            limit,
            cycles: false,
        }),
        &fx.repo(),
        &FakeTodo::default(),
    )
}

#[test]
fn entering_done_after_a_passing_live_run_records_clean() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| {
        state.phase = PhaseKind::LiveTest;
        state.live_start_max_task_id = Some(3);
        state.live_stamp = Some(stamp(&head, StampOutcome::Pass));
    });

    let report = advance(&fx, &todo).unwrap();

    assert_eq!(report.data["to"], "DONE");
    assert_eq!(report.data["outcome"], "clean");
    assert_eq!(fx.state().outcome, Some(CycleOutcome::Clean));
}

#[test]
fn entering_done_after_a_failed_live_run_with_a_new_task_records_bugs_filed() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| {
        state.phase = PhaseKind::LiveTest;
        state.live_start_max_task_id = Some(3);
        state.live_stamp = Some(stamp(&head, StampOutcome::Fail));
    });

    // No bug filed yet: refused.
    todo.max_id.set(3);
    let err = advance(&fx, &todo).unwrap_err();
    assert_refused(&err, "gate_refused");

    // The bug is filed in todo and recorded as a linked finding (DEC-027).
    todo.tasks
        .borrow_mut()
        .insert("T-004".to_string(), task("T-004", "open", 2));
    todo.max_id.set(4);
    let dossier = FakeDossier::default();
    dossier.link("T-004", "FND-001");
    let report = advance_with(&fx, &todo, &dossier).unwrap();
    assert_eq!(report.data["outcome"], "bugs_filed");
    let state = fx.state();
    assert_eq!(state.phase, PhaseKind::Done);
    assert_eq!(state.outcome, Some(CycleOutcome::BugsFiled));
}

#[test]
fn entering_done_needs_a_linked_finding_for_every_task_filed_during_live_test() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-003", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| {
        state.phase = PhaseKind::LiveTest;
        state.live_start_max_task_id = Some(3);
        state.live_stamp = Some(stamp(&head, StampOutcome::Fail));
    });
    todo.tasks
        .borrow_mut()
        .insert("T-004".to_string(), task("T-004", "open", 2));
    todo.max_id.set(4);
    let dossier = FakeDossier::default();
    let journal_len = fx.journal().len();

    // T-004 was filed during LIVE_TEST without a finding: refused. T-003 is
    // at the baseline and is not checked.
    let err = advance_with(&fx, &todo, &dossier).unwrap_err();
    assert_refused(&err, "gate_refused");
    let message = err.to_string();
    assert!(
        message.contains(
            "task T-004 (Task T-004) was filed during LIVE_TEST but has no dossier finding (DEC-027)"
        ),
        "{message}"
    );
    assert!(!message.contains("T-003"), "{message}");
    assert!(
        err.fixes().iter().any(|fix| fix
            == "dossier found \"<what was seen>\" --task T-004 --topic <topic> --evidence \"<how it was seen>\""),
        "{:?}",
        err.fixes()
    );
    assert_eq!(fx.state().phase, PhaseKind::LiveTest);
    assert_eq!(fx.journal().len(), journal_len);

    // `phase status` shows the same blocker.
    let status = status::run_in_with_dossier(&fx.repo(), &todo, &dossier, false).unwrap();
    let blockers = status.data["gates"]["blockers"].as_array().unwrap();
    assert!(
        blockers
            .iter()
            .any(|b| b["reason"].as_str().unwrap_or("").contains("task T-004")),
        "{blockers:?}"
    );

    dossier.link("T-004", "FND-002");
    let report = advance_with(&fx, &todo, &dossier).unwrap();
    assert_eq!(report.data["to"], "DONE");
    assert_eq!(report.data["outcome"], "bugs_filed");
}

// ---------------------------------------------------------------------------
// back
// ---------------------------------------------------------------------------

#[test]
fn back_returns_to_code_and_clears_the_stamps() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| {
        state.phase = PhaseKind::Build;
        state.test_stamp = Some(stamp(&head, StampOutcome::Pass));
        state.build_stamp = Some(stamp(&head, StampOutcome::Fail));
        state
            .dispatches
            .push(dispatch("T-001", "phase-T-001-claude"));
    });

    let report = back(&fx, Some("  build broke  ")).unwrap();

    assert_eq!(report.data["from"], "BUILD");
    assert_eq!(report.data["to"], "CODE");
    assert_eq!(report.data["reason"], "build broke");
    assert_eq!(report.data["cleared"], json!(["test", "build"]));
    let state = fx.state();
    assert_eq!(state.phase, PhaseKind::Code);
    assert!(state.test_stamp.is_none());
    assert!(state.build_stamp.is_none());
    assert!(state.live_stamp.is_none());
    assert_eq!(state.dispatches.len(), 1, "dispatch records survive back");
    let last = fx.journal().last().cloned().unwrap();
    assert_eq!(last.action, "back");
    assert_eq!(last.details["reason"], "build broke");
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn back_is_refused_outside_test_build_and_live_test() {
    let fx = Fixture::new();
    let err = back(&fx, None).unwrap_err();
    assert_refused(&err, "gate_refused");

    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();
    let err = back(&fx, Some("nothing to undo")).unwrap_err();
    assert_refused(&err, "gate_refused");

    fx.edit_state(|state| state.phase = PhaseKind::Done);
    let err = back(&fx, None).unwrap_err();
    assert_refused(&err, "gate_refused");
    assert_eq!(err.fixes(), ["phase start".to_string()]);
}

// ---------------------------------------------------------------------------
// log
// ---------------------------------------------------------------------------

#[test]
fn log_shows_the_newest_entries_up_to_the_limit() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    advance(&fx, &todo).unwrap();

    let report = log(&fx, 1).unwrap();
    assert_eq!(report.data["total"], 2);
    assert_eq!(report.data["integrity_ok"], true);
    let entries = report.data["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["action"], "advance");
    assert!(report.human.contains("advance"), "{}", report.human);
    assert!(!report.human.contains("  start  "), "{}", report.human);

    let all = log(&fx, 20).unwrap();
    let actions: Vec<&str> = all.data["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["action"].as_str().unwrap())
        .collect();
    assert_eq!(actions, ["start", "advance"]);
}

#[test]
fn log_of_an_empty_journal_says_so() {
    let fx = Fixture::new();
    let report = log(&fx, 20).unwrap();
    assert_eq!(report.data["total"], 0);
    assert!(report.human.contains("The journal is empty."));
}

// ---------------------------------------------------------------------------
// status: human and --json output
// ---------------------------------------------------------------------------

#[test]
fn status_lists_pending_deferred_checks_and_those_from_before_the_cycle() {
    let fx = Fixture::new();
    let mut todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    todo.pending = vec!["T-001".to_string(), "T-009".to_string()];

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["pending"], json!(["T-001", "T-009"]));
    assert_eq!(checks["mode"], "cycle");
    assert_eq!(checks["cycle_tasks"], json!(["T-001"]));
    assert_eq!(checks["before_cycle"], json!(["T-009"]));
    assert_eq!(
        checks["clear_commands"],
        json!(["todo verify --mark-verified --only T-009 --note \"...\""])
    );
    assert!(report.human.contains(COUNT_LINE_1_OF_2), "{}", report.human);
    assert!(
        !report.human.contains("T-009") && !report.human.contains("--before"),
        "the default report shows counts and no ids: {}",
        report.human
    );
}

#[test]
fn status_deferred_lists_ids_and_clears_only_the_earlier_tasks() {
    let fx = Fixture::new();
    let mut todo = FakeTodo::with(&[task("T-005", "open", 2), task("T-006", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    fx.edit_state(|state| {
        state
            .dispatches
            .push(dispatch("T-009", "phase-T-009-claude"))
    });
    // T-007 and T-008 sit between the cycle tasks T-006 and T-009 by number.
    todo.pending = ["T-001", "T-005", "T-006", "T-007", "T-008", "T-009"]
        .map(String::from)
        .to_vec();

    let report = status_listing(&fx.repo(), &todo);
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["cycle_tasks"], json!(["T-005", "T-006", "T-009"]));
    assert_eq!(checks["before_cycle"], json!(["T-001", "T-007", "T-008"]));
    let commands = vec![String::from(
        "todo verify --mark-verified --only T-001,T-007,T-008 --note \"...\"",
    )];
    assert_eq!(checks["clear_commands"], json!(commands));
    assert!(
        report
            .human
            .contains("  from this cycle (phase run test runs them): T-005, T-006, T-009"),
        "{}",
        report.human
    );
    assert!(
        report
            .human
            .contains("  from earlier tasks (not run by phase run test): T-001, T-007, T-008"),
        "{}",
        report.human
    );
    assert!(
        report.human.contains(&format!("    {}", commands[0])),
        "{}",
        report.human
    );
    assert!(
        !report.human.contains("--before"),
        "no clear command may name --before: {}",
        report.human
    );
}

#[test]
fn status_deferred_lists_only_cycle_tasks_whose_check_is_pending() {
    let fx = Fixture::new();
    let mut todo = FakeTodo::with(&[task("T-001", "open", 2), task("T-003", "blocked", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    // T-001 is finished, so its check is pending; T-003 is blocked and has no check.
    todo.finish("T-001", "phase-T-001-claude");
    todo.pending = vec!["T-001".to_string()];

    let report = status_listing(&fx.repo(), &todo);
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["pending"], json!(["T-001"]));
    assert_eq!(checks["cycle_tasks"], json!(["T-001", "T-003"]));
    assert_eq!(checks["before_cycle"], json!([]));
    assert!(
        report.human.contains(
            "Deferred checks pending: 1 (1 from this cycle, run by phase run test; phase status --deferred lists them)"
        ),
        "{}",
        report.human
    );
    let listed = report
        .human
        .lines()
        .find(|line| line.starts_with("  from this cycle"))
        .unwrap();
    assert_eq!(
        listed, "  from this cycle (phase run test runs them): T-001",
        "{}",
        report.human
    );
}

#[test]
fn status_deferred_splits_many_earlier_ids_into_commands_of_at_most_100() {
    let fx = Fixture::new();
    let mut todo = FakeTodo::with(&[task("T-900", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    let earlier: Vec<String> = (1..=250).map(|n| format!("T-{n:03}")).collect();
    todo.pending = earlier.clone();
    todo.pending.push("T-900".to_string());

    let report = status_listing(&fx.repo(), &todo);
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["before_cycle"], json!(earlier));
    let commands: Vec<&str> = checks["clear_commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|command| command.as_str().unwrap())
        .collect();
    assert_eq!(commands.len(), 3, "{commands:?}");
    let mut named: Vec<String> = Vec::new();
    for (command, expected) in commands.iter().zip([100, 100, 50]) {
        let ids = command
            .strip_prefix("todo verify --mark-verified --only ")
            .and_then(|rest| rest.strip_suffix(" --note \"...\""))
            .unwrap_or_else(|| panic!("unexpected command {command}"));
        let ids: Vec<String> = ids.split(',').map(String::from).collect();
        assert_eq!(ids.len(), expected);
        named.extend(ids);
    }
    assert_eq!(named, earlier);
    for command in &commands {
        assert!(report.human.contains(&format!("    {command}")));
    }
}
