//! Tests for the shell runner of DEC-011: cmd /C on Windows, sh -c on Unix.

#[path = "support/runner.rs"]
mod support;

use phase::runner::{RunOptions, capture, run_shell};
use std::time::{Duration, Instant};
use support::*;

/// Locates Git for Windows's `bash.exe` without ever picking WSL's
/// `C:\Windows\System32\bash.exe` (GitHub #31).
#[cfg(windows)]
fn find_git_for_windows_bash() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;

    let mut candidates = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = std::env::var_os(var) {
            let git = PathBuf::from(root).join("Git");
            candidates.push(git.join("bin").join("bash.exe"));
            candidates.push(git.join("usr").join("bin").join("bash.exe"));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let git = PathBuf::from(local).join("Programs").join("Git");
        candidates.push(git.join("bin").join("bash.exe"));
        candidates.push(git.join("usr").join("bin").join("bash.exe"));
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            if dir.join("git.exe").is_file() {
                candidates.push(dir.join("bash.exe"));
                if let Some(parent) = dir.parent() {
                    candidates.push(parent.join("bin").join("bash.exe"));
                    candidates.push(parent.join("usr").join("bin").join("bash.exe"));
                }
            }
        }
    }
    candidates.into_iter().find(|path| path.is_file())
}

const WRITER_ID_ENV: &str = "PHASE_RUNNER_CONCURRENT_WRITER";

const WRITER_COUNT: usize = 8;

const LINES_PER_WRITER: usize = 100;

/// A PowerShell command that computes until its process used one second of CPU
/// time, so the result does not depend on how busy the PC is.
#[cfg(windows)]
const BURN_ONE_CPU_SECOND: &str = "powershell -NoProfile -Command \"$p = [Diagnostics.Process]::GetCurrentProcess(); while ($p.TotalProcessorTime.TotalMilliseconds -lt 1000) { $p.Refresh() }\"";

/// Asserts about one second of CPU time; PowerShell's own start is included.
#[cfg(windows)]
fn assert_about_one_cpu_second(outcome: &phase::runner::RunOutcome) {
    assert!(outcome.success(), "stderr: {}", outcome.stderr);
    let cpu_ms = outcome.cpu_ms.expect("cpu_ms");
    assert!((950..6000).contains(&cpu_ms), "cpu_ms: {cpu_ms}");
}

#[cfg(windows)]
const RUN_METER_CHILD_ENV: &str = "PHASE_RUNNER_METER_CHILD";

#[cfg(windows)]
const RUN_METER_PEAK_BYTES: usize = 200 * 1024 * 1024;

#[cfg(windows)]
fn own_cpu_ms() -> u64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut create, mut exit, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: GetCurrentProcess is valid and all pointers refer to local FILETIMEs.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut create,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    assert_ne!(ok, 0, "GetProcessTimes failed");
    let to_u64 = |ft: FILETIME| (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    to_u64(kernel).saturating_add(to_u64(user)) / 10_000
}

/// GitHub #31: Git for Windows bash fails on its first write when stdout/stderr
/// point at a file opened with `append(true)`. Opening the log with `write(true)`
/// lets bash scripts write to both stdout and stderr in a keep-survivors run.
#[cfg(windows)]
#[test]
fn keep_survivors_runs_git_bash_and_captures_stdout_and_stderr() {
    let Some(bash) = find_git_for_windows_bash() else {
        eprintln!("skipped: Git for Windows bash.exe is not installed");
        return;
    };
    let command = format!(
        "\"{}\" -c \"echo from-bash-stdout; echo from-bash-stderr >&2\"",
        bash.display()
    );
    let outcome = run_shell(&command, &RunOptions::new().keep_survivors(true)).unwrap();
    assert!(
        outcome.success(),
        "git bash failed with exit {}: {}",
        outcome.exit_code,
        outcome.stdout
    );
    assert!(
        outcome.stdout.contains("from-bash-stdout"),
        "missing stdout: {:?}",
        outcome.stdout
    );
    assert!(
        outcome.stdout.contains("from-bash-stderr"),
        "missing stderr: {:?}",
        outcome.stdout
    );
    assert_eq!(outcome.stderr, "");
}

/// Helper for `keep_survivors_concurrent_writers_lose_no_lines`.
#[test]
#[ignore = "helper: run only as a child process of keep_survivors_concurrent_writers_lose_no_lines"]
fn concurrent_log_writer_helper() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let Some(role) = std::env::var_os(WRITER_ID_ENV) else {
        return;
    };
    let role = role.to_string_lossy();
    if role == "parent" {
        let exe = std::env::current_exe().unwrap();
        let mut children = Vec::with_capacity(WRITER_COUNT);
        for id in 0..WRITER_COUNT {
            let child = Command::new(&exe)
                .args([
                    "concurrent_log_writer_helper",
                    "--exact",
                    "--ignored",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(WRITER_ID_ENV, id.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap();
            children.push(child);
        }
        for mut child in children {
            assert!(child.wait().unwrap().success());
        }
        return;
    }

    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    for line in 0..LINES_PER_WRITER {
        // Leading and trailing newlines in one write keep each marker on its
        // own line even next to the test harness's un-terminated status line.
        let text = format!("\nWRITER-{role}-{line}\n");
        if line % 2 == 0 {
            stdout.write_all(text.as_bytes()).unwrap();
            stdout.flush().unwrap();
        } else {
            stderr.write_all(text.as_bytes()).unwrap();
            stderr.flush().unwrap();
        }
    }
}

#[test]
fn keep_survivors_concurrent_writers_lose_no_lines() {
    use std::collections::BTreeSet;

    let exe = std::env::current_exe().unwrap();
    let command = format!(
        "\"{}\" concurrent_log_writer_helper --exact --ignored --nocapture --test-threads=1",
        exe.display()
    );
    let options = RunOptions::new()
        .keep_survivors(true)
        .env(WRITER_ID_ENV, "parent");
    let outcome = run_shell(&command, &options).unwrap();
    assert!(
        outcome.success(),
        "concurrent writers failed (exit {}): {}",
        outcome.exit_code,
        outcome.stdout
    );

    let seen: BTreeSet<&str> = outcome
        .stdout
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("WRITER-"))
        .collect();
    let mut missing = Vec::new();
    for writer in 0..WRITER_COUNT {
        for line in 0..LINES_PER_WRITER {
            let expected = format!("WRITER-{writer}-{line}");
            if !seen.contains(expected.as_str()) {
                missing.push(expected);
            }
        }
    }
    assert!(
        missing.is_empty(),
        "lost {} of {} lines (first few: {:?})",
        missing.len(),
        WRITER_COUNT * LINES_PER_WRITER,
        &missing[..missing.len().min(10)]
    );
}

#[cfg(windows)]
#[test]
fn a_busy_command_reports_its_cpu_time() {
    assert_about_one_cpu_second(&capture(BURN_ONE_CPU_SECOND).unwrap());
}

#[cfg(windows)]
#[test]
fn the_cpu_time_includes_a_grandchild_that_already_ended() {
    let command = format!("cmd /D /C {BURN_ONE_CPU_SECOND}&& echo done");
    let outcome = capture(&command).unwrap();
    assert_eq!(outcome.stdout.trim(), "done");
    assert_about_one_cpu_second(&outcome);
}

#[cfg(windows)]
#[test]
fn a_command_that_holds_200_mb_reports_at_least_that_peak() {
    let outcome = capture(
        "powershell -NoProfile -Command \"$b = New-Object byte[] 209715200; Write-Output $b.Length\"",
    )
    .unwrap();
    assert_eq!(outcome.stdout.trim(), "209715200", "{}", outcome.stderr);
    let peak = outcome.peak_memory_bytes.expect("peak_memory_bytes");
    assert!(peak >= 209_715_200, "peak: {peak}");
}

#[test]
fn a_run_without_a_job_object_reports_no_usage() {
    let options = RunOptions::new().keep_survivors(true);
    let outcome = run_shell("echo hi", &options).unwrap();
    assert!(outcome.success());
    assert_eq!(outcome.cpu_ms, None);
    assert_eq!(outcome.peak_memory_bytes, None);
}

#[test]
fn an_outcome_without_usage_still_reads() {
    let outcome: phase::runner::RunOutcome =
        serde_json::from_str(r#"{"exit_code":0,"stdout":"","stderr":"","duration_ms":5}"#).unwrap();
    assert_eq!(outcome.cpu_ms, None);
    assert_eq!(outcome.peak_memory_bytes, None);
    assert!(!outcome.timed_out);
}

#[cfg(windows)]
#[test]
#[ignore = "helper: run only as a child process of run_meter_measures_children_nests_and_keeps_survivors"]
fn run_meter_child_process() {
    use std::process::{Command, Stdio};

    let Some(role) = std::env::var_os(RUN_METER_CHILD_ENV) else {
        return;
    };
    if role == "work" {
        let mut mem = vec![1u8; RUN_METER_PEAK_BYTES];
        std::hint::black_box(&mut mem);
        let start = own_cpu_ms();
        let mut acc = 0u64;
        while own_cpu_ms().saturating_sub(start) < 1000 {
            for i in 0..100_000u64 {
                acc = acc.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(i);
            }
            std::hint::black_box(acc);
        }
        assert_eq!(mem[0], 1);
        assert_eq!(mem[RUN_METER_PEAK_BYTES - 1], 1);
        return;
    }

    let meter = phase::runner::RunMeter::attach_current().expect("RunMeter::attach_current");

    // 1. Direct child outside run_shell (like todo and its task checks).
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "run_meter_child_process",
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(RUN_METER_CHILD_ENV, "work")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "work child failed: {status:?}");

    // 2. Contained run_shell nests its own kill-on-close Job Object inside RunMeter.
    let nested = run_shell("echo nested-ok", &RunOptions::new()).unwrap();
    assert!(nested.success(), "nested stderr: {}", nested.stderr);
    assert_eq!(nested.stdout.trim(), "nested-ok");

    // 3. A keep-survivors child must live on after RunMeter drops and this process exits.
    let survivor = run_shell(
        "start \"\" /b ping -n 22 127.0.0.1&& echo survivor-ok",
        &RunOptions::new().keep_survivors(true),
    )
    .unwrap();
    assert!(survivor.success(), "survivor stdout: {}", survivor.stdout);
    assert!(survivor.stdout.contains("survivor-ok"));

    let (cpu_ms, peak_bytes) = meter.usage();
    println!(
        "METER cpu_ms={} peak_bytes={}",
        cpu_ms.expect("cpu_ms"),
        peak_bytes.expect("peak_memory_bytes")
    );
}

#[cfg(windows)]
#[test]
fn run_meter_measures_children_nests_and_keeps_survivors() {
    use std::process::{Command, Stdio};

    let pattern = "-n 22 127.0.0.1";
    let before = ping_pids(pattern);
    let started = Instant::now();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "run_meter_child_process",
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(RUN_METER_CHILD_ENV, "parent")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let elapsed = started.elapsed();
    let survivors: Vec<u32> = ping_pids(pattern).difference(&before).copied().collect();
    let _cleanup = KillOnDrop(survivors.clone());

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "child failed: {stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // The test harness prints the name of the test on the same line.
    let line = stdout
        .lines()
        .find_map(|line| line.find("METER ").map(|at| &line[at..]))
        .unwrap_or_else(|| panic!("missing METER line: {stdout}"));
    let mut cpu_ms = None;
    let mut peak_bytes = None;
    for part in line.split_whitespace().skip(1) {
        if let Some(v) = part.strip_prefix("cpu_ms=") {
            cpu_ms = v.parse::<u64>().ok();
        } else if let Some(v) = part.strip_prefix("peak_bytes=") {
            peak_bytes = v.parse::<u64>().ok();
        }
    }
    assert!(
        cpu_ms.is_some_and(|ms| ms >= 950),
        "expected >= 950 ms CPU time, got {cpu_ms:?} ({line})"
    );
    assert!(
        peak_bytes.is_some_and(|b| b >= RUN_METER_PEAK_BYTES as u64),
        "expected >= {RUN_METER_PEAK_BYTES} peak bytes, got {peak_bytes:?} ({line})"
    );
    assert!(
        elapsed < Duration::from_secs(15),
        "caller waited {elapsed:?}; survivor held output pipe"
    );
    assert!(
        !survivors.is_empty(),
        "survivor was killed when RunMeter dropped or process exited"
    );
}
