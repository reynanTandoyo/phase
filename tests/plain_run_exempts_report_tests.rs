//! Tests of `phase run test|build|live-check` with no cycle running: a plain

#[path = "support/plain_run.rs"]
mod support;

use phase::cli::{RunTarget, RunTestArgs};
use phase::select::mark::root_key;
use phase::state::PhaseKind;
use serde_json::json;
use std::fs;
use support::*;

const TEST_ALL: RunTarget = RunTarget::Test(RunTestArgs {
    alone: false,
    all: true,
    reason: None,
});

#[test]
fn a_plain_test_all_run_exempts_whole_selection_warning_and_marks_report() {
    let script = if cfg!(windows) {
        "check.cmd"
    } else {
        "check.sh"
    };
    let script_text = if cfg!(windows) {
        "@echo off\r\nif defined PHASE_TEST_NEVER phase test-changed\r\ntype .git\\marks >> \"%PHASE_TEST_SELECTION_PATH%\"\r\nexit /b 0\r\n"
    } else {
        "if [ -n \"$PHASE_TEST_NEVER\" ]; then phase test-changed; fi\ncat .git/marks >> \"$PHASE_TEST_SELECTION_PATH\"\nexit 0\n"
    };
    let cmd = if cfg!(windows) {
        ".\\check.cmd"
    } else {
        "sh ./check.sh"
    };
    let env = Env::new(PhaseKind::Done, &config(cmd));
    add_js_test(&env);
    fs::write(env.repo.root().join(script), script_text).unwrap();
    git(env.repo.root(), &["add", script]);
    git(env.repo.root(), &["commit", "-q", "-m", "check script"]);

    let mark = json!({
        "root": root_key(env.repo.root()),
        "all": true,
        "audit": false,
        "traced": true,
        "stacks": { "js": { "units": 3, "picked": 3, "skipped": 0, "picked_ids": ["j1", "j2", "j3"] } },
    });
    fs::write(env.repo.root().join(".git/marks"), format!("{mark}\n")).unwrap();

    // With `--all`, running every test is requested, so there is no warning.
    let report = env.run(TEST_ALL).unwrap();
    assert_eq!(report.data["warnings"], json!([]));
    assert_eq!(report.data["all"], true);
    assert_eq!(report.data["selection"]["all"], true);
    assert!(
        report
            .human
            .contains("tests: 3 of 3 picked, 0 skipped (all tests)"),
        "{}",
        report.human
    );
    let entry = env.last_entry();
    assert_eq!(entry.details["all"], true);
    assert_eq!(entry.details["selection"]["all"], true);

    // Without `--all`, a script that ran `--all` still warns in DONE.
    let normal = env.run(TEST).unwrap();
    let warnings = normal.data["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{}", normal.data);
    assert!(
        warnings[0]
            .as_str()
            .unwrap()
            .contains("ran only with --all or --audit"),
        "{:?}",
        warnings
    );

    // A failing `--all` plain run still records `all: true` in the journal.
    let failing = Env::new(PhaseKind::Done, &config("exit 2"));
    failing.run(TEST_ALL).unwrap_err();
    assert_eq!(failing.last_entry().details["all"], true);
}
