//! Integration tests for the lifecycle commands (`start`, `advance`, `back`,

#[path = "support/lifecycle.rs"]
mod support;

use phase::cli::StatusArgs;
use phase::cmd::status;
use phase::gates::CustomCommands;
use serde_json::json;
use support::*;

#[test]
fn status_in_off_is_short_by_default_and_full_with_flag() {
    let fx = Fixture::new();
    configure(
        &fx,
        &format!("{PHASE_TOML}test_cmd = \"cargo test\"\npresets = [\"rust\"]\n"),
    );

    let short = status_run_in(&fx.repo(), &FakeTodo::default()).unwrap();
    let short_text = human_output(&short);
    assert!(short_text.starts_with("Phase: OFF"), "{short_text}");
    assert!(short_text.contains("Stamps: none"), "{short_text}");
    assert!(
        short_text.contains("warning: the next `phase start` refuses when it finds these tests"),
        "{short_text}"
    );
    assert!(short_text.contains("Integrity: ok"), "{short_text}");
    assert!(
        short
            .human
            .lines()
            .last()
            .is_some_and(|line| line.contains("phase status --full")),
        "{}",
        short.human
    );
    assert!(
        short_text.contains("Next:\n  - phase start"),
        "{short_text}"
    );
    assert!(!short_text.contains("Models:"), "{short_text}");
    assert!(!short_text.contains("Build cache:"), "{short_text}");

    let full = status::run_in_args(
        &fx.repo(),
        &FakeTodo::default(),
        &FakeDossier::default(),
        &StatusArgs {
            full: true,
            ..StatusArgs::default()
        },
    )
    .unwrap();
    assert!(full.human.contains("Models:"), "{}", full.human);
    assert!(full.human.contains("Build cache:"), "{}", full.human);
    assert!(
        !full.human.contains("phase status --full"),
        "{}",
        full.human
    );
}

#[test]
fn status_without_a_cycle_points_to_start() {
    let fx = Fixture::new();
    let report = status_run_in(&fx.repo(), &FakeTodo::default()).unwrap();
    assert_eq!(report.data["phase"], "OFF");
    assert_eq!(report.data["gates"]["checked"], false);
    assert_eq!(report.data["config"]["source"], "working");
    assert_eq!(report.next, ["phase start".to_string()]);
    assert!(report.human.starts_with("Phase: OFF"), "{}", report.human);
}

#[test]
fn status_skips_custom_gate_commands_unless_run_is_chosen() {
    let fx = Fixture::new();
    let cmd = if cfg!(windows) {
        "type nul > marker.txt"
    } else {
        "touch marker.txt"
    };
    fx.write(
        "phase.toml",
        &format!("{PHASE_TOML}unmerged_cmd = \"{cmd}\"\n"),
    );
    fx.commit("configure unmerged_cmd");
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    let marker = fx.root.join("marker.txt");

    // phase status does not run the custom command; it notes that it did not (DEC-032).
    let report = status_run_in(&fx.repo(), &todo).unwrap();
    assert!(!marker.exists(), "phase status must not run unmerged_cmd");
    let notes = report.data["gates"]["notes"].as_array().unwrap();
    assert!(
        notes.iter().any(|note| note
            .as_str()
            .is_some_and(|text| text.starts_with("unmerged_cmd: not run"))),
        "{notes:?}"
    );
    assert!(
        report.human.contains("  note: unmerged_cmd: not run"),
        "{}",
        report.human
    );

    // phase status --gates runs it.
    status::run_in_with_options(
        &fx.repo(),
        &todo,
        &FakeDossier::default(),
        false,
        CustomCommands::Run,
    )
    .unwrap();
    assert!(
        marker.exists(),
        "phase status --gates must run unmerged_cmd"
    );
}

#[test]
fn start_report_prints_human_and_json() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    let report = start(&fx, &todo, &[], &["T-009"]).unwrap();

    let text = human_output(&report);
    assert!(text.contains("Started cycle"), "{text}");
    assert!(text.contains("Scope: all tasks; excluding T-009"), "{text}");
    assert!(text.contains("T-001"), "{text}");

    let envelope = json_envelope(&report);
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["command"], "start");
    assert_eq!(envelope["data"]["phase"], "CODE");
    assert_eq!(envelope["next"], json!(["phase status"]));
}

#[test]
fn start_names_deferred_checks_pending_from_earlier_tasks() {
    let fx = Fixture::new();
    let mut todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    todo.pending = vec!["T-004".to_string()];

    let report = start(&fx, &todo, &[], &[]).unwrap();

    let text = human_output(&report);
    assert!(
        text.contains(
            "Deferred checks pending from tasks finished before this cycle (1): T-004; they are not run by phase run test unless deferred_checks = \"all\" (todo show T-004)"
        ),
        "{text}"
    );

    let envelope = json_envelope(&report);
    assert_eq!(
        envelope["data"]["deferred_checks_pending"],
        json!(["T-004"])
    );
}

#[test]
fn start_has_no_deferred_checks_line_when_none_are_pending() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);

    let report = start(&fx, &todo, &[], &[]).unwrap();

    let text = human_output(&report);
    assert!(!text.contains("Deferred checks pending"), "{text}");

    let envelope = json_envelope(&report);
    assert_eq!(envelope["data"]["deferred_checks_pending"], json!([]));
}
