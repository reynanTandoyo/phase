#![cfg(windows)]

use std::fs;
use std::path::Path;

use phase::runner::RunOptions;
use phase::select::trace::Tracer;
use phase::select::trace_windows::{WindowsTracer, parse_log_dir};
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

    let canonical_a = fs::canonicalize(&a_txt).unwrap_or_else(|_| a_txt.clone());
    let expected_suffix = canonical_a
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_ascii_lowercase();
    let opened_a = trace_log.opened.iter().any(|path| {
        let lower = path.to_ascii_lowercase();
        lower.ends_with(&format!("\\{expected_suffix}"))
            || lower.ends_with(&format!("/{expected_suffix}"))
    });
    assert!(
        opened_a,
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
fn check_fails_when_extraction_path_is_a_file() {
    let temp = TempDir::new().unwrap();
    let blocked = temp.path().join("not-a-dir");
    fs::write(&blocked, "block").unwrap();

    let tracer = WindowsTracer::in_dir(&blocked);
    assert!(tracer.check().is_err());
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
