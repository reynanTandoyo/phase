//! Integration tests for the lifecycle commands (`start`, `advance`, `back`,

#[path = "support/lifecycle.rs"]
mod support;

use phase::state::TestRule;
use serde_json::json;
use support::*;

#[test]
fn start_warns_when_test_cmd_runs_the_whole_suite() {
    let fx = Fixture::new();
    configure(
        &fx,
        "live_check_cmd = \"echo ok\"\ntest_cmd = \"cargo test\"\npresets = [\"rust\"]\n[test_select]\nenforce = false\n",
    );

    let report = start(&fx, &FakeTodo::default(), &[], &[]).unwrap();

    let warnings = report.data["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{}", report.data);
    let text = warnings[0].as_str().unwrap();
    assert!(
        text.starts_with("test_cmd runs the whole suite (`cargo test` has no target flag"),
        "{text}"
    );
    assert!(
        text.ends_with("give it PHASE_CHANGED_FILES to test only the changed code (README)"),
        "{text}"
    );
    assert!(
        human_output(&report).contains("warning: test_cmd runs the whole suite"),
        "{}",
        report.human
    );
}

#[test]
fn start_does_not_warn_for_a_script_test_cmd() {
    let fx = Fixture::new();
    configure(
        &fx,
        "live_check_cmd = \"echo ok\"\ntest_cmd = \"./scripts/test.sh\"\npresets = [\"rust\"]\n[test_select]\nenforce = false\n",
    );

    let report = start(&fx, &FakeTodo::default(), &[], &[]).unwrap();

    assert_eq!(report.data["warnings"], json!([]));
    assert!(!report.human.contains("warning:"), "{}", report.human);
}

#[test]
fn start_does_not_warn_when_test_cmd_uses_the_changed_files() {
    let fx = Fixture::new();
    configure(
        &fx,
        "live_check_cmd = \"echo ok\"\ntest_cmd = 'if [ -n \"$PHASE_CHANGED_FILES\" ]; then cargo test -p phase; else cargo test; fi'\npresets = [\"rust\"]\n[test_select]\nenforce = false\n",
    );

    let report = start(&fx, &FakeTodo::default(), &[], &[]).unwrap();

    assert_eq!(report.data["warnings"], json!([]));
}

#[test]
fn start_does_not_warn_when_test_cmd_uses_phase_changed_since() {
    let fx = Fixture::new();
    configure(
        &fx,
        "live_check_cmd = \"echo ok\"\ntest_cmd = 'if [ -n \"$PHASE_CHANGED_SINCE\" ]; then cargo test -p phase; else cargo test; fi'\npresets = [\"rust\"]\n[test_select]\nenforce = false\n",
    );

    let report = start(&fx, &FakeTodo::default(), &[], &[]).unwrap();

    assert_eq!(report.data["warnings"], json!([]));
}

#[test]
fn start_does_not_warn_with_test_scope_all() {
    let fx = Fixture::new();
    configure(
        &fx,
        "live_check_cmd = \"echo ok\"\ntest_cmd = \"cargo test\"\npresets = [\"rust\"]\ntest_scope = \"all\"\n[test_select]\nenforce = false\n",
    );

    let report = start(&fx, &FakeTodo::default(), &[], &[]).unwrap();

    assert_eq!(report.data["warnings"], json!([]));
}

#[test]
fn status_warns_when_test_cmd_runs_the_whole_suite() {
    let fx = Fixture::new();
    configure(
        &fx,
        "live_check_cmd = \"echo ok\"\ntest_cmd = \"cargo test\"\npresets = [\"rust\"]\n[test_select]\nenforce = false\n",
    );

    let report = status_run_in(&fx.repo(), &FakeTodo::default()).unwrap();

    let warnings = report.data["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{}", report.data);
    assert!(
        human_output(&report).contains("warning: test_cmd runs the whole suite"),
        "{}",
        report.human
    );
}

#[test]
fn the_whole_suite_warning_is_gone_where_the_rule_applies() {
    let fx = Fixture::new();
    // No Cargo.toml, so the repository has no Rust tests and the start is allowed.
    configure(
        &fx,
        &format!("{PHASE_TOML}test_cmd = \"cargo test\"\npresets = [\"rust\"]\n"),
    );
    let todo = FakeTodo::default();

    let report = start(&fx, &todo, &[], &[]).unwrap();
    assert_eq!(report.data["warnings"], json!([]));
    assert_eq!(fx.state().test_rule, Some(TestRule::default()));
    let status = status_run_in(&fx.repo(), &todo).unwrap();
    assert_eq!(status.data["warnings"], json!([]));

    // A cycle that an older phase started keeps its warning.
    fx.edit_state(|state| state.test_rule = None);
    let status = status_run_in(&fx.repo(), &todo).unwrap();
    let warnings = status.data["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{}", status.data);
    assert!(
        warnings[0]
            .as_str()
            .unwrap()
            .starts_with("test_cmd runs the whole suite"),
        "{}",
        status.data
    );
}
