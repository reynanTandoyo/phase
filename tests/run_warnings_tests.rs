//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::cli::{RunArgs, RunTarget, RunTestArgs};
use phase::cmd::run::{run_warnings, run_with_verifier};
use phase::integrity;
use phase::state::{RunRecord, StampOutcome};
use phase::steps::{StepResult, StepStatus};
use serde_json::json;
use support1::*;

// ------------------------------------------------------------ run warnings (T-167)

/// The hint that ends every rerun warning.
const RERUN_HINT: &str = "test_cmd can skip them with PHASE_RERUN_STEPS and PHASE_CHANGED_SINCE.";

/// A test run record with the given outcome, duration and steps.
fn test_run(outcome: StampOutcome, duration_ms: u64, steps: Vec<StepResult>) -> RunRecord {
    RunRecord {
        sha: "a".repeat(40),
        at: "2026-01-01T00:00:00Z".to_owned(),
        duration_ms,
        exit_code: if outcome == StampOutcome::Pass { 0 } else { 1 },
        outcome,
        steps,
        selection: None,
    }
}

/// A `test_cmd` that takes about a second, so a tiny `max_test_minutes` is exceeded.
fn slow_cmd() -> &'static str {
    if cfg!(windows) {
        "ping -n 2 127.0.0.1 > nul"
    } else {
        "sleep 1"
    }
}

/// A `test_cmd` that reports unit ok (90 s), lint ok and e2e failed, and exits 1.
fn rerun_fail_cmd() -> &'static str {
    if cfg!(windows) {
        "echo PHASE-STEP unit ok 90& echo PHASE-STEP lint ok 1& echo PHASE-STEP e2e failed 1& exit 1"
    } else {
        "printf 'PHASE-STEP unit ok 90\\nPHASE-STEP lint ok 1\\nPHASE-STEP e2e failed 1\\n' && exit 1"
    }
}

#[test]
fn rerun_warns_about_the_steps_that_passed_in_the_failed_run_before() {
    let previous = test_run(
        StampOutcome::Fail,
        100_000,
        vec![
            step("unit", StepStatus::Ok, 40.0),
            step("lint", StepStatus::Ok, 20.0),
            step("e2e", StepStatus::Failed, 30.0),
        ],
    );
    // unit and lint passed before and repeat now (unit ok, lint failed); e2e
    // failed before, so it does not count.
    let steps = vec![
        step("unit", StepStatus::Ok, 60.0),
        step("lint", StepStatus::Failed, 30.0),
        step("e2e", StepStatus::Ok, 5.0),
    ];

    let warnings = run_warnings(Some(&previous), &steps, 95_000, None);
    assert_eq!(
        warnings,
        vec![format!(
            "warning: this rerun repeated 2 steps that passed before (1.50 min): unit, lint. {RERUN_HINT}"
        )]
    );
}

#[test]
fn rerun_does_not_count_skipped_steps() {
    let previous = test_run(
        StampOutcome::Fail,
        10_000,
        vec![
            step("unit", StepStatus::Ok, 1.0),
            step("e2e", StepStatus::Ok, 1.0),
        ],
    );
    let steps = vec![
        step("unit", StepStatus::Skipped, 0.0),
        step("e2e", StepStatus::Ok, 10.0),
    ];

    let warnings = run_warnings(Some(&previous), &steps, 10_000, None);
    assert_eq!(
        warnings,
        vec![format!(
            "warning: this rerun repeated 1 step that passed before (0.17 min): e2e. {RERUN_HINT}"
        )]
    );
}

#[test]
fn rerun_names_at_most_ten_steps_and_counts_the_rest() {
    let names: Vec<String> = (1..=12).map(|i| format!("s{i:02}")).collect();
    let previous = test_run(
        StampOutcome::Fail,
        1_000,
        names
            .iter()
            .map(|name| step(name, StepStatus::Ok, 1.0))
            .collect(),
    );
    let steps: Vec<StepResult> = names
        .iter()
        .map(|name| step(name, StepStatus::Ok, 1.0))
        .collect();

    let warnings = run_warnings(Some(&previous), &steps, 12_000, None);
    assert_eq!(
        warnings,
        vec![format!(
            "warning: this rerun repeated 12 steps that passed before (0.20 min): s01, s02, s03, s04, s05, s06, s07, s08, s09, s10 and 2 more. {RERUN_HINT}"
        )]
    );
}

#[test]
fn rerun_warns_nothing_when_the_run_before_passed_or_does_not_exist() {
    let previous = test_run(
        StampOutcome::Pass,
        1_000,
        vec![step("unit", StepStatus::Ok, 1.0)],
    );
    let steps = vec![step("unit", StepStatus::Ok, 1.0)];

    assert!(run_warnings(Some(&previous), &steps, 1_000, None).is_empty());
    assert!(run_warnings(None, &steps, 1_000, None).is_empty());
}

#[test]
fn rerun_does_not_count_steps_that_did_not_pass_before() {
    let previous = test_run(
        StampOutcome::Fail,
        1_000,
        vec![step("unit", StepStatus::Failed, 1.0)],
    );
    // unit failed before, and a new step has no earlier result.
    let steps = vec![
        step("unit", StepStatus::Ok, 1.0),
        step("e2e", StepStatus::Ok, 1.0),
    ];

    assert!(run_warnings(Some(&previous), &steps, 1_000, None).is_empty());
}

#[test]
fn slower_run_warns_when_it_is_over_a_fifth_and_a_minute_longer() {
    let previous = test_run(StampOutcome::Pass, 120_000, Vec::new());

    let warnings = run_warnings(Some(&previous), &[], 180_000, None);
    assert_eq!(
        warnings,
        vec!["warning: this run took 3.00 min, the run before took 2.00 min".to_owned()]
    );
}

#[test]
fn slower_run_warns_nothing_at_exactly_a_fifth_longer() {
    let previous = test_run(StampOutcome::Pass, 300_000, Vec::new());

    // Exactly 20% and a minute longer: not more than 20%.
    assert!(run_warnings(Some(&previous), &[], 360_000, None).is_empty());
}

#[test]
fn slower_run_warns_nothing_under_a_minute_longer() {
    let previous = test_run(StampOutcome::Pass, 10_000, Vec::new());

    // Four times as long, but only 30 seconds longer.
    assert!(run_warnings(Some(&previous), &[], 40_000, None).is_empty());
}

#[test]
fn run_warns_when_it_takes_longer_than_max_test_minutes() {
    assert_eq!(
        run_warnings(None, &[], 120_000, Some(1.5)),
        vec!["warning: this run took 2.00 min, more than max_test_minutes (1.5)".to_owned()]
    );
    assert!(
        run_warnings(None, &[], 90_000, Some(1.5)).is_empty(),
        "exactly the limit is not over it"
    );
    assert!(
        run_warnings(None, &[], 999_999_999, None).is_empty(),
        "without max_test_minutes there is no warning"
    );
}

#[test]
fn run_test_warns_about_a_rerun_that_repeats_steps_that_passed_before() {
    let env = TestRepo::new();
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    // The first failed run has no run before it, so nothing is repeated.
    env.write_accepted_config(failing_steps_cmd(), "exit 0", "exit 0");
    run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();
    let journal = env.store.read_journal().unwrap();
    let first = journal
        .iter()
        .find(|entry| entry.action == "run_test")
        .expect("first run_test entry");
    assert_eq!(first.details["warnings"], json!([]));

    // The second run fails again: unit passed before and repeats, so it is warned.
    env.write_accepted_config(rerun_fail_cmd(), "exit 0", "exit 0");
    run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap_err();
    let journal = env.store.read_journal().unwrap();
    let second = journal.last().expect("journal entry");
    assert_eq!(second.action, "run_test");
    assert_eq!(
        second.details["warnings"],
        json!([format!(
            "warning: this rerun repeated 1 step that passed before (1.50 min): unit. {RERUN_HINT}"
        )])
    );

    // A passing rerun repeats unit (1.25 s); e2e is skipped and does not count.
    env.write_accepted_config(passing_steps_cmd(), "exit 0", "exit 0");
    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    let expected = format!(
        "warning: this rerun repeated 1 step that passed before (0.02 min): unit. {RERUN_HINT}"
    );
    assert_eq!(report.data["warnings"], json!([expected]));
    assert!(
        report.human.lines().any(|line| line == expected),
        "{}",
        report.human
    );
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_test_quiet_still_records_the_steps_the_command_printed() {
    // `quiet: true` only stops the echo of the command's output; the output is
    // still captured and parsed, so the PHASE-STEP lines reach the report.
    let env = TestRepo::new();
    env.write_accepted_config(passing_steps_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);
    let ctx = env.ctx();
    assert!(ctx.quiet);

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority: None,
        },
        &ctx,
        &wave,
    )
    .unwrap();

    let expected_steps = vec![
        StepResult {
            name: "unit".to_owned(),
            status: StepStatus::Ok,
            seconds: 1.25,
        },
        StepResult {
            name: "e2e".to_owned(),
            status: StepStatus::Skipped,
            seconds: 0.0,
        },
    ];
    assert_eq!(report.data["steps"], json!(expected_steps));
}

#[test]
fn run_test_warns_nothing_after_a_passed_run() {
    let env = TestRepo::new();
    env.write_accepted_config(passing_steps_cmd(), "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    for _ in 0..2 {
        let report = run_with_verifier(
            &RunArgs {
                target: RunTarget::Test(RunTestArgs::default()),
                no_wait: false,
                priority: None,
            },
            &env.ctx(),
            &wave,
        )
        .unwrap();
        assert_eq!(report.data["warnings"], json!([]), "{}", report.data);
        assert!(
            !report
                .human
                .lines()
                .any(|line| line.starts_with("warning:")),
            "{}",
            report.human
        );
    }
}

#[test]
fn run_test_warns_when_the_run_is_longer_than_max_test_minutes() {
    let env = TestRepo::new();
    env.write_accepted_toml(&format!(
        "test_cmd = \"{}\"\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\nmax_test_minutes = 0.001\n",
        slow_cmd()
    ));
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    let report = run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();
    let warnings = report.data["warnings"]
        .as_array()
        .expect("warnings is an array");
    assert_eq!(warnings.len(), 1, "{}", report.data);
    let text = warnings[0].as_str().expect("warning is a string");
    assert!(
        text.starts_with("warning: this run took ")
            && text.ends_with(" min, more than max_test_minutes (0.001)"),
        "{text}"
    );
    assert!(
        report.human.lines().any(|line| line == text),
        "{}",
        report.human
    );
}
