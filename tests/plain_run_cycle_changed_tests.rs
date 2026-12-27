//! Tests of `phase run test|build|live-check` with no cycle running: a plain

#[path = "support/plain_run.rs"]
mod support;

use phase::accepted;
use phase::cli::{RunTarget, RunTestArgs, StartArgs};
use phase::cmd::lifecycle::{Lifecycle, run_in};
use phase::error::EXIT_REFUSED;
use phase::integrity;
use phase::select::mark::root_key;
use phase::select::rule::TEST_CMD_LINE;
use phase::state::{PhaseKind, StampOutcome};
use phase::steps::{StepResult, StepStatus};
use serde_json::{Value, json};
use std::fs;
use support::*;

const TEST_ALL_ALONE: RunTarget = RunTarget::Test(RunTestArgs {
    alone: true,
    all: true,
    reason: None,
});

const TARGETS: [(RunTarget, &str); 3] = [
    (TEST, "test"),
    (RunTarget::Build, "build"),
    (RunTarget::LiveCheck, "live-check"),
];

#[test]
fn every_target_runs_in_done_and_off_and_changes_only_after_cycle() {
    for phase in [PhaseKind::Done, PhaseKind::Off] {
        let env = Env::new(phase, &config("exit 0"));
        let before = env.state();
        for (target, name) in TARGETS {
            let report = env.run(target).unwrap();
            assert_eq!(report.command, format!("run {name}"));
            assert_eq!(report.data["outcome"], "pass");
            assert_eq!(report.data["warnings"], json!([]));
            assert!(report.data.get("stamp").is_none(), "{}", report.data);
            assert!(report.human.contains("no stamp"), "{}", report.human);

            let record = env.after(name).unwrap();
            assert_eq!(record.sha, env.head());
            assert_eq!(record.outcome, StampOutcome::Pass);

            let entry = env.last_entry();
            assert_eq!(entry.action, "plain_run");
            assert_eq!(entry.details["target"], name);
            assert_eq!(entry.details["sha"], env.head());
            assert_eq!(entry.details["outcome"], "pass");
            assert!(entry.details["duration_ms"].is_u64());
            assert!(entry.details["waited_ms"].is_u64());
            assert_eq!(entry.details["shared_with"], json!([]));
        }
        env.assert_only_after_cycle_changed(&before);
    }
}

#[test]
fn a_failed_plain_run_exits_1_keeps_its_output_and_changes_no_phase() {
    for phase in [PhaseKind::Done, PhaseKind::Off] {
        let env = Env::new(phase, &config("echo broken part&& exit 3"));
        let before = env.state();
        for (target, name) in TARGETS {
            let err = env.run(target).unwrap_err();
            assert_eq!(err.exit_code(), EXIT_REFUSED);
            assert_eq!(err.code(), "command_failed");
            assert!(err.to_string().contains("exit code 3"), "{err}");

            let record = env.after(name).unwrap();
            assert_eq!(record.exit_code, 3);
            assert_eq!(record.outcome, StampOutcome::Fail);
            let entry = env.last_entry();
            assert_eq!(entry.action, "plain_run");
            assert_eq!(entry.details["outcome"], "fail");
            let tail = entry.details["output_tail"].as_str().unwrap();
            assert!(tail.contains("broken part"), "{tail}");
        }
        env.assert_only_after_cycle_changed(&before);
    }
}

#[test]
fn a_plain_test_runs_the_stages_first_and_stops_at_a_failing_one() {
    let toml = |stage: &str| {
        format!(
            "{}[[test_stages]]\nname = \"quick\"\ncmd = {stage:?}\n",
            config("echo x> ran.txt")
        )
    };
    let env = Env::new(PhaseKind::Done, &toml("exit 4"));
    let err = env.run(TEST).unwrap_err();
    assert!(err.to_string().contains("test stage `quick`"), "{err}");
    assert!(!env.repo.root().join("ran.txt").exists());
    assert_eq!(env.last_entry().details["failed_stage"], "quick");
    assert_eq!(env.after("test").unwrap().exit_code, 4);

    let env = Env::new(PhaseKind::Done, &toml("echo PHASE-STEP lint ok 1.5"));
    let report = env.run(TEST).unwrap();
    assert!(env.repo.root().join("ran.txt").exists());
    assert_eq!(report.data["stages"][0]["passed"], true);
    assert_eq!(report.data["changed_by_command"], json!(["ran.txt"]));
    assert_eq!(env.after("test").unwrap().steps[0].name, "lint");
}

#[cfg(windows)]
#[test]
fn a_plain_test_gets_the_variables_of_a_normal_run() {
    let cmd = "echo [%PHASE_RERUN_STEPS%] [%PHASE_CHANGED_SINCE%] [%PHASE_CHANGED_FILES%]> vars.txt& type \"%PHASE_TASK_CHECKS_PATH%\"> checks.txt";
    let env = Env::new(PhaseKind::Done, &config(cmd));
    let start = env.head();
    fs::write(env.repo.root().join("fix.txt"), "fix").unwrap();
    git(env.repo.root(), &["add", "fix.txt"]);
    git(env.repo.root(), &["commit", "-q", "-m", "small fix"]);

    // Without a plain run before it, the last test of the cycle counts.
    env.run(TEST).unwrap();
    let read = |name: &str| fs::read_to_string(env.repo.root().join(name)).unwrap();
    // cmd prints the name of a variable that is set to an empty value.
    assert_eq!(
        read("vars.txt").trim(),
        format!("[%PHASE_RERUN_STEPS%] [{start}] [fix.txt]")
    );
    assert_eq!(read("checks.txt"), "");

    // Afterwards the last plain run counts.
    let head = env.head();
    env.set_state(|state| {
        let last = state.after_cycle.test.as_mut().unwrap();
        last.steps = vec![StepResult {
            name: "unit".to_owned(),
            status: StepStatus::Failed,
            seconds: 1.0,
        }];
    });
    env.run(TEST).unwrap();
    let vars = read("vars.txt");
    assert!(vars.starts_with(&format!("[unit] [{head}] [")), "{vars}");
}

#[test]
fn a_changed_phase_toml_warns_and_the_accepted_commands_run() {
    let env = Env::new(PhaseKind::Done, &config("exit 0"));
    let working = env.repo.root().join("phase.toml");
    for text in [config("exit 9"), "not toml".to_owned()] {
        fs::write(&working, text).unwrap();
        let report = env.run(RunTarget::Build).unwrap();
        assert_eq!(report.data["command"], "exit 0");
        let warnings: &Value = &report.data["warnings"];
        let warning = warnings[0].as_str().unwrap();
        assert!(warning.contains("phase start"), "{warning}");
    }
}

#[test]
fn a_plain_run_without_an_accepted_config_is_refused() {
    let env = Env::new(PhaseKind::Off, &config("exit 0"));
    fs::remove_file(accepted::accepted_path(&env.repo)).unwrap();
    for (target, _) in TARGETS {
        let err = env.run(target).unwrap_err();
        assert_eq!(err.exit_code(), EXIT_REFUSED);
        assert!(err.fixes().iter().any(|fix| fix == "phase start"));
    }
    assert!(env.state().after_cycle.is_empty());
}

#[test]
fn an_unknown_live_check_program_records_nothing() {
    let env = Env::new(PhaseKind::Done, &config("no-such-program-t314"));
    let entries = env.store.read_journal().unwrap().len();
    let err = env.run(RunTarget::LiveCheck).unwrap_err();
    assert_eq!(err.code(), "config_error");
    assert_eq!(env.store.read_journal().unwrap().len(), entries);
    assert!(env.state().after_cycle.is_empty());
}

#[test]
fn the_phases_of_a_cycle_still_refuse_the_wrong_target() {
    let env = Env::new(PhaseKind::Code, &config("exit 0"));
    for (target, _) in TARGETS {
        let err = env.run(target).unwrap_err();
        assert_eq!(err.exit_code(), EXIT_REFUSED);
        assert!(err.to_string().contains("in phase CODE"), "{err}");
    }
    assert!(env.state().after_cycle.is_empty());
}

#[test]
fn phase_start_clears_the_plain_runs() {
    let env = Env::new(PhaseKind::Done, &config("exit 0"));
    for (target, _) in TARGETS {
        env.run(target).unwrap();
    }
    assert!(!env.state().after_cycle.is_empty());

    let args = StartArgs {
        only: Vec::new(),
        exclude: Vec::new(),
    };
    run_in(&Lifecycle::Start(&args), &env.repo, &NoChecks).unwrap();
    let state = env.state();
    assert_eq!(state.phase, PhaseKind::Code);
    assert!(state.after_cycle.is_empty());
    let raw = fs::read_to_string(env.store.state_path()).unwrap();
    assert!(!raw.contains("after_cycle"), "{raw}");
    integrity::verify(&env.store).unwrap();
}

#[test]
fn status_names_the_runs_since_the_cycle_and_marks_changed_files_stale() {
    let env = Env::new(PhaseKind::Done, &config("exit 0"));
    for (target, _) in TARGETS {
        env.run(target).unwrap();
    }
    let short = env.head()[..7].to_owned();
    let line = format!("Since the cycle: test pass, build pass, live-check pass at {short}.");

    let report = phase::cmd::status::run_in(&env.repo, &NoChecks).unwrap();
    assert!(report.human.contains(&line), "{}", report.human);
    assert_eq!(report.data["after_cycle"]["build"]["fresh"], true);

    fs::write(env.repo.root().join("fix.txt"), "changed").unwrap();
    let report = phase::cmd::status::run_in(&env.repo, &NoChecks).unwrap();
    assert!(
        report.human.contains("test pass (stale)"),
        "{}",
        report.human
    );
    assert_eq!(report.data["after_cycle"]["test"]["fresh"], false);
}

#[test]
fn phase_start_names_a_passed_plain_test_run_and_gives_no_stamp() {
    let env = Env::new(PhaseKind::Done, &config("exit 0"));
    env.run(TEST).unwrap();
    let head = env.head();

    let args = StartArgs {
        only: Vec::new(),
        exclude: Vec::new(),
    };
    let report = run_in(&Lifecycle::Start(&args), &env.repo, &NoChecks).unwrap();
    assert_eq!(report.data["plain_test"]["sha"], head.as_str());
    assert!(
        report.human.contains("a plain test run passed"),
        "{}",
        report.human
    );
    assert!(env.state().test_stamp.is_none());
}

#[test]
fn a_plain_test_records_what_test_changed_picked() {
    let cmd = if cfg!(windows) {
        "type .git\\marks >> \"%PHASE_TEST_SELECTION_PATH%\""
    } else {
        "cat .git/marks >> \"$PHASE_TEST_SELECTION_PATH\""
    };
    for phase in [PhaseKind::Done, PhaseKind::Off] {
        let env = Env::new(phase, &config(cmd));
        let mark = json!({
            "root": root_key(env.repo.root()),
            "all": true,
            "audit": false,
            "traced": false,
            "stacks": { "rust": { "units": 2, "picked": 2, "skipped": 0, "picked_ids": ["a", "b"] } },
        });
        fs::write(env.repo.root().join(".git/marks"), format!("{mark}\n")).unwrap();

        let report = env.run(TEST).unwrap();

        let expected = json!({
            "all": true,
            "audit": false,
            "traced": false,
            "stacks": { "rust": { "units": 2, "picked": 2, "skipped": 0 } },
            "whole": ["rust"],
        });
        assert_eq!(report.data["selection"], expected);
        assert_eq!(env.last_entry().details["selection"], expected);
        assert_eq!(json!(env.after("test").unwrap().selection), expected);
        assert!(
            report.human.contains("tests: 2 of 2 picked, 0 skipped"),
            "{}",
            report.human
        );
        integrity::verify(&env.store).unwrap();
    }
}

#[test]
fn a_plain_test_run_that_a_cycle_would_refuse_passes_with_a_warning() {
    for phase in [PhaseKind::Done, PhaseKind::Off] {
        let env = Env::new(phase, &config("exit 0"));
        add_js_test(&env);

        let report = env.run(TEST).unwrap();

        assert_eq!(report.data["outcome"], "pass");
        let warnings = report.data["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1, "{}", report.data);
        let warning = warnings[0].as_str().unwrap();
        assert!(
            warning.starts_with(
                "warning: neither test_cmd nor a test stage starts `phase test-changed`"
            ),
            "{warning}"
        );
        assert!(
            warning.contains("the tests of js") && warning.contains(TEST_CMD_LINE),
            "{warning}"
        );
        assert!(report.human.contains(warning), "{}", report.human);
        assert_eq!(env.after("test").unwrap().outcome, StampOutcome::Pass);

        // A build is no test run.
        let build = env.run(RunTarget::Build).unwrap();
        assert_eq!(build.data["warnings"], json!([]));
    }
}

#[test]
fn a_plain_test_run_has_no_warning_with_enforce_false() {
    let toml = format!("{}[test_select]\nenforce = false\n", config("exit 0"));
    let env = Env::new(PhaseKind::Done, &toml);
    add_js_test(&env);

    let report = env.run(TEST).unwrap();

    assert_eq!(report.data["warnings"], json!([]));
}

#[test]
fn a_plain_test_all_run_sets_env_records_all_and_allows_alone() {
    let cmd = if cfg!(windows) {
        "echo [%PHASE_TEST_ALL%]> all.txt"
    } else {
        "printf '[%s]\n' \"$PHASE_TEST_ALL\" > all.txt"
    };
    for phase in [PhaseKind::Done, PhaseKind::Off] {
        let env = Env::new(phase, &config(cmd));

        let report = env.run(TEST_ALL_ALONE).unwrap();

        assert_eq!(report.data["outcome"], "pass");
        assert_eq!(report.data["all"], true);
        assert!(
            report.human.contains("All tests ran (--all)."),
            "{}",
            report.human
        );
        let entry = env.last_entry();
        assert_eq!(entry.action, "plain_run");
        assert_eq!(entry.details["all"], true);
        let captured = fs::read_to_string(env.repo.root().join("all.txt")).unwrap();
        assert_eq!(captured.trim(), "[1]");
        integrity::verify(&env.store).unwrap();

        // A normal run without `--all` leaves PHASE_TEST_ALL unset and omits `all`.
        let normal = env.run(TEST).unwrap();
        assert!(normal.data.get("all").is_none(), "{}", normal.data);
        assert!(env.last_entry().details.get("all").is_none());
        let captured = fs::read_to_string(env.repo.root().join("all.txt")).unwrap();
        let expected_unset = if cfg!(windows) {
            "[%PHASE_TEST_ALL%]"
        } else {
            "[]"
        };
        assert_eq!(captured.trim(), expected_unset);
    }
}
