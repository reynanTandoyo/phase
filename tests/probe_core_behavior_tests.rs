//! Integration tests for `phase run probe` (T-319, DEC-076, GitHub #34).

#[path = "support/probe.rs"]
mod support;

use phase::accepted;
use phase::error::EXIT_REFUSED;
use phase::gates::{self};
use phase::git::normalize_path;
use phase::integrity;
use phase::state::{DispatchRecord, JournalEntry, PhaseKind};
use serde_json::json;
use std::fs;
use std::path::Path;
use support::*;
use tempfile::TempDir;

// ------------------------------------------------------------------ core behavior

#[test]
fn build_command_runs_in_code_and_writes_no_stamp_or_run_record() {
    let env = Env::new(PhaseKind::Code, DEFAULT_TOML);
    let before = env.state();

    // `cargo build` is blocked directly in CODE by the Rust preset, but allowed
    // through `phase run probe` as long as it does not contain `build_cmd`
    // (`cargo build --release`).
    let report = env
        .run(
            "check cargo build options in CODE",
            vec!["cargo".to_owned(), "build".to_owned(), "--help".to_owned()],
        )
        .expect("build command should run via probe in CODE");
    assert_eq!(report.command, "run probe");
    assert_eq!(report.data["target"], "probe");
    assert_eq!(report.data["outcome"], "pass");
    assert_eq!(report.data["exit_code"], 0);
    assert_eq!(report.data["command"], "cargo build --help");
    assert_eq!(report.data["reason"], "check cargo build options in CODE");
    assert_eq!(report.data["agent"], "orchestrator");
    assert_eq!(report.data["number"], 1);
    assert_eq!(report.data["limit"], 5);
    assert!(report.data["duration_ms"].is_u64());
    assert!(report.human.contains("No stamp was recorded"));

    let after = env.state();
    assert_eq!(after.phase, PhaseKind::Code);
    assert_eq!(after.probes_used, 1);
    assert_eq!(after.test_stamp, before.test_stamp);
    assert_eq!(after.build_stamp, before.build_stamp);
    assert_eq!(after.live_stamp, before.live_stamp);
    assert!(after.runs.is_empty());
    assert!(after.after_cycle.is_empty());
    integrity::verify(&env.store).unwrap();

    let entries = env.probe_entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].agent, "orchestrator");
    assert_eq!(entries[0].details["command"], "cargo build --help");
    assert_eq!(
        entries[0].details["reason"],
        "check cargo build options in CODE"
    );
    assert_eq!(entries[0].details["outcome"], "pass");
    assert!(entries[0].details.get("task").is_none());
}

#[test]
fn probe_runs_in_test_and_changes_no_stamp_or_gate() {
    let env = Env::new(PhaseKind::Test, DEFAULT_TOML);
    let config = accepted::load_accepted(&env.repo).unwrap().unwrap();

    // Before the probe, TEST -> BUILD is refused because there is no test stamp.
    let blockers_before =
        gates::check_advance(&env.state(), &config, &env.repo, &NoTasks, &NoTasks).unwrap();
    assert!(!blockers_before.is_empty());

    let report = env
        .run("measure helper work in TEST", helper_cmd(&["work"]))
        .expect("probe should run in TEST");
    assert_eq!(report.data["phase"], "TEST");
    assert_eq!(report.data["outcome"], "pass");

    let after = env.state();
    assert_eq!(after.phase, PhaseKind::Test);
    assert_eq!(after.probes_used, 1);
    assert!(after.test_stamp.is_none());
    assert!(after.build_stamp.is_none());
    assert!(after.live_stamp.is_none());
    assert!(after.runs.is_empty());

    // After the probe, TEST -> BUILD is still blocked by the exact same missing stamp.
    let blockers_after =
        gates::check_advance(&after, &config, &env.repo, &NoTasks, &NoTasks).unwrap();
    assert_eq!(blockers_after, blockers_before);

    let entry = env.probe_entries().pop().unwrap();
    assert!(entry.details["duration_ms"].is_u64());
    #[cfg(windows)]
    {
        assert!(entry.details["cpu_ms"].is_u64(), "{}", entry.details);
        assert!(
            entry.details["peak_memory_bytes"].as_u64().unwrap_or(0) > 0,
            "{}",
            entry.details
        );
    }
    integrity::verify(&env.store).unwrap();
}

#[test]
fn probe_refuses_phases_other_than_code_and_test() {
    for phase in [
        PhaseKind::Off,
        PhaseKind::Build,
        PhaseKind::LiveTest,
        PhaseKind::Done,
    ] {
        let env = Env::new(phase, DEFAULT_TOML);
        let journal_before = env.store.read_journal().unwrap().len();
        let err = env
            .run("measure something", helper_cmd(&["ok"]))
            .expect_err(&format!("phase {phase} should refuse probe"));
        assert_eq!(err.code(), "gate_refused", "{phase}: {err}");
        assert_eq!(err.exit_code(), EXIT_REFUSED);
        assert!(
            err.to_string().contains(phase.as_str()),
            "{phase}: message should name current phase: {err}"
        );
        assert!(err.hint().is_some(), "{phase}: should explain why");
        assert_eq!(env.state().probes_used, 0);
        assert_eq!(env.store.read_journal().unwrap().len(), journal_before);
    }
}

#[test]
fn probe_runs_in_the_folder_it_was_started_in_from_main_and_worktree() {
    let env = Env::new(PhaseKind::Code, DEFAULT_TOML);

    // 1. Subdirectory of the main checkout.
    let main_sub = env.repo.root().join("crates").join("sub");
    fs::create_dir_all(&main_sub).unwrap();
    let main_cwd_file = env.repo.root().join("main-cwd.txt");
    env.run_in_dir(
        &main_sub,
        "check subdir cwd",
        helper_cmd(&["cwd", &main_cwd_file.display().to_string()]),
    )
    .expect("probe in subdir should succeed");
    let recorded_main_cwd = normalize_path(Path::new(
        fs::read_to_string(&main_cwd_file).unwrap().trim(),
    ));
    assert_eq!(recorded_main_cwd, normalize_path(&main_sub));

    // 2. Linked task worktree with a matching dispatch record.
    let wt_parent = TempDir::new().unwrap();
    let wt_root = wt_parent.path().join("t-319-wt");
    git(
        env.repo.root(),
        &[
            "worktree",
            "add",
            "-b",
            "feature/t-319",
            &wt_root.display().to_string(),
        ],
    );
    let wt_sub = wt_root.join("nested");
    fs::create_dir_all(&wt_sub).unwrap();

    env.store
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "dispatch", json!({})),
            |state| {
                state.dispatches.push(DispatchRecord {
                    task_id: "T-319".to_owned(),
                    level: 3,
                    runner: "antigravity".to_owned(),
                    model: "gemini-4-neon-xhigh".to_owned(),
                    effort: "default".to_owned(),
                    agent_name: "phase-T-319-antigravity".to_owned(),
                    at: "2026-12-26T09:05:00Z".to_owned(),
                    fallback_reason: None,
                    worktree_path: Some(wt_root.display().to_string()),
                    branch: Some("feature/t-319".to_owned()),
                    unconfirmed: false,
                });
                Ok(())
            },
        )
        .unwrap();

    let wt_cwd_file = wt_parent.path().join("wt-cwd.txt");
    let report = env
        .run_in_dir(
            &wt_sub,
            "measure in task worktree",
            helper_cmd(&["cwd", &wt_cwd_file.display().to_string()]),
        )
        .expect("probe in task worktree should succeed");
    let recorded_wt_cwd =
        normalize_path(Path::new(fs::read_to_string(&wt_cwd_file).unwrap().trim()));
    assert_eq!(recorded_wt_cwd, normalize_path(&wt_sub));
    assert_eq!(report.data["agent"], "phase-T-319-antigravity");
    assert_eq!(report.data["task"], "T-319");

    let entries = env.probe_entries();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].agent, "phase-T-319-antigravity");
    assert_eq!(entries[1].details["task"], "T-319");
    assert_eq!(env.state().probes_used, 2);
    integrity::verify(&env.store).unwrap();
}
