//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::cli::{RunArgs, RunTarget};
use phase::cmd::run::run as run_cmd;
use phase::error::EXIT_REFUSED;
use phase::integrity;
use phase::state::PhaseKind;
use support1::*;

fn run_clean() -> RunArgs {
    RunArgs {
        target: RunTarget::Clean,
        no_wait: false,
        priority: None,
    }
}

#[test]
fn run_clean_is_refused_before_done() {
    let env = TestRepo::new();
    env.write_accepted_toml(
        "live_check_cmd = \"exit 0\"\nclean_cmd = \"echo cleaned > clean_marker.txt\"\n",
    );
    for phase in [
        PhaseKind::Code,
        PhaseKind::Test,
        PhaseKind::Build,
        PhaseKind::LiveTest,
    ] {
        env.set_state(|s| s.phase = phase);
        let err = run_cmd(&run_clean(), &env.ctx()).unwrap_err();
        assert_eq!(err.exit_code(), EXIT_REFUSED, "phase {phase}");
        assert_eq!(err.code(), "gate_refused", "phase {phase}");
        assert!(err.fixes().iter().any(|f| f == "phase status"));
        assert!(err.to_string().contains("DONE"), "{err}");
        assert!(
            !env.repo.root().join("clean_marker.txt").exists(),
            "the clean command must not run in {phase}"
        );
    }
}

#[test]
fn run_clean_runs_the_command_in_done_without_a_stamp() {
    let env = TestRepo::new();
    env.write_accepted_toml(
        "live_check_cmd = \"exit 0\"\nclean_cmd = \"echo cleaned > clean_marker.txt\"\n",
    );
    env.set_state(|s| s.phase = PhaseKind::Done);
    let before = env.store.read_unlocked().unwrap();
    let journal_before = env.store.read_journal().unwrap().len();

    let report = run_cmd(&run_clean(), &env.ctx()).unwrap();
    assert_eq!(report.command, "run clean");
    assert_eq!(report.data["ran"], true);
    assert!(env.repo.root().join("clean_marker.txt").is_file());

    let after = env.store.read_unlocked().unwrap();
    assert_eq!(after.phase, PhaseKind::Done);
    assert_eq!(after.test_stamp, before.test_stamp);
    assert_eq!(after.build_stamp, before.build_stamp);
    assert_eq!(after.live_stamp, before.live_stamp);

    let journal = env.store.read_journal().unwrap();
    assert_eq!(journal.len(), journal_before + 1);
    assert_eq!(journal[journal.len() - 1].action, "run_clean");
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_clean_runs_in_off() {
    let env = TestRepo::new();
    env.write_accepted_toml(
        "live_check_cmd = \"exit 0\"\nclean_cmd = \"echo cleaned > clean_marker.txt\"\n",
    );
    env.set_state(|s| s.phase = PhaseKind::Off);
    run_cmd(&run_clean(), &env.ctx()).unwrap();
    assert!(env.repo.root().join("clean_marker.txt").is_file());
}

#[test]
fn run_clean_reports_a_failing_command() {
    let env = TestRepo::new();
    env.write_accepted_toml("live_check_cmd = \"exit 0\"\nclean_cmd = \"exit 3\"\n");
    env.set_state(|s| s.phase = PhaseKind::Done);
    let err = run_cmd(&run_clean(), &env.ctx()).unwrap_err();
    assert_eq!(err.code(), "command_failed");
    assert!(err.to_string().contains('3'), "{err}");
}

#[test]
fn run_clean_with_nothing_configured_is_ok_and_names_the_key() {
    let env = TestRepo::new();
    env.write_accepted_toml("live_check_cmd = \"exit 0\"\n");
    env.set_state(|s| s.phase = PhaseKind::Done);
    let journal_before = env.store.read_journal().unwrap().len();

    let report = run_cmd(&run_clean(), &env.ctx()).unwrap();
    assert_eq!(report.command, "run clean");
    assert_eq!(report.data["ran"], false);
    assert!(report.next.iter().any(|n| n.contains("clean_cmd")));
    assert_eq!(env.store.read_journal().unwrap().len(), journal_before);
}

#[test]
fn run_clean_with_presets_that_have_no_default_runs_nothing() {
    let env = TestRepo::new();
    env.write_accepted_toml("presets = [\"python\", \"node\"]\nlive_check_cmd = \"exit 0\"\n");
    env.set_state(|s| s.phase = PhaseKind::Done);
    let report = run_cmd(&run_clean(), &env.ctx()).unwrap();
    assert_eq!(report.data["ran"], false);
}
