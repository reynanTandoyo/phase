//! Integration tests for the lifecycle commands (`start`, `advance`, `back`,

#[path = "support/lifecycle.rs"]
mod support;

use phase::state::{Deferral, LandRecord, PhaseKind, RetryRecord, StampOutcome};
use phase::steps::StepStatus;
use serde_json::json;
use support::*;

fn land(task_id: &str, sha: &str, left_at: Option<&str>) -> LandRecord {
    LandRecord {
        task_id: task_id.to_string(),
        sha: sha.to_string(),
        at: "2026-12-16T00:00:00Z".to_string(),
        left_at: left_at.map(str::to_string),
    }
}

/// Starts a cycle with one blocked and one open task, defers both, and moves
/// the cycle to `phase`.
fn deferred_cycle(fx: &Fixture, todo: &FakeTodo, phase: PhaseKind) {
    start(fx, todo, &[], &[]).unwrap();
    fx.edit_state(|state| {
        state.phase = phase;
        for id in ["T-001", "T-002"] {
            state.deferred.push(Deferral {
                task_id: id.to_string(),
                reason: "needs a hand check".to_string(),
                at: "2026-12-15T00:00:00Z".to_string(),
                by: None,
            });
        }
    });
}

const CLOSE_BLOCKED: &str = "todo done T-001 --from-blocked --no-verify --force --commit HEAD --note \"<what the hand check showed>\" --agent <agent>";

const CLOSE_OPEN: &str = "todo done T-002 --no-verify --force --commit HEAD --note \"<what the hand check showed>\" --agent <agent>";

#[test]
fn live_test_status_names_the_command_that_closes_each_deferred_task() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "blocked", 2), task("T-002", "open", 2)]);
    deferred_cycle(&fx, &todo, PhaseKind::LiveTest);

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    // A blocked task: `--from-blocked`; an open one: none.
    let deferred = envelope["data"]["deferred"].as_array().unwrap();
    assert_eq!(deferred[0]["task_id"], "T-001");
    assert_eq!(deferred[0]["close_command"], CLOSE_BLOCKED);
    assert_eq!(deferred[1]["task_id"], "T-002");
    assert_eq!(deferred[1]["close_command"], CLOSE_OPEN);
    assert!(!CLOSE_OPEN.contains("--from-blocked"));

    let text = human_output(&report);
    assert!(
        text.contains(&format!("  close after the hand check: {CLOSE_BLOCKED}")),
        "{text}"
    );
    assert!(
        text.contains(&format!("  close after the hand check: {CLOSE_OPEN}")),
        "{text}"
    );
    let reason = text.find("T-001: needs a hand check").unwrap();
    assert!(text.find(CLOSE_BLOCKED).unwrap() > reason, "{text}");

    let next: Vec<&str> = envelope["next"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap())
        .collect();
    assert!(next.contains(&CLOSE_BLOCKED), "{next:?}");
    assert!(next.contains(&CLOSE_OPEN), "{next:?}");
}

#[test]
fn live_test_status_names_no_close_command_for_a_finished_deferred_task() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "blocked", 2), task("T-002", "open", 2)]);
    deferred_cycle(&fx, &todo, PhaseKind::LiveTest);
    todo.finish("T-002", "owner");

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let envelope = json_envelope(&report);

    let deferred = envelope["data"]["deferred"].as_array().unwrap();
    assert_eq!(deferred[0]["close_command"], CLOSE_BLOCKED);
    assert!(deferred[1]["close_command"].is_null());
    assert!(
        !report.human.contains("todo done T-002"),
        "{}",
        report.human
    );
}

#[test]
fn status_in_other_phases_shows_no_close_command() {
    for phase in [
        PhaseKind::Code,
        PhaseKind::Test,
        PhaseKind::Build,
        PhaseKind::Done,
    ] {
        let fx = Fixture::new();
        let todo = FakeTodo::with(&[task("T-001", "blocked", 2), task("T-002", "open", 2)]);
        deferred_cycle(&fx, &todo, phase);

        let report = status_run_in(&fx.repo(), &todo).unwrap();
        let envelope = json_envelope(&report);

        let deferred = envelope["data"]["deferred"].as_array().unwrap();
        assert_eq!(deferred.len(), 2, "{phase}");
        assert!(
            deferred.iter().all(|d| d["close_command"].is_null()),
            "{phase}"
        );
        assert!(
            !report.human.contains("close after the hand check"),
            "{phase}"
        );
        assert!(
            !envelope["next"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item.as_str().unwrap().starts_with("todo done")),
            "{phase}"
        );
    }
}

#[test]
fn status_shows_landed_and_left_tasks_in_human_and_json() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", 1),
        task("T-002", "open", 1),
        task("T-003", "open", 1),
    ]);
    start(&fx, &todo, &[], &[]).unwrap();
    let full_sha = "0123456789abcdef0123456789abcdef01234567";
    let other_sha = "fedcba9876543210fedcba9876543210fedcba98";
    fx.edit_state(|state| {
        // T-001 landed and its worktree left; T-002 landed but not left yet.
        state
            .lands
            .push(land("T-001", full_sha, Some("2026-12-16T00:01:00Z")));
        state.lands.push(land("T-002", other_sha, None));
    });
    todo.finish("T-001", "phase-T-001-claude");

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let text = human_output(&report);

    let row_text = |id: &str| {
        text.lines()
            .find(|candidate| candidate.contains(&format!("{id} [")))
            .unwrap_or_else(|| panic!("no row for {id}: {text}"))
            .to_string()
    };
    assert!(
        row_text("T-001").ends_with(" · landed 01234567 · left"),
        "{text}"
    );
    assert!(row_text("T-002").ends_with(" · landed fedcba98"), "{text}");
    assert!(!row_text("T-002").contains(" · left"), "{text}");
    assert!(!row_text("T-003").contains(" · landed"), "{text}");

    let tasks = report.data["tasks"].as_array().unwrap();
    let row = |id: &str| tasks.iter().find(|t| t["id"] == id).unwrap();
    assert_eq!(row("T-001")["landed"], full_sha);
    assert_eq!(row("T-001")["left"], true);
    assert_eq!(row("T-002")["landed"], other_sha);
    assert_eq!(row("T-002")["left"], false);
    assert!(row("T-003")["landed"].is_null());
    assert_eq!(row("T-003")["left"], false);
}

#[test]
fn status_shows_the_last_run_of_each_target_with_its_steps() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    let sha = fx.head();
    let short = &sha[..8];
    fx.edit_state(|state| {
        state.runs.record_test(run(
            &sha,
            738_000,
            StampOutcome::Fail,
            vec![
                step("lint", StepStatus::Ok, 0.5),
                step("unit", StepStatus::Failed, 3.0),
                step("docs", StepStatus::Skipped, 0.0),
                step("slow", StepStatus::Ok, 246.0),
            ],
        ));
        state
            .runs
            .record_build(run(&sha, 90_000, StampOutcome::Pass, Vec::new()));
    });

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert_eq!(
        runs_block(&report.human),
        vec![
            format!(
                "  test: failed in 12.3 min at {short} (steps: 2 ok, 1 failed: unit, 1 skipped; slowest: slow 4.1 min)"
            ),
            format!("  build: passed in 1.5 min at {short}"),
        ],
        "{}",
        report.human
    );
    assert_eq!(report.data["runs"]["test"]["duration_ms"], 738_000);
    assert_eq!(report.data["runs"]["test"]["outcome"], "fail");
    assert_eq!(report.data["runs"]["test"]["steps"][1]["name"], "unit");
    assert_eq!(report.data["runs"]["test"]["steps"][1]["status"], "failed");
    assert_eq!(report.data["runs"]["build"]["outcome"], "pass");
    assert!(report.data["runs"]["build"].get("steps").is_none());
}

#[test]
fn status_runs_block_names_the_number_of_steps_that_passed_only_alone() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    let sha = fx.head();
    let short = &sha[..8];
    fx.edit_state(|state| {
        state.runs.record_test(run(
            &sha,
            120_000,
            StampOutcome::Pass,
            vec![
                step("unit", StepStatus::Failed, 3.0),
                step("api", StepStatus::Failed, 5.0),
                step("lint", StepStatus::Ok, 1.0),
            ],
        ));
        state.runs.test_retry = Some(RetryRecord {
            passed_only_alone: vec!["unit".to_string(), "api".to_string()],
            duration_ms: 4_500,
        });
    });

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert_eq!(
        runs_block(&report.human),
        vec![format!(
            "  test: passed in 2.0 min at {short} (steps: 1 ok, 2 failed: unit, api; slowest: api 5.0 s); 2 steps passed only alone (retry alone 4.5 s)"
        )],
        "{}",
        report.human
    );
    assert_eq!(
        report.data["runs"]["test_retry"]["passed_only_alone"],
        json!(["unit", "api"])
    );
    assert_eq!(report.data["runs"]["test_retry"]["duration_ms"], 4_500);

    // Singular phrasing for one step.
    fx.edit_state(|state| {
        state.runs.test_retry = Some(RetryRecord {
            passed_only_alone: vec!["unit".to_string()],
            duration_ms: 1_200,
        });
    });
    let one = status_run_in(&fx.repo(), &todo).unwrap();
    assert!(
        runs_block(&one.human)[0].ends_with("; 1 step passed only alone (retry alone 1.2 s)"),
        "{}",
        one.human
    );

    // No note when the second run had zero steps passing only alone.
    fx.edit_state(|state| {
        state.runs.test_retry = Some(RetryRecord {
            passed_only_alone: Vec::new(),
            duration_ms: 1_000,
        });
    });
    let none = status_run_in(&fx.repo(), &todo).unwrap();
    assert!(
        !runs_block(&none.human)[0].contains("passed only alone"),
        "{}",
        none.human
    );
}

#[test]
fn status_run_lines_without_steps_end_after_the_sha() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    let sha = fx.head();
    let short = &sha[..8];
    fx.edit_state(|state| {
        state
            .runs
            .record_build(run(&sha, 90_000, StampOutcome::Pass, Vec::new()));
        state
            .runs
            .record_live_check(run(&sha, 4_000, StampOutcome::Fail, Vec::new()));
    });

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert_eq!(
        runs_block(&report.human),
        vec![
            format!("  build: passed in 1.5 min at {short}"),
            format!("  live-check: failed in 4.0 s at {short}"),
        ],
        "{}",
        report.human
    );
    assert!(!report.human.contains("(steps:"), "{}", report.human);
    assert!(report.data["runs"]["live_check"].get("steps").is_none());
}

#[test]
fn status_leaves_out_the_runs_block_when_nothing_ran() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert!(!report.human.contains("Runs:"), "{}", report.human);
    assert_eq!(report.data["runs"], json!({}));
}

#[test]
fn status_shows_a_proposed_baseline_with_its_failing_steps_and_next_commands() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    let sha = fx.head();
    fx.edit_state(|state| {
        state.baseline = Some(recorded_baseline(&sha, &["api", "integration"], false));
    });

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert!(
        report.human.contains(&format!(
            "Baseline at {}: not accepted (accept it with: phase baseline accept --reason \"<why>\")\n2 failing steps: api, integration",
            &sha[..8]
        )),
        "{}",
        report.human
    );
    assert_eq!(report.data["baseline"]["sha"], sha.as_str());
    assert_eq!(
        report.data["baseline"]["failed_steps"],
        json!(["api", "integration"])
    );
    assert!(report.data["baseline"]["accepted_at"].is_null());
    assert!(
        report
            .next
            .iter()
            .any(|cmd| cmd == "phase baseline accept --reason \"<why>\""),
        "{:?}",
        report.next
    );
    for step in ["api", "integration"] {
        let hint = format!("todo add --title \"Fix {step}\" ...");
        assert!(report.next.contains(&hint), "{:?}", report.next);
    }
}
