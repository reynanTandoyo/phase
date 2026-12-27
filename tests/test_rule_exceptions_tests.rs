//! Tests of the rule that a cycle runs its tests through `phase test-changed`

#[path = "support/test_rule.rs"]
mod support;

use phase::cli::TestChangedArgs;
use phase::cmd::{Report, test_changed};
use phase::integrity;
use phase::select::Stack;
use phase::select::rule::TEST_CMD_LINE;
use phase::state::{PhaseKind, StampOutcome, TestRule};
use serde_json::json;
use std::fs;
use support::*;

// ----------------------------------------------------------------- exceptions

#[test]
fn a_valid_exception_takes_its_stack_out_of_the_rule() {
    let fx = Fixture::new(&[JS], &toml("npm test", &exception("js", "999.0.0")));
    fx.accept(&toml("npm test", &exception("js", "999.0.0")));
    fx.start().unwrap();

    let toml = toml(CHECK, &exception("python", "9999-12-31"));
    let fx = Fixture::in_test(&[JS, PYTHON], &toml);
    let rule = TestRule {
        exceptions: vec![Stack::Python],
    };
    assert_eq!(fx.state().test_rule, Some(rule));
    fx.write_marks(&[(&["js"], "")]);
    fx.run_test().unwrap();
    fx.assert_stamped();
}

#[test]
fn an_expired_exception_of_a_stack_with_tests_stops_the_start() {
    for until in ["1.0.0", "2020-01-01"] {
        let ended = format!(
            "the [[test_select.exception]] for js has ended (until {until}, reason: needs a device)"
        );
        let expired = exception("js", until);

        // Also when the commands are right.
        let fx = Fixture::new(&[JS], &toml("phase test-changed", &expired));
        let err = fx.start().unwrap_err();
        assert_eq!(err.code(), "gate_refused");
        assert_contains(&err.to_string(), &[&ended]);
        assert_eq!(err.fixes(), ["phase config accept --reason \"<why>\""]);

        let fx = Fixture::new(&[JS], &toml("npm test", &expired));
        let err = fx.start().unwrap_err();
        assert_contains(&err.to_string(), &["neither test_cmd nor", &ended]);
        assert_eq!(
            err.fixes(),
            [TEST_CMD_LINE, "phase config accept --reason \"<why>\""]
        );

        let fx = Fixture::new(
            &[JS],
            &toml("phase test-changed", &exception("dart", until)),
        );
        fx.accept(&toml("phase test-changed", &exception("dart", until)));
        fx.start().unwrap();
    }
}

#[test]
fn an_exception_that_held_at_the_start_holds_for_the_whole_cycle() {
    let fx = Fixture::in_test(
        &[JS, PYTHON],
        &toml(CHECK, &exception("python", "9999-12-31")),
    );
    fx.write_marks(&[(&["js"], "")]);
    // The same exception after its end.
    fx.accept(&toml(CHECK, &exception("python", "2020-01-01")));

    fx.run_test().unwrap();
    fx.assert_stamped();

    fx.set_state(|state| state.test_rule = Some(TestRule::default()));
    let err = fx.run_test().unwrap_err();
    assert_contains(&err.to_string(), &["did not run for python"]);
}

#[test]
fn test_changed_leaves_out_a_stack_only_when_the_owner_accepted_it() {
    let rest = format!(
        "[test_select]\ntracer = \"off\"\n{}",
        exception("python", "9999-12-31")
    );
    let toml = toml("phase test-changed", &rest);
    let fx = Fixture::new(&[JS, PYTHON], &toml);
    let stacks = |report: &Report| -> Vec<String> {
        let selected = report.data["selected"].as_array().unwrap();
        let stacks = selected.iter().map(|unit| unit["stack"].as_str().unwrap());
        stacks.map(str::to_owned).collect()
    };
    let dry_run = TestChangedArgs {
        dry_run: true,
        ..TestChangedArgs::default()
    };

    // Anyone can write an exception into the working file.
    let report = test_changed::run(&dry_run, &fx.ctx()).unwrap();
    assert_eq!(stacks(&report), ["js", "python"]);
    assert!(report.data.get("left_out").is_none(), "{}", report.data);

    fx.accept(&toml);
    let line = "Left out by an accepted exception, the project runs these tests itself: python (until 9999-12-31: needs a device)";
    let report = test_changed::run(&dry_run, &fx.ctx()).unwrap();
    assert_eq!(stacks(&report), ["js"]);
    assert_eq!(report.data["left_out"][0]["stack"], "python");
    assert_eq!(report.human.matches(line).count(), 1, "{}", report.human);

    let explain = TestChangedArgs {
        explain: vec!["api/tests/test_a.py".to_owned()],
        ..TestChangedArgs::default()
    };
    let report = test_changed::run(&explain, &fx.ctx()).unwrap();
    assert_contains(&report.human, &[line]);
}

// ------------------------------------------------------------- phase run test

#[test]
fn a_run_without_a_mark_for_a_stack_gets_no_stamp() {
    let fx = Fixture::in_test(&[JS, PYTHON], &toml(CHECK, ""));

    // The script names `phase test-changed`, but it did not run.
    let err = fx.run_test().unwrap_err();
    assert_contains(&err.to_string(), &["did not run for python and js"]);

    fx.write_marks(&[(&["js"], "")]);
    let err = fx.run_test().unwrap_err();
    assert_eq!(err.code(), "command_failed");
    assert_contains(
        &err.to_string(),
        &[
            "the tests passed, but `phase test-changed` did not run for python (DEC-079)",
            TEST_CMD_LINE,
            "no stamp is written; TEST remains open",
        ],
    );
    assert_eq!(
        err.fixes(),
        [
            TEST_CMD_LINE,
            "phase config accept --reason \"<why>\"",
            "phase run test"
        ]
    );
    let state = fx.state();
    assert_eq!(state.phase, PhaseKind::Test);
    assert!(state.test_stamp.is_none());
    let run = state.runs.test.unwrap();
    assert_eq!((run.outcome, run.exit_code), (StampOutcome::Fail, 0));
    let entry = fx.store.read_journal().unwrap().pop().unwrap();
    assert_eq!(entry.action, "run_test");
    assert_eq!(entry.details["outcome"], "fail");
    assert_contains(
        entry.details["unselected"].as_str().unwrap(),
        &["did not run for python"],
    );
    integrity::verify(&fx.store).unwrap();

    fx.write_marks(&[(&["js"], ""), (&["python"], "")]);
    let report = fx.run_test().unwrap();
    assert_eq!(report.data["warnings"], json!([]));
    fx.assert_stamped();
}

#[test]
fn a_run_of_every_test_counts_only_beside_a_normal_one() {
    for flag in ["--all", "--audit"] {
        let fx = Fixture::in_test(&[JS, PYTHON], &toml(CHECK, ""));

        fx.write_marks(&[(&["js", "python"], flag), (&["js"], "")]);
        let err = fx.run_test().unwrap_err();
        assert_contains(
            &err.to_string(),
            &[
                "every test of python ran, because `phase test-changed` ran only with --all or --audit",
            ],
        );
        assert!(!err.to_string().contains("did not run for"), "{err}");
        let run = fx.state().runs.test.unwrap();
        let whole = run.selection.unwrap().whole;
        assert_eq!(whole, ["python".to_owned()].into(), "{flag}");
        assert!(fx.state().test_stamp.is_none());

        fx.write_marks(&[(&["js", "python"], flag), (&["js", "python"], "")]);
        fx.run_test().unwrap();
        fx.assert_stamped();
    }
}

#[test]
fn commands_changed_in_the_cycle_are_refused_before_anything_runs() {
    let fx = Fixture::in_test(&[JS], &toml(CHECK, ""));
    fx.write(CHECK_FILE, &check_script("echo ran> ran.txt"));
    let entries = fx.store.read_journal().unwrap().len();

    let err = fx.run_test().unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert_contains(
        &err.to_string(),
        &["cannot run `phase run test`: neither test_cmd nor a test stage starts"],
    );
    assert_contains(err.hint().unwrap(), &["phase.toml is frozen in a cycle"]);
    assert!(!fx.repo.root().join("ran.txt").exists());
    assert_eq!(fx.store.read_journal().unwrap().len(), entries);
}

#[test]
fn a_cycle_of_an_older_phase_keeps_its_rules_with_one_warning() {
    let fx = Fixture::new(&[JS], &toml("exit 0", ""));
    fx.accept(&toml("exit 0", ""));
    fx.set_state(|state| {
        state.phase = PhaseKind::Test;
        state.cycle_id = Some("cycle-old".to_owned());
    });

    let report = fx.run_test().unwrap();

    let warnings = texts(&report.data["warnings"]);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_contains(
        &warnings[0],
        &[
            "warning: this cycle started without the rule about `phase test-changed`",
            "the next `phase start` refuses: neither test_cmd nor",
        ],
    );
    fx.assert_stamped();
    let raw = fs::read_to_string(fx.store.state_path()).unwrap();
    assert!(!raw.contains("test_rule"), "{raw}");
}

#[test]
fn enforce_false_switches_the_rule_off() {
    let off = toml("exit 0", "[test_select]\nenforce = false\n");
    let fx = Fixture::in_test(&[JS], &off);
    assert_eq!(fx.state().test_rule, None);
    let report = fx.run_test().unwrap();
    assert_eq!(report.data["warnings"], json!([]));
    fx.assert_stamped();

    // Also when the owner accepts it in a running cycle.
    let fx = Fixture::in_test(&[JS], &toml(CHECK, ""));
    fx.run_test().unwrap_err();
    fx.accept(&off);
    fx.run_test().unwrap();
    fx.assert_stamped();
}
