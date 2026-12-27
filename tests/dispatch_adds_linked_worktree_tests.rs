//! Integration tests for `phase dispatch` and `phase model` (T-042; DEC-016,

#[path = "support/dispatch_1.rs"]
mod support1;
#[path = "support/dispatch_2.rs"]
mod support2;

use phase::cli::DispatchArgs;
use phase::cmd::dispatch::{Dispatch, run_in};
use phase::runner::RunOptions;
use std::fs;
use std::path::PathBuf;
use support1::*;
use tempfile::TempDir;

/// The worktree path (canonicalized) and branch the only dispatch recorded.
fn recorded_worktree(fx: &Fixture) -> (Option<PathBuf>, Option<String>) {
    let state = fx.state();
    let record = &state.dispatches[0];
    (
        record
            .worktree_path
            .as_deref()
            .map(|path| fs::canonicalize(path).unwrap()),
        record.branch.clone(),
    )
}

#[test]
fn a_custom_launchers_worktree_is_recorded_by_its_branch_last_segment() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    let worktree = add_worktree(&fx, "wt-t-001", "feat/t-001");

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let (path, branch) = recorded_worktree(&fx);
    assert_eq!(path, Some(fs::canonicalize(&worktree).unwrap()));
    assert_eq!(branch.as_deref(), Some("feat/t-001"));
}

#[test]
fn the_branch_segment_match_ignores_case() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    let worktree = add_worktree(&fx, "wt-upper", "feat/T-001");

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let (path, branch) = recorded_worktree(&fx);
    assert_eq!(path, Some(fs::canonicalize(&worktree).unwrap()));
    assert_eq!(branch.as_deref(), Some("feat/T-001"));
}

#[test]
fn a_folder_name_match_wins_over_a_branch_match() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    add_worktree(&fx, "wt-by-branch", "feat/t-001");
    let by_folder = add_worktree(&fx, "t-001", "feat/other");

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let (path, branch) = recorded_worktree(&fx);
    assert_eq!(path, Some(fs::canonicalize(&by_folder).unwrap()));
    assert_eq!(branch.as_deref(), Some("feat/other"));
}

#[test]
fn near_miss_worktree_names_are_not_recorded() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    add_worktree(&fx, "wt-longer", "feat/t-0011");
    add_worktree(&fx, "wt-prefixed", "feat/xt-001");
    add_worktree(&fx, "wt-nested", "feat/t-001/extra");
    add_worktree(&fx, "t-001-extra", "feat/t-001-extra");

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    assert_eq!(recorded_worktree(&fx), (None, None));
}

#[test]
fn dispatch_again_without_a_receipt_records_the_numbered_second_worktree() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    let first = add_worktree(&fx, "t-001", "t-001");

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    // Orca creates `<id_lower>-2` on a second dispatch while the first worktree still exists (#21).
    let second = add_worktree(&fx, "t-001-2", "t-001-2");
    dispatch_with(&fx, &todo, &orca, "T-001", None, true).unwrap();

    let state = fx.state();
    assert_eq!(state.dispatches.len(), 2);
    assert_eq!(
        state.dispatches[0]
            .worktree_path
            .as_deref()
            .map(|path| fs::canonicalize(path).unwrap()),
        Some(fs::canonicalize(&first).unwrap())
    );
    assert_eq!(state.dispatches[0].branch.as_deref(), Some("t-001"));
    assert_eq!(
        state.dispatches[1]
            .worktree_path
            .as_deref()
            .map(|path| fs::canonicalize(path).unwrap()),
        Some(fs::canonicalize(&second).unwrap())
    );
    assert_eq!(state.dispatches[1].branch.as_deref(), Some("t-001-2"));
}

#[test]
fn dispatch_again_records_a_recreated_worktree_with_the_same_folder_name() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    let same_folder = fx._tmp.path().join("t-001");
    orca.on_launch_add_worktree(&fx.root, &same_folder, "user/t-001");
    let first_report = dispatch(&fx, &todo, &orca, "T-001", None).unwrap();
    assert!(first_report.data["warning"].is_null());
    assert!(
        !first_report.human.contains("warning:"),
        "{}",
        first_report.human
    );

    // Remove the first worktree and branch before dispatching again.
    git(
        &fx.root,
        &[
            "worktree",
            "remove",
            "--force",
            same_folder.to_str().unwrap(),
        ],
    );
    git(&fx.root, &["branch", "-D", "user/t-001"]);

    // Orca creates the same folder again during `dispatch --again`.
    orca.on_launch_add_worktree(&fx.root, &same_folder, "user/t-001-retry");
    let second_report = dispatch_with(&fx, &todo, &orca, "T-001", None, true).unwrap();

    let state = fx.state();
    assert_eq!(state.dispatches.len(), 2);
    assert_eq!(
        state.dispatches[1]
            .worktree_path
            .as_deref()
            .map(|path| fs::canonicalize(path).unwrap()),
        Some(fs::canonicalize(&same_folder).unwrap())
    );
    assert_eq!(
        state.dispatches[1].branch.as_deref(),
        Some("user/t-001-retry")
    );
    assert!(second_report.data["warning"].is_null());
    assert!(
        !second_report.human.contains("warning:"),
        "{}",
        second_report.human
    );
}

#[test]
fn dispatch_again_while_old_worktree_exists_records_the_new_numbered_worktree() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    let first = fx._tmp.path().join("t-001");
    orca.on_launch_add_worktree(&fx.root, &first, "user/t-001");
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    // The first worktree still exists; the second launch creates `<id>-2`.
    let second = fx._tmp.path().join("t-001-2");
    orca.on_launch_add_worktree(&fx.root, &second, "user/t-001-2");
    dispatch_with(&fx, &todo, &orca, "T-001", None, true).unwrap();

    let state = fx.state();
    assert_eq!(state.dispatches.len(), 2);
    assert_eq!(
        state.dispatches[0]
            .worktree_path
            .as_deref()
            .map(|path| fs::canonicalize(path).unwrap()),
        Some(fs::canonicalize(&first).unwrap())
    );
    assert_eq!(state.dispatches[0].branch.as_deref(), Some("user/t-001"));
    assert_eq!(
        state.dispatches[1]
            .worktree_path
            .as_deref()
            .map(|path| fs::canonicalize(path).unwrap()),
        Some(fs::canonicalize(&second).unwrap())
    );
    assert_eq!(state.dispatches[1].branch.as_deref(), Some("user/t-001-2"));
}

#[test]
fn a_worktree_that_appeared_during_launch_wins_over_a_preexisting_one() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    // A matching folder already exists before the launch.
    add_worktree(&fx, "t-001", "feat/old");
    // During launch, a new worktree appears matching by branch.
    let appeared = fx._tmp.path().join("wt-fresh");
    orca.on_launch_add_worktree(&fx.root, &appeared, "feat/t-001");

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let (path, branch) = recorded_worktree(&fx);
    assert_eq!(path, Some(fs::canonicalize(&appeared).unwrap()));
    assert_eq!(branch.as_deref(), Some("feat/t-001"));
}

#[test]
fn default_launcher_warns_when_no_worktree_is_found() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    let report = dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    assert_eq!(recorded_worktree(&fx), (None, None));
    assert!(
        report.human.contains("warning:"),
        "expected a warning in human report: {}",
        report.human
    );
    assert!(
        report.human.contains("phase land"),
        "expected `phase land` in warning: {}",
        report.human
    );
    let warning = report.data["warning"].as_str().unwrap_or_default();
    assert!(warning.contains("phase land"), "{warning}");
}

#[test]
fn custom_launcher_does_not_warn_when_no_worktree_is_found() {
    let config = format!(
        "{}\n[runners.claude]\nlaunch = \"echo launched {{runner}} {{id}}\"\n",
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

    assert_eq!(recorded_worktree(&fx), (None, None));
    assert!(report.data["warning"].is_null());
    assert!(!report.human.contains("warning:"), "{}", report.human);
}
