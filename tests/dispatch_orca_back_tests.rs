//! Integration tests for `phase dispatch` and `phase model` (T-042; DEC-016,

#[path = "support/dispatch_1.rs"]
mod support1;
#[path = "support/dispatch_2.rs"]
mod support2;

use phase::cli::{DispatchArgs, Runner as CliRunner};
use phase::cmd::dispatch::{Dispatch, run_in};
use phase::error::EXIT_USAGE;
use phase::integrity;
use phase::runner::RunOptions;
use support1::*;
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Balancing and fallback
// ---------------------------------------------------------------------------

#[test]
fn two_dispatches_of_one_level_are_balanced_across_runners() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", Some(3)),
        task("T-002", "open", Some(3)),
    ]);
    fx.start(&todo, &[]);

    let first = dispatch(&fx, &todo, &orca, "T-001", None).unwrap();
    let second = dispatch(&fx, &todo, &orca, "T-002", None).unwrap();

    assert_eq!(first.data["record"]["runner"], "claude");
    assert_eq!(second.data["record"]["runner"], "antigravity");
    let launches = orca.launches();
    assert_eq!(launches.len(), 2, "{launches:?}");
    assert!(
        launches[0].contains("--agent claude --model claude-opus-5-6 --effort high"),
        "{launches:?}"
    );
    assert!(
        launches[1].contains("--agent antigravity --model gemini-4-neon --effort medium"),
        "{launches:?}"
    );

    let runners: Vec<String> = fx
        .state()
        .dispatches
        .iter()
        .map(|record| record.runner.clone())
        .collect();
    assert_eq!(runners, vec!["claude", "antigravity"]);
}

#[test]
fn a_failed_launch_falls_back_to_the_next_runner_and_is_journaled() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    orca.fail("claude");
    let todo = FakeTodo::with(&[task("T-003", "open", Some(3))]);
    fx.start(&todo, &[]);

    let report = dispatch(&fx, &todo, &orca, "T-003", None).unwrap();

    let launches = orca.launches();
    assert_eq!(launches.len(), 2, "{launches:?}");
    assert!(launches[0].contains("--agent claude"), "{launches:?}");
    assert!(launches[1].contains("--agent antigravity"), "{launches:?}");

    let state = fx.state();
    assert_eq!(state.dispatches.len(), 1);
    let record = &state.dispatches[0];
    assert_eq!(record.runner, "antigravity");
    assert_eq!(record.agent_name, "phase-T-003-antigravity");
    let reason = record.fallback_reason.as_deref().unwrap_or_default();
    assert!(reason.contains("claude"), "{reason}");
    assert!(reason.contains("launch failed for claude"), "{reason}");

    let failed = report.data["failed_attempts"].as_array().unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0]["runner"], "claude");

    let journal = fx.journal();
    let fallback = journal
        .iter()
        .find(|entry| entry.action == "dispatch_fallback")
        .expect("a dispatch_fallback entry");
    assert_eq!(fallback.details["runner"], "claude");
    assert_eq!(fallback.details["next_runner"], "antigravity");
    assert!(
        fallback.details["error"]
            .as_str()
            .unwrap()
            .contains("launch failed for claude")
    );
    let actions = journal_actions(&fx);
    let fallback_at = actions.iter().position(|a| a == "dispatch_fallback");
    let dispatch_at = actions.iter().position(|a| a == "dispatch");
    assert!(fallback_at < dispatch_at, "{actions:?}");
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn a_runner_orca_does_not_list_falls_back_without_a_launch() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    orca.set_installed(r#"{"ok":true,"result":{"agents":[{"id":"claude","name":"Claude"}]}}"#);
    let todo = FakeTodo::with(&[task("T-002", "open", Some(2))]);
    fx.start(&todo, &[]);

    let report = dispatch(&fx, &todo, &orca, "T-002", Some(CliRunner::Antigravity)).unwrap();

    assert_eq!(report.data["record"]["runner"], "claude");
    let launches = orca.launches();
    assert_eq!(launches.len(), 1, "{launches:?}");
    assert!(launches[0].contains("--agent claude"), "{launches:?}");
    let reason = fx.state().dispatches[0]
        .fallback_reason
        .clone()
        .unwrap_or_default();
    assert!(reason.contains("antigravity"), "{reason}");
    assert!(reason.contains("orca agent installed"), "{reason}");
    assert!(journal_actions(&fx).contains(&"dispatch_fallback".to_string()));
}

#[test]
fn installed_runners_in_text_form_are_understood() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    orca.set_installed("claude               Claude\nantigravity          Antigravity");
    let todo = FakeTodo::with(&[task("T-002", "open", Some(2))]);
    fx.start(&todo, &[]);

    let report = dispatch(&fx, &todo, &orca, "T-002", Some(CliRunner::Antigravity)).unwrap();

    assert_eq!(report.data["record"]["runner"], "antigravity");
    assert!(
        report.data["failed_attempts"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn when_every_runner_fails_dispatch_refuses_listing_each_error() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    orca.fail("claude");
    orca.fail("antigravity");
    let todo = FakeTodo::with(&[task("T-004", "open", Some(4))]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-004", None));

    assert_refused(&error, "no worker could be started for T-004");
    let message = error.to_string();
    assert!(message.contains("claude claude-fable-5-2"), "{message}");
    assert!(
        message.contains("antigravity gemini-4-neon-xhigh"),
        "{message}"
    );
    assert!(message.contains("launch failed for claude"), "{message}");
    assert!(
        message.contains("launch failed for antigravity"),
        "{message}"
    );
    assert!(fx.state().dispatches.is_empty());
    let fallbacks = journal_actions(&fx)
        .into_iter()
        .filter(|action| action == "dispatch_fallback")
        .count();
    assert_eq!(fallbacks, 2);
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn without_orca_dispatch_refuses_with_an_install_hint() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    let empty = TempDir::new().unwrap();
    let args = DispatchArgs {
        id: "T-001".to_string(),
        runner: None,
        again: false,
    };
    let options = RunOptions::new().env("PATH", empty.path().as_os_str());

    let error = refusal(run_in(
        &Dispatch::Dispatch(&args),
        &fx.repo(),
        &todo,
        &options,
    ));

    assert_eq!(error.code(), "prereq_missing", "{error}");
    assert_eq!(error.exit_code(), EXIT_USAGE);
    assert!(error.to_string().contains("Orca"), "{error}");
    assert!(error.hint().unwrap_or_default().contains("install Orca"));
    assert!(fx.state().dispatches.is_empty());
}

#[test]
fn custom_launch_template_dispatches_without_orca_on_path() {
    let config = format!(
        "{}\n[runners.claude]\nlaunch = \"echo launched {{runner}} {{model}} {{id}}\"\n",
        default_phase_toml()
    );
    let fx = Fixture::with_config(&config);
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    let empty = TempDir::new().unwrap();
    let args = DispatchArgs {
        id: "T-001".to_string(),
        runner: None,
        again: false,
    };
    let options = RunOptions::new().env("PATH", empty.path().as_os_str());

    let report = run_in(&Dispatch::Dispatch(&args), &fx.repo(), &todo, &options).unwrap();

    assert_eq!(report.data["record"]["runner"], "claude");
    assert_eq!(report.data["record"]["model"], "claude-haiku-5-5");
    assert!(report.data["orca_dispatch_id"].is_null());
    assert!(!report.human.contains("Orca dispatch:"), "{}", report.human);
    assert_eq!(fx.state().dispatches.len(), 1);
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn mixed_launchers_without_orca_dispatch_to_the_custom_runner() {
    // Level 3 lists claude (default Orca template) and antigravity (custom
    // launch); with Orca off PATH the custom runner still starts (DEC-025).
    let config = format!(
        "{}\n[runners.antigravity]\nlaunch = \"echo launched antigravity {{id}}\"\n",
        default_phase_toml()
    );
    let fx = Fixture::with_config(&config);
    let todo = FakeTodo::with(&[task("T-003", "open", Some(3))]);
    fx.start(&todo, &[]);
    let empty = TempDir::new().unwrap();
    let args = DispatchArgs {
        id: "T-003".to_string(),
        runner: Some(CliRunner::Claude),
        again: false,
    };
    let options = RunOptions::new().env("PATH", empty.path().as_os_str());

    let report = run_in(&Dispatch::Dispatch(&args), &fx.repo(), &todo, &options).unwrap();

    assert_eq!(report.data["record"]["runner"], "antigravity");
    assert_eq!(
        report.data["record"]["agent_name"],
        "phase-T-003-antigravity"
    );
    assert!(report.data["orca_dispatch_id"].is_null());
    let failed = report.data["failed_attempts"].as_array().unwrap();
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0]["runner"], "claude");
    let err = failed[0]["error"].as_str().unwrap();
    assert!(err.contains("Orca is not available"), "{err}");
    assert!(err.contains("not found on PATH"), "{err}");

    let reason = fx.state().dispatches[0]
        .fallback_reason
        .clone()
        .unwrap_or_default();
    assert!(reason.contains("claude"), "{reason}");
    assert!(reason.contains("Orca is not available"), "{reason}");
    let journal = fx.journal();
    let fallback = journal
        .iter()
        .find(|entry| entry.action == "dispatch_fallback")
        .expect("a dispatch_fallback entry");
    assert_eq!(fallback.details["runner"], "claude");
    assert_eq!(fallback.details["next_runner"], "antigravity");
    let actions = journal_actions(&fx);
    let fallback_at = actions.iter().position(|a| a == "dispatch_fallback");
    let dispatch_at = actions.iter().position(|a| a == "dispatch");
    assert!(fallback_at < dispatch_at, "{actions:?}");
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn all_default_launchers_without_orca_keep_the_prereq_missing_refusal() {
    // Level 3 has two default-template runners: no custom launcher to fall
    // back to, so the Orca error is returned unchanged.
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-003", "open", Some(3))]);
    fx.start(&todo, &[]);
    let empty = TempDir::new().unwrap();
    let args = DispatchArgs {
        id: "T-003".to_string(),
        runner: None,
        again: false,
    };
    let options = RunOptions::new().env("PATH", empty.path().as_os_str());

    let error = refusal(run_in(
        &Dispatch::Dispatch(&args),
        &fx.repo(),
        &todo,
        &options,
    ));

    assert_eq!(error.code(), "prereq_missing", "{error}");
    assert_eq!(error.exit_code(), EXIT_USAGE);
    assert!(
        error.to_string().contains("Orca is not available"),
        "{error}"
    );
    assert!(error.hint().unwrap_or_default().contains("install Orca"));
    assert!(fx.state().dispatches.is_empty());
    assert!(!journal_actions(&fx).contains(&"dispatch_fallback".to_string()));
}

#[test]
fn custom_installed_check_exit_one_falls_back_without_orca() {
    let config = format!(
        "{}\n[runners.claude]\nlaunch = \"echo launched claude {{id}}\"\ninstalled_check = \"exit 1\"\n\n[runners.antigravity]\nlaunch = \"echo launched antigravity {{id}}\"\ninstalled_check = \"exit 0\"\n",
        default_phase_toml()
    );
    let fx = Fixture::with_config(&config);
    let todo = FakeTodo::with(&[task("T-003", "open", Some(3))]);
    fx.start(&todo, &[]);
    let empty = TempDir::new().unwrap();
    let args = DispatchArgs {
        id: "T-003".to_string(),
        runner: None,
        again: false,
    };
    let options = RunOptions::new().env("PATH", empty.path().as_os_str());

    let report = run_in(&Dispatch::Dispatch(&args), &fx.repo(), &todo, &options).unwrap();

    assert_eq!(report.data["record"]["runner"], "antigravity");
    assert_eq!(
        report.data["record"]["agent_name"],
        "phase-T-003-antigravity"
    );
    assert!(report.data["orca_dispatch_id"].is_null());
    let failed = report.data["failed_attempts"].as_array().unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0]["runner"], "claude");
    let err = failed[0]["error"].as_str().unwrap();
    assert!(err.contains("installed_check"), "{err}");
    assert!(err.contains("exited with code 1"), "{err}");

    let reason = fx.state().dispatches[0]
        .fallback_reason
        .clone()
        .unwrap_or_default();
    assert!(reason.contains("claude"), "{reason}");
    assert!(reason.contains("installed_check"), "{reason}");
    let actions = journal_actions(&fx);
    let fallback_at = actions.iter().position(|a| a == "dispatch_fallback");
    let dispatch_at = actions.iter().position(|a| a == "dispatch");
    assert!(fallback_at < dispatch_at, "{actions:?}");
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn custom_installed_check_failure_for_all_candidates_refuses_without_orca_hint() {
    let config = format!(
        "{}\n[runners.claude]\nlaunch = \"echo launched claude {{id}}\"\ninstalled_check = \"exit 1\"\n",
        default_phase_toml()
    );
    let fx = Fixture::with_config(&config);
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    let empty = TempDir::new().unwrap();
    let args = DispatchArgs {
        id: "T-001".to_string(),
        runner: None,
        again: false,
    };
    let options = RunOptions::new().env("PATH", empty.path().as_os_str());

    let error = refusal(run_in(
        &Dispatch::Dispatch(&args),
        &fx.repo(),
        &todo,
        &options,
    ));

    assert_refused(&error, "no worker could be started for T-001");
    assert!(error.to_string().contains("installed_check"), "{error}");
    assert!(!error.hint().unwrap_or_default().contains("orca"));
    assert!(fx.state().dispatches.is_empty());
}

// ---------------------------------------------------------------------------
// Refusals
// ---------------------------------------------------------------------------

#[test]
fn level_5_is_refused_without_calling_orca() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-005", "open", Some(5))]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-005", None));

    assert_refused(&error, "must be split");
    assert_eq!(error.hint(), Some("todo split T-005"));
    assert!(orca.calls().is_empty(), "{:?}", orca.calls());
    assert!(fx.state().dispatches.is_empty());
}
