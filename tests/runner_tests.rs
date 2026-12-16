//! Tests for the shell runner of DEC-011: cmd /C on Windows, sh -c on Unix.

use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use phase::runner::{Echo, RunOptions, capture, run_shell};

#[test]
fn exit_zero_succeeds_and_captures_stdout() {
    let outcome = capture("echo hello").unwrap();
    assert_eq!(outcome.exit_code, 0);
    assert!(outcome.success());
    assert!(!outcome.command_not_found());
    assert_eq!(outcome.stdout.trim(), "hello");
    assert_eq!(outcome.stderr, "");
}

#[test]
fn non_zero_exit_code_is_reported_not_an_error() {
    let outcome = capture("exit 3").unwrap();
    assert_eq!(outcome.exit_code, 3);
    assert!(!outcome.success());
    assert!(!outcome.command_not_found());
}

#[test]
fn stderr_is_captured_separately() {
    let outcome = capture("1>&2 echo oops").unwrap();
    assert!(outcome.success());
    assert_eq!(outcome.stdout, "");
    assert_eq!(outcome.stderr.trim(), "oops");
}

#[test]
fn stdout_and_stderr_are_both_captured() {
    let outcome = capture("echo out&& 1>&2 echo err&& exit 4").unwrap();
    assert_eq!(outcome.exit_code, 4);
    assert_eq!(outcome.stdout.trim(), "out");
    assert_eq!(outcome.stderr.trim(), "err");
}

#[test]
fn missing_command_is_a_failed_outcome_with_a_message() {
    let outcome = capture("phase-no-such-command-4f2a --version").unwrap();
    assert!(!outcome.success());
    assert!(outcome.command_not_found(), "exit {}", outcome.exit_code);
    if cfg!(windows) {
        // cmd reports 9009, or 1 under `cmd /D /S /C` on some machines.
        assert!(
            [1, 9009].contains(&outcome.exit_code),
            "exit {}",
            outcome.exit_code
        );
    } else {
        assert_eq!(outcome.exit_code, 127);
    }
    assert!(
        outcome.stderr.contains("phase-no-such-command-4f2a"),
        "stderr: {}",
        outcome.stderr
    );
}

#[test]
fn empty_command_is_a_config_error() {
    for command in ["", "   "] {
        let error = capture(command).unwrap_err();
        assert_eq!(error.code(), "config_error");
        assert_eq!(error.exit_code(), 2);
    }
}

#[test]
fn missing_working_directory_is_a_command_failed_error() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("does-not-exist");
    let error = run_shell("echo hi", &RunOptions::new().cwd(&missing)).unwrap_err();
    assert_eq!(error.code(), "command_failed");
    assert_eq!(error.exit_code(), 1);
    assert!(error.hint().unwrap_or_default().contains("does-not-exist"));
}

#[test]
fn runs_in_the_given_working_directory() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("marker.txt"), "inside").unwrap();
    let command = if cfg!(windows) {
        "type marker.txt"
    } else {
        "cat marker.txt"
    };
    let outcome = run_shell(command, &RunOptions::new().cwd(dir.path())).unwrap();
    assert!(outcome.success(), "stderr: {}", outcome.stderr);
    assert_eq!(outcome.stdout.trim(), "inside");
}

#[test]
fn extra_environment_variables_reach_the_command() {
    let command = if cfg!(windows) {
        "echo %PHASE_RUNNER_TEST%"
    } else {
        "echo \"$PHASE_RUNNER_TEST\""
    };
    let options = RunOptions::new().env("PHASE_RUNNER_TEST", "from-phase");
    let outcome = run_shell(command, &options).unwrap();
    assert_eq!(outcome.stdout.trim(), "from-phase");
}

#[test]
fn non_utf8_output_is_decoded_lossily() {
    let dir = tempfile::tempdir().unwrap();
    // No leading FF FE: cmd's `type` would read that as a UTF-16 BOM.
    fs::write(dir.path().join("bytes.bin"), [0x80, b'o', b'k', 0xff]).unwrap();
    let command = if cfg!(windows) {
        "type bytes.bin"
    } else {
        "cat bytes.bin"
    };
    let outcome = run_shell(command, &RunOptions::new().cwd(dir.path())).unwrap();
    assert!(outcome.success(), "stderr: {}", outcome.stderr);
    assert!(outcome.stdout.contains('\u{fffd}'), "{:?}", outcome.stdout);
    assert!(outcome.stdout.contains("ok"), "{:?}", outcome.stdout);
}

#[test]
fn quoting_reaches_the_shell_verbatim() {
    let outcome = capture("echo \"a  b\"&& echo c").unwrap();
    assert!(outcome.success());
    let lines: Vec<&str> = outcome.stdout.lines().map(str::trim).collect();
    if cfg!(windows) {
        // cmd.exe echoes the quotes themselves.
        assert_eq!(lines, ["\"a  b\"", "c"]);
    } else {
        assert_eq!(lines, ["a  b", "c"]);
    }
}

#[cfg(windows)]
#[test]
fn multi_line_command_is_refused_on_windows() {
    let error = capture("echo one\necho two").unwrap_err();
    assert_eq!(error.code(), "config_error");
}

#[cfg(unix)]
#[test]
fn multi_line_command_runs_every_line_on_unix() {
    let outcome = capture("echo one\necho two").unwrap();
    assert_eq!(outcome.stdout, "one\ntwo\n");
}

#[test]
fn streaming_still_captures_the_output() {
    for echo in [Echo::Split, Echo::Stderr] {
        let options = RunOptions::new().echo(echo);
        let outcome = run_shell("echo streamed&& 1>&2 echo streamed-err", &options).unwrap();
        assert!(outcome.success());
        assert_eq!(outcome.stdout.trim(), "streamed");
        assert_eq!(outcome.stderr.trim(), "streamed-err");
    }
}

#[test]
fn duration_is_measured() {
    let command = if cfg!(windows) {
        "ping -n 2 127.0.0.1 >nul"
    } else {
        "sleep 1"
    };
    let outcome = capture(command).unwrap();
    assert!(outcome.success(), "stderr: {}", outcome.stderr);
    assert!(outcome.duration_ms >= 800, "{} ms", outcome.duration_ms);
    assert!(outcome.duration_ms < 30_000, "{} ms", outcome.duration_ms);
}

#[test]
fn background_children_are_killed_when_the_shell_exits() {
    // The background child inherits the output pipes and would hold them
    // open for about 30 seconds unless the runner kills the process tree.
    let command = if cfg!(windows) {
        "start /b ping -n 30 127.0.0.1 >nul&& echo started"
    } else {
        "sleep 30 & echo started"
    };
    let started = Instant::now();
    let outcome = capture(command).unwrap();
    let elapsed = started.elapsed();
    assert!(outcome.success(), "stderr: {}", outcome.stderr);
    assert_eq!(outcome.stdout.trim(), "started");
    assert!(
        elapsed < Duration::from_secs(15),
        "run took {elapsed:?}; the background child was not killed"
    );
}

#[test]
fn keep_survivors_leaves_background_children_alive_and_returns_promptly() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("marker.txt");
    // The background child holds the inherited pipes open for ~4 seconds and
    // writes marker.txt only if it survives past run_shell returning.
    let command = if cfg!(windows) {
        "start \"\" /b cmd /c \"ping -n 5 127.0.0.1 >nul && echo alive> marker.txt\" && echo started"
    } else {
        "(sleep 4; echo alive > marker.txt) & echo started"
    };
    let options = RunOptions::new().cwd(dir.path()).keep_survivors(true);
    let started = Instant::now();
    let outcome = run_shell(command, &options).unwrap();
    let elapsed = started.elapsed();
    assert!(outcome.success(), "stderr: {}", outcome.stderr);
    assert_eq!(outcome.stdout.trim(), "started");
    assert!(
        elapsed < Duration::from_secs(10),
        "run took {elapsed:?}; pipe readers did not time out"
    );

    let deadline = Instant::now() + Duration::from_secs(10);
    while !marker.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(100));
    }
    assert!(
        marker.is_file(),
        "survivor did not write marker.txt after run_shell returned"
    );
    assert_eq!(fs::read_to_string(&marker).unwrap().trim(), "alive");
}

#[test]
fn without_keep_survivors_background_child_is_killed_before_it_can_finish() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("marker.txt");
    let command = if cfg!(windows) {
        "start \"\" /b cmd /c \"ping -n 3 127.0.0.1 >nul && echo alive> marker.txt\" && echo started"
    } else {
        "(sleep 2; echo alive > marker.txt) & echo started"
    };
    let options = RunOptions::new().cwd(dir.path());
    let outcome = run_shell(command, &options).unwrap();
    assert!(outcome.success(), "stderr: {}", outcome.stderr);
    assert_eq!(outcome.stdout.trim(), "started");

    thread::sleep(Duration::from_secs(3));
    assert!(
        !marker.exists(),
        "background child survived without keep_survivors and wrote marker.txt"
    );
}

#[test]
fn outcome_serializes_with_its_four_fields() {
    let outcome = capture("exit 0").unwrap();
    let json = serde_json::to_value(&outcome).unwrap();
    for field in ["exit_code", "stdout", "stderr", "duration_ms"] {
        assert!(json.get(field).is_some(), "missing {field}");
    }
}
