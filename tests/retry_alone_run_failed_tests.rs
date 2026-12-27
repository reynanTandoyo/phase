//! Tests of the second run of failed test steps, alone (DEC-075). `test_cmd`

#[path = "support/retry_alone.rs"]
mod support;

use phase::integrity;
use phase::state::{RunRecord, StampOutcome};
use phase::steps::{StepList, StepResult, StepStatus};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use support::*;

/// The variables that must be the same in both runs.
const SAME_VARS: [&str; 6] = [
    "PHASE_CHANGED_SINCE",
    "PHASE_CHANGED_FILES",
    "PHASE_CHANGED_FILES_PATH",
    "PHASE_CHANGED_SINCE_LAST_RUN",
    "PHASE_CHANGED_SINCE_LAST_RUN_PATH",
    "PHASE_COVERED_CHECKS_PATH",
];

/// Not a test by itself: the body of `test_cmd`. Call N writes its variables to
/// `N.json` and follows `N.txt`: `write <file>`, `commit <message>`,
/// `cover <task>` and `exit <code>` are done, every other line is printed.
#[test]
fn helper_process() {
    use std::io::Write;

    let plans = Path::new(PLANS);
    if !plans.is_dir() {
        return;
    }
    let call = calls_in(plans) + 1;
    let mut seen = json!({});
    for name in SAME_VARS
        .into_iter()
        .chain(["PHASE_RERUN_STEPS", "PHASE_RETRY_ALONE"])
    {
        seen[name] = json!(std::env::var(name).ok());
    }
    if let Some(list) = std::env::var_os("PHASE_CHANGED_FILES_PATH") {
        seen["list"] = json!(fs::read_to_string(list).unwrap());
    }
    fs::write(plans.join(format!("{call}.json")), seen.to_string()).unwrap();

    let plan = fs::read_to_string(plans.join(format!("{call}.txt"))).unwrap();
    println!();
    for line in plan.lines() {
        match line.split_once(' ') {
            Some(("write", file)) => fs::write(file, "written by test_cmd\n").unwrap(),
            Some(("commit", message)) => git(
                Path::new("."),
                &["commit", "-q", "--allow-empty", "-m", message],
            ),
            Some(("cover", task)) => {
                let report = std::env::var_os("PHASE_COVERED_CHECKS_PATH").unwrap();
                fs::write(report, format!("{task}\n")).unwrap();
            }
            Some(("exit", code)) => {
                std::io::stdout().flush().unwrap();
                std::process::exit(code.parse().unwrap());
            }
            _ => println!("{line}"),
        }
    }
}

#[test]
fn a_run_passes_when_every_failed_step_passes_alone() {
    let env = Env::new(RETRY_ON, &[TWO_FAIL, BOTH_PASS]);

    let report = env.run().unwrap();

    assert_eq!(env.calls(), 2);
    assert_eq!(report.data["outcome"], "pass");
    assert_eq!(report.data["exit_code"], 1);
    assert_eq!(report.data["passed_only_alone"], json!(["unit", "e2e"]));
    let human = &report.human;
    assert!(
        human.contains("\nPassed only when alone: unit, e2e (second run: "),
        "{human}"
    );
    let warning = "warning: these steps failed at first and passed only when alone, so they are sensitive to load: unit, e2e";
    assert!(human.contains(warning), "{human}");
    assert_eq!(report.data["warnings"], json!([warning]));

    assert_eq!(report.next.len(), 3, "{:?}", report.next);
    for (command, step) in report.next.iter().zip(["unit", "e2e"]) {
        assert!(command.starts_with("todo add --title "), "{command}");
        assert!(
            command.contains(&format!("Test step {step} passes only when alone")),
            "{command}"
        );
    }
    assert_eq!(report.next[2], "phase advance");

    let state = env.state();
    let stamp = state.test_stamp.unwrap();
    assert_eq!(stamp.outcome, StampOutcome::Pass);
    assert_eq!(stamp.exit_code, 1);
    assert_eq!(stamp.sha, env.repo.head_sha().unwrap());
    integrity::verify(&env.store).unwrap();
}

#[test]
fn the_records_keep_the_first_run_and_add_the_second_one() {
    let env = Env::new(RETRY_ON, &[TWO_FAIL, BOTH_PASS, "PHASE-STEP lint ok 0.1"]);

    env.run().unwrap();

    let runs = env.state().runs;
    let first = runs.test.unwrap();
    assert_eq!(first.outcome, StampOutcome::Pass);
    assert_eq!(first.exit_code, 1);
    assert_eq!(first.steps.len(), 3);
    assert_eq!(first.steps.failed_names(), ["unit", "e2e"]);
    let second = runs.test_retry.unwrap();
    assert_eq!(second.passed_only_alone, ["unit", "e2e"]);

    let details = env.details();
    assert_eq!(details["outcome"], "pass");
    assert_eq!(details["exit_code"], 1);
    assert_eq!(details["steps"], json!(first.steps));
    assert_eq!(details["duration_ms"], first.duration_ms);
    assert_eq!(details["passed_only_alone"], json!(["unit", "e2e"]));
    assert!(
        details["output_tail"]
            .as_str()
            .is_some_and(|tail| tail.contains("PHASE-STEP unit failed")),
        "{details}"
    );
    let retry = &details["retry_alone"];
    assert_eq!(retry["duration_ms"], second.duration_ms);
    assert_eq!(retry["waited_ms"], 0);
    assert_eq!(retry["exit_code"], 0);
    assert_eq!(retry["failed_twice"], json!([]));
    assert_eq!(retry["problem"], Value::Null);
    assert_eq!(retry["steps"].as_array().unwrap().len(), 2);
    #[cfg(windows)]
    assert!(details["cpu_ms"].is_u64(), "{details}");

    // The next run has no second run, so its record has none either.
    env.run().unwrap();
    let runs = env.state().runs;
    assert_eq!(runs.previous_test.unwrap(), first);
    assert_eq!(runs.test_retry, None);
    let details = env.details();
    assert_eq!(details["passed_only_alone"], json!([]));
    assert!(details.get("retry_alone").is_none(), "{details}");
}

#[test]
fn the_second_run_gets_the_failed_steps_and_the_same_changed_files() {
    let env = Env::new(RETRY_ON, &[TWO_FAIL, BOTH_PASS]);
    let start = env.repo.head_sha().unwrap();
    env.write("app.txt", "second\n");
    git(env.repo.root(), &["commit", "-q", "-a", "-m", "second"]);
    env.set_state(|state| {
        state.start_sha = Some(start.clone());
        state.runs.record_test(RunRecord {
            sha: start,
            at: "2026-12-26T08:00:00Z".to_owned(),
            duration_ms: 10,
            exit_code: 1,
            outcome: StampOutcome::Fail,
            steps: vec![StepResult {
                name: "old".to_owned(),
                status: StepStatus::Failed,
                seconds: 1.0,
            }],
            selection: None,
        });
    });

    env.run().unwrap();

    let (first, second) = (env.seen(1), env.seen(2));
    for name in SAME_VARS.into_iter().chain(["list"]) {
        assert!(first[name].is_string(), "{name}: {first}");
        assert_eq!(first[name], second[name], "{name}");
    }
    assert_eq!(second["PHASE_CHANGED_FILES"], "app.txt");
    assert_eq!(second["list"], "app.txt\n");
    assert_eq!(first["PHASE_RERUN_STEPS"], "old");
    assert_eq!(second["PHASE_RERUN_STEPS"], "unit,e2e");
    assert_eq!(first["PHASE_RETRY_ALONE"], Value::Null);
    assert_eq!(second["PHASE_RETRY_ALONE"], "1");
}

#[test]
fn steps_that_fail_twice_fail_the_run_after_one_second_run() {
    let env = Env::new(RETRY_ON, &[TWO_FAIL, TWO_FAIL]);

    let message = env.fail();

    assert_eq!(env.calls(), 2, "there is at most one second run");
    assert!(
        message.contains("failed twice: unit, e2e; passed only when alone: none"),
        "{message}"
    );
    let details = env.details();
    assert_eq!(details["outcome"], "fail");
    assert_eq!(details["passed_only_alone"], json!([]));
    assert_eq!(
        details["retry_alone"]["failed_twice"],
        json!(["unit", "e2e"])
    );
    assert_eq!(details["warnings"], json!([]));
    let retry = env.state().runs.test_retry.unwrap();
    assert!(retry.passed_only_alone.is_empty());
}

#[test]
fn a_step_that_fails_is_skipped_or_is_missing_in_the_second_run_counts_as_failed() {
    let all_fail = "PHASE-STEP unit failed 1\nPHASE-STEP e2e failed 1\nPHASE-STEP api failed 1\nPHASE-STEP db failed 1\nexit 1";
    let mixed = "PHASE-STEP unit ok 1\nPHASE-STEP e2e failed 1\nPHASE-STEP api skipped 0\nexit 1";
    let env = Env::new(RETRY_ON, &[all_fail, mixed, "PHASE-STEP unit ok 1"]);

    let message = env.fail();

    assert!(
        message.contains(
            "failed twice: e2e, api (skipped), db (not reported); passed only when alone: unit"
        ),
        "{message}"
    );
    let details = env.details();
    assert_eq!(details["passed_only_alone"], json!(["unit"]));
    assert_eq!(
        details["retry_alone"]["failed_twice"],
        json!(["e2e", "api", "db"])
    );
    assert_eq!(
        env.state().runs.test_retry.unwrap().passed_only_alone,
        ["unit"]
    );

    // A step that passed only alone runs again next time, like the others.
    env.run().unwrap();
    let next = env.seen(3);
    assert_eq!(next["PHASE_RERUN_STEPS"], "unit,e2e,api,db");
    assert_eq!(next["PHASE_RETRY_ALONE"], Value::Null);
}

#[test]
fn a_missing_step_fails_the_run_even_when_the_second_run_exits_0() {
    let env = Env::new(RETRY_ON, &[TWO_FAIL, "PHASE-STEP unit ok 1"]);
    let message = env.fail();
    assert!(
        message.contains("failed twice: e2e (not reported); passed only when alone: unit"),
        "{message}"
    );
}

#[test]
fn the_second_run_does_not_count_when_head_or_a_tracked_file_changed() {
    let app_changed = "tracked files changed since the first run started: app.txt";
    let head_changed = "HEAD changed since the first run started";
    for (action, reason) in [
        ("write app.txt", app_changed),
        ("commit moved", head_changed),
    ] {
        // Changed before the second run: it does not start.
        let first = format!("{action}\n{TWO_FAIL}");
        let env = Env::new(RETRY_ON, &[&first, BOTH_PASS]);
        let message = env.fail();
        assert_eq!(env.calls(), 1, "{message}");
        assert!(message.contains(reason), "{message}");
        assert!(!message.contains("failed twice"), "{message}");
        let details = env.details();
        assert_eq!(details["passed_only_alone"], json!([]));
        assert!(
            details["retry_alone"].get("duration_ms").is_none(),
            "{details}"
        );
        assert_eq!(env.state().runs.test_retry, None);

        // Changed while it runs: its results are not used.
        let second = format!("{action}\n{BOTH_PASS}");
        let env = Env::new(RETRY_ON, &[TWO_FAIL, &second]);
        let message = env.fail();
        assert_eq!(env.calls(), 2, "{message}");
        assert!(
            message.contains(&format!("the second run does not count: {reason}")),
            "{message}"
        );
        assert!(!message.contains("failed twice"), "{message}");
        assert_eq!(env.details()["passed_only_alone"], json!([]));
    }
}

#[test]
fn ignored_untracked_and_older_changes_do_not_matter() {
    // TODO.md is in clean_ignore, and new.txt is not tracked.
    let first = format!("write TODO.md\nwrite new.txt\n{TWO_FAIL}");
    let env = Env::new(RETRY_ON, &[&first, BOTH_PASS]);
    env.run().unwrap();
    assert!(env.state().test_stamp.is_some());

    // The file was changed before the first run, so both runs saw the same.
    let env = Env::new(RETRY_ON, &[TWO_FAIL, BOTH_PASS]);
    env.write("app.txt", "not committed\n");
    env.run().unwrap();
    assert!(env.state().test_stamp.is_some());

    // It was changed before the first run and again during it.
    let first = format!("write app.txt\n{TWO_FAIL}");
    let env = Env::new(RETRY_ON, &[&first, BOTH_PASS]);
    env.write("app.txt", "not committed\n");
    let message = env.fail();
    assert!(message.contains("app.txt"), "{message}");
}

#[test]
fn nothing_runs_twice_when_the_key_is_off() {
    for keys in ["", "retry_failed_alone = false\n"] {
        let env = Env::new(keys, &[TWO_FAIL, BOTH_PASS]);
        let message = env.fail();
        assert_eq!(env.calls(), 1);
        assert!(!message.contains("second run"), "{message}");
        let details = env.details();
        assert_eq!(details["passed_only_alone"], json!([]));
        assert!(details.get("retry_alone").is_none(), "{details}");
        assert_eq!(env.state().runs.test_retry, None);
    }
}

#[test]
fn a_run_without_failed_steps_and_a_failed_stage_are_not_repeated() {
    for plan in ["exit 1", "PHASE-STEP lint ok 0.1\nexit 1"] {
        let env = Env::new(RETRY_ON, &[plan, BOTH_PASS]);
        env.fail();
        assert_eq!(env.calls(), 1, "{plan}");
    }

    let stage =
        "test_stages = [{ name = \"quick\", cmd = \"echo PHASE-STEP quick failed 1&& exit 1\" }]\n";
    let env = Env::new(&format!("{RETRY_ON}{stage}"), &[BOTH_PASS]);
    let message = env.fail();
    assert!(message.contains("test stage `quick` failed"), "{message}");
    assert_eq!(env.calls(), 0);
    let details = env.details();
    assert_eq!(details["steps"][0]["status"], "failed", "{details}");
    assert_eq!(details["passed_only_alone"], json!([]));
}

#[test]
fn a_failure_that_an_accepted_baseline_excuses_is_not_repeated() {
    let env = Env::new(RETRY_ON, &[TWO_FAIL, BOTH_PASS]);
    env.set_baseline(&["unit", "e2e"], true);
    let report = env.run().unwrap();
    assert_eq!(env.calls(), 1);
    assert_eq!(report.data["baseline_failures"], json!(["unit", "e2e"]));
    assert_eq!(report.data["passed_only_alone"], json!([]));
}

#[test]
fn only_the_steps_outside_the_accepted_baseline_run_again() {
    // The second run also repeats e2e, which the baseline still excuses.
    let second = "PHASE-STEP unit ok 0.2\nPHASE-STEP e2e failed 0.3\nexit 1";
    let env = Env::new(RETRY_ON, &[TWO_FAIL, second]);
    env.set_baseline(&["e2e"], true);

    let report = env.run().unwrap();

    assert_eq!(env.seen(2)["PHASE_RERUN_STEPS"], "unit");
    assert_eq!(report.data["baseline_failures"], json!(["e2e"]));
    assert_eq!(report.data["passed_only_alone"], json!(["unit"]));
    let human = &report.human;
    assert!(
        human.contains("Tests passed except 1 step already failing before this cycle: e2e"),
        "{human}"
    );
    assert!(human.contains("Passed only when alone: unit"), "{human}");
    assert!(env.state().test_stamp.is_some());
}

#[test]
fn a_proposed_baseline_excuses_nothing() {
    let env = Env::new(RETRY_ON, &[TWO_FAIL, TWO_FAIL]);
    env.set_baseline(&["unit", "e2e"], false);
    let message = env.fail();
    assert_eq!(env.seen(2)["PHASE_RERUN_STEPS"], "unit,e2e");
    assert!(message.contains("phase baseline accept"), "{message}");
    assert!(message.contains("failed twice: unit, e2e"), "{message}");
}

#[test]
fn another_failure_in_the_second_run_fails_the_run() {
    let lint = format!("{BOTH_PASS}\nPHASE-STEP lint failed 0.1\nexit 1");
    let crash = format!("{BOTH_PASS}\nexit 3");
    for (second, reason) in [
        (lint, "these steps failed only in the second run: lint"),
        (crash, "the second run ended with exit code 3"),
    ] {
        let env = Env::new(RETRY_ON, &[TWO_FAIL, &second]);
        let message = env.fail();
        assert!(message.contains(reason), "{message}");
        assert!(
            message.contains("failed twice: none; passed only when alone: unit, e2e"),
            "{message}"
        );
    }
}
