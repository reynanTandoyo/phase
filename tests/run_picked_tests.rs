//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::cmd::run::run_with_verifier;
use phase::integrity;
use phase::select::mark::root_key;
use phase::select::rule::TEST_CMD_LINE;
use phase::state::{StampOutcome, TestRule};
use serde_json::json;
use std::fs;
use std::path::Path;
use support1::*;
use support2::*;
use tempfile::TempDir;

// ------------------------------------------------ the picked tests (DEC-079)

/// A command that appends the file `name` of the repository's `.git` folder to
/// the selection file, as a `phase test-changed` in it would do.
fn mark_cmd(name: &str) -> String {
    if cfg!(windows) {
        format!("type .git\\{name} >> \"%PHASE_TEST_SELECTION_PATH%\"")
    } else {
        format!("cat .git/{name} >> \"$PHASE_TEST_SELECTION_PATH\"")
    }
}

/// The line of a traced `phase test-changed` in `root` that found `units` units
/// of `stack` and picked `picked`.
fn mark_line(root: &Path, stack: &str, units: usize, picked: &[&str]) -> String {
    let line = json!({
        "root": root_key(root),
        "all": false,
        "audit": false,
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

#[test]
fn two_calls_for_two_stacks_are_joined_and_other_lines_do_not_count() {
    let env = TestRepo::new();
    let other = TempDir::new().unwrap();
    let root = env.repo.root();
    env.write_marks("first", &[mark_line(root, "rust", 100, &["r1", "r2"])]);
    env.write_marks(
        "second",
        &[
            mark_line(other.path(), "dart", 50, &["d1"]),
            "{\"root\": broken\n".to_owned(),
            mark_line(root, "python", 61, &["p1"]),
        ],
    );
    let separator = if cfg!(windows) { "& " } else { "; " };
    let cmd = [mark_cmd("first"), mark_cmd("second")].join(separator);
    env.accept_test_cmd(&cmd, "");
    env.enter_test_with_cycle_task();

    let report = run_test_report(&env, &FakeWave::passing(0, &[]));

    let expected = json!({
        "all": false,
        "audit": false,
        "traced": true,
        "stacks": {
            "python": { "units": 61, "picked": 1, "skipped": 60 },
            "rust": { "units": 100, "picked": 2, "skipped": 98 },
        },
    });
    assert_eq!(report.data["selection"], expected);
    assert_eq!(last_run_details(&env)["selection"], expected);
    let record = env.store.read_unlocked().unwrap().runs.test.unwrap();
    assert_eq!(json!(record.selection), expected);
    assert!(
        report
            .human
            .lines()
            .any(|line| line == "tests: 3 of 161 picked, 158 skipped"),
        "{}",
        report.human
    );
    integrity::verify(&env.store).unwrap();
    env.assert_no_selection_file();
}

#[test]
fn a_run_without_test_changed_has_no_selection() {
    let env = TestRepo::new();
    env.accept_test_cmd("exit 0", "");
    env.enter_test_with_cycle_task();

    let report = run_test_report(&env, &FakeWave::passing(0, &[]));

    assert!(report.data.get("selection").is_none(), "{}", report.data);
    assert!(!report.human.contains("tests: "), "{}", report.human);
    assert!(last_run_details(&env).get("selection").is_none());
    let raw = fs::read_to_string(env.store.state_path()).unwrap();
    assert!(!raw.contains("selection"), "{raw}");
    env.assert_no_selection_file();
}

#[test]
fn the_second_run_adds_to_the_selection_without_counting_a_unit_twice() {
    let env = TestRepo::new();
    let root = env.repo.root();
    env.write_marks("first", &[mark_line(root, "rust", 10, &["r1", "r2"])]);
    env.write_marks("again", &[mark_line(root, "rust", 10, &["r2", "r3"])]);
    let (first, again) = (mark_cmd("first"), mark_cmd("again"));
    let cmd = if cfg!(windows) {
        format!(
            "if defined PHASE_RETRY_ALONE ({again}& echo PHASE-STEP r2 ok 1) else ({first}& echo PHASE-STEP r2 failed 1& exit 1)"
        )
    } else {
        format!(
            "if [ -n \"$PHASE_RETRY_ALONE\" ]; then {again}; echo PHASE-STEP r2 ok 1; else {first}; echo PHASE-STEP r2 failed 1; exit 1; fi"
        )
    };
    env.accept_test_cmd(&cmd, "retry_failed_alone = true\n");
    env.enter_test_with_cycle_task();

    let report = run_test_report(&env, &FakeWave::passing(0, &[]));

    assert_eq!(report.data["passed_only_alone"], json!(["r2"]));
    assert_eq!(
        report.data["selection"]["stacks"],
        json!({ "rust": { "units": 10, "picked": 3, "skipped": 7 } })
    );
}

#[test]
fn a_failed_run_and_a_failed_stage_keep_the_selection() {
    let env = TestRepo::new();
    env.write_marks(
        "first",
        &[mark_line(env.repo.root(), "js", 4, &["j1", "j2"])],
    );
    env.enter_test_with_cycle_task();
    let failing = format!("{}&& exit 3", mark_cmd("first"));
    let stage = format!("[[test_stages]]\nname = \"quick\"\ncmd = {failing:?}\n");
    for (test_cmd, rest) in [(failing.as_str(), ""), ("exit 0", stage.as_str())] {
        env.accept_test_cmd(test_cmd, rest);
        run_with_verifier(&run_test_args(), &env.ctx(), &FakeWave::passing(0, &[])).unwrap_err();
        let counts = json!({ "js": { "units": 4, "picked": 2, "skipped": 2 } });
        assert_eq!(last_run_details(&env)["selection"]["stacks"], counts);
        let record = env.store.read_unlocked().unwrap().runs.test.unwrap();
        assert_eq!(json!(record.selection.unwrap().stacks), counts);
        env.assert_no_selection_file();
    }
}

#[test]
fn a_run_without_a_selection_names_the_failed_task_checks_too() {
    let env = TestRepo::new();
    env.commit_file("package.json", "{\"name\":\"demo\"}\n", "a JS project");
    env.commit_file("a.test.js", "export {};\n", "a test");
    // The script names `phase test-changed`, but the call never runs.
    let (script, text, cmd) = if cfg!(windows) {
        (
            "check.cmd",
            "@if defined PHASE_TEST_NEVER phase test-changed\r\n@exit /b 0\r\n",
            ".\\check.cmd",
        )
    } else {
        (
            "check.sh",
            "if [ -n \"$PHASE_TEST_NEVER\" ]; then phase test-changed; fi\nexit 0\n",
            "sh ./check.sh",
        )
    };
    env.commit_file(script, text, "a check script");
    env.accept_test_cmd(cmd, "");
    env.enter_test_with_cycle_task();
    env.set_state(|s| s.test_rule = Some(TestRule::default()));

    let err =
        run_with_verifier(&run_test_args(), &env.ctx(), &two_failing_checks_wave()).unwrap_err();

    let message = err.to_string();
    assert!(
        message.starts_with("deferred task checks failed: "),
        "{message}"
    );
    assert!(
        message.contains("the tests passed, but `phase test-changed` did not run for js"),
        "{message}"
    );
    assert!(message.ends_with("TEST remains open"), "{message}");
    let fixes = err.fixes();
    assert!(fixes.iter().any(|fix| fix.starts_with("todo show ")));
    assert!(fixes.iter().any(|fix| fix == TEST_CMD_LINE), "{fixes:?}");
    let reruns = fixes.iter().filter(|fix| *fix == "phase run test").count();
    assert_eq!(reruns, 1, "{fixes:?}");
    let state = env.store.read_unlocked().unwrap();
    assert!(state.test_stamp.is_none());
    assert_eq!(state.runs.test.unwrap().outcome, StampOutcome::Fail);
}
