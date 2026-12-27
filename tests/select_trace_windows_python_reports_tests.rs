#![cfg(windows)]

#[path = "support/select_trace_windows.rs"]
mod support;

use phase::runner::RunOptions;
use phase::select::trace::Tracer;
use phase::select::trace_windows::{ProcessId, WindowsTracer, parse_log_dir};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use support::*;
use tempfile::TempDir;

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
            "S C:\\tools|pnpm\"*\n",
            "S C:\\|a |*\n",
            "S C:\\repo\\no-pattern\n",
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
    assert_eq!(ended_pids(&parsed, true), BTreeSet::from([100, 200]));
    assert_eq!(line_pids(&parsed.job), BTreeSet::from([100, 200, 300]));
    assert_eq!(
        parsed.helpers,
        [ProcessId {
            pid: 300,
            created: None
        }]
    );
    assert!(parsed.log.opened.contains("C:\\Windows\\System32\\cmd.exe"));
    assert!(parsed.log.opened.contains("C:\\repo\\a.txt"));
    assert!(parsed.log.opened.contains("C:\\repo\\b.txt"));
    assert!(parsed.log.written.contains("C:\\repo\\out.txt"));
    assert!(parsed.log.absent.contains("C:\\repo\\missing.txt"));
    assert_eq!(
        parsed.log.listed,
        paths(&["C:\\repo\\d", "C:\\repo\\no-pattern"])
    );
    // No folder name holds a `|`, so the first one ends it.
    let searched = [("C:\\", "a |*"), ("C:\\tools", "pnpm\"*")]
        .map(|(folder, pattern)| (folder.to_string(), pattern.to_string()));
    assert_eq!(parsed.log.searched, BTreeSet::from(searched.clone()));
    let by_cmd = parsed.processes.iter().find(|p| p.id.pid == 100).unwrap();
    assert_eq!(by_cmd.log.searched, BTreeSet::from(searched));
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
