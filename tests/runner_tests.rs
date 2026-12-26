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
    // The background child holds the inherited log file open for ~4 seconds
    // and writes marker.txt only if it survives past run_shell returning.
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
        "run took {elapsed:?}; the run waited for the survivor"
    );

    // The redirection creates marker.txt before `echo` writes into it, so wait
    // for the content, not just for the file.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut content = String::new();
    while Instant::now() < deadline {
        content = fs::read_to_string(&marker).unwrap_or_default();
        if content.trim() == "alive" {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    assert!(
        marker.is_file(),
        "survivor did not write marker.txt after run_shell returned"
    );
    assert_eq!(content.trim(), "alive");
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
fn keep_survivors_still_reports_a_missing_command() {
    let options = RunOptions::new().keep_survivors(true);
    let outcome = run_shell("phase-no-such-command-4f2a --version", &options).unwrap();
    assert!(!outcome.success());
    assert!(outcome.command_not_found(), "exit {}", outcome.exit_code);
    // stdout and stderr share the log file, returned as stdout.
    assert_eq!(outcome.stderr, "");
    assert!(
        outcome.stdout.contains("phase-no-such-command-4f2a"),
        "stdout: {}",
        outcome.stdout
    );
}

#[test]
fn keep_survivors_captures_stdout_and_stderr_together() {
    let options = RunOptions::new().keep_survivors(true).echo(Echo::Stderr);
    let outcome = run_shell("echo out&& 1>&2 echo err&& exit 4", &options).unwrap();
    assert_eq!(outcome.exit_code, 4);
    let lines: Vec<&str> = outcome.stdout.lines().map(str::trim).collect();
    assert_eq!(lines, ["out", "err"]);
    assert_eq!(outcome.stderr, "");
}

/// Set for the child test process that plays `phase run live-check`.
#[cfg(windows)]
const SURVIVOR_CHILD_ENV: &str = "PHASE_RUNNER_SURVIVOR_CHILD";

/// The keep-survivors run of the pipe test below, in its own process so its
/// stdout is a pipe the test reads (like an agent's shell tool reads phase).
/// It does nothing unless that test starts it.
#[cfg(windows)]
#[test]
#[ignore = "helper: run only as a child process of keep_survivors_does_not_hold_the_callers_output_pipe"]
fn survivor_child_process() {
    if std::env::var_os(SURVIVOR_CHILD_ENV).is_none() {
        return;
    }
    let options = RunOptions::new().keep_survivors(true);
    let outcome = run_shell(
        "start \"\" /b ping -n 20 127.0.0.1&& echo survivor-started",
        &options,
    )
    .unwrap();
    println!(
        "exit={} captured={}",
        outcome.exit_code,
        outcome.stdout.contains("survivor-started")
    );
}

/// The ids of the running ping processes whose command line contains `args`.
#[cfg(windows)]
fn ping_pids(args: &str) -> std::collections::BTreeSet<u32> {
    let script = format!(
        "Get-CimInstance Win32_Process | Where-Object {{ $_.Name -eq 'PING.EXE' -and $_.CommandLine -like '*{args}*' }} | ForEach-Object {{ $_.ProcessId }}"
    );
    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .collect()
}

/// Kills the listed processes when dropped, also when an assertion fails.
#[cfg(windows)]
struct KillOnDrop(Vec<u32>);

#[cfg(windows)]
impl Drop for KillOnDrop {
    fn drop(&mut self) {
        for pid in &self.0 {
            let _ = std::process::Command::new("taskkill")
                .args(["/F", "/PID", &pid.to_string()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

#[cfg(windows)]
#[test]
fn keep_survivors_does_not_hold_the_callers_output_pipe() {
    use std::process::{Command, Stdio};

    let pattern = "-n 20 127.0.0.1";
    let before = ping_pids(pattern);
    let started = Instant::now();
    // The child's stdout and stderr are pipes: output() returns only once
    // every holder of their write ends, survivors included, has closed them.
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "survivor_child_process",
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(SURVIVOR_CHILD_ENV, "1")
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
    assert!(
        stdout.contains("exit=0 captured=true"),
        "child stdout: {stdout}"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "the caller waited {elapsed:?}; the survivor held its output pipe"
    );
    assert!(
        !survivors.is_empty(),
        "the started ping is not running after the run returned"
    );
}

/// DEC-060: a configured command shares phase's console when phase has one. The
/// script asks `GetConsoleProcessList` from inside the command: it exits 0 only
/// with a console, and its output still comes back through the pipes.
#[cfg(windows)]
#[test]
fn command_shares_phases_console_when_phase_has_one() {
    if !phase::runner::has_console() {
        eprintln!("skipped: the test process has no console, so the command has none either");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("console-check.ps1");
    fs::write(
        &script,
        "Add-Type -Namespace Probe -Name Native -MemberDefinition '[DllImport(\"kernel32.dll\")] public static extern uint GetConsoleProcessList(uint[] list, uint count);'\r\n\
         $list = New-Object uint32[] 4\r\n\
         $count = [Probe.Native]::GetConsoleProcessList($list, 4)\r\n\
         Write-Output \"console-processes=$count\"\r\n\
         if ($count -gt 0) { exit 0 } else { exit 1 }\r\n",
    )
    .unwrap();
    let command = format!(
        "powershell -NoProfile -ExecutionPolicy Bypass -File \"{}\"",
        script.display()
    );
    let outcome = run_shell(&command, &RunOptions::new().cwd(dir.path())).unwrap();
    assert!(
        outcome.success(),
        "the command had no console; stdout: {} stderr: {}",
        outcome.stdout,
        outcome.stderr
    );
    assert!(
        outcome.stdout.contains("console-processes="),
        "output capture broke: {}",
        outcome.stdout
    );
}

#[cfg(windows)]
#[test]
fn a_normal_run_kills_the_started_ping() {
    let pattern = "-n 21 127.0.0.1";
    let before = ping_pids(pattern);
    let outcome = capture("start \"\" /b ping -n 21 127.0.0.1&& echo started").unwrap();
    let mut leftover: Vec<u32> = ping_pids(pattern).difference(&before).copied().collect();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !leftover.is_empty() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(200));
        leftover = ping_pids(pattern).difference(&before).copied().collect();
    }
    let _cleanup = KillOnDrop(leftover.clone());
    assert!(outcome.success(), "stderr: {}", outcome.stderr);
    assert!(outcome.stdout.contains("started"), "{}", outcome.stdout);
    assert!(
        leftover.is_empty(),
        "the ping survived a normal run: {leftover:?}"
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

const WRITER_ID_ENV: &str = "PHASE_RUNNER_CONCURRENT_WRITER";
const WRITER_COUNT: usize = 8;
const LINES_PER_WRITER: usize = 100;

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
