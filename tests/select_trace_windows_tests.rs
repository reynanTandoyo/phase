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

    let cmd =
        "type a.txt & dir /b d & if exist missing.txt echo x & cmd /c type b.txt & echo x> out.txt";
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
        log_dir.path().join("100.log"),
        concat!(
            "P 100 1 C:\\Windows\\System32\\cmd.exe\n",
            "C 200\n",
            "O C:\\repo\\a.txt\n",
            "W C:\\repo\\out.txt\n",
            "A C:\\repo\\missing.txt\n",
            "L C:\\repo\\d\n",
        ),
    )
    .unwrap();
    fs::write(
        log_dir.path().join("200.log"),
        "P 200 100 C:\\Windows\\System32\\cmd.exe\nO C:\\repo\\b.txt\n",
    )
    .unwrap();

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert_eq!(parsed.log.untraceable, None);
    assert_eq!(parsed.processes.len(), 2);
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
