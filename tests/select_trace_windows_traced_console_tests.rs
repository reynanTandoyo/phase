#![cfg(windows)]

#[path = "support/select_trace_windows.rs"]
mod support;

use phase::runner::RunOptions;
use phase::select::trace::Tracer;
use phase::select::trace_windows::{WindowsTracer, parse_log_dir};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;
use support::*;
use tempfile::TempDir;

#[test]
fn traced_console_child_without_window_is_not_untraceable_and_has_conhost_j_line() {
    let Some(python) = find_working_python() else {
        return;
    };

    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");

    let cmd = format!(
        "{python} -c \"import subprocess; subprocess.run(['cmd','/c','echo hi'], creationflags=0x08000000)\""
    );
    let (outcome, trace_log) = tracer
        .run(&cmd, &RunOptions::new().cwd(work.path()), log_dir.path())
        .expect("traced python run should succeed");

    assert!(outcome.success(), "stderr={}", outcome.stderr);
    assert_eq!(
        trace_log.untraceable, None,
        "trace should be complete, got untraceable: {:?}",
        trace_log.untraceable
    );

    let parsed = parse_log_dir(log_dir.path()).expect("should parse trace logs");
    let conhost = system_conhost();
    assert!(
        parsed
            .job
            .iter()
            .filter_map(|line| line.image.as_deref())
            .any(|image| image.eq_ignore_ascii_case(&conhost)),
        "expected a J line naming {conhost}, got: {:?}",
        parsed.job
    );
}

#[test]
fn traced_normal_run_has_e_per_p_j_equals_p_and_cmd_exe_observation() {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();

    fs::write(work.path().join("a.txt"), "alpha\r\n").unwrap();
    fs::write(work.path().join("b.txt"), "beta\r\n").unwrap();

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");

    let (outcome, trace_log) = tracer
        .run(
            "type a.txt & cmd /c type b.txt",
            &RunOptions::new().cwd(work.path()),
            log_dir.path(),
        )
        .expect("traced run should succeed");

    assert!(
        outcome.success(),
        "expected exit 0, got {}: stderr={}",
        outcome.exit_code,
        outcome.stderr
    );
    assert_eq!(
        trace_log.untraceable, None,
        "trace should be complete, got untraceable: {:?}",
        trace_log.untraceable
    );
    assert!(
        contains_path_ending_with(&trace_log.opened, "cmd.exe"),
        "expected cmd.exe exe path in opened set, got: {:?}",
        trace_log.opened
    );

    let parsed = parse_log_dir(log_dir.path()).expect("should parse trace logs");
    let p_pids: BTreeSet<u32> = parsed
        .processes
        .iter()
        .map(|proc_info| proc_info.id.pid)
        .collect();
    assert!(
        p_pids.len() >= 2,
        "expected at least 2 traced processes, got: {:?}",
        parsed.processes
    );
    assert_eq!(
        ended_pids(&parsed, true),
        p_pids,
        "expected one E line per P line"
    );
    assert_eq!(
        line_pids(&parsed.job),
        p_pids,
        "expected J lines equal to P pids"
    );
}

#[test]
fn traced_command_with_quoted_pipe_and_redirect_runs_like_untraced() {
    // cmd must parse the command once: a pipe and a redirection inside quotes
    // belong to the inner command, not to the cmd that starts the launcher.
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");

    let (outcome, trace_log) = tracer
        .run(
            "cmd /d /c \"echo piped| findstr piped > inner.txt\"",
            &RunOptions::new().cwd(work.path()),
            log_dir.path(),
        )
        .expect("traced run should complete");

    assert!(
        outcome.success(),
        "exit {}: stdout={} stderr={}",
        outcome.exit_code,
        outcome.stdout,
        outcome.stderr
    );
    let inner = fs::read_to_string(work.path().join("inner.txt")).unwrap();
    assert!(inner.contains("piped"), "{inner}");
    assert_eq!(trace_log.untraceable, None);
    assert!(
        contains_path_ending_with(&trace_log.written, "inner.txt"),
        "expected inner.txt in written, got: {:?}",
        trace_log.written
    );
}

#[test]
fn traced_child_killed_after_read_keeps_read_and_trace_is_valid() {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();

    fs::write(work.path().join("read_me.txt"), "read before kill\r\n").unwrap();

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");

    // PowerShell reads the file, then kills itself with taskkill /f, so its
    // DLL never writes the E line.
    let (_outcome, trace_log) = tracer
        .run(
            "powershell -NoProfile -Command \"Get-Content -Raw read_me.txt | Out-Null; taskkill /f /pid $PID | Out-Null; Start-Sleep -Seconds 30\"",
            &RunOptions::new().cwd(work.path()),
            log_dir.path(),
        )
        .expect("traced run should complete");

    assert_eq!(
        trace_log.untraceable, None,
        "a killed process keeps a valid trace, got untraceable: {:?}",
        trace_log.untraceable
    );
    assert!(
        contains_path_ending_with(&trace_log.opened, "read_me.txt"),
        "expected read_me.txt in opened set, got: {:?}",
        trace_log.opened
    );

    let parsed = parse_log_dir(log_dir.path()).expect("should parse trace logs");
    let powershell_pids: BTreeSet<u32> = parsed
        .processes
        .iter()
        .filter(|proc_info| {
            proc_info
                .exe
                .to_ascii_lowercase()
                .ends_with("powershell.exe")
        })
        .map(|proc_info| proc_info.id.pid)
        .collect();
    assert!(
        !powershell_pids.is_empty(),
        "expected a traced powershell.exe, got: {:?}",
        parsed.processes
    );
    assert!(
        powershell_pids.is_subset(&ended_pids(&parsed, false)),
        "expected the killed powershell.exe without an E line: {:?}",
        parsed.processes
    );
}

#[test]
fn traced_junction_reports_both_junction_and_target_paths() {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();

    let real_dir = work.path().join("real_dir");
    fs::create_dir(&real_dir).unwrap();
    fs::write(real_dir.join("target.txt"), "through junction\r\n").unwrap();

    let junc_dir = work.path().join("junc_dir");
    let mklink_status = Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&junc_dir)
        .arg(&real_dir)
        .status()
        .expect("mklink /J should launch");
    assert!(mklink_status.success(), "mklink /J should succeed");

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");

    let (outcome, trace_log) = tracer
        .run(
            "type junc_dir\\target.txt",
            &RunOptions::new().cwd(work.path()),
            log_dir.path(),
        )
        .expect("traced junction run should succeed");

    assert!(
        outcome.success(),
        "expected exit 0, got {}: stderr={}",
        outcome.exit_code,
        outcome.stderr
    );
    assert_eq!(
        trace_log.untraceable, None,
        "trace should be complete, got untraceable: {:?}",
        trace_log.untraceable
    );
    assert!(
        contains_path_ending_with(&trace_log.opened, "junc_dir\\target.txt"),
        "expected junction path in opened set, got: {:?}",
        trace_log.opened
    );
    assert!(
        contains_path_ending_with(&trace_log.opened, "real_dir\\target.txt"),
        "expected target path in opened set, got: {:?}",
        trace_log.opened
    );
}

#[test]
fn traced_child_with_custom_environment_is_traced() {
    let Some(python) = find_working_python() else {
        return;
    };

    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();

    fs::write(work.path().join("c.txt"), "gamma from custom env\r\n").unwrap();

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");

    let cmd = format!(
        "{python} -c \"import subprocess, os; subprocess.run(['cmd','/c','type c.txt'], env={{'SystemRoot': os.environ['SystemRoot']}})\""
    );
    let (outcome, trace_log) = tracer
        .run(&cmd, &RunOptions::new().cwd(work.path()), log_dir.path())
        .expect("traced python run should succeed");

    assert!(
        outcome.success(),
        "expected exit 0, got {}: stderr={}",
        outcome.exit_code,
        outcome.stderr
    );
    assert!(
        outcome.stdout.contains("gamma from custom env"),
        "unexpected stdout: {:?}",
        outcome.stdout
    );
    assert_eq!(
        trace_log.untraceable, None,
        "trace should be complete, got untraceable: {:?}",
        trace_log.untraceable
    );
    assert!(
        contains_path_ending_with(&trace_log.opened, "c.txt"),
        "expected c.txt in opened, got: {:?}",
        trace_log.opened
    );

    let parsed = parse_log_dir(log_dir.path()).expect("should parse trace logs");
    let traced_pids: BTreeSet<u32> = parsed.processes.iter().map(|p| p.id.pid).collect();
    let has_child_cmd_p = parsed.processes.iter().any(|proc_info| {
        traced_pids.contains(&proc_info.parent.pid)
            && Path::new(&proc_info.exe)
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe"))
    });
    assert!(
        has_child_cmd_p,
        "expected a P line for the child cmd.exe, got processes: {:?}",
        parsed.processes
    );
}
