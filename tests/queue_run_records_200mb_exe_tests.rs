//! Tests of the heavy commands in the machine-wide queue (DEC-074), with the

#[path = "support/queue_run_1.rs"]
mod support1;
#[path = "support/queue_run_2.rs"]
mod support2;

use phase::error::EXIT_REFUSED;
use phase::queue::{Queue, Target};
use phase::state::PhaseKind;
use serde_json::{Value, json};
use std::fs;

use std::thread;
use std::time::Duration;
use support1::*;
use tempfile::TempDir;

#[test]
fn live_check_claims_screen_when_missing_or_freed_and_skips_unavailable_or_nested() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::LiveTest);
    assert_eq!(Queue::at(queue.path()).snapshot().live.claim, None);

    // Cycle already in LIVE_TEST without a claim: live-check claims it and keeps it.
    alpha.release();
    alpha.spawn(queue.path(), &["run", "live-check"]).succeed();
    alpha.assert_live_check_passed();
    assert_eq!(
        Queue::at(queue.path())
            .snapshot()
            .live
            .claim
            .unwrap()
            .project,
        "alpha"
    );

    // Owner removes the claim: the next live-check claims the screen again and keeps it.
    let removed = Queue::at(queue.path()).remove_screen_claim().unwrap();
    assert_eq!(removed.unwrap().project, "alpha");
    assert_eq!(Queue::at(queue.path()).snapshot().live.claim, None);

    alpha.reset_marks();
    alpha.release();
    alpha.spawn(queue.path(), &["run", "live-check"]).succeed();
    assert_eq!(
        Queue::at(queue.path())
            .snapshot()
            .live
            .claim
            .unwrap()
            .project,
        "alpha"
    );

    // Unavailable queue: live-check succeeds, prints no error, and claims nothing.
    let bad_dir = TempDir::new().unwrap();
    let blocker_file = bad_dir.path().join("not_a_dir");
    fs::write(&blocker_file, b"file").unwrap();
    let unavailable_queue = blocker_file.join("queue");
    let beta = Project::named("beta", PhaseKind::LiveTest);
    beta.release();
    let (out, err) = beta
        .spawn_live(&unavailable_queue, &["run", "live-check"])
        .succeed();
    assert!(!out.contains("error["), "{out}");
    assert!(!err.contains("error["), "{err}");
    beta.assert_live_check_passed();

    // Nested run inside a Compute run: live-check succeeds without error and claims nothing.
    let nested_queue = TempDir::new().unwrap();
    let inner = Project::named_with_cmd("inner", PhaseKind::LiveTest, "exit 0");
    // Place `--dir` before `run live-check` so Windows cmd.exe never strips outer quotes.
    let nested_cmd = format!(
        "\"{}\" --dir \"{}\" run live-check",
        env!("CARGO_BIN_EXE_phase"),
        inner.repo.root().display()
    );
    let outer = Project::named_with_cmd("outer", PhaseKind::Test, &nested_cmd);
    let (out, err) = outer
        .spawn_live(nested_queue.path(), &["run", "test"])
        .succeed();
    assert!(!out.contains("Waiting for"), "{out}");
    assert!(!err.contains("error["), "{err}");
    inner.assert_live_check_passed();
    assert_eq!(Queue::at(nested_queue.path()).snapshot().live.claim, None);
}

#[test]
fn status_of_a_live_test_reports_the_screen_and_an_unusable_queue_folder() {
    // A cycle that entered LIVE_TEST without a claim, before any queue exists.
    let project = Project::new(PhaseKind::LiveTest);
    let queue_dir = project.dir.path().join("queue");
    let queue_status = || {
        let output = project
            .command(&queue_dir, &["status", "--json"])
            .output()
            .unwrap();
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["ok"], true, "{report}");
        report["data"]["queue"].clone()
    };

    let status = queue_status();
    assert_eq!(status["has_screen"], false);
    assert_eq!(
        status["summary"],
        "this repository does not have the screen; do not test by hand; phase run live-check takes the screen when it is free"
    );

    // A file where the queue folder should be.
    fs::write(&queue_dir, "").unwrap();
    let status = queue_status();
    assert_eq!(status["has_screen"], false);
    assert_eq!(status["relevant"], false);
    assert_eq!(status.get("summary"), None);
}

#[cfg(windows)]
#[test]
fn a_test_run_with_a_busy_200mb_task_check_records_its_usage() {
    let queue = TempDir::new().unwrap();
    let project = Project::named_with_cmd("checked", PhaseKind::Test, "exit 0");
    project.set_open_at_start(&["T-001"]);

    let mut cmd = project.command(queue.path(), &["run", "test", "--json"]);
    cmd.env(CHECK_EXE_ENV, std::env::current_exe().unwrap());
    let output = cmd.output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "status={:?}\nstdout={stdout}\nstderr={stderr}",
        output.status
    );
    assert_eq!(stdout.lines().count(), 1, "{stdout}");

    let body: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(body["ok"], true, "{body}");
    assert_eq!(body["data"]["deferred_checks"]["checked"], 1, "{body}");
    assert_eq!(body["data"]["shared_with"], json!([]), "{body}");

    let details = project.last_details("run_test");
    for (label, value) in [("json", &body["data"]), ("journal", &details)] {
        let cpu_ms = value["cpu_ms"]
            .as_u64()
            .unwrap_or_else(|| panic!("{label} missing cpu_ms: {value}"));
        let peak = value["peak_memory_bytes"]
            .as_u64()
            .unwrap_or_else(|| panic!("{label} missing peak_memory_bytes: {value}"));
        assert!(
            cpu_ms >= 950,
            "{label}: expected cpu_ms >= 950 from task check, got {cpu_ms} ({value})"
        );
        assert!(
            peak >= CHECK_MEMORY_BYTES as u64,
            "{label}: expected peak_memory_bytes >= {CHECK_MEMORY_BYTES}, got {peak} ({value})"
        );
    }
}

#[test]
fn take_turn_passes_expected_peak_bytes_from_last_passed_run() {
    let queue = TempDir::new().unwrap();
    let project = Project::named("needs", PhaseKind::Test);
    project.seed_run("run_test", "pass", 4_000, 512_000_000);
    project.seed_run("run_test", "fail", 100, 100_000_000);
    project.seed_run("run_build", "pass", 9_000, 999_000_000);

    let test_run = project.spawn(queue.path(), &["run", "test"]);
    project.wait_for_start();
    let holder = Queue::at(queue.path())
        .snapshot()
        .compute
        .holder
        .expect("test holder");
    assert_eq!(holder.expected_ms, Some(4_000));
    assert_eq!(holder.expected_peak_bytes, Some(512_000_000));
    project.release();
    test_run.succeed();

    project.set_phase(PhaseKind::Build);
    project.reset_marks();
    let build_run = project.spawn(queue.path(), &["run", "build"]);
    project.wait_for_start();
    let holder = Queue::at(queue.path())
        .snapshot()
        .compute
        .holder
        .expect("build holder");
    assert_eq!(holder.expected_ms, Some(9_000));
    assert_eq!(holder.expected_peak_bytes, Some(999_000_000));
    project.release();
    build_run.succeed();
}

#[test]
fn baseline_always_runs_alone_and_refuses_neighbours() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::Test);
    let beta = Project::named("beta", PhaseKind::Code);
    let gamma = Project::named("gamma", PhaseKind::Test);

    // Part A: baseline waits behind an active test with WaitReason::Alone.
    let alpha_run = alpha.spawn(queue.path(), &["run", "test"]);
    alpha.wait_for_start();
    let beta_run = beta.spawn_live(queue.path(), &["baseline"]);
    beta_run.wait_for_stdout("baseline alone wait reason", |line| {
        line.contains("Waiting for alpha (test, running ")
            && line.contains("Waiting because one of the runs must run alone.")
    });
    assert!(!beta.has("start"));

    alpha.release();
    alpha_run.succeed();
    beta.wait_for_start();

    // Part B: while baseline holds seat 1, it marks alone=true and blocks neighbours.
    let holder = Queue::at(queue.path())
        .snapshot()
        .compute
        .holder
        .expect("baseline holder");
    assert_eq!(holder.project, "beta");
    assert_eq!(holder.target, Target::Baseline);
    assert!(holder.alone);

    let gamma_run = gamma.spawn_live(queue.path(), &["run", "test"]);
    gamma_run.wait_for_stdout("gamma alone wait reason", |line| {
        line.contains("Waiting for beta (baseline, running ")
            && line.contains("Waiting because one of the runs must run alone.")
    });
    assert!(!gamma.has("start"));

    beta.release();
    beta_run.succeed();
    gamma.release();
    gamma_run.succeed();
    assert_eq!(gamma.last_details("run_test")["shared_with"], json!([]));
}

#[cfg(windows)]
#[test]
fn shared_failure_prints_hint_records_both_sides_and_alone_blocks_sharing() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::Build);
    let beta = Project::named("beta", PhaseKind::Test);
    let gamma = Project::named("gamma", PhaseKind::Test);
    let delta = Project::named("delta", PhaseKind::Test);

    // Seed small peak memory so the PC has plenty of memory room to share.
    alpha.seed_run("run_build", "pass", 60_000, 1_000_000);
    beta.seed_run("run_test", "pass", 60_000, 1_000_000);
    gamma.seed_run("run_test", "pass", 60_000, 1_000_000);
    delta.seed_run("run_test", "pass", 60_000, 1_000_000);
    beta.clear_test_stamp();
    gamma.clear_test_stamp();
    beta.fail_on_release();
    gamma.fail_on_release();

    // 1. Alpha starts a build in seat 1; beta (failing test) starts beside it
    // once the CPU use is known.
    let alpha_run = alpha.spawn_live(queue.path(), &["run", "build", "--json"]);
    alpha.wait_for_start();

    fs::remove_file(beta.free_pc()).unwrap();
    let beta_run = beta.spawn_live(queue.path(), &["run", "test"]);
    beta_run.wait_for_stdout("beta measuring wait reason", |line| {
        line.contains("Waiting for alpha (build, running ")
            && line.contains("Waiting because the CPU use is still being measured.")
    });
    fs::write(beta.free_pc(), "").unwrap();
    beta_run.wait_for_stdout("beta running beside alpha", |line| {
        line == "Running beside alpha (build)."
    });
    beta.wait_for_start();
    assert!(!alpha.has("end"), "alpha must still be running beside beta");
    assert_eq!(Queue::at(queue.path()).snapshot().compute.holders.len(), 2);

    // Beta fails while shared: prints neighbour hint and puts --alone in Next.
    beta.release();
    let (beta_out, beta_err) = beta_run.fail_with(EXIT_REFUSED);
    assert!(
        beta_out.contains("Running beside alpha (build)."),
        "{beta_out}"
    );
    assert!(
        beta_err.contains(
            "alpha (build) ran beside this test. If the failure looks like a timeout, repeat it with: phase run test --alone."
        ),
        "{beta_err}"
    );
    assert!(
        beta_err.contains("  - phase run test --alone"),
        "{beta_err}"
    );
    assert!(
        beta.state().test_stamp.is_none(),
        "a failed shared test must not stamp HEAD"
    );
    assert_eq!(
        beta.last_details("run_test")["shared_with"],
        json!([{ "project": "alpha", "target": "build" }])
    );

    // 2. Gamma runs with --alone while alpha is still running (> 15 s old):
    // it must wait with WaitReason::Alone and never share with alpha.
    let gamma_run = gamma.spawn_live(queue.path(), &["run", "test", "--alone"]);
    gamma_run.wait_for_stdout("gamma alone wait reason", |line| {
        line.contains("Waiting for alpha (build, running ")
            && line.contains("Waiting because one of the runs must run alone.")
    });
    thread::sleep(Duration::from_millis(500));
    assert!(!gamma.has("start"), "--alone must wait for active run");

    // 3. Alpha ends: its JSON and journal record beta (the later neighbour),
    // and not gamma.
    alpha.release();
    let (alpha_out, _alpha_err) = alpha_run.succeed();
    assert_eq!(alpha_out.lines().count(), 1, "{alpha_out}");
    let alpha_body: Value = serde_json::from_str(&alpha_out).unwrap();
    assert_eq!(
        alpha_body["data"]["shared_with"],
        json!([{ "project": "beta", "target": "test" }])
    );
    assert_eq!(
        alpha.last_details("run_build")["shared_with"],
        json!([{ "project": "beta", "target": "test" }])
    );

    // 4. Gamma (--alone) now holds seat 1 and keeps the other seats closed for delta.
    gamma.wait_for_start();
    assert!(
        Queue::at(queue.path())
            .snapshot()
            .compute
            .holder
            .expect("gamma holder")
            .alone
    );
    let delta_run = delta.spawn_live(queue.path(), &["run", "test", "--json"]);
    delta_run.wait_for_stderr("delta waits for --alone", |line| {
        line.contains("Waiting for gamma (test, running ")
            && line.contains("Waiting because one of the runs must run alone.")
    });
    thread::sleep(Duration::from_millis(500));
    assert!(!delta.has("start"), "--alone must let nobody in");

    // Gamma fails alone: no shared-failure hint and empty shared_with.
    gamma.release();
    let (gamma_out, gamma_err) = gamma_run.fail_with(EXIT_REFUSED);
    assert!(!gamma_out.contains("Running beside"), "{gamma_out}");
    assert!(!gamma_err.contains("ran beside this test"), "{gamma_err}");
    assert!(!gamma_err.contains("phase run test --alone"), "{gamma_err}");
    assert_eq!(gamma.last_details("run_test")["shared_with"], json!([]));

    // Delta runs alone after gamma ends and passes with empty shared_with.
    delta.release();
    let (delta_out, delta_err) = delta_run.succeed();
    assert!(!delta_err.contains("Running beside"), "{delta_err}");
    let delta_body: Value = serde_json::from_str(&delta_out).unwrap();
    assert_eq!(delta_body["data"]["shared_with"], json!([]));
    assert_eq!(delta.last_details("run_test")["shared_with"], json!([]));
}
