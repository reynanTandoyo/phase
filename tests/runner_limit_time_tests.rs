//! Tests for the shell runner of DEC-011: cmd /C on Windows, sh -c on Unix.

#[path = "support/runner.rs"]
mod support;

use phase::runner::{RunOptions, capture, run_shell};
use std::thread;
use std::time::{Duration, Instant};
use support::*;

#[test]
fn time_limit_stops_a_slow_command_and_its_children() {
    #[cfg(windows)]
    {
        let child_pattern = "-n 24 127.0.0.1";
        let before = ping_pids(child_pattern);
        let started = Instant::now();
        let outcome = run_shell(
            "echo before-timeout&& start \"\" /b ping -n 24 127.0.0.1 >nul&& ping -n 23 127.0.0.1 >nul",
            &RunOptions::new().time_limit(Duration::from_secs(1)),
        )
        .unwrap();
        let elapsed = started.elapsed();

        let mut leftover: Vec<u32> = ping_pids(child_pattern)
            .difference(&before)
            .copied()
            .collect();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !leftover.is_empty() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(200));
            leftover = ping_pids(child_pattern)
                .difference(&before)
                .copied()
                .collect();
        }
        let _cleanup = KillOnDrop(leftover.clone());

        assert!(outcome.timed_out, "expected timed_out = true");
        assert!(!outcome.success());
        assert_ne!(outcome.exit_code, 0);
        assert!(!outcome.command_not_found());
        assert!(
            outcome.stdout.contains("before-timeout"),
            "stdout: {:?}",
            outcome.stdout
        );
        assert!(outcome.duration_ms >= 800, "{} ms", outcome.duration_ms);
        assert!(
            outcome.duration_ms < 15_000,
            "{} ms (elapsed {elapsed:?})",
            outcome.duration_ms
        );
        assert!(
            outcome.cpu_ms.is_some(),
            "expected cpu_ms to be read before closing the job"
        );
        assert!(
            outcome.peak_memory_bytes.is_some(),
            "expected peak_memory_bytes to be read before closing the job"
        );
        assert!(
            leftover.is_empty(),
            "child ping survived the time limit: {leftover:?}"
        );
    }

    #[cfg(not(windows))]
    {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("survived.txt");
        let started = Instant::now();
        let outcome = run_shell(
            "(sleep 2; echo alive > survived.txt) & echo before-timeout; sleep 20",
            &RunOptions::new()
                .cwd(dir.path())
                .time_limit(Duration::from_secs(1)),
        )
        .unwrap();
        let elapsed = started.elapsed();

        assert!(outcome.timed_out, "expected timed_out = true");
        assert!(!outcome.success());
        assert_ne!(outcome.exit_code, 0);
        assert!(!outcome.command_not_found());
        assert!(
            outcome.stdout.contains("before-timeout"),
            "stdout: {:?}",
            outcome.stdout
        );
        assert!(outcome.duration_ms >= 800, "{} ms", outcome.duration_ms);
        assert!(
            outcome.duration_ms < 15_000,
            "{} ms (elapsed {elapsed:?})",
            outcome.duration_ms
        );

        thread::sleep(Duration::from_secs(2));
        assert!(
            !marker.exists(),
            "child survived the time limit and wrote survived.txt"
        );
    }
}

#[test]
fn time_limit_does_not_affect_a_fast_command() {
    let options = RunOptions::new().time_limit(Duration::from_secs(10));
    let outcome = run_shell("echo fast", &options).unwrap();
    assert!(outcome.success(), "stderr: {}", outcome.stderr);
    assert!(!outcome.timed_out);
    assert_eq!(outcome.exit_code, 0);
    assert_eq!(outcome.stdout.trim(), "fast");
    assert!(outcome.duration_ms < 5_000, "{} ms", outcome.duration_ms);
}

#[test]
fn without_time_limit_behavior_is_unchanged() {
    assert_eq!(RunOptions::default().time_limit, None);
    let outcome = capture("echo unchanged").unwrap();
    assert!(outcome.success(), "stderr: {}", outcome.stderr);
    assert!(!outcome.timed_out);
    assert_eq!(outcome.exit_code, 0);
    assert_eq!(outcome.stdout.trim(), "unchanged");
}
