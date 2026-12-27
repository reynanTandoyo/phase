//! Integration tests for the lifecycle commands (`start`, `advance`, `back`,

#[path = "support/lifecycle.rs"]
mod support;

use phase::config::{AgentSpec, Runner};
use phase::state::Deferral;
use phase::todo_cli::TaskInfo;
use serde_json::json;
use support::*;

/// A task of milestone `milestone`, finished without a dispatch.
fn in_milestone(id: &str, status: &str, milestone: &str) -> TaskInfo {
    TaskInfo {
        milestone: Some(milestone.to_string()),
        ancestors: vec![milestone.to_string()],
        ..task(id, status, 2)
    }
}

/// A fake todo with milestones M1 and M2, T-001 open in M1 and the highest ID 1.
fn todo_with_two_milestones() -> FakeTodo {
    let todo = FakeTodo::with(&[
        TaskInfo {
            is_milestone: true,
            ..task("M1", "open", 1)
        },
        TaskInfo {
            is_milestone: true,
            ..task("M2", "open", 1)
        },
        in_milestone("T-001", "open", "M1"),
    ]);
    todo.max_id.set(1);
    todo
}

#[test]
fn status_default_report_counts_250_earlier_ids_without_listing_them() {
    let fx = Fixture::new();
    let mut todo = FakeTodo::with(&[task("T-900", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    todo.pending = (1..=250).map(|n| format!("T-{n:03}")).collect();
    todo.pending.push("T-900".to_string());

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert!(
        report.human.contains(
            "Deferred checks pending: 251 (1 from this cycle, run by phase run test; 250 from earlier tasks, not run by phase run test; phase status --deferred lists them)"
        ),
        "{}",
        report.human
    );
    assert!(
        !report.human.contains("T-001") && !report.human.contains("--mark-verified"),
        "{}",
        report.human
    );
}

#[test]
fn status_counts_a_task_dispatched_this_cycle_as_from_this_cycle() {
    let fx = Fixture::new();
    let mut todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    fx.edit_state(|state| {
        state
            .dispatches
            .push(dispatch("T-002", "phase-T-002-claude"))
    });
    todo.pending = vec![
        "T-001".to_string(),
        "T-002".to_string(),
        "T-009".to_string(),
    ];

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["cycle_tasks"], json!(["T-001", "T-002"]));
    assert_eq!(checks["before_cycle"], json!(["T-009"]));
    assert!(
        report
            .human
            .contains("Deferred checks pending: 3 (2 from this cycle, run by phase run test; 1 from earlier tasks, not run by phase run test; phase status --deferred lists them)"),
        "{}",
        report.human
    );
}

#[test]
fn start_records_the_highest_task_id() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    todo.max_id.set(12);

    start(&fx, &todo, &[], &[]).unwrap();

    assert_eq!(fx.state().start_max_task_id, Some(12));
}

#[test]
fn status_counts_a_task_created_in_scope_during_the_cycle_as_from_this_cycle() {
    let fx = Fixture::new();
    let mut todo = todo_with_two_milestones();
    start(&fx, &todo, &["M1"], &[]).unwrap();
    // Created after `phase start` and finished without a dispatch.
    todo.tasks
        .borrow_mut()
        .insert("T-002".to_string(), in_milestone("T-002", "done", "M1"));
    todo.pending = vec!["T-002".to_string(), "T-009".to_string()];
    todo.tasks
        .borrow_mut()
        .insert("T-009".to_string(), in_milestone("T-009", "done", "M2"));
    todo.max_id.set(9);

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["cycle_tasks"], json!(["T-001", "T-002"]));
    assert_eq!(checks["before_cycle"], json!(["T-009"]));
    assert!(report.human.contains(COUNT_LINE_1_OF_2), "{}", report.human);
}

#[test]
fn status_leaves_a_task_created_outside_the_scope_out_of_this_cycle() {
    let fx = Fixture::new();
    let mut todo = todo_with_two_milestones();
    start(&fx, &todo, &["M1"], &[]).unwrap();
    todo.tasks
        .borrow_mut()
        .insert("T-002".to_string(), in_milestone("T-002", "done", "M2"));
    todo.pending = vec!["T-002".to_string()];

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["cycle_tasks"], json!(["T-001"]));
    assert_eq!(checks["before_cycle"], json!(["T-002"]));
}

#[test]
fn status_without_start_max_task_id_keeps_the_tasks_of_the_cycle_as_before() {
    let fx = Fixture::new();
    let mut todo = todo_with_two_milestones();
    start(&fx, &todo, &["M1"], &[]).unwrap();
    // A state written before `start_max_task_id` existed.
    fx.edit_state(|state| state.start_max_task_id = None);
    todo.tasks
        .borrow_mut()
        .insert("T-002".to_string(), in_milestone("T-002", "done", "M1"));
    todo.pending = vec!["T-002".to_string()];

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["cycle_tasks"], json!(["T-001"]));
    assert_eq!(checks["before_cycle"], json!(["T-002"]));
}

#[test]
fn status_with_deferred_checks_all_says_phase_run_test_runs_them_all() {
    let fx = Fixture::new();
    fx.write(
        "phase.toml",
        "live_check_cmd = \"echo ok\"\ndeferred_checks = \"all\"\n",
    );
    fx.commit("deferred_checks = all");
    let mut todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    todo.pending = vec!["T-001".to_string(), "T-009".to_string()];

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    let checks = &envelope["data"]["deferred_checks"];
    assert_eq!(checks["mode"], "all");
    assert_eq!(checks["before_cycle"], json!(["T-009"]));
    assert_eq!(checks["clear_commands"], json!([]));
    assert!(
        report
            .human
            .contains("Deferred checks pending: 2 (phase run test runs them all; phase status --deferred lists them)"),
        "{}",
        report.human
    );
    assert!(
        !report.human.contains("not run by phase run test")
            && !report.human.contains("from earlier tasks"),
        "with deferred_checks = all nothing is skipped: {}",
        report.human
    );
}

#[test]
fn status_has_no_deferred_checks_line_when_none_are_pending() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    assert!(envelope["data"]["deferred_checks"].is_null());
    assert!(
        !report.human.contains("Deferred checks pending"),
        "{}",
        report.human
    );
}

#[test]
fn status_reports_tasks_dispatches_deferrals_and_blockers_in_json() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", 2),
        task("T-002", "blocked", 3),
        task("T-003", "open", 1),
    ]);
    start(&fx, &todo, &[], &["T-003"]).unwrap();
    fx.edit_state(|state| {
        state
            .dispatches
            .push(dispatch("T-001", "phase-T-001-claude"));
        state.deferred.push(Deferral {
            task_id: "T-002".to_string(),
            reason: "waits on the owner".to_string(),
            at: "2026-12-15T00:00:00Z".to_string(),
            by: Some("orchestrator".to_string()),
        });
    });

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["command"], "status");
    assert!(envelope["error"].is_null());
    let data = &envelope["data"];
    assert_eq!(data["phase"], "CODE");
    assert_eq!(data["scope"]["exclude"], json!(["T-003"]));
    assert_eq!(data["open_at_start"], json!(["T-001", "T-002"]));

    let tasks = data["tasks"].as_array().unwrap();
    let task_ids: Vec<&str> = tasks.iter().map(|t| t["id"].as_str().unwrap()).collect();
    assert_eq!(task_ids, ["T-001", "T-002"]);
    assert_eq!(tasks[0]["level"], 2);
    assert_eq!(tasks[0]["dispatch"]["agent_name"], "phase-T-001-claude");
    assert_eq!(tasks[0]["deferred"], false);
    assert_eq!(tasks[1]["level"], 3);
    assert!(tasks[1]["dispatch"].is_null());
    assert_eq!(tasks[1]["deferred"], true);

    assert_eq!(data["deferred"][0]["task_id"], "T-002");
    assert_eq!(data["deferred"][0]["reason"], "waits on the owner");

    assert_eq!(data["gates"]["checked"], true);
    assert_eq!(data["gates"]["next_phase"], "TEST");
    assert_eq!(data["gates"]["can_advance"], false);
    let blockers = data["gates"]["blockers"].as_array().unwrap();
    assert!(
        blockers
            .iter()
            .any(|b| b["reason"].as_str().unwrap().contains("T-001")
                && b["fix"].as_str().is_some_and(|fix| !fix.is_empty())),
        "{blockers:?}"
    );
    assert!(
        !blockers
            .iter()
            .any(|b| b["reason"].as_str().unwrap().contains("T-002")),
        "a deferred task must not block: {blockers:?}"
    );
    let next = envelope["next"].as_array().unwrap();
    assert!(!next.is_empty());

    assert_eq!(data["config"]["source"], "accepted");
    assert_eq!(data["config"]["has_loosening"], false);
    assert_eq!(data["integrity"]["ok"], true);
    assert!(data["stamps"]["test"].is_null());
}

#[test]
fn status_human_output_names_phase_tasks_and_deferrals() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2), task("T-002", "blocked", 3)]);
    start(&fx, &todo, &[], &[]).unwrap();
    fx.edit_state(|state| {
        state
            .dispatches
            .push(dispatch("T-001", "phase-T-001-claude"));
        state.deferred.push(Deferral {
            task_id: "T-002".to_string(),
            reason: "waits on the owner".to_string(),
            at: "2026-12-15T00:00:00Z".to_string(),
            by: None,
        });
    });

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let text = human_output(&report);

    assert!(text.starts_with("Phase: CODE"), "{text}");
    assert!(text.contains("Scope: all tasks"), "{text}");
    assert!(text.contains("test: none"), "{text}");
    assert!(text.contains("Gates (CODE -> TEST)"), "{text}");
    assert!(text.contains("fix: "), "{text}");
    assert!(text.contains("T-001 [open] level 2"), "{text}");
    assert!(text.contains("phase-T-001-claude"), "{text}");
    assert!(text.contains("T-002 [blocked] level 3"), "{text}");
    assert!(text.contains("T-002: waits on the owner"), "{text}");
    assert!(
        text.contains("Config: phase.toml matches the accepted copy"),
        "{text}"
    );
    assert!(text.contains("Integrity: ok"), "{text}");
    assert!(text.contains("Next:"), "{text}");
}

#[test]
fn start_freezes_the_models_and_status_lists_them_per_level() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();

    // phase.toml sets levels 1 to 3; level 4 comes from phase (DEC-067).
    let state = fx.state();
    let own = vec![AgentSpec {
        runner: Runner::Claude,
        model: "claude-test".to_owned(),
        effort: None,
    }];
    for level in [1, 2, 3] {
        assert_eq!(state.agent_levels.get(&level), Some(&own));
    }
    assert_eq!(state.agent_levels.get(&4), Some(&phase::levels::builtin(4)));

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let text = human_output(&report);
    assert!(text.contains("Models:"), "{text}");
    assert!(
        text.contains("  level 1: claude claude-test [set in phase.toml]\n"),
        "{text}"
    );
    assert!(
        text.contains("  level 4: claude claude-opus-5-6 (xhigh)\n"),
        "{text}"
    );
    assert!(!text.contains("old default models"), "{text}");
    assert_eq!(
        report.data["config"]["overridden_levels"],
        json!([1, 2, 3]),
        "{}",
        report.data
    );
    assert_eq!(report.data["config"]["ignored_levels"], json!([]));
}

#[test]
fn status_shows_the_frozen_models_and_names_old_defaults_in_phase_toml() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();

    // A newer phase with other built-in models must not change the running cycle.
    fx.edit_state(|state| {
        state.agent_levels.insert(
            4,
            vec![AgentSpec {
                runner: Runner::Claude,
                model: "older-model".to_owned(),
                effort: None,
            }],
        );
    });
    // Level 1 holds the list an older phase init wrote: it counts as not set.
    fx.write(
        "phase.toml",
        &PHASE_TOML.replace(
            r#"agents.levels.1 = [{ runner = "claude", model = "claude-test" }]"#,
            r#"agents.levels.1 = [{ runner = "claude", model = "claude-haiku-5-5", effort = "xhigh" }]"#,
        ),
    );

    let text = human_output(&status_run_in(&fx.repo(), &todo).unwrap());
    assert!(text.contains("  level 4: claude older-model\n"), "{text}");
    assert!(
        text.contains("still lists the old default models of level 1"),
        "{text}"
    );
}
