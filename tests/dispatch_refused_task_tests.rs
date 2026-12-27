//! Integration tests for `phase dispatch` and `phase model` (T-042; DEC-016,

#[path = "support/dispatch_1.rs"]
mod support1;
#[path = "support/dispatch_2.rs"]
mod support2;

use phase::cli::Runner as CliRunner;
use phase::cmd::dispatch::{agent_name, brief_path};
use phase::cmd::lifecycle::{self};
use phase::config::Runner;
use phase::integrity;
use phase::state::{Deferral, PhaseKind};
use support1::*;
use support2::*;

#[test]
fn a_task_without_a_level_is_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-006", "open", None)]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-006", None));

    assert_refused(&error, "no todo difficulty level");
    assert!(orca.calls().is_empty());
}

#[test]
fn a_milestone_is_refused_before_any_worker_is_chosen() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let mut milestone = task("T-010", "open", Some(1));
    milestone.title = "A milestone".to_string();
    milestone.is_milestone = true;
    let todo = FakeTodo::with(&[milestone]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-010", None));

    assert_refused(&error, "T-010 is a milestone; dispatch its tasks instead");
    assert_eq!(error.fixes(), ["todo list --milestone T-010".to_string()]);
    assert!(orca.calls().is_empty(), "{:?}", orca.calls());
    assert!(fx.state().dispatches.is_empty());
    assert!(!journal_actions(&fx).contains(&"dispatch".to_string()));
    assert!(!brief_path(&fx.repo(), "T-010").exists());
}

#[test]
fn a_deferred_task_is_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-008", "open", Some(2))]);
    fx.start(&todo, &[]);
    fx.edit_state(|state| {
        state.deferred.push(Deferral {
            task_id: "T-008".to_string(),
            reason: "blocked on a question".to_string(),
            at: "2026-12-15T00:00:00Z".to_string(),
            by: None,
        });
    });

    let error = refusal(dispatch(&fx, &todo, &orca, "T-008", None));

    assert_refused(&error, "deferred");
    assert!(orca.calls().is_empty());
    assert!(fx.state().dispatches.is_empty());
}

#[test]
fn a_claimed_task_is_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let mut claimed = task("T-009", "claimed", Some(2));
    claimed.owner = Some("someone-else".to_string());
    let todo = FakeTodo::with(&[claimed]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-009", None));

    assert_refused(&error, "already claimed by someone-else");
    assert!(orca.calls().is_empty());
}

#[test]
fn an_open_task_waiting_on_open_dependencies_is_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let mut waiting = task("T-012", "open", Some(2));
    waiting.waiting_on = vec!["T-011".to_string(), "T-010".to_string()];
    let todo = FakeTodo::with(&[
        task("T-010", "claimed", Some(2)),
        task("T-011", "open", Some(2)),
        waiting,
    ]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-012", None));

    assert_refused(&error, "T-012 waits for T-011, T-010");
    assert_eq!(
        error.hint(),
        Some("dispatch it after its dependencies are done")
    );
    assert_eq!(error.fixes(), ["todo show T-011".to_string()]);
    assert!(orca.calls().is_empty(), "{:?}", orca.calls());
    assert!(fx.state().dispatches.is_empty());
    assert!(!brief_path(&fx.repo(), "T-012").exists());
}

#[test]
fn a_done_task_is_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-010", "done", Some(2))]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-010", None));

    assert_refused(&error, "only open tasks can be dispatched");
}

#[test]
fn a_task_outside_the_cycle_scope_is_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", Some(1)),
        task("T-002", "open", Some(1)),
    ]);
    fx.start(&todo, &["T-001"]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-002", None));

    assert_refused(&error, "outside this cycle's scope");
    assert!(orca.calls().is_empty());
}

#[test]
fn a_runner_outside_the_level_is_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(
        &fx,
        &todo,
        &orca,
        "T-001",
        Some(CliRunner::Antigravity),
    ));

    assert_refused(&error, "runner antigravity is not allowed");
    assert!(orca.calls().is_empty());
}

#[test]
fn dispatch_is_refused_without_a_cycle() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-001", None));

    assert_refused(&error, "OFF");
    assert!(orca.calls().is_empty());
}

#[test]
fn dispatch_is_allowed_in_test_and_refused_in_build() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", Some(1)),
        task("T-002", "open", Some(1)),
    ]);
    fx.start(&todo, &[]);

    fx.edit_state(|state| state.phase = PhaseKind::Test);
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    fx.edit_state(|state| state.phase = PhaseKind::Build);
    let error = refusal(dispatch(&fx, &todo, &orca, "T-002", None));
    assert_refused(&error, "only in CODE and TEST");
    assert_eq!(orca.launches().len(), 1);
}

// ---------------------------------------------------------------------------
// A dispatched worker that has not claimed its task yet (T-191)
// ---------------------------------------------------------------------------

#[test]
fn a_second_dispatch_of_a_task_its_worker_has_not_claimed_is_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", Some(1)),
        task("T-002", "open", Some(1)),
    ]);
    fx.start(&todo, &[]);
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let error = refusal(dispatch(&fx, &todo, &orca, "T-001", None));

    assert_refused(&error, "T-001 was dispatched at ");
    assert!(
        error
            .to_string()
            .contains("as phase-T-001-claude and has not claimed it yet"),
        "{error}"
    );
    assert!(
        error
            .to_string()
            .contains("run phase dispatch T-001 --again if it stopped"),
        "{error}"
    );
    assert_eq!(error.fixes(), ["todo show T-001".to_string()]);
    assert_eq!(orca.launches().len(), 1, "{:?}", orca.calls());
    assert_eq!(fx.state().dispatches.len(), 1);

    // Another open task is not affected by the first worker.
    dispatch(&fx, &todo, &orca, "T-002", None).unwrap();
    assert_eq!(orca.launches().len(), 2, "{:?}", orca.calls());
}

#[test]
fn again_dispatches_a_task_whose_worker_stopped_before_claiming_it() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let report = dispatch_with(&fx, &todo, &orca, "T-001", None, true).unwrap();

    assert_eq!(orca.launches().len(), 2, "{:?}", orca.calls());
    let state = fx.state();
    assert_eq!(state.dispatches.len(), 2);
    assert_eq!(state.dispatches[1].task_id, "T-001");
    assert_eq!(state.dispatches[1].agent_name, "phase-T-001-claude");
    assert_eq!(report.data["record"]["task_id"], "T-001");
}

#[test]
fn a_task_whose_dispatched_worker_landed_it_is_not_refused() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();
    landed(&fx, "T-001");

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    assert_eq!(orca.launches().len(), 2, "{:?}", orca.calls());
    assert_eq!(fx.state().dispatches.len(), 2);
}

// ---------------------------------------------------------------------------
// The record in state, the work order and the report
// ---------------------------------------------------------------------------

#[test]
fn a_dispatch_is_recorded_in_state_and_journal() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-002", "open", Some(2))]);
    fx.start(&todo, &[]);

    let report = dispatch(&fx, &todo, &orca, "T-002", None).unwrap();

    let state = fx.state();
    assert_eq!(state.dispatches.len(), 1);
    let record = &state.dispatches[0];
    assert_eq!(record.task_id, "T-002");
    assert_eq!(record.level, 2);
    assert_eq!(record.runner, "claude");
    assert_eq!(record.model, "claude-sonnet-5-6");
    assert_eq!(record.effort, "high");
    assert_eq!(record.agent_name, "phase-T-002-claude");
    assert_eq!(record.agent_name, agent_name("T-002", Runner::Claude));
    assert!(record.fallback_reason.is_none());
    assert!(chrono::DateTime::parse_from_rfc3339(&record.at).is_ok());

    let journal = fx.journal();
    let entry = journal.last().unwrap();
    assert_eq!(entry.action, "dispatch");
    assert_eq!(entry.agent, lifecycle::ORCHESTRATOR_ACTOR);
    assert_eq!(entry.details["record"]["task_id"], "T-002");
    assert_eq!(entry.details["orca_dispatch_id"], "ctx_fake_claude");
    assert_eq!(state.journal_head, entry.hash);
    integrity::verify(&fx.store()).unwrap();

    assert_eq!(report.command, "dispatch");
    assert_eq!(report.data["orca_dispatch_id"], "ctx_fake_claude");
    assert_eq!(report.data["record"]["agent_name"], "phase-T-002-claude");
    assert!(
        report.human.contains("phase-T-002-claude"),
        "{}",
        report.human
    );
    assert!(report.human.contains("ctx_fake_claude"), "{}", report.human);
    assert!(!report.next.is_empty());
}

#[test]
fn a_landed_tasks_worktree_is_removed_by_the_next_dispatch() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", Some(1)),
        task("T-002", "open", Some(1)),
    ]);
    fx.start(&todo, &[]);
    let worktree = add_worktree(&fx, "wt-t-001", "feat/t-001");
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();
    landed(&fx, "T-001");

    let report = dispatch(&fx, &todo, &orca, "T-002", None).unwrap();

    assert!(!worktree.exists(), "the landed worktree is still there");
    assert!(git(&fx.root, &["branch", "--list", "feat/t-001"]).is_empty());
    let state = fx.state();
    assert!(state.land_for("T-001").unwrap().left_at.is_some());
    assert_eq!(state.dispatches.len(), 2);
    let leave = fx
        .journal()
        .into_iter()
        .find(|entry| entry.action == "leave")
        .unwrap();
    assert_eq!(leave.details["task"], "T-001");
    assert_eq!(leave.details["method"], "git");
    assert_eq!(leave.details["by"], "dispatch");
    integrity::verify(&fx.store()).unwrap();
    assert!(
        report
            .human
            .contains("Cleaned up the worktree of T-001 (landed)."),
        "{}",
        report.human
    );
    assert_eq!(report.data["cleaned_up"][0], "T-001");
}

#[test]
fn a_task_that_landed_just_now_keeps_its_worktree_for_its_worker() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", Some(1)),
        task("T-002", "open", Some(1)),
    ]);
    fx.start(&todo, &[]);
    let worktree = add_worktree(&fx, "wt-t-001", "feat/t-001");
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();
    landed_at(&fx, "T-001", &chrono::Utc::now().to_rfc3339());

    let report = dispatch(&fx, &todo, &orca, "T-002", None).unwrap();

    assert!(
        worktree.exists(),
        "the worktree of a fresh land was removed"
    );
    assert!(fx.state().land_for("T-001").unwrap().left_at.is_none());
    assert!(
        report.data["cleaned_up"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
}

#[test]
fn landed_recently_uses_the_sweep_grace() {
    use phase::cmd::dispatch::{LAND_SWEEP_GRACE, landed_recently};
    let now = chrono::Utc::now();
    let fresh = (now - chrono::Duration::minutes(1)).to_rfc3339();
    let old = (now - LAND_SWEEP_GRACE - chrono::Duration::minutes(1)).to_rfc3339();
    assert!(landed_recently(&fresh, now));
    assert!(!landed_recently(&old, now));
    assert!(!landed_recently("not a time", now));
}

#[test]
fn a_dispatched_task_without_a_land_record_keeps_its_worktree() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", Some(1)),
        task("T-002", "open", Some(1)),
    ]);
    fx.start(&todo, &[]);
    let worktree = add_worktree(&fx, "wt-t-001", "feat/t-001");
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let report = dispatch(&fx, &todo, &orca, "T-002", None).unwrap();

    assert!(worktree.exists(), "an unlanded worktree was removed");
    let state = fx.state();
    assert!(state.lands.is_empty());
    assert!(!journal_actions(&fx).iter().any(|action| action == "leave"));
    assert!(!report.human.contains("Cleaned up"), "{}", report.human);
}
