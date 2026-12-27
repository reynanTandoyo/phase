//! The loosened rules that `phase status` and the DONE report list (T-436).

#[path = "support/lifecycle.rs"]
mod support;

use phase::cli::{ConfigAcceptArgs, ConfigAction, ConfigArgs, PhaseName, SetArgs};
use phase::cmd::lifecycle::Lifecycle;
use phase::cmd::{Ctx, config};
use phase::state::{JournalEntry, PhaseKind, StampOutcome};
use serde_json::{Value, json};
use support::*;

fn force(fx: &Fixture, phase: PhaseName, reason: &str) {
    let args = SetArgs {
        phase,
        force: true,
        reason: Some(reason.to_owned()),
    };
    run_in(&Lifecycle::Set(&args), &fx.repo(), &FakeTodo::default()).unwrap();
}

fn accept(fx: &Fixture, reason: &str) {
    let args = ConfigArgs {
        action: ConfigAction::Accept(ConfigAcceptArgs {
            reason: Some(reason.to_owned()),
        }),
    };
    let ctx = Ctx {
        json: false,
        dir: fx.root.clone(),
        quiet: true,
    };
    config::run(&args, &ctx).unwrap();
}

/// Puts the cycle in LIVE_TEST with a passed live check and advances to DONE.
fn advance_to_done(fx: &Fixture, todo: &FakeTodo) -> (String, Value) {
    let head = fx.head();
    fx.edit_state(|state| {
        state.phase = PhaseKind::LiveTest;
        state.live_start_max_task_id = Some(0);
        state.live_stamp = Some(stamp(&head, StampOutcome::Pass));
    });
    let report = advance(fx, todo).unwrap();
    (report.human, report.data)
}

#[test]
fn a_forced_set_and_a_config_accept_are_shown_with_their_reasons() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    fx.edit_state(|state| state.phase = PhaseKind::Test);
    force(&fx, PhaseName::Build, "flaky runner");
    let changed = PHASE_TOML.replace("echo ok", "echo changed");
    fx.write("phase.toml", &changed);
    fx.commit("change the live check");
    accept(&fx, "new live check");

    let set_line = "Bypassed: set --force TEST -> BUILD (flaky runner)";
    let config_line = "Accepted phase.toml: live_check_cmd (new live check)";
    let status = status_run_in(&fx.repo(), &todo).unwrap();
    assert!(status.human.contains(set_line), "{}", status.human);
    assert!(status.human.contains(config_line), "{}", status.human);
    let listed = &status.data["bypassed"];
    assert_eq!(listed[0]["action"], "set --force");
    assert_eq!(listed[0]["reason"], "flaky runner");
    assert_eq!(listed[1]["action"], "config accept");
    assert_eq!(listed[1]["changes"], json!(["live_check_cmd"]));

    let (human, data) = advance_to_done(&fx, &todo);
    assert!(human.contains(set_line), "{human}");
    assert!(human.contains(config_line), "{human}");
    assert_eq!(data["bypassed"].as_array().unwrap().len(), 2);
}

#[test]
fn a_config_accept_after_the_cycle_before_counts_for_the_next_one() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    force(&fx, PhaseName::Done, "first cycle");
    accept(&fx, "between cycles");
    start(&fx, &todo, &[], &[]).unwrap();

    let status = status_run_in(&fx.repo(), &todo).unwrap();

    assert!(
        status.human.contains("(between cycles)"),
        "{}",
        status.human
    );
    assert!(!status.human.contains("first cycle"), "{}", status.human);
}

#[test]
fn a_cycle_without_a_loosened_rule_shows_nothing() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();

    let status = status_run_in(&fx.repo(), &todo).unwrap();
    assert!(!status.human.contains("Bypassed:"), "{}", status.human);
    assert_eq!(status.data["bypassed"], json!([]));

    let (human, data) = advance_to_done(&fx, &todo);
    assert!(!human.contains("Bypassed:"), "{human}");
    assert!(!human.contains("Accepted phase.toml"), "{human}");
    assert_eq!(data["bypassed"], json!([]));
}

#[test]
fn an_old_entry_without_a_reason_is_shown_without_one() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    let entry = JournalEntry::new("owner", "set", json!({"from": "TEST", "to": "BUILD"}));
    fx.store()
        .mutate_locked_with_journal(entry, |_| Ok(()))
        .unwrap();

    let status = status_run_in(&fx.repo(), &todo).unwrap();

    assert!(
        status
            .human
            .lines()
            .any(|line| line == "Bypassed: set --force TEST -> BUILD"),
        "{}",
        status.human
    );
    assert_eq!(status.data["bypassed"][0]["reason"], Value::Null);
}
