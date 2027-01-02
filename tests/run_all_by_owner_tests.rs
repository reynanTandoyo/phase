//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::cli::{RunArgs, RunTarget, RunTestArgs};
use phase::cmd::run::{run_as_owner_with_verifier, run_with_verifier};
use phase::integrity;
use phase::select::mark::root_key;
use phase::state::{StampOutcome, TestRule};
use serde_json::json;
use std::fs;
use std::path::Path;
use support1::*;
use support2::*;

// ----------------------------------------- phase run test --all (T-336, DEC-079)

fn run_test_all_args(alone: bool) -> RunArgs {
    RunArgs {
        target: RunTarget::Test(RunTestArgs {
            alone,
            all: true,
            reason: None,
        }),
        no_wait: false,
        priority: None,
    }
}

fn whole_mark_line(root: &Path, stack: &str, flag: &str, units: usize, picked: &[&str]) -> String {
    let line = json!({
        "root": root_key(root),
        "all": flag == "--all",
        "audit": flag == "--audit",
        "traced": true,
        "stacks": { stack: {
            "units": units,
            "picked": picked.len(),
            "skipped": units - picked.len(),
            "picked_ids": picked,
        }},
    });
    format!("{line}\n")
}

/// Commits a check script that visibly mentions `phase test-changed` (on an
/// unused branch), records `PHASE_TEST_ALL` to `.git/saw_all`, and forwards
/// `.git/marks` to `PHASE_TEST_SELECTION_PATH`. Returns the command to put in
/// `test_cmd`.
fn commit_mark_script(env: &TestRepo) -> &'static str {
    let (script, text, cmd) = if cfg!(windows) {
        (
            "check.cmd",
            "@echo off\r\nif defined PHASE_TEST_NEVER phase test-changed\r\necho [%PHASE_TEST_ALL%]> .git\\saw_all\r\nif exist .git\\marks type .git\\marks >> \"%PHASE_TEST_SELECTION_PATH%\"\r\nexit /b 0\r\n",
            ".\\check.cmd",
        )
    } else {
        (
            "check.sh",
            "if [ -n \"$PHASE_TEST_NEVER\" ]; then phase test-changed; fi\nprintf '[%s]\n' \"$PHASE_TEST_ALL\" > .git/saw_all\nif [ -f .git/marks ]; then cat .git/marks >> \"$PHASE_TEST_SELECTION_PATH\"; fi\nexit 0\n",
            "sh ./check.sh",
        )
    };
    env.commit_file(script, text, "mark script");
    cmd
}

#[test]
fn run_test_all_by_owner_is_exempt_from_whole_check_and_stamps_head() {
    let env = TestRepo::new();
    env.commit_file("web/package.json", "{\"name\":\"demo\"}\n", "js project");
    env.commit_file("web/a.test.js", "export {};\n", "js test");
    env.commit_file(
        "api/pyproject.toml",
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        "python project",
    );
    env.commit_file(
        "api/tests/test_a.py",
        "def test_a():\n    assert True\n",
        "python test",
    );
    let cmd = commit_mark_script(&env);
    env.accept_test_cmd(cmd, "");
    env.enter_test_with_cycle_task();
    env.set_state(|s| s.test_rule = Some(TestRule::default()));

    let root = env.repo.root();
    env.write_marks(
        "marks",
        &[
            whole_mark_line(root, "js", "--all", 2, &["j1", "j2"]),
            whole_mark_line(root, "python", "--all", 3, &["p1", "p2", "p3"]),
        ],
    );

    // Owner's `phase run test --all --alone` passes, sets PHASE_TEST_ALL=1,
    // records `all: true` in report and journal (actor "owner"), and stamps HEAD.
    let report = run_as_owner_with_verifier(
        &run_test_all_args(true),
        &env.ctx(),
        &FakeWave::passing(0, &[]),
    )
    .unwrap();

    assert_eq!(report.data["all"], true);
    assert_eq!(report.data["selection"]["all"], true);
    assert!(
        report
            .human
            .contains("tests: 5 of 5 picked, 0 skipped (all tests)"),
        "{}",
        report.human
    );
    let saw_all = fs::read_to_string(root.join(".git/saw_all")).unwrap();
    assert_eq!(saw_all.trim(), "[1]");

    let entry = last_journal_entry(&env, "run_test");
    assert_eq!(entry["agent"], "owner");
    assert_eq!(entry["details"]["all"], true);
    assert_eq!(entry["details"]["selection"]["all"], true);

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.test_stamp.expect("owner --all run must stamp HEAD");
    assert_eq!(stamp.outcome, StampOutcome::Pass);
    assert_eq!(stamp.sha, env.repo.head_sha().unwrap());
    assert!(state.runs.test.unwrap().selection.unwrap().all);
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn test_cmd_with_all_or_audit_still_gets_no_stamp_even_with_run_test_all() {
    for flag in ["--all", "--audit"] {
        // Direct `test_cmd = "phase test-changed --all|--audit"` is refused
        // before running, even when the owner asks for `--all`.
        let env = TestRepo::new();
        env.commit_file("package.json", "{\"name\":\"demo\"}\n", "js project");
        env.commit_file("a.test.js", "export {};\n", "js test");
        let whole_cmd = format!("phase test-changed {flag}");
        env.accept_test_cmd(&whole_cmd, "");
        env.enter_test_with_cycle_task();
        env.set_state(|s| s.test_rule = Some(TestRule::default()));

        let err = run_as_owner_with_verifier(
            &run_test_all_args(false),
            &env.ctx(),
            &FakeWave::passing(0, &[]),
        )
        .unwrap_err();
        assert_eq!(err.code(), "gate_refused");
        assert!(err.to_string().contains(&whole_cmd), "{err}");
        assert!(env.store.read_unlocked().unwrap().test_stamp.is_none());

        // A script that runs `--all` or `--audit` during a normal `phase run test`
        // (without `--all`) still gets no stamp.
        let env = TestRepo::new();
        env.commit_file("package.json", "{\"name\":\"demo\"}\n", "js project");
        env.commit_file("a.test.js", "export {};\n", "js test");
        let cmd = commit_mark_script(&env);
        env.accept_test_cmd(cmd, "");
        env.enter_test_with_cycle_task();
        env.set_state(|s| s.test_rule = Some(TestRule::default()));
        env.write_marks(
            "marks",
            &[whole_mark_line(env.repo.root(), "js", flag, 1, &["j1"])],
        );

        let err = run_with_verifier(&run_test_args(), &env.ctx(), &FakeWave::passing(0, &[]))
            .unwrap_err();
        assert!(
            err.to_string().contains(
                "every test of js ran, because `phase test-changed` ran only with --all or --audit"
            ),
            "{flag}: {err}"
        );
        assert!(env.store.read_unlocked().unwrap().test_stamp.is_none());
    }

    // Even under `phase run test --all`, a script that ran only `--audit`
    // (never `--all`) still gets no stamp.
    let env = TestRepo::new();
    env.commit_file("package.json", "{\"name\":\"demo\"}\n", "js project");
    env.commit_file("a.test.js", "export {};\n", "js test");
    let cmd = commit_mark_script(&env);
    env.accept_test_cmd(cmd, "");
    env.enter_test_with_cycle_task();
    env.set_state(|s| s.test_rule = Some(TestRule::default()));
    env.write_marks(
        "marks",
        &[whole_mark_line(
            env.repo.root(),
            "js",
            "--audit",
            1,
            &["j1"],
        )],
    );

    let err = run_as_owner_with_verifier(
        &run_test_all_args(false),
        &env.ctx(),
        &FakeWave::passing(0, &[]),
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("ran only with --all or --audit"),
        "{err}"
    );
    assert!(env.store.read_unlocked().unwrap().test_stamp.is_none());
}

#[test]
fn run_test_all_still_reports_a_missing_stack_and_writes_no_stamp() {
    let env = TestRepo::new();
    env.commit_file("web/package.json", "{\"name\":\"demo\"}\n", "js project");
    env.commit_file("web/a.test.js", "export {};\n", "js test");
    env.commit_file(
        "api/pyproject.toml",
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        "python project",
    );
    env.commit_file(
        "api/tests/test_a.py",
        "def test_a():\n    assert True\n",
        "python test",
    );
    let cmd = commit_mark_script(&env);
    env.accept_test_cmd(cmd, "");
    env.enter_test_with_cycle_task();
    env.set_state(|s| s.test_rule = Some(TestRule::default()));

    // Only `js` ran with `--all`; `python` did not run at all.
    env.write_marks(
        "marks",
        &[whole_mark_line(env.repo.root(), "js", "--all", 1, &["j1"])],
    );

    let err = run_as_owner_with_verifier(
        &run_test_all_args(false),
        &env.ctx(),
        &FakeWave::passing(0, &[]),
    )
    .unwrap_err();
    assert_eq!(err.code(), "command_failed");
    assert!(
        err.to_string()
            .contains("`phase test-changed` did not run for python"),
        "{err}"
    );
    assert!(
        !err.to_string().contains("every test of js ran"),
        "js ran with --all and must be exempt: {err}"
    );
    let state = env.store.read_unlocked().unwrap();
    assert!(state.test_stamp.is_none());
    let entry = last_journal_entry(&env, "run_test");
    assert_eq!(entry["agent"], "owner");
    assert_eq!(entry["details"]["all"], true);
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_test_all_records_all_without_selection_and_on_stage_failure() {
    let env = TestRepo::new();
    env.accept_test_cmd("exit 0", "");
    env.enter_test_with_cycle_task();

    let report = run_as_owner_with_verifier(
        &run_test_all_args(false),
        &env.ctx(),
        &FakeWave::passing(0, &[]),
    )
    .unwrap();
    assert_eq!(report.data["all"], true);
    assert!(
        report.human.contains("All tests ran (--all)."),
        "{}",
        report.human
    );
    let entry = last_journal_entry(&env, "run_test");
    assert_eq!(entry["agent"], "owner");
    assert_eq!(entry["details"]["all"], true);

    // A failing stage during `--all` still records `all: true` under actor "owner".
    env.write_accepted_config_with_stages("exit 0", &[("lint", "exit 2")]);
    run_as_owner_with_verifier(
        &run_test_all_args(false),
        &env.ctx(),
        &FakeWave::passing(0, &[]),
    )
    .unwrap_err();
    let stage_entry = last_journal_entry(&env, "run_test");
    assert_eq!(stage_entry["agent"], "owner");
    assert_eq!(stage_entry["details"]["all"], true);
    assert_eq!(stage_entry["details"]["failed_stage"], "lint");
}
