#![cfg(windows)]

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;

use phase::runner::RunOptions;
use phase::select::trace::Tracer;
use phase::select::trace_windows::{WindowsTracer, parse_log_dir};
use tempfile::TempDir;

fn contains_path_ending_with(paths: &BTreeSet<String>, suffix: &str) -> bool {
    let expected = suffix.to_ascii_lowercase();
    let backslash_suffix = format!("\\{expected}");
    let slash_suffix = format!("/{expected}");
    paths.iter().any(|path| {
        let lower = path.to_ascii_lowercase();
        lower.ends_with(&backslash_suffix) || lower.ends_with(&slash_suffix)
    })
}

fn find_working_python() -> Option<&'static str> {
    for candidate in ["python", "python3"] {
        let ok = Command::new(candidate)
            .args(["-c", "print('ok')"])
            .output()
            .is_ok_and(|out| {
                out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "ok"
            });
        if ok {
            return Some(candidate);
        }
    }
    None
}

#[test]
fn traced_type_reports_opened_file_and_cmd_process_line() {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();

    let a_txt = work.path().join("a.txt");
    fs::write(&a_txt, "hello from traced type\r\n").unwrap();

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");

    let (outcome, trace_log) = tracer
        .run(
            "type a.txt",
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
    assert!(
        outcome.stdout.contains("hello from traced type"),
        "unexpected stdout: {:?}",
        outcome.stdout
    );
    assert_eq!(
        trace_log.untraceable, None,
        "trace should be complete, got untraceable: {:?}",
        trace_log.untraceable
    );
    assert!(
        contains_path_ending_with(&trace_log.opened, "a.txt"),
        "expected a.txt in opened set, got: {:?}",
        trace_log.opened
    );

    let parsed = parse_log_dir(log_dir.path()).expect("should parse trace logs");
    let has_cmd_p = parsed.processes.iter().any(|proc_info| {
        Path::new(&proc_info.exe)
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe"))
    });
    assert!(
        has_cmd_p,
        "expected a P line for cmd.exe, got processes: {:?}",
        parsed.processes
    );
}

#[test]
fn traced_command_line_reports_open_list_absent_child_and_write() {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();

    fs::write(work.path().join("a.txt"), "alpha\r\n").unwrap();
    fs::write(work.path().join("b.txt"), "beta\r\n").unwrap();
    let dir_d = work.path().join("d");
    fs::create_dir(&dir_d).unwrap();
    fs::write(dir_d.join("entry.txt"), "inside d\r\n").unwrap();

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");

    let cmd = "type a.txt & dir /b d & (if exist missing.txt echo x) & cmd /c type b.txt & echo x> out.txt";
    let (outcome, trace_log) = tracer
        .run(cmd, &RunOptions::new().cwd(work.path()), log_dir.path())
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
        contains_path_ending_with(&trace_log.opened, "a.txt"),
        "expected a.txt in opened, got: {:?}",
        trace_log.opened
    );
    assert!(
        contains_path_ending_with(&trace_log.opened, "b.txt"),
        "expected b.txt in opened, got: {:?}",
        trace_log.opened
    );
    assert!(
        contains_path_ending_with(&trace_log.listed, "d"),
        "expected d in listed, got: {:?}",
        trace_log.listed
    );
    assert!(
        contains_path_ending_with(&trace_log.absent, "missing.txt"),
        "expected missing.txt in absent, got: {:?}",
        trace_log.absent
    );
    assert!(
        contains_path_ending_with(&trace_log.written, "out.txt"),
        "expected out.txt in written, got: {:?}",
        trace_log.written
    );

    let parsed = parse_log_dir(log_dir.path()).expect("should parse trace logs");
    let cmd_count = parsed
        .processes
        .iter()
        .filter(|proc_info| {
            Path::new(&proc_info.exe)
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe"))
        })
        .count();
    assert!(
        cmd_count >= 2,
        "expected P lines for both cmd.exe processes, got {} ({:?})",
        cmd_count,
        parsed.processes
    );
}

#[test]
fn traced_python_subprocess_reports_child_read() {
    let Some(python) = find_working_python() else {
        return;
    };

    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();

    fs::write(work.path().join("c.txt"), "gamma from child python\n").unwrap();

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");

    let cmd = format!(
        "{python} -c \"import subprocess, sys; subprocess.check_call([sys.executable, '-c', 'import sys; open(sys.argv[1]).read()', 'c.txt'])\""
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
}

#[test]
fn traced_python_stat_and_exists_by_name_are_observed() {
    // Python 3.12+ stats through GetFileInformationByName
    // (NtQueryInformationByName), which opens no handle.
    let Some(python) = find_working_python() else {
        return;
    };

    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();
    fs::write(work.path().join("stat_me.txt"), "x").unwrap();

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");

    let cmd = format!(
        "{python} -c \"import os; os.stat('stat_me.txt'); os.path.exists('not_here.txt')\""
    );
    let (outcome, trace_log) = tracer
        .run(&cmd, &RunOptions::new().cwd(work.path()), log_dir.path())
        .expect("traced python run should succeed");

    assert!(outcome.success(), "stderr={}", outcome.stderr);
    assert_eq!(trace_log.untraceable, None);
    assert!(
        contains_path_ending_with(&trace_log.opened, "stat_me.txt"),
        "expected stat_me.txt in opened, got: {:?}",
        trace_log.opened
    );
    assert!(
        contains_path_ending_with(&trace_log.absent, "not_here.txt"),
        "expected not_here.txt in absent, got: {:?}",
        trace_log.absent
    );
}

#[test]
fn traced_rename_reports_source_and_destination_written() {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();
    fs::write(work.path().join("before.txt"), "x").unwrap();

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");

    let (outcome, trace_log) = tracer
        .run(
            "ren before.txt after.txt",
            &RunOptions::new().cwd(work.path()),
            log_dir.path(),
        )
        .expect("traced rename should succeed");

    assert!(outcome.success(), "stderr={}", outcome.stderr);
    assert!(work.path().join("after.txt").is_file());
    assert!(
        contains_path_ending_with(&trace_log.written, "after.txt"),
        "expected after.txt in written, got: {:?}",
        trace_log.written
    );
    assert!(
        contains_path_ending_with(&trace_log.written, "before.txt"),
        "expected before.txt in written, got: {:?}",
        trace_log.written
    );
}

#[test]
fn traced_loop_opening_same_file_10000_times_logs_it_once() {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();

    fs::write(work.path().join("loop.txt"), "x").unwrap();

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");

    let (outcome, trace_log) = tracer
        .run(
            "for /L %i in (1,1,10000) do @type loop.txt >nul",
            &RunOptions::new().cwd(work.path()),
            log_dir.path(),
        )
        .expect("traced loop should succeed");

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
        contains_path_ending_with(&trace_log.opened, "loop.txt"),
        "expected loop.txt in opened, got: {:?}",
        trace_log.opened
    );

    let mut raw_open_count = 0usize;
    for entry in fs::read_dir(log_dir.path()).unwrap() {
        let path = entry.unwrap().path();
        if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("log"))
        {
            let content = fs::read_to_string(&path).unwrap();
            for line in content.lines() {
                if let Some(rest) = line.strip_prefix("O ") {
                    let lower = rest.to_ascii_lowercase();
                    if lower.ends_with("\\loop.txt") || lower.ends_with("/loop.txt") {
                        raw_open_count += 1;
                    }
                }
            }
        }
    }
    assert_eq!(
        raw_open_count, 1,
        "expected loop.txt to be logged exactly once in raw trace logs, got {raw_open_count}"
    );
}

#[test]
fn check_fails_when_extraction_path_is_a_file() {
    let temp = TempDir::new().unwrap();
    let blocked = temp.path().join("not-a-dir");
    fs::write(&blocked, "block").unwrap();

    let tracer = WindowsTracer::in_dir(&blocked);
    assert!(tracer.check().is_err());
}

#[test]
fn parse_log_dir_parses_all_line_kinds_and_checks_children() {
    let log_dir = TempDir::new().unwrap();
    fs::write(
        log_dir.path().join("launch.log"),
        "C 100\nJ 100\nJ 200\nJ 300\n",
    )
    .unwrap();
    fs::write(
        log_dir.path().join("100.log"),
        concat!(
            "P 100 1 C:\\Windows\\System32\\cmd.exe\n",
            "C 200\n",
            "O C:\\repo\\a.txt\n",
            "W C:\\repo\\out.txt\n",
            "A C:\\repo\\missing.txt\n",
            "L C:\\repo\\d\n",
            "E 100\n",
        ),
    )
    .unwrap();
    fs::write(
        log_dir.path().join("200.log"),
        "P 200 100 C:\\Windows\\System32\\cmd.exe\nO C:\\repo\\b.txt\nE 200\n",
    )
    .unwrap();
    fs::write(log_dir.path().join("300.log"), "H 300\n").unwrap();

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert_eq!(parsed.log.untraceable, None);
    assert_eq!(parsed.processes.len(), 2);
    assert_eq!(parsed.ended, BTreeSet::from([100, 200]));
    assert_eq!(parsed.job_pids, BTreeSet::from([100, 200, 300]));
    assert_eq!(parsed.helper_pids, BTreeSet::from([300]));
    assert!(parsed.log.opened.contains("C:\\Windows\\System32\\cmd.exe"));
    assert!(parsed.log.opened.contains("C:\\repo\\a.txt"));
    assert!(parsed.log.opened.contains("C:\\repo\\b.txt"));
    assert!(parsed.log.written.contains("C:\\repo\\out.txt"));
    assert!(parsed.log.absent.contains("C:\\repo\\missing.txt"));
    assert!(parsed.log.listed.contains("C:\\repo\\d"));
}

#[test]
fn parse_log_dir_marks_untraced_child_untraceable() {
    let log_dir = TempDir::new().unwrap();
    fs::write(log_dir.path().join("launch.log"), "C 4242\n").unwrap();

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert!(
        parsed
            .log
            .untraceable
            .as_deref()
            .is_some_and(|reason| reason.contains("child 4242 was not traced")),
        "unexpected untraceable: {:?}",
        parsed.log.untraceable
    );
}

#[test]
fn parse_log_dir_keeps_process_without_end_marker() {
    let log_dir = TempDir::new().unwrap();
    fs::write(log_dir.path().join("launch.log"), "C 100\nJ 100\n").unwrap();
    fs::write(
        log_dir.path().join("100.log"),
        "P 100 1 C:\\Windows\\System32\\cmd.exe\nO C:\\repo\\a.txt\n",
    )
    .unwrap();

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert_eq!(
        parsed.log.untraceable, None,
        "a killed process keeps a valid trace, got untraceable: {:?}",
        parsed.log.untraceable
    );
    assert!(parsed.log.opened.contains("C:\\repo\\a.txt"));
    assert!(parsed.ended.is_empty());
    assert_eq!(parsed.ended_without_report, BTreeSet::from([100]));
}

#[test]
fn parse_log_dir_marks_deleted_log_untraceable() {
    // A failed log write deletes the process's log: the launcher's J line
    // stays, the P line is gone.
    let log_dir = TempDir::new().unwrap();
    fs::write(
        log_dir.path().join("launch.log"),
        "C 100\nJ 100\nJ 200 C:\\tools\\dart.exe\n",
    )
    .unwrap();
    fs::write(
        log_dir.path().join("100.log"),
        "P 100 1 C:\\Windows\\System32\\cmd.exe\nE 100\n",
    )
    .unwrap();

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert!(
        parsed.log.untraceable.as_deref().is_some_and(
            |reason| reason.contains("process 200 was started outside the traced path")
        ),
        "unexpected untraceable: {:?}",
        parsed.log.untraceable
    );
    assert!(parsed.ended_without_report.is_empty());
}

#[test]
fn parse_log_dir_marks_untracked_job_pid_untraceable() {
    let log_dir = TempDir::new().unwrap();
    fs::write(log_dir.path().join("launch.log"), "J 100\nJ 555\n").unwrap();
    fs::write(
        log_dir.path().join("100.log"),
        "P 100 1 C:\\Windows\\System32\\cmd.exe\nE 100\n",
    )
    .unwrap();

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert!(
        parsed.log.untraceable.as_deref().is_some_and(
            |reason| reason.contains("process 555 was started outside the traced path")
        ),
        "unexpected untraceable: {:?}",
        parsed.log.untraceable
    );
}

#[test]
fn parse_log_dir_names_the_unresolved_path_in_the_untraceable_reason() {
    // The hook writes `U unresolved path: <API> <raw name>` (T-230); the reason
    // keeps the whole text after `U `.
    let log_dir = TempDir::new().unwrap();
    fs::write(
        log_dir.path().join("100.log"),
        concat!(
            "P 100 1 C:\\Windows\\System32\\cmd.exe\n",
            r"U unresolved path: NtCreateFile \\?\GLOBALROOT\x",
            "\n",
            "E 100\n",
        ),
    )
    .unwrap();

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert_eq!(
        parsed.log.untraceable.as_deref(),
        Some(r"unresolved path: NtCreateFile \\?\GLOBALROOT\x"),
        "unexpected untraceable: {:?}",
        parsed.log.untraceable
    );
}

fn system_conhost() -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    format!("{}\\System32\\conhost.exe", root.trim_end_matches('\\'))
}

fn write_traced_cmd_and_one_job_line(log_dir: &Path, job_line: &str) {
    fs::write(
        log_dir.join("launch.log"),
        format!("C 100\nJ 100\n{job_line}\n"),
    )
    .unwrap();
    fs::write(
        log_dir.join("100.log"),
        "P 100 1 C:\\Windows\\System32\\cmd.exe\nE 100\n",
    )
    .unwrap();
}

#[test]
fn parse_log_dir_ignores_conhost_job_pid_without_p_line() {
    let log_dir = TempDir::new().unwrap();
    let image = system_conhost();
    write_traced_cmd_and_one_job_line(log_dir.path(), &format!("J 555 {image}"));

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert_eq!(parsed.log.untraceable, None);
    assert_eq!(parsed.job_pids, BTreeSet::from([100, 555]));
    assert_eq!(parsed.job_images.get(&555), Some(&image));
}

#[test]
fn parse_log_dir_compares_the_conhost_path_case_insensitively() {
    let log_dir = TempDir::new().unwrap();
    let image = system_conhost().to_ascii_uppercase();
    write_traced_cmd_and_one_job_line(log_dir.path(), &format!("J 555 {image}"));

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert_eq!(parsed.log.untraceable, None);
}

#[test]
fn parse_log_dir_marks_other_job_image_without_p_line_untraceable() {
    let log_dir = TempDir::new().unwrap();
    write_traced_cmd_and_one_job_line(
        log_dir.path(),
        "J 555 C:\\Users\\someone\\AppData\\conhost.exe",
    );

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert!(
        parsed.log.untraceable.as_deref().is_some_and(
            |reason| reason.contains("process 555 was started outside the traced path")
        ),
        "unexpected untraceable: {:?}",
        parsed.log.untraceable
    );
}

#[test]
fn parse_log_dir_marks_job_line_without_image_untraceable() {
    let log_dir = TempDir::new().unwrap();
    write_traced_cmd_and_one_job_line(log_dir.path(), "J 555");

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert_eq!(parsed.job_pids, BTreeSet::from([100, 555]));
    assert!(!parsed.job_images.contains_key(&555));
    assert!(
        parsed.log.untraceable.as_deref().is_some_and(
            |reason| reason.contains("process 555 was started outside the traced path")
        ),
        "unexpected untraceable: {:?}",
        parsed.log.untraceable
    );
}

#[test]
fn parse_log_dir_keeps_job_image_with_spaces() {
    let log_dir = TempDir::new().unwrap();
    write_traced_cmd_and_one_job_line(log_dir.path(), "J 555 C:\\Program Files\\x y\\tool.exe");

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert_eq!(
        parsed.job_images.get(&555).map(String::as_str),
        Some("C:\\Program Files\\x y\\tool.exe")
    );
}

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
            .job_images
            .values()
            .any(|image| image.eq_ignore_ascii_case(&conhost)),
        "expected a J line naming {conhost}, got: {:?}",
        parsed.job_images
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
        .map(|proc_info| proc_info.pid)
        .collect();
    assert!(
        p_pids.len() >= 2,
        "expected at least 2 traced processes, got: {:?}",
        parsed.processes
    );
    assert_eq!(
        parsed.ended, p_pids,
        "expected one E line per P line: ended={:?}, p_pids={:?}",
        parsed.ended, p_pids
    );
    assert_eq!(
        parsed.job_pids, p_pids,
        "expected J lines equal to P pids: job_pids={:?}, p_pids={:?}",
        parsed.job_pids, p_pids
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
        .map(|proc_info| proc_info.pid)
        .collect();
    assert!(
        !powershell_pids.is_empty(),
        "expected a traced powershell.exe, got: {:?}",
        parsed.processes
    );
    assert!(
        powershell_pids.is_subset(&parsed.ended_without_report),
        "expected the killed powershell.exe without an E line: powershell={:?}, ended_without_report={:?}",
        powershell_pids,
        parsed.ended_without_report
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
    let traced_pids: BTreeSet<u32> = parsed.processes.iter().map(|p| p.pid).collect();
    let has_child_cmd_p = parsed.processes.iter().any(|proc_info| {
        traced_pids.contains(&proc_info.parent_pid)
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
