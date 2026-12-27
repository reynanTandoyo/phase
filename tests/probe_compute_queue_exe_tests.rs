//! Integration tests for `phase run probe` (T-319, DEC-076, GitHub #34).

#[path = "support/probe.rs"]
mod support;

use phase::error::EXIT_LOCK_BUSY;
use phase::integrity;
use phase::queue::{QUEUE_DIR_ENV, Queue, Request, Target};
use phase::state::PhaseKind;
use serde_json::Value;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use support::*;
use tempfile::TempDir;

fn path_with_tools() -> std::ffi::OsString {
    let mut paths = vec![tools().bin_dir.clone()];
    if let Some(existing) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&existing));
    }
    std::env::join_paths(paths).unwrap()
}

// ------------------------------------------------------------------ compute queue

#[test]
fn probe_waits_its_turn_in_compute_lane_and_wait_time_does_not_count_toward_limit() {
    // 0.05 min = 3.0 seconds limit. We hold the Compute lane for 3.5 seconds
    // (longer than the probe time limit!) so the test proves BOTH that the
    // probe waits in the Compute lane AND that waiting time does not eat into
    // `probe_minutes`.
    let toml = format!("probe_minutes = 0.05\n{DEFAULT_TOML}");
    let env = Env::new(PhaseKind::Code, &toml);
    let queue_dir = TempDir::new().unwrap();
    let queue = Queue::at(queue_dir.path());

    // Hold the Compute lane exclusively so the probe must wait.
    let holder = queue
        .acquire(
            &Request {
                target: Target::Test,
                repo_root: env.repo.root().to_path_buf(),
                expected_ms: Some(1000),
                alone: true,
                expected_peak_bytes: None,
            },
            false,
            |_| {},
        )
        .unwrap();

    // First verify `--no-wait` returns exit code 3 (lock busy) and uses no probe slot.
    let no_wait_output = Command::new(env!("CARGO_BIN_EXE_phase"))
        .args([
            "run",
            "probe",
            "--no-wait",
            "--json",
            "--dir",
            &env.repo.root().display().to_string(),
            "--reason",
            "busy check",
            "--",
            &tools().helper.display().to_string(),
            "ok",
        ])
        .env(QUEUE_DIR_ENV, queue_dir.path())
        .env("PATH", path_with_tools())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(
        no_wait_output.status.code(),
        Some(EXIT_LOCK_BUSY),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&no_wait_output.stdout),
        String::from_utf8_lossy(&no_wait_output.stderr)
    );
    assert_eq!(env.state().probes_used, 0);

    // Now start a waiting probe via the real binary.
    let child = Command::new(env!("CARGO_BIN_EXE_phase"))
        .args([
            "run",
            "probe",
            "--json",
            "--dir",
            &env.repo.root().display().to_string(),
            "--reason",
            "measure after queue wait",
            "--",
            &tools().helper.display().to_string(),
            "ok",
        ])
        .env(QUEUE_DIR_ENV, queue_dir.path())
        .env("PATH", path_with_tools())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    // Wait until the probe is visibly waiting in the Compute lane.
    let deadline = Instant::now() + Duration::from_secs(30);
    while !queue
        .snapshot()
        .compute
        .waiting
        .iter()
        .any(|entry| entry.target == Target::Probe)
    {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for probe to enter Compute queue: {:?}",
            queue.snapshot()
        );
        thread::sleep(Duration::from_millis(20));
    }

    // Hold the lane longer than `probe_minutes` (3.0 s) before releasing.
    thread::sleep(Duration::from_millis(3_300));
    drop(holder);

    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "probe should pass after wait (time in line must not count toward probe_minutes)\nstdout: {stdout}\nstderr: {stderr}"
    );
    let envelope: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["command"], "run probe");
    assert_eq!(envelope["data"]["outcome"], "pass");
    assert!(
        envelope["data"]["waited_ms"].as_u64().unwrap_or(0) >= 3_000,
        "expected waited_ms >= 3000: {}",
        envelope["data"]
    );
    assert!(
        envelope["data"]["duration_ms"].as_u64().unwrap_or(u64::MAX) < 3_000,
        "expected duration_ms < 3000: {}",
        envelope["data"]
    );
    assert_eq!(env.state().probes_used, 1);
    integrity::verify(&env.store).unwrap();
}
