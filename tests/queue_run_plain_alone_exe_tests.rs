//! Tests of the heavy commands in the machine-wide queue (DEC-074), with the

#[path = "support/queue_run_1.rs"]
mod support1;
#[path = "support/queue_run_2.rs"]
mod support2;

use phase::cmd::run::last_run_needs;
use phase::error::EXIT_REFUSED;
use phase::integrity;
use phase::queue::{Queue, Target};
use phase::state::{JournalEntry, PhaseKind};
use serde_json::{Value, json};
use std::fs;

use support1::*;
use support2::*;
use tempfile::TempDir;

#[cfg(windows)]
#[test]
fn shared_passing_test_has_no_hint_and_shared_json_failure_sets_next() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::Test);
    let beta = Project::named("beta", PhaseKind::Test);

    alpha.seed_run("run_test", "pass", 60_000, 1_000_000);
    beta.seed_run("run_test", "pass", 60_000, 1_000_000);
    beta.clear_test_stamp();
    beta.fail_on_release();

    let alpha_run = alpha.spawn_live(queue.path(), &["run", "test", "--json"]);
    alpha.wait_for_start();

    let beta_run = beta.spawn_live(queue.path(), &["run", "test", "--json"]);
    beta_run.wait_for_stderr("beta running beside alpha", |line| {
        line == "Running beside alpha (test)."
    });
    beta.wait_for_start();
    assert!(!alpha.has("end"), "alpha must still be running beside beta");

    beta.release();
    let (beta_out, beta_err) = beta_run.fail_with(EXIT_REFUSED);
    assert!(
        beta_err.contains("Running beside alpha (test)."),
        "{beta_err}"
    );
    assert_eq!(beta_out.lines().count(), 1, "{beta_out}");
    let beta_body: Value = serde_json::from_str(&beta_out).unwrap();
    assert_eq!(beta_body["ok"], false, "{beta_body}");
    assert!(
        beta_body["error"]["hint"]
            .as_str()
            .is_some_and(|hint| hint.contains(
                "alpha (test) ran beside this test. If the failure looks like a timeout, repeat it with: phase run test --alone."
            )),
        "{beta_body}"
    );
    assert!(
        beta_body["next"]
            .as_array()
            .is_some_and(|next| next.iter().any(|item| item == "phase run test --alone")),
        "{beta_body}"
    );
    assert_eq!(
        beta.last_details("run_test")["shared_with"],
        json!([{ "project": "alpha", "target": "test" }])
    );

    // Alpha passes after sharing with beta: records shared_with and prints no failure hint.
    alpha.release();
    let (alpha_out, alpha_err) = alpha_run.succeed();
    assert_eq!(alpha_out.lines().count(), 1, "{alpha_out}");
    let alpha_body: Value = serde_json::from_str(&alpha_out).unwrap();
    assert_eq!(alpha_body["ok"], true, "{alpha_body}");
    assert_eq!(
        alpha_body["data"]["shared_with"],
        json!([{ "project": "beta", "target": "test" }])
    );
    assert!(!alpha_out.contains("ran beside this test"), "{alpha_out}");
    assert!(!alpha_err.contains("ran beside this test"), "{alpha_err}");
    assert!(!alpha_out.contains("phase run test --alone"), "{alpha_out}");
    assert!(!alpha_err.contains("phase run test --alone"), "{alpha_err}");
    assert_eq!(
        alpha.last_details("run_test")["shared_with"],
        json!([{ "project": "beta", "target": "test" }])
    );
}

#[test]
fn a_direct_test_changed_takes_the_peak_of_the_last_selected_test_run() {
    let project = Project::named("needs", PhaseKind::Test);
    let needs = || last_run_needs(&project.store(), Target::TestChanged);
    let record = |action: &str, details: Value| {
        let entry = JournalEntry::new("orchestrator", action, details);
        project
            .store()
            .mutate_locked_with_journal(entry, |_| Ok(()))
            .unwrap();
    };
    let run = |peak: u64| {
        json!({
            "outcome": "pass",
            "duration_ms": 4_000,
            "peak_memory_bytes": peak,
            "selection": {},
        })
    };

    project.seed_run("run_test", "pass", 4_000, 111);
    assert_eq!(needs(), (None, None), "a run without a selection");

    record("run_test", run(222));
    assert_eq!(needs(), (None, Some(222)));

    let mut plain = run(333);
    plain["target"] = json!("test");
    record("plain_run", plain);
    project.seed_run("run_test", "pass", 4_000, 444);
    assert_eq!(needs(), (None, Some(333)));
}

#[cfg(windows)]
#[test]
fn three_runs_share_the_pc_and_alone_and_baseline_wait_for_all() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::Test);
    let beta = Project::named("beta", PhaseKind::Test);
    let gamma = Project::named("gamma", PhaseKind::Test);
    let delta = Project::named("delta", PhaseKind::Test);
    let epsilon = Project::named("epsilon", PhaseKind::Code);
    for project in [&alpha, &beta, &gamma] {
        project.seed_run("run_test", "pass", 60_000, 1_000_000);
    }
    gamma.clear_test_stamp();
    gamma.fail_on_release();

    let alpha_run = alpha.spawn_live(queue.path(), &["run", "test"]);
    alpha.wait_for_start();
    let beta_run = beta.spawn_live(queue.path(), &["run", "test"]);
    beta.wait_for_start();
    let gamma_run = gamma.spawn_live(queue.path(), &["run", "test"]);
    gamma.wait_for_start();
    assert!(!alpha.has("end") && !beta.has("end"));
    assert_eq!(Queue::at(queue.path()).snapshot().compute.holders.len(), 3);

    let delta_run = delta.spawn_live(queue.path(), &["run", "test", "--alone"]);
    delta_run.wait_for_stdout("delta alone wait reason", |line| {
        line.contains("Waiting because one of the runs must run alone.")
    });
    let baseline_run = epsilon.spawn_live(queue.path(), &["baseline"]);
    wait_for_queue(queue.path(), "--alone and baseline in line", |s| {
        s.compute.waiting.len() == 2
    });

    gamma.release();
    let (_, gamma_err) = gamma_run.fail_with(EXIT_REFUSED);
    assert!(
        gamma_err.contains(
            "alpha (test), beta (test) ran beside this test. If the failure looks like a timeout, repeat it with: phase run test --alone."
        ),
        "{gamma_err}"
    );
    assert!(
        gamma_err.contains("  - phase run test --alone"),
        "{gamma_err}"
    );
    alpha.release();
    alpha_run.succeed();
    assert!(!delta.has("start"), "--alone must wait for beta");
    assert!(!epsilon.has("start"));

    beta.release();
    beta_run.succeed();
    delta.wait_for_start();
    assert!(!epsilon.has("start"), "baseline must wait for delta");
    delta.release();
    delta_run.succeed();
    epsilon.wait_for_start();
    epsilon.release();
    baseline_run.succeed();

    for (project, neighbours) in [
        (&alpha, ["beta", "gamma"]),
        (&beta, ["alpha", "gamma"]),
        (&gamma, ["alpha", "beta"]),
    ] {
        assert_eq!(
            project.last_details("run_test")["shared_with"],
            json!(neighbours.map(|name| json!({ "project": name, "target": "test" })))
        );
    }
    assert_eq!(delta.last_details("run_test")["shared_with"], json!([]));
}

#[test]
fn a_plain_live_check_holds_the_live_lane_but_claims_no_screen() {
    let queue = TempDir::new().unwrap();
    let project = Project::new(PhaseKind::Done);
    let run = project.spawn(queue.path(), &["run", "live-check"]);
    project.wait_for_start();
    let live = Queue::at(queue.path()).snapshot().live;
    assert_eq!(live.holders.len(), 1);
    assert_eq!(live.claim, None);

    project.release();
    run.succeed();
    let live = Queue::at(queue.path()).snapshot().live;
    assert!(live.holders.is_empty());
    assert_eq!(live.claim, None);
    let details = project.last_details("plain_run");
    assert_eq!(details["target"], "live-check");
    assert_eq!(details["outcome"], "pass");
    assert_eq!(project.phase(), PhaseKind::Done);
}

#[test]
fn a_plain_test_records_its_neighbour_and_usage_and_alone_waits() {
    let queue = TempDir::new().unwrap();
    let first = Project::named("first", PhaseKind::Done);
    let first_run = first.spawn(queue.path(), &["run", "test", "--alone"]);
    first.wait_for_start();

    let second = Project::named("second", PhaseKind::Off);
    let second_run = second.spawn(queue.path(), &["run", "test"]);
    wait_for_queue(queue.path(), "the second run", |s| {
        s.compute.waiting.len() == 1
    });
    assert!(!second.has("start"));

    second.release();
    first.release();
    first_run.succeed();
    second_run.succeed();
    for project in [&first, &second] {
        let details = project.last_details("plain_run");
        assert_eq!(details["target"], "test");
        assert_eq!(details["shared_with"], json!([]));
        #[cfg(windows)]
        {
            assert!(details["cpu_ms"].is_u64(), "{details}");
            assert!(details["peak_memory_bytes"].is_u64(), "{details}");
        }
        assert!(project.state().after_cycle.test.is_some());
    }
}

#[test]
fn a_cycle_that_starts_during_a_plain_run_does_not_get_its_result() {
    let queue = TempDir::new().unwrap();
    // The cycle starts while the command runs: the run is only in the journal.
    let project = Project::new(PhaseKind::Done);
    let run = project.spawn(queue.path(), &["run", "build"]);
    project.wait_for_start();
    project.set_phase(PhaseKind::Code);

    // The cycle starts while the plain run waits: it does not run at all.
    let waiting = Project::new(PhaseKind::Done);
    let waiting_run = waiting.spawn(queue.path(), &["run", "test", "--alone"]);
    wait_for_queue(queue.path(), "the waiting run", |s| {
        s.compute.waiting.len() == 1
    });
    waiting.set_phase(PhaseKind::Code);

    project.release();
    let text = run.succeed();
    assert!(text.contains("only in the journal"), "{text}");
    assert_eq!(project.last_details("plain_run")["target"], "build");
    assert!(project.state().after_cycle.is_empty());
    assert_eq!(project.phase(), PhaseKind::Code);

    let text = waiting_run.fail_with(EXIT_REFUSED);
    assert!(text.contains("in phase CODE"), "{text}");
    assert!(!waiting.has("start"));
    integrity::verify(&project.store()).unwrap();
}

#[cfg(windows)]
#[test]
fn a_second_run_gives_its_seat_back_and_waits_in_line() {
    let alpha = Project::named("alpha", PhaseKind::Test);
    let (status, stdout, stderr) = retry_behind_beta(&alpha, || {});
    assert!(status.success(), "{stdout}{stderr}");

    let body: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(body["data"]["passed_only_alone"], json!(["helper"]));
    assert!(alpha.state().test_stamp.is_some());
    assert!(
        stderr.contains("runs once more, without other projects beside them: helper"),
        "{stderr}"
    );
    assert!(stderr.contains("Your turn after "), "{stderr}");

    let details = alpha.last_details("run_test");
    let waited = details["retry_alone"]["waited_ms"].as_u64();
    assert!(waited > Some(0), "{details}");
    assert_eq!(details["waited_ms"].as_u64(), waited);
    // One Job Object measures all runs.
    assert!(details["cpu_ms"].is_u64(), "{details}");
    integrity::verify(&alpha.store()).unwrap();
}

#[cfg(windows)]
#[test]
fn a_file_or_phase_changed_during_the_wait_stops_the_second_run() {
    let edited = Project::named("alpha", PhaseKind::Test);
    edited.commit_change("app.txt", "one\n", "add app.txt");
    let edit = || fs::write(edited.repo.root().join("app.txt"), "two\n").unwrap();
    let returned = Project::named("alpha", PhaseKind::Test);
    let go_back = || returned.set_phase(PhaseKind::Code);

    let edited_run = retry_behind_beta(&edited, edit);
    let returned_run = retry_behind_beta(&returned, go_back);

    for (project, (status, stdout, stderr), reason) in [
        (&edited, edited_run, "since the first run started: app.txt"),
        (
            &returned,
            returned_run,
            "the cycle or its accepted phase.toml",
        ),
    ] {
        assert_eq!(status.code(), Some(EXIT_REFUSED), "{stdout}{stderr}");
        let body: Value = serde_json::from_str(&stdout).unwrap();
        let message = body["error"]["message"].as_str().unwrap();
        assert!(message.contains(reason), "{message}");
        assert!(!project.has("retry_start"), "{message}");
        let details = project.last_details("run_test");
        assert_eq!(details["outcome"], "fail");
        assert_eq!(details["passed_only_alone"], json!([]));
    }
    assert!(edited.state().test_stamp.is_none());
}

#[test]
fn a_second_run_that_calls_phase_does_not_wait_for_itself() {
    let queue = TempDir::new().unwrap();
    let phase = env!("CARGO_BIN_EXE_phase");
    let cmd = if cfg!(windows) {
        format!(
            "\"{phase}\" test-changed && (if defined PHASE_RETRY_ALONE (echo PHASE-STEP own ok 1) else (echo PHASE-STEP own failed 1& exit 1))"
        )
    } else {
        format!(
            "\"{phase}\" test-changed && if [ -n \"$PHASE_RETRY_ALONE\" ]; then echo PHASE-STEP own ok 1; else echo PHASE-STEP own failed 1; exit 1; fi"
        )
    };
    let project = Project::with_cmd(PhaseKind::Test, &cmd);
    project.retry_failed_alone();

    let text = project.spawn(queue.path(), &["run", "test"]).succeed();

    assert!(text.contains("No test units found."), "{text}");
    assert!(!text.contains("Waiting for"), "{text}");
    assert!(text.contains("Passed only when alone: own"), "{text}");
}

#[cfg(windows)]
#[test]
fn two_neighbours_that_both_retry_alone_both_finish() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::Test);
    let beta = Project::named("beta", PhaseKind::Test);
    for project in [&alpha, &beta] {
        project.seed_run("run_test", "pass", 60_000, 1_000_000);
        project.retry_failed_alone();
        project.fail_on_release();
        project.fail_in_place();
    }

    let alpha_run = alpha.spawn_live(queue.path(), &["run", "test"]);
    alpha.wait_for_start();
    let beta_run = beta.spawn_live(queue.path(), &["run", "test"]);
    beta.wait_for_start();
    assert_eq!(Queue::at(queue.path()).snapshot().compute.holders.len(), 2);

    // Both fail twice at the same time, and both want to be alone.
    alpha.release();
    beta.release();
    wait_until("one second run", || {
        alpha.has("retry_start") || beta.has("retry_start")
    });
    wait_for_queue(queue.path(), "the other one in line", |s| {
        s.compute.holders.len() == 1
            && s.compute.holders[0].alone
            && s.compute.waiting.len() == 1
            && s.compute.waiting[0].alone
    });
    assert_ne!(alpha.has("retry_start"), beta.has("retry_start"));

    alpha.release_retry();
    beta.release_retry();
    alpha_run.succeed();
    beta_run.succeed();
    for (project, neighbour) in [(&alpha, "beta"), (&beta, "alpha")] {
        let details = project.last_details("run_test");
        assert_eq!(details["outcome"], "pass", "{details}");
        assert_eq!(details["passed_only_alone"], json!(["helper"]));
        // The neighbour of the first run stays in the record.
        assert_eq!(
            details["shared_with"],
            json!([{ "project": neighbour, "target": "test" }])
        );
        assert!(project.state().test_stamp.is_some());
    }
}
