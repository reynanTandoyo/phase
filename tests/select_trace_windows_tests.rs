#![cfg(windows)]

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::Command;

use phase::runner::RunOptions;
use phase::select::FileUniverse;
use phase::select::trace::{
    DigestContext, Observation, SplitTrace, TraceLog, TraceRoots, Tracer, digest, digest_all,
    matches_pattern, normalize, search_finds,
};
use phase::select::trace_windows::{
    ParsedTrace, ProcessId, ProcessLine, TracedProcess, WindowsTracer, parse_log_dir,
};
use tempfile::TempDir;
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY};

/// The process IDs that `C` or `J` lines name.
fn line_pids(lines: &[ProcessLine]) -> BTreeSet<u32> {
    lines.iter().map(|line| line.id.pid).collect()
}

/// The image path in the `C` or `J` line of the process `pid`.
fn image_of(lines: &[ProcessLine], pid: u32) -> Option<&str> {
    let line = lines.iter().find(|line| line.id.pid == pid)?;
    line.image.as_deref()
}

/// The IDs of the traced processes that wrote an end marker, or that did not.
fn ended_pids(parsed: &ParsedTrace, ended: bool) -> BTreeSet<u32> {
    let processes = parsed.processes.iter();
    processes
        .filter(|process| process.ended == ended)
        .map(|process| process.id.pid)
        .collect()
}

fn contains_path_ending_with(paths: &BTreeSet<String>, suffix: &str) -> bool {
    let expected = suffix.to_ascii_lowercase();
    let backslash_suffix = format!("\\{expected}");
    let slash_suffix = format!("/{expected}");
    paths.iter().any(|path| {
        let lower = path.to_ascii_lowercase();
        lower.ends_with(&backslash_suffix) || lower.ends_with(&slash_suffix)
    })
}

/// True when `program` runs with `args` and prints `ok`.
fn prints_ok(program: &str, args: &[&str]) -> bool {
    let out = Command::new(program).args(args).output();
    out.is_ok_and(|out| out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "ok")
}

fn find_working_python() -> Option<&'static str> {
    ["python", "python3"]
        .into_iter()
        .find(|python| prints_ok(python, &["-c", "print('ok')"]))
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

#[test]
fn parse_log_dir_names_a_lost_program_from_its_c_line_or_its_j_line() {
    let log_dir = write_logs(&[
        (
            "launch.log",
            "C 100 C:\\Windows\\System32\\cmd.exe\nJ 100\nJ 301\nJ 302 C:\\my tools\\j.exe\nJ 303\n",
        ),
        (
            "100.log",
            "P 100 1 C:\\Windows\\System32\\cmd.exe\nC 301 C:\\my tools\\c.exe\nC 302\nC 303\nE 100\n",
        ),
    ]);

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert_eq!(image_of(&parsed.children, 301), Some("C:\\my tools\\c.exe"));
    assert_eq!(
        line_pids(&parsed.children),
        BTreeSet::from([100, 301, 302, 303])
    );
    let reasons = parsed.log.untraceable.as_deref().unwrap();
    for reason in [
        "child 301 (C:\\my tools\\c.exe) was not traced",
        "child 302 (C:\\my tools\\j.exe) was not traced",
        "child 303 was not traced",
        "process 301 (C:\\my tools\\c.exe) was started outside the traced path",
        "process 302 (C:\\my tools\\j.exe) was started outside the traced path",
        "process 303 was started outside the traced path",
    ] {
        assert!(reasons.contains(reason), "{reason}: {reasons}");
    }
}

#[test]
fn parse_log_dir_notices_a_lost_child_whose_id_a_traced_process_got() {
    // cmd starts a.exe and then b.exe, and both get the ID 200.
    let parse = |a: &str, b: &str, traced: &[&str]| {
        let first = format!(
            "P 100@1 1 C:\\Windows\\System32\\cmd.exe\n\
             C {a} C:\\tools\\a.exe\nC {b} C:\\tools\\b.exe\nE 100\n"
        );
        let second: String = traced
            .iter()
            .map(|id| format!("P {id} 100@1 C:\\tools\\x.exe\nE 200\n"))
            .collect();
        let logs = [
            ("launch.log", "C 100@1\nJ 100@1\n"),
            ("100.log", first.as_str()),
            ("200.log", second.as_str()),
        ];
        parse_log_dir(write_logs(&logs).path()).unwrap()
    };

    // The creation times tell which of the two was lost.
    let parsed = parse("200@10", "200@20", &["200@20"]);
    assert_eq!(
        parsed.log.untraceable.as_deref(),
        Some("child 200 (C:\\tools\\a.exe) was not traced")
    );
    assert!(parsed.reused_pids.is_empty());
    // Without them it is only known that one of them was.
    let parsed = parse("200", "200", &["200"]);
    assert_eq!(
        parsed.log.untraceable.as_deref(),
        Some("child 200 was not traced")
    );
    assert_eq!(parsed.reused_pids, BTreeSet::from([200]));
    // Both were traced, one after the other.
    for (a, b) in [("200@10", "200@20"), ("200", "200")] {
        let parsed = parse(a, b, &[a, b]);
        assert_eq!(parsed.log.untraceable, None, "{a} {b}");
        assert!(parsed.reused_pids.is_empty(), "{a} {b}");
    }
}

#[test]
fn parse_log_dir_matches_job_lines_by_creation_time() {
    let untraceable = |job: &str, second: &str| {
        let launch = format!("C 100@1\nJ 100@1\n{job}");
        let logs = [
            ("launch.log", launch.as_str()),
            (
                "100.log",
                "P 100@1 1 C:\\Windows\\System32\\cmd.exe\nE 100\n",
            ),
            ("200.log", second),
        ];
        parse_log_dir(write_logs(&logs).path())
            .unwrap()
            .log
            .untraceable
    };
    let one = "P 200@20 100@1 C:\\tools\\b.exe\nE 200\n";
    let two = format!("P 200@10 100@1 C:\\tools\\a.exe\nE 200\n{one}");
    let conhost = system_conhost();

    // The first process with the ID had ended before the launcher opened it.
    assert_eq!(untraceable("J 200\nJ 200@20\n", &two), None);
    assert_eq!(
        untraceable("J 200\nJ 200@20\n", one).as_deref(),
        Some("process 200 was started outside the traced path")
    );
    assert_eq!(
        untraceable("J 200@10 C:\\tools\\odd.exe\nJ 200@20\n", one).as_deref(),
        Some("process 200 (C:\\tools\\odd.exe) was started outside the traced path")
    );
    // A conhost.exe had the ID before, or a Detours helper.
    assert_eq!(
        untraceable(&format!("J 200@10 {conhost}\nJ 200@20\n"), one),
        None
    );
    assert_eq!(
        untraceable("J 200@10\nJ 200@20\n", &format!("H 200@10\n{one}")),
        None
    );
}

#[test]
fn parse_log_dir_reads_two_headers_of_one_process_as_one_process() {
    // Two tracer DLLs are in a process when a traced test uses the tracer.
    let logs = [(
        "100.log",
        "P 100@1 1 C:\\a.exe\nP 100@1 1 C:\\a.exe\nO C:\\repo\\a.txt\nE 100\nE 100\n\
         P 100@2 1 C:\\b.exe\nO C:\\repo\\b.txt\nE 100\n",
    )];
    let parsed = parse_log_dir(write_logs(&logs).path()).unwrap();
    let opened: Vec<&BTreeSet<String>> = parsed
        .processes
        .iter()
        .map(|process| &process.log.opened)
        .collect();
    assert_eq!(
        opened,
        [
            &paths(&[r"C:\a.exe", r"C:\repo\a.txt"]),
            &paths(&[r"C:\b.exe", r"C:\repo\b.txt"]),
        ]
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
    assert_eq!(ended_pids(&parsed, false), BTreeSet::from([100]));
}

/// Parses a run in which cmd 100 has the line `child` for one more program,
/// which has no log, and the launcher the line `job`.
fn parse_without_log(child: &str, job: &str) -> ParsedTrace {
    let cmd = r"C:\Windows\System32\cmd.exe";
    let launch = format!("C 100@1 ready {cmd}\nJ 100@1 exit:0 {cmd}\n{job}\n");
    let first = format!("P 100@1 1 {cmd}\n{child}\nE 100\n");
    let logs = [("launch.log", launch.as_str()), ("100.log", first.as_str())];
    parse_log_dir(write_logs(&logs).path()).unwrap()
}

#[test]
fn parse_log_dir_takes_a_ready_child_without_a_log_as_ended_before_it_began() {
    let tool = r"C:\my tools\ffmpeg.exe";
    // Python and Rust end a program with 1, .NET with -1, a closed job with 0.
    for code in ["1", "4294967295", "0"] {
        let parsed = parse_without_log(
            &format!("C 200@2 ready {tool}"),
            &format!("J 200@2 exit:{code} {tool}"),
        );
        assert_eq!(parsed.log.untraceable, None, "{code}");
        assert_eq!(image_of(&parsed.children, 200), Some(tool));
        assert_eq!(image_of(&parsed.job, 200), Some(tool));
        // All it observed is its program file, for the process that started it.
        assert_eq!(parsed.processes.len(), 1);
        assert_eq!(
            parsed.processes[0].log.opened,
            paths(&[r"C:\Windows\System32\cmd.exe", tool])
        );
    }
}

#[test]
fn parse_log_dir_keeps_every_other_child_without_a_log_untraceable() {
    let not_traced = r"child 200 (C:\a.exe) was not traced";
    let outside = r"process 200 (C:\a.exe) was started outside the traced path";
    for (child, job, reason) in [
        // It did not get the tracer DLL or its settings.
        (r"C 200@2 C:\a.exe", r"J 200@2 exit:1 C:\a.exe", not_traced),
        // It still ran at the end, or the launcher could not read the code.
        (r"C 200@2 ready C:\a.exe", r"J 200@2 C:\a.exe", not_traced),
        // Windows could not load it: STATUS_DLL_NOT_FOUND.
        (
            r"C 200@2 ready C:\a.exe",
            r"J 200@2 exit:3221225781 C:\a.exe",
            not_traced,
        ),
        // The launcher did not see it, or only a process that may be another.
        (r"C 200@2 ready C:\a.exe", "", not_traced),
        (r"C 200@2 ready C:\a.exe", "J 200 exit:1", not_traced),
        (r"C 200 ready C:\a.exe", "J 200 exit:1", not_traced),
        // Nothing names the program file it depends on.
        (
            "C 200@2 ready",
            "J 200@2 exit:1",
            "child 200 was not traced",
        ),
        // Windows started it another way.
        ("", r"J 200@2 exit:1 C:\a.exe", outside),
    ] {
        let parsed = parse_without_log(child, job);
        let reasons = parsed.log.untraceable.unwrap_or_default();
        assert!(reasons.contains(reason), "{child} / {job}: {reasons:?}");
    }
}

#[test]
fn parse_log_dir_tells_an_ended_child_from_a_traced_one_with_the_same_id() {
    let logs = [
        (
            "launch.log",
            "C 100@1 ready C:\\cmd.exe\nJ 100@1 exit:0 C:\\cmd.exe\n\
             J 200@10 exit:1 C:\\a.exe\nJ 200@20 exit:0 C:\\b.exe\n",
        ),
        (
            "100.log",
            "P 100@1 1 C:\\cmd.exe\nC 200@10 ready C:\\a.exe\nC 200@20 ready C:\\b.exe\nE 100\n",
        ),
        ("200.log", "P 200@20 100@1 C:\\b.exe\nE 200\n"),
    ];
    let parsed = parse_log_dir(write_logs(&logs).path()).unwrap();
    assert_eq!(parsed.log.untraceable, None);
    assert!(parsed.reused_pids.is_empty());
    let opened: Vec<&BTreeSet<String>> = parsed
        .processes
        .iter()
        .map(|process| &process.log.opened)
        .collect();
    assert_eq!(
        opened,
        [
            &paths(&[r"C:\cmd.exe", r"C:\a.exe"]),
            &paths(&[r"C:\b.exe"])
        ]
    );
}

#[test]
fn parse_log_dir_keeps_the_launchers_reason_for_a_lost_log() {
    let parsed = parse_without_log(
        r"C 200@2 ready C:\a.exe",
        "J 200@2 exit:0 C:\\a.exe\nU a traced process could not write its log",
    );
    assert_eq!(
        parsed.log.untraceable.as_deref(),
        Some("a traced process could not write its log")
    );
    assert_eq!(parsed.unplaced.untraceable, parsed.log.untraceable);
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
    assert_eq!(line_pids(&parsed.job), BTreeSet::from([100, 555]));
    assert_eq!(image_of(&parsed.job, 555), Some(image.as_str()));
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
            |reason| reason.contains("process 555 (C:\\Users\\someone\\AppData\\conhost.exe)")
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
    assert_eq!(line_pids(&parsed.job), BTreeSet::from([100, 555]));
    assert_eq!(image_of(&parsed.job, 555), None);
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
        image_of(&parsed.job, 555),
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

// ---- one flutter test call, split by test file (DEC-078) ----------------

const TESTER: &str = r"C:\flutter\bin\cache\artifacts\engine\windows-x64\flutter_tester.exe";

fn write_logs(logs: &[(&str, &str)]) -> TempDir {
    let log_dir = TempDir::new().unwrap();
    for (name, content) in logs {
        fs::write(log_dir.path().join(name), content).unwrap();
    }
    log_dir
}

/// A recorded `flutter test` call: cmd 100 starts dart 110, which starts the
/// compiler 120 and the testers 200, 300 and 400. Tester 200 has a child and a
/// grandchild, tester 300 has a child.
fn three_testers() -> Vec<(&'static str, String)> {
    let tester = |pid: u32, name: &str, rest: &str| {
        format!(
            "P {pid} 110 {TESTER}\nT {pid} file:///C:/repo/test/{name}_test.dart\n\
             O C:\\repo\\test\\fixtures\\{name}.json\nO C:\\flutter\\icudtl.dat\n{rest}E {pid}\n"
        )
    };
    vec![
        (
            "launch.log",
            "C 100\nJ 100\nJ 110\nJ 120\nJ 200\nJ 210\nJ 211\nJ 300\nJ 310\nJ 400\n".to_string(),
        ),
        (
            "100.log",
            "P 100 1 C:\\Windows\\System32\\cmd.exe\nC 110\nE 100\n".to_string(),
        ),
        (
            "110.log",
            "P 110 100 C:\\flutter\\dartvm.exe\nO C:\\repo\\pubspec.yaml\nC 120\nC 200\nC 300\nC 400\nE 110\n"
                .to_string(),
        ),
        (
            "120.log",
            "P 120 110 C:\\flutter\\dartaotruntime.exe\nO C:\\repo\\lib\\a.dart\nW C:\\repo\\build\\x.dill\nE 120\n"
                .to_string(),
        ),
        ("200.log", tester(200, "a", "C 210\n")),
        (
            "210.log",
            "P 210 200 C:\\Windows\\System32\\cmd.exe\nC 211\nL C:\\repo\\test\\golden\nE 210\n".to_string(),
        ),
        (
            "211.log",
            "P 211 210 C:\\tools\\git.exe\nA C:\\repo\\missing.txt\nE 211\n".to_string(),
        ),
        ("300.log", tester(300, "b", "C 310\n")),
        (
            "310.log",
            "P 310 300 C:\\tools\\sqlite.exe\nW C:\\repo\\test\\b.db\nE 310\n".to_string(),
        ),
        ("400.log", tester(400, "c", "")),
    ]
}

/// Parses `three_testers` after `change` edited it (log name -> content).
fn parse_three_testers(change: impl Fn(&mut Vec<(&'static str, String)>)) -> ParsedTrace {
    let mut logs = three_testers();
    change(&mut logs);
    let logs: Vec<(&str, &str)> = logs
        .iter()
        .map(|(name, content)| (*name, content.as_str()))
        .collect();
    parse_log_dir(write_logs(&logs).path()).unwrap()
}

fn append(logs: &mut [(&'static str, String)], name: &str, lines: &str) {
    let (_, content) = logs.iter_mut().find(|(log, _)| *log == name).unwrap();
    content.push_str(lines);
}

fn paths(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|path| (*path).to_string()).collect()
}

/// Checks that nothing was split and that nothing was lost.
fn assert_not_split(parsed: &ParsedTrace, reason: &str) {
    let split = parsed.split();
    assert_eq!(split.unusable.as_deref(), Some(reason));
    assert!(split.files.is_empty(), "{:?}", split.files);
    assert_eq!(split.shared, parsed.log);
}

#[test]
fn split_gives_each_test_file_its_tester_and_all_processes_below_it() {
    let parsed = parse_three_testers(|_| {});
    assert_eq!(parsed.log.untraceable, None);
    assert_eq!(parsed.processes.len(), 9);
    let sqlite = parsed.processes.iter().find(|p| p.id.pid == 310).unwrap();
    assert_eq!(sqlite.log.written, paths(&[r"C:\repo\test\b.db"]));

    let split = parsed.split();
    assert_eq!(split.unusable, None);
    let files: Vec<&str> = split.files.keys().map(String::as_str).collect();
    assert_eq!(
        files,
        [
            r"C:\repo\test\a_test.dart",
            r"C:\repo\test\b_test.dart",
            r"C:\repo\test\c_test.dart"
        ]
    );
    assert_eq!(
        split.files[r"C:\repo\test\a_test.dart"],
        TraceLog {
            opened: paths(&[
                TESTER,
                r"C:\repo\test\fixtures\a.json",
                r"C:\flutter\icudtl.dat",
                r"C:\Windows\System32\cmd.exe",
                r"C:\tools\git.exe",
            ]),
            listed: paths(&[r"C:\repo\test\golden"]),
            absent: paths(&[r"C:\repo\missing.txt"]),
            ..TraceLog::default()
        }
    );
    assert_eq!(
        split.files[r"C:\repo\test\b_test.dart"],
        TraceLog {
            opened: paths(&[
                TESTER,
                r"C:\repo\test\fixtures\b.json",
                r"C:\flutter\icudtl.dat",
                r"C:\tools\sqlite.exe",
            ]),
            written: paths(&[r"C:\repo\test\b.db"]),
            ..TraceLog::default()
        }
    );
    assert_eq!(
        split.shared,
        TraceLog {
            opened: paths(&[
                r"C:\Windows\System32\cmd.exe",
                r"C:\flutter\dartvm.exe",
                r"C:\flutter\dartaotruntime.exe",
                r"C:\repo\pubspec.yaml",
                r"C:\repo\lib\a.dart",
            ]),
            written: paths(&[r"C:\repo\build\x.dill"]),
            ..TraceLog::default()
        }
    );
    assert_eq!(split.whole(), parsed.log);
}

#[test]
fn split_keeps_untraceable_reasons_with_their_part() {
    let parsed = parse_three_testers(|logs| {
        // Below tester 200: a path that did not resolve.
        append(logs, "211.log", "U unresolved path: NtCreateFile x\n");
        // Tester 300 started a child that was never traced.
        append(logs, "300.log", "C 320\n");
        append(logs, "launch.log", "J 320 C:\\tools\\odd.exe\n");
    });
    let split = parsed.split();
    assert_eq!(split.unusable, None);
    let reason = |name: &str| {
        split.files[&format!(r"C:\repo\test\{name}_test.dart")]
            .untraceable
            .as_deref()
    };
    assert_eq!(reason("a"), Some("unresolved path: NtCreateFile x"));
    assert_eq!(
        reason("b"),
        Some(
            "child 320 (C:\\tools\\odd.exe) was not traced; \
             process 320 (C:\\tools\\odd.exe) was started outside the traced path"
        )
    );
    assert_eq!(reason("c"), None);
    assert_eq!(split.shared.untraceable, None);
}

#[test]
fn split_shares_what_cannot_be_placed() {
    let parsed = parse_three_testers(|logs| {
        // Nobody started 555; the parent of 600 is not in the trace.
        append(
            logs,
            "launch.log",
            "J 555 C:\\tools\\odd.exe\nU job object unavailable (error 5)\n",
        );
        logs.push((
            "600.log",
            "P 600 599 C:\\tools\\lost.exe\nO C:\\repo\\lost.txt\nU lost\nE 600\n".to_string(),
        ));
    });
    let split = parsed.split();
    assert_eq!(split.unusable, None);
    assert!(split.files.values().all(|log| log.untraceable.is_none()));
    assert!(split.shared.opened.contains(r"C:\repo\lost.txt"));
    let reasons = split.shared.untraceable.as_deref().unwrap();
    for reason in [
        "job object unavailable (error 5)",
        "process 555 (C:\\tools\\odd.exe) was started outside the traced path",
        "lost",
    ] {
        assert!(reasons.contains(reason), "{reason}: {reasons}");
    }
}

#[test]
fn split_accepts_a_killed_tester() {
    // flutter test kills each tester, so there is no E line.
    let parsed = parse_three_testers(|logs| {
        for (_, content) in logs.iter_mut() {
            *content = content.replace("E 300\n", "");
        }
    });
    assert_eq!(ended_pids(&parsed, false), BTreeSet::from([300]));
    let split = parsed.split();
    assert_eq!(split.unusable, None);
    let log = &split.files[r"C:\repo\test\b_test.dart"];
    assert_eq!(log.untraceable, None);
    assert!(log.opened.contains(r"C:\repo\test\fixtures\b.json"));
}

#[test]
fn split_needs_the_test_file_of_every_tester() {
    let parsed = parse_three_testers(|logs| {
        for (_, content) in logs.iter_mut() {
            *content = content.replace("T 300 file:///C:/repo/test/b_test.dart\n", "");
        }
    });
    assert_not_split(&parsed, "tester process 300 does not name its test file");
}

#[test]
fn split_refuses_two_testers_for_one_file() {
    let parsed = parse_three_testers(|logs| {
        for (_, content) in logs.iter_mut() {
            *content = content.replace(
                "T 300 file:///C:/repo/test/b_test.dart",
                "T 300 file:///c:/Repo/test/A_test.dart",
            );
        }
    });
    assert_not_split(
        &parsed,
        r"tester processes 200 and 300 ran the same test file C:\Repo\test\A_test.dart",
    );
}

/// Checks that nothing was split, and which files of `C:\repo` the testers and
/// the processes below them observed together.
fn assert_testers_read(parsed: &ParsedTrace, expected: &[&str]) {
    let split = parsed.split();
    let not_split = split.unusable.expect("not split");
    let testers = not_split.testers.expect("the testers are known");
    assert_eq!(opened_in_repo(&testers), paths(expected));
}

/// The files of `C:\repo` that a log has as opened.
fn opened_in_repo(log: &TraceLog) -> BTreeSet<String> {
    let opened = log.opened.iter();
    opened
        .filter_map(|path| path.strip_prefix(r"C:\repo\"))
        .map(str::to_string)
        .collect()
}

#[test]
fn a_run_with_two_testers_for_one_file_keeps_what_its_testers_observed() {
    let parsed = parse_three_testers(|logs| {
        for (_, content) in logs.iter_mut() {
            *content = content.replace("b_test.dart", "a_test.dart");
        }
        append(logs, "211.log", "O C:\\repo\\lib\\b.dart\n");
    });
    // Not lib/a.dart of the compiler and pubspec.yaml of the tool.
    assert_testers_read(
        &parsed,
        &[
            r"lib\b.dart",
            r"test\fixtures\a.json",
            r"test\fixtures\b.json",
            r"test\fixtures\c.json",
        ],
    );
    let testers = parsed.split().unusable.unwrap().testers.unwrap();
    assert_eq!(testers.written, paths(&[r"C:\repo\test\b.db"]));
    assert_eq!(testers.listed, paths(&[r"C:\repo\test\golden"]));
    assert_eq!(testers.absent, paths(&[r"C:\repo\missing.txt"]));
}

#[test]
fn a_run_that_is_not_split_counts_an_unclear_process_as_one_of_a_tester() {
    let parsed = parse_reused(&[
        ("200.log", tester("200@10", "a", "")),
        ("300.log", tester("300@12", "a", "")),
        // Two processes had the ID 310, one below a tester and one not.
        (
            "310.log",
            tool("310", "200@10", "below.txt") + &tool("310", "110@2", "tool.txt"),
        ),
        ("320.log", tool("320", "310", "unclear.txt")),
        // The creation times tell these two with the ID 330 apart.
        (
            "330.log",
            tool("330@20", "300@12", "own.txt") + &tool("330@40", "110@2", "compiler.txt"),
        ),
        ("340.log", tool("340@41", "330@40", "below_compiler.txt")),
        // Nothing is known about the parent.
        ("350.log", tool("350@42", "999", "lost.txt")),
    ]);
    assert_eq!(parsed.reused_pids, BTreeSet::from([310]));
    assert_testers_read(
        &parsed,
        &["a.json", "below.txt", "lost.txt", "own.txt", "unclear.txt"],
    );
}

/// The log of a tester that dart 110 started: it runs `<name>_test.dart` and
/// reads `C:\repo\<name>.json`.
fn tester(id: &str, name: &str, rest: &str) -> String {
    let (pid, _) = id.split_once('@').unwrap();
    format!(
        "P {id} 110@2 {TESTER}\nT {pid} file:///C:/repo/test/{name}_test.dart\n\
         O C:\\repo\\{name}.json\n{rest}E {pid}\n"
    )
}

/// The log of a program that `parent` started and that reads `C:\repo\<file>`.
fn tool(id: &str, parent: &str, file: &str) -> String {
    format!("P {id} {parent} C:\\tools\\tool.exe\nO C:\\repo\\{file}\n")
}

/// Parses a `flutter test` call with creation times, in which Windows gave some
/// process IDs away again: cmd 100 starts dart 110, which starts what `logs`
/// holds.
fn parse_reused(logs: &[(&str, String)]) -> ParsedTrace {
    let mut all = vec![
        ("launch.log", "C 100@1\nJ 100@1\nJ 110@2\n"),
        (
            "100.log",
            "P 100@1 1 C:\\Windows\\System32\\cmd.exe\nC 110@2\n",
        ),
        (
            "110.log",
            "P 110@2 100@1 C:\\flutter\\dartvm.exe\nO C:\\repo\\pubspec.yaml\n",
        ),
    ];
    all.extend(logs.iter().map(|(name, log)| (*name, log.as_str())));
    parse_log_dir(write_logs(&all).path()).unwrap()
}

/// Checks which files of `C:\repo` each test file (by its short name) and the
/// shared part got, and that nothing was lost.
fn assert_split(parsed: &ParsedTrace, files: &[(&str, &[&str])], shared: &[&str]) {
    let split = parsed.split();
    assert_eq!(split.unusable, None);
    assert_eq!(split.whole(), parsed.log);
    assert_eq!(split.files.len(), files.len(), "{:?}", split.files.keys());
    for (name, expected) in files {
        let log = &split.files[&format!(r"C:\repo\test\{name}_test.dart")];
        assert_eq!(opened_in_repo(log), paths(expected), "{name}");
    }
    assert_eq!(opened_in_repo(&split.shared), paths(shared), "shared");
}

#[test]
fn split_tells_two_testers_with_the_same_id_apart() {
    let parsed = parse_reused(&[
        (
            "200.log",
            tester("200@10", "a", "C 210@11\n") + &tester("200@50", "b", "C 210@51\n"),
        ),
        (
            "210.log",
            tool("210@11", "200@10", "a.txt") + &tool("210@51", "200@50", "b.txt"),
        ),
    ]);
    assert_eq!(parsed.log.untraceable, None);
    assert!(parsed.reused_pids.is_empty());
    assert_split(
        &parsed,
        &[("a", &["a.json", "a.txt"]), ("b", &["b.json", "b.txt"])],
        &["pubspec.yaml"],
    );
}

#[test]
fn split_tells_a_tester_and_a_tool_with_the_same_id_apart() {
    // Dart started a tool with the ID 200, before tester a and after it.
    let parsed = parse_reused(&[(
        "200.log",
        tool("200@10", "110@2", "before.txt")
            + &tester("200@20", "a", "")
            + &tool("200@30", "110@2", "after.txt"),
    )]);
    assert!(parsed.reused_pids.is_empty());
    assert_split(
        &parsed,
        &[("a", &["a.json"])],
        &["after.txt", "before.txt", "pubspec.yaml"],
    );
}

#[test]
fn split_tells_the_tools_of_two_testers_with_the_same_id_apart() {
    let parsed = parse_reused(&[
        ("200.log", tester("200@10", "a", "C 310@20\n")),
        ("300.log", tester("300@12", "b", "C 310@40\n")),
        (
            "310.log",
            tool("310@20", "200@10", "a.txt") + &tool("310@40", "300@12", "b.txt"),
        ),
    ]);
    assert_eq!(parsed.log.untraceable, None);
    assert!(parsed.reused_pids.is_empty());
    assert_split(
        &parsed,
        &[("a", &["a.json", "a.txt"]), ("b", &["b.json", "b.txt"])],
        &["pubspec.yaml"],
    );
}

#[test]
fn split_finds_the_right_parent_when_its_id_was_used_twice() {
    // The tool 310@20 of tester a and the tool 310@40 of tester b each start
    // more programs.
    let parsed = parse_reused(&[
        ("200.log", tester("200@10", "a", "")),
        ("300.log", tester("300@12", "b", "")),
        (
            "310.log",
            tool("310@20", "200@10", "a1.txt") + &tool("310@40", "300@12", "b1.txt"),
        ),
        // The parent still ran.
        ("321.log", tool("321@21", "310@20", "a2.txt")),
        ("341.log", tool("341@41", "310@40", "b2.txt")),
        // It had ended: the last one with the ID that was created before.
        ("322.log", tool("322@22", "310", "a3.txt")),
        ("342.log", tool("342@42", "310", "b3.txt")),
        // It had ended, and the next process already had the ID.
        ("323.log", tool("323@23", "310@40", "a4.txt")),
        // No process with the ID was created before.
        ("319.log", tool("319@19", "310", "lost.txt")),
    ]);
    assert!(parsed.reused_pids.is_empty());
    assert_split(
        &parsed,
        &[
            ("a", &["a.json", "a1.txt", "a2.txt", "a3.txt", "a4.txt"]),
            ("b", &["b.json", "b1.txt", "b2.txt", "b3.txt"]),
        ],
        &["lost.txt", "pubspec.yaml"],
    );
}

#[test]
fn split_gives_an_unclear_process_only_to_the_test_files_it_can_belong_to() {
    // Two processes had the ID 310, and no line has their creation times.
    let logs = |second_parent: &str| {
        parse_reused(&[
            ("200.log", tester("200@10", "a", "")),
            ("300.log", tester("300@12", "b", "")),
            ("400.log", tester("400@14", "c", "")),
            (
                "310.log",
                tool("310", "200@10", "a1.txt") + &tool("310", second_parent, "second.txt"),
            ),
            ("320.log", tool("320", "310", "unclear.txt")),
        ])
    };
    let two_testers = logs("300@12");
    assert_eq!(two_testers.reused_pids, BTreeSet::from([310]));
    assert_split(
        &two_testers,
        &[
            ("a", &["a.json", "a1.txt", "unclear.txt"]),
            ("b", &["b.json", "second.txt", "unclear.txt"]),
            ("c", &["c.json"]),
        ],
        &["pubspec.yaml"],
    );
    // The second one belongs to no test file, so its child may be anybody's.
    let one_tester = logs("110@2");
    assert_eq!(one_tester.reused_pids, BTreeSet::from([310]));
    assert_split(
        &one_tester,
        &[
            ("a", &["a.json", "a1.txt", "unclear.txt"]),
            ("b", &["b.json"]),
            ("c", &["c.json"]),
        ],
        &["pubspec.yaml", "second.txt", "unclear.txt"],
    );
}

#[test]
fn split_gives_a_program_that_was_ended_at_once_to_its_test_file() {
    let parsed = parse_reused(&[
        (
            "launch.log",
            "C 100@1\nJ 100@1\nJ 110@2\nJ 210@11 exit:1 C:\\repo\\tool.exe\n".to_string(),
        ),
        (
            "200.log",
            tester("200@10", "a", "C 210@11 ready C:\\repo\\tool.exe\n"),
        ),
        ("300.log", tester("300@20", "b", "")),
    ]);
    assert_eq!(parsed.log.untraceable, None);
    assert_split(
        &parsed,
        &[("a", &["a.json", "tool.exe"]), ("b", &["b.json"])],
        &["pubspec.yaml"],
    );
}

#[test]
fn split_blames_the_tester_that_lost_a_child_whose_id_was_used_twice() {
    let reasons = |a_child: &str, b_child: &str, traced: &str, job: &str| {
        let parsed = parse_reused(&[
            ("200.log", tester("200@10", "a", a_child)),
            ("300.log", tester("300@12", "b", b_child)),
            ("400.log", tester("400@14", "c", "")),
            ("310.log", tool(traced, "300@12", "b.txt")),
            ("job.log", job.to_string()),
        ]);
        let split = parsed.split();
        assert_eq!(split.unusable, None);
        let mut reasons: Vec<Option<String>> = split
            .files
            .values()
            .map(|log| log.untraceable.clone())
            .collect();
        reasons.push(split.shared.untraceable);
        reasons
    };
    let some = |reason: &str| Some(reason.to_string());

    assert_eq!(
        reasons(
            "C 310@20 C:\\tools\\odd.exe\n",
            "C 310@40 C:\\tools\\tool.exe\n",
            "310@40",
            "J 310@20 C:\\tools\\odd.exe\nJ 310@40 C:\\tools\\tool.exe\n",
        ),
        [
            some(
                "child 310 (C:\\tools\\odd.exe) was not traced; \
                 process 310 (C:\\tools\\odd.exe) was started outside the traced path"
            ),
            None,
            None,
            None,
        ]
    );
    // Without creation times it can be the child of a or of b, but not of c.
    let unclear = some("child 310 was not traced");
    assert_eq!(
        reasons(
            "C 310 C:\\tools\\odd.exe\n",
            "C 310 C:\\tools\\tool.exe\n",
            "310",
            "",
        ),
        [unclear.clone(), unclear, None, None]
    );
}

#[test]
fn split_gives_a_nested_tester_to_both_files() {
    // The test in a_test.dart runs `flutter test` itself.
    let parsed = parse_three_testers(|logs| {
        logs.push((
            "220.log",
            format!(
                "P 220 211 {TESTER}\nT 220 file:///C:/repo/test/inner_test.dart\nO C:\\repo\\inner.txt\nE 220\n"
            ),
        ));
    });
    let split = parsed.split();
    assert_eq!(split.unusable, None);
    for name in ["a", "inner"] {
        let log = &split.files[&format!(r"C:\repo\test\{name}_test.dart")];
        assert!(log.opened.contains(r"C:\repo\inner.txt"), "{name}");
    }
    assert!(!split.shared.opened.contains(r"C:\repo\inner.txt"));
}

fn split_one_tester(uri: &str) -> ParsedTrace {
    let log = format!("P 200 1 {TESTER}\nT 200 {uri}\nE 200\n");
    parse_log_dir(write_logs(&[("200.log", &log)]).path()).unwrap()
}

#[test]
fn split_decodes_the_uri_of_the_test_file() {
    for (uri, path) in [
        (
            "file:///C:/Users/J%C3%B6rg%20M/my%20app/test/%C3%BC%20b_test.dart",
            "C:\\Users\\J\u{f6}rg M\\my app\\test\\\u{fc} b_test.dart",
        ),
        (
            "file:///d:/app/a%23b%25_test.dart",
            r"D:\app\a#b%_test.dart",
        ),
        (
            "file://server/share/app/a_test.dart",
            r"\\server\share\app\a_test.dart",
        ),
    ] {
        let split = split_one_tester(uri).split();
        assert_eq!(split.unusable, None, "{uri}");
        let files: Vec<&str> = split.files.keys().map(String::as_str).collect();
        assert_eq!(files, [path]);
    }
}

#[test]
fn split_refuses_a_uri_that_names_no_file() {
    for uri in [
        "package:app/a_test.dart",
        "file:///home/u/a_test.dart",
        "file:///C:/a%2_test.dart",
        "file:///C:/%FF_test.dart",
        "file://",
    ] {
        assert_not_split(
            &split_one_tester(uri),
            &format!("tester process 200 names a test file that is not a file URI: {uri}"),
        );
    }
}

/// Copies cmd.exe to `<work>\flutter_tester.exe`: a program with the name of
/// the tester that reads files and starts processes when told to.
fn install_fake_tester(work: &Path) {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    let cmd = Path::new(&root).join("System32").join("cmd.exe");
    fs::copy(cmd, work.join("flutter_tester.exe")).unwrap();
}

/// Writes `<work>\<folder>\listener.dart` as flutter test does and returns the
/// last argument of the tester, with the `/` flutter test puts in it.
fn write_listener(work: &Path, folder: &str, imports: &str) -> String {
    let dir = work.join(folder);
    fs::create_dir(&dir).unwrap();
    let text = format!(
        "// @dart=3.14\nimport 'dart:async';\nimport 'dart:convert';  // flutter_ignore\n\n{imports}\nvoid main() {{}}\n"
    );
    fs::write(dir.join("listener.dart"), text).unwrap();
    format!("\"{}/listener.dart.dill\"", dir.display())
}

fn raw_logs(log_dir: &Path) -> String {
    let mut all = String::new();
    for entry in fs::read_dir(log_dir).unwrap() {
        all.push_str(&String::from_utf8(fs::read(entry.unwrap().path()).unwrap()).unwrap());
    }
    all
}

#[test]
fn traced_testers_name_their_test_files_and_split_the_run() {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let logs = TempDir::new().unwrap();
    let log_dir = logs.path().join("log");
    install_fake_tester(work.path());
    for name in ["a", "a_child", "b", "tool"] {
        fs::write(work.path().join(format!("{name}.txt")), "x\r\n").unwrap();
    }
    fs::write(
        work.path().join("a.cmd"),
        "@type a.txt\r\n@cmd /d /c type a_child.txt\r\n",
    )
    .unwrap();
    fs::write(work.path().join("b.cmd"), "@type b.txt\r\n").unwrap();
    let a = write_listener(
        work.path(),
        "listener \u{fc} a",
        "import 'file:///C:/my%20app/test/%C3%BC_test.dart' as test;\n\
         import 'file:///C:/my%20app/test/flutter_test_config.dart' as test_config;\n",
    );
    let b = write_listener(
        work.path(),
        "listener_b",
        "import 'file:///C:/my%20app/test/b_test.dart' as test;\r\n",
    );

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");
    let command = format!(
        ".\\flutter_tester.exe /d /c .\\a.cmd {a} & .\\flutter_tester.exe /d /c .\\b.cmd {b} & type tool.txt"
    );
    let (outcome, split) = tracer
        .run_split(&command, &RunOptions::new().cwd(work.path()), &log_dir)
        .expect("traced run should succeed");

    assert!(outcome.success(), "stderr={}", outcome.stderr);
    assert_eq!(split.unusable, None);
    assert_eq!(split.whole().untraceable, None);
    let files: Vec<&str> = split.files.keys().map(String::as_str).collect();
    let a_test = "C:\\my app\\test\\\u{fc}_test.dart";
    let b_test = r"C:\my app\test\b_test.dart";
    assert_eq!(files, [b_test, a_test]);

    let has = |log: &TraceLog, name: &str| contains_path_ending_with(&log.opened, name);
    for (log, own) in [
        (&split.files[a_test], &["a.txt", "a_child.txt"][..]),
        (&split.files[b_test], &["b.txt"][..]),
        (&split.shared, &["tool.txt"][..]),
    ] {
        for name in ["a.txt", "a_child.txt", "b.txt", "tool.txt"] {
            assert_eq!(has(log, name), own.contains(&name), "{name}: {log:?}");
        }
    }

    // The hook's own read is not an observation.
    let raw = raw_logs(&log_dir);
    assert!(!raw.contains("listener.dart"), "{raw}");
}

/// Starts 40 short programs that read `<name>.txt`. With an `ids.txt` of an
/// earlier call it goes on until one of them has an ID from there: threads take
/// their IDs from the same list as processes, so many short threads bring the
/// old IDs back to its front.
const MANY_PROCESSES: &str = r#"
import os, subprocess, sys, threading, time

name = sys.argv[1]

def process_id():
    child = subprocess.Popen(['cmd', '/d', '/c', 'type', name + '.txt'], stdout=subprocess.DEVNULL)
    if child.wait() != 0:
        sys.exit(1)
    return child.pid

def thread_id():
    ids = []
    thread = threading.Thread(target=lambda: ids.append(threading.get_native_id()))
    thread.start()
    thread.join()
    return ids[0]

earlier = set()
if os.path.exists('ids.txt'):
    with open('ids.txt') as file:
        earlier = set(map(int, file.read().split()))
ids = [process_id() for _ in range(40)]
end = time.monotonic() + 20
while earlier and earlier.isdisjoint(ids) and time.monotonic() < end:
    while thread_id() not in earlier and time.monotonic() < end:
        pass
    ids += [process_id() for _ in range(10)]
with open('ids.txt', 'w') as file:
    file.write(' '.join(map(str, ids)))
"#;

#[test]
fn traced_short_processes_with_a_reused_id_stay_with_their_test_file() {
    let Some(python) = find_working_python() else {
        return;
    };
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let logs = TempDir::new().unwrap();
    let log_dir = logs.path().join("log");
    install_fake_tester(work.path());
    fs::write(work.path().join("many.py"), MANY_PROCESSES).unwrap();
    let mut testers = Vec::new();
    for name in ["a", "b"] {
        fs::write(work.path().join(format!("{name}.txt")), "x\r\n").unwrap();
        let script = format!("@{python} many.py {name}\r\n");
        fs::write(work.path().join(format!("{name}.cmd")), script).unwrap();
        let listener = write_listener(
            work.path(),
            &format!("listener_{name}"),
            &format!("import 'file:///C:/app/test/{name}_test.dart' as test;\n"),
        );
        testers.push(format!(
            ".\\flutter_tester.exe /d /c .\\{name}.cmd {listener}"
        ));
    }

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");
    let (outcome, split) = tracer
        .run_split(
            &testers.join(" && "),
            &RunOptions::new().cwd(work.path()),
            &log_dir,
        )
        .expect("traced run should succeed");

    assert!(outcome.success(), "stderr={}", outcome.stderr);
    assert_eq!(split.unusable, None);
    assert_eq!(split.whole().untraceable, None);
    let a = &split.files[r"C:\app\test\a_test.dart"];
    let b = &split.files[r"C:\app\test\b_test.dart"];
    for (log, reads_a, reads_b) in [
        (a, true, false),
        (b, false, true),
        (&split.shared, false, false),
    ] {
        assert_eq!(contains_path_ending_with(&log.opened, "a.txt"), reads_a);
        assert_eq!(contains_path_ending_with(&log.opened, "b.txt"), reads_b);
    }

    // The process itself and the one that started it name it alike.
    let parsed = parse_log_dir(&log_dir).unwrap();
    assert!(parsed.reused_pids.is_empty(), "{:?}", parsed.reused_pids);
    let ids: BTreeSet<ProcessId> = parsed.processes.iter().map(|p| p.id).collect();
    assert!(ids.iter().all(|id| id.created.is_some()), "{ids:?}");
    assert_eq!(ids.len(), parsed.processes.len());
    let children: BTreeSet<ProcessId> = parsed.children.iter().map(|line| line.id).collect();
    assert_eq!(children, ids);

    let pids: BTreeSet<u32> = ids.iter().map(|id| id.pid).collect();
    if pids.len() == ids.len() {
        eprintln!(
            "not checked: Windows gave none of {} process IDs away again",
            ids.len()
        );
    }
}

#[test]
fn traced_tester_without_a_readable_listener_runs_and_names_no_file() {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let logs = TempDir::new().unwrap();
    let log_dir = logs.path().join("log");
    install_fake_tester(work.path());
    fs::write(work.path().join("ok.cmd"), "@echo ran\r\n").unwrap();
    let import = "import 'file:///C:/app/test/a_test.dart' as test;\n";
    let two = write_listener(work.path(), "two", &import.repeat(2));
    let none = write_listener(
        work.path(),
        "none",
        "import 'file:///C:/app/test/flutter_test_config.dart' as test_config;\n",
    );
    let big = write_listener(
        work.path(),
        "big",
        &format!("{import}// {}\n", "x".repeat(64 * 1024)),
    );
    let one = write_listener(work.path(), "one", import);
    let not_a_dill = one.replace(".dill", "");
    let invalid = write_listener(work.path(), "invalid", import);
    let mut bytes = fs::read(work.path().join("invalid").join("listener.dart")).unwrap();
    bytes.push(0xFF);
    fs::write(work.path().join("invalid").join("listener.dart"), bytes).unwrap();

    let arguments = [
        two.as_str(),
        none.as_str(),
        big.as_str(),
        invalid.as_str(),
        not_a_dill.as_str(),
        r".\missing\listener.dart.dill",
        "",
    ];
    let command = arguments
        .map(|argument| format!(".\\flutter_tester.exe /d /c .\\ok.cmd {argument}"))
        .join(" & ");
    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");
    let (outcome, split) = tracer
        .run_split(&command, &RunOptions::new().cwd(work.path()), &log_dir)
        .expect("traced run should succeed");

    assert!(outcome.success(), "stderr={}", outcome.stderr);
    assert_eq!(outcome.stdout.matches("ran").count(), arguments.len());
    let parsed = parse_log_dir(&log_dir).unwrap();
    assert!(parsed.processes.iter().all(|p| p.test_uris.is_empty()));
    assert_eq!(parsed.log.untraceable, None);
    assert!(split.files.is_empty());
    assert!(
        split
            .unusable
            .as_deref()
            .is_some_and(|reason| reason.contains("does not name its test file")),
        "{:?}",
        split.unusable
    );
    assert_eq!(split.shared, parsed.log);
}

#[test]
#[ignore = "needs the Flutter SDK on PATH and takes about a minute; run it by hand"]
fn real_flutter_test_call_is_split_by_test_file() {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let logs = TempDir::new().unwrap();
    // The space and the umlaut must survive the URI in listener.dart.
    let app = work.path().join("my \u{fc} app");
    let test_dir = app.join("test");
    fs::create_dir_all(&test_dir).unwrap();
    fs::write(
        app.join("pubspec.yaml"),
        "name: split_app\npublish_to: none\nenvironment:\n  sdk: ^3.0.0\n\
         dependencies:\n  flutter:\n    sdk: flutter\n\
         dev_dependencies:\n  flutter_test:\n    sdk: flutter\n",
    )
    .unwrap();
    let names = ["a", "b", "c"];
    for name in names {
        fs::write(test_dir.join(format!("{name}.txt")), name).unwrap();
        fs::write(
            test_dir.join(format!("{name}_test.dart")),
            format!(
                "import 'dart:io';\nimport 'package:flutter_test/flutter_test.dart';\n\
                 void main() {{\n  test('{name}', () {{\n    \
                 expect(File('test/{name}.txt').readAsStringSync(), '{name}');\n  }});\n}}\n"
            ),
        )
        .unwrap();
    }

    let options = RunOptions::new().cwd(&app);
    let pub_get = phase::runner::run_shell("flutter pub get", &options).unwrap();
    assert!(pub_get.success(), "{}{}", pub_get.stdout, pub_get.stderr);

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");
    let (outcome, split) = tracer
        .run_split(
            "flutter test --reporter json test/a_test.dart test/b_test.dart test/c_test.dart",
            &options,
            &logs.path().join("log"),
        )
        .expect("traced run should succeed");

    assert!(outcome.success(), "{}{}", outcome.stdout, outcome.stderr);
    assert_eq!(split.unusable, None);
    assert_eq!(split.files.len(), names.len(), "{:?}", split.files.keys());
    for name in names {
        let suffix = format!("my \u{fc} app\\test\\{name}_test.dart");
        let (_, log) = split
            .files
            .iter()
            .find(|(path, _)| path.ends_with(&suffix))
            .unwrap_or_else(|| panic!("no log for {suffix}: {:?}", split.files.keys()));
        assert_eq!(log.untraceable, None);
        for other in names {
            assert_eq!(
                contains_path_ending_with(&log.opened, &format!("test\\{other}.txt")),
                other == name,
                "{name} and {other}.txt"
            );
        }
    }
    assert_eq!(split.shared.untraceable, None);
}

// ---- one vitest call, split by worker process (DEC-084) ------------------

const NODE: &str = r"C:\node\node.exe";

/// Parses a `vitest run` call: cmd 100 starts node 110, the vitest process,
/// which starts what `logs` holds.
fn parse_vitest(logs: &[(&str, String)]) -> ParsedTrace {
    let vitest = format!("P 110@2 100@1 {NODE}\nO C:\\repo\\vitest.config.js\n");
    let mut all = vec![
        ("launch.log", "C 100@1\nJ 100@1\nJ 110@2\n"),
        (
            "100.log",
            "P 100@1 1 C:\\Windows\\System32\\cmd.exe\nC 110@2\n",
        ),
        ("110.log", vitest.as_str()),
    ];
    all.extend(logs.iter().map(|(name, log)| (*name, log.as_str())));
    parse_log_dir(write_logs(&all).path()).unwrap()
}

/// The log of a worker that `parent` started: it gets `numbers` one after the
/// other and reads `C:\repo\<file>`. Vitest kills it, so there is no end marker.
fn worker(id: &str, parent: &str, numbers: &[&str], file: &str) -> String {
    let (pid, _) = id.split_once('@').unwrap();
    let mut log = format!("P {id} {parent} {NODE}\nO C:\\node\\preload.js\n");
    for number in numbers {
        log.push_str(&format!("V {pid} {number}\n"));
    }
    log + &format!("O C:\\repo\\{file}\n")
}

/// Checks which files of `C:\repo` each worker number and the shared part got,
/// and that nothing was lost.
fn assert_split_by_worker(parsed: &ParsedTrace, numbers: &[(&str, &[&str])], shared: &[&str]) {
    let split = parsed.split_by_worker();
    assert_eq!(split.unusable, None);
    assert_eq!(split.whole(), parsed.log);
    let found: Vec<(&str, BTreeSet<String>)> = split
        .files
        .iter()
        .map(|(number, log)| (number.as_str(), opened_in_repo(log)))
        .collect();
    let expected: Vec<(&str, BTreeSet<String>)> = numbers
        .iter()
        .map(|(number, files)| (*number, paths(files)))
        .collect();
    assert_eq!(found, expected);
    assert_eq!(opened_in_repo(&split.shared), paths(shared), "shared");
}

/// Checks that nothing was split, that nothing was lost, and that the run does
/// not claim to know which processes ran tests.
fn assert_not_split_by_worker(parsed: &ParsedTrace, reason: &str) {
    let split = parsed.split_by_worker();
    assert_eq!(
        split,
        SplitTrace::not_split(parsed.log.clone(), None, reason)
    );
}

#[test]
fn split_by_worker_gives_each_number_its_process_and_all_below_it() {
    let parsed = parse_vitest(&[
        // The compiler, another child of the vitest process.
        ("120.log", tool("120@3", "110@2", "src.ts")),
        (
            "200.log",
            worker("200@10", "110@2", &["1"], "a.json") + "C 210@11\n",
        ),
        ("210.log", tool("210@11", "200@10", "a_child.txt")),
        ("211.log", tool("211@12", "210@11", "a_grandchild.txt")),
        // Vitest sets the number at the start and again for the run.
        ("300.log", worker("300@13", "110@2", &["2", "2"], "b.json")),
        // The worker of a later file got the ID of an ended one.
        (
            "400.log",
            worker("400@14", "110@2", &["3"], "c.json")
                + &worker("400@50", "110@2", &["10"], "d.json"),
        ),
    ]);
    assert_eq!(parsed.log.untraceable, None);
    assert_split_by_worker(
        &parsed,
        &[
            ("1", &["a.json", "a_child.txt", "a_grandchild.txt"]),
            ("10", &["d.json"]),
            ("2", &["b.json"]),
            ("3", &["c.json"]),
        ],
        &["src.ts", "vitest.config.js"],
    );
}

#[test]
fn split_by_worker_keeps_untraceable_reasons_with_their_part() {
    let parsed = parse_vitest(&[
        (
            "200.log",
            worker("200@10", "110@2", &["1"], "a.json") + "U unresolved path: NtCreateFile x\n",
        ),
        ("300.log", worker("300@12", "110@2", &["2"], "b.json")),
    ]);
    let split = parsed.split_by_worker();
    assert_eq!(split.unusable, None);
    assert_eq!(
        split.files["1"].untraceable.as_deref(),
        Some("unresolved path: NtCreateFile x")
    );
    assert_eq!(split.files["2"].untraceable, None);
    assert_eq!(split.shared.untraceable, None);
}

#[test]
fn split_by_worker_refuses_a_worker_with_two_numbers() {
    // Without isolation one process runs several test files.
    let parsed = parse_vitest(&[
        ("200.log", worker("200@10", "110@2", &["1", "3"], "a.json")),
        ("300.log", worker("300@12", "110@2", &["2"], "b.json")),
    ]);
    assert_not_split_by_worker(
        &parsed,
        "worker process 200 has more than one number: 1 and 3",
    );
    // An empty value is one too.
    let parsed = parse_vitest(&[("200.log", worker("200@10", "110@2", &["1", ""], "a.json"))]);
    assert_not_split_by_worker(
        &parsed,
        "worker process 200 has more than one number:  and 1",
    );
}

#[test]
fn split_by_worker_refuses_two_workers_with_one_number() {
    let parsed = parse_vitest(&[
        ("200.log", worker("200@10", "110@2", &["1"], "a.json")),
        ("300.log", worker("300@12", "110@2", &["1"], "b.json")),
    ]);
    assert_not_split_by_worker(
        &parsed,
        "worker processes 200 and 300 have the same number 1",
    );
}

#[test]
fn split_by_worker_counts_a_vitest_call_of_a_test_as_part_of_the_test() {
    // The test of worker 1 runs vitest itself, without isolation: its workers
    // count from 1 again, and one of them gets two numbers.
    let nested = |parent: &str| {
        parse_vitest(&[
            ("200.log", worker("200@10", "110@2", &["1"], "a.json")),
            ("300.log", worker("300@11", "110@2", &["2"], "b.json")),
            ("310.log", tool("310@20", "200@10", "inner.config.js")),
            (
                "320.log",
                worker("320@21", parent, &["1", "2"], "inner_1.json"),
            ),
            (
                "330.log",
                worker("330@22", "310@20", &["2"], "inner_2.json"),
            ),
            ("340.log", tool("340@23", "330@22", "inner_child.txt")),
        ])
    };
    assert_split_by_worker(
        &nested("310@20"),
        &[
            (
                "1",
                &[
                    "a.json",
                    "inner.config.js",
                    "inner_1.json",
                    "inner_2.json",
                    "inner_child.txt",
                ],
            ),
            ("2", &["b.json"]),
        ],
        &["vitest.config.js"],
    );
    // Nothing is known about its parent, so it can be a worker of this call.
    assert_not_split_by_worker(
        &nested("999"),
        "worker process 320 has more than one number: 1 and 2",
    );
}

#[test]
fn split_by_worker_does_not_leave_out_a_worker_that_may_not_be_below_another() {
    // Two processes had the ID 310, one below worker 1 and one not, and no line
    // has their creation times.
    let parsed = |number: &str| {
        parse_vitest(&[
            ("200.log", worker("200@10", "110@2", &["1"], "a.json")),
            (
                "310.log",
                tool("310", "200@10", "below.txt") + &tool("310", "110@2", "tool.txt"),
            ),
            (
                "320.log",
                worker("320@30", "310", &[number], "unclear.json"),
            ),
        ])
    };
    assert_not_split_by_worker(
        &parsed("1"),
        "worker processes 200 and 320 have the same number 1",
    );
    let two = parsed("2");
    assert_eq!(two.reused_pids, BTreeSet::from([310]));
    assert_split_by_worker(
        &two,
        &[
            ("1", &["a.json", "below.txt", "unclear.json"]),
            ("2", &["unclear.json"]),
        ],
        &["tool.txt", "vitest.config.js"],
    );
}

#[test]
fn a_run_is_split_by_test_file_or_by_worker_never_by_both() {
    let parsed = parse_vitest(&[
        ("200.log", tester("200@10", "a", "")),
        ("300.log", worker("300@12", "110@2", &["1"], "b.json")),
    ]);
    assert_split(
        &parsed,
        &[("a", &["a.json"])],
        &["b.json", "vitest.config.js"],
    );
    assert_split_by_worker(
        &parsed,
        &[("1", &["b.json"])],
        &["a.json", "vitest.config.js"],
    );
}

/// A test file of a Vitest call with the numbers of its workers.
type FileWorkers<'a> = (&'a str, &'a [&'a str]);

fn workers_of(files: &[FileWorkers]) -> BTreeMap<String, BTreeSet<String>> {
    files
        .iter()
        .map(|(file, numbers)| ((*file).to_string(), paths(numbers)))
        .collect()
}

#[test]
fn by_test_file_gives_each_file_the_logs_of_its_workers() {
    let parsed = parse_vitest(&[
        ("200.log", worker("200@10", "110@2", &["1"], "a.json")),
        ("300.log", worker("300@12", "110@2", &["2"], "b.json")),
        // The same file in another Vitest project.
        ("400.log", worker("400@14", "110@2", &["3"], "a_dom.json")),
    ]);
    let by_worker = parsed.split_by_worker();
    let split = by_worker.clone().by_test_file(&workers_of(&[
        (r"C:\repo\a.test.js", &["1", "3"]),
        (r"C:\repo\b.test.js", &["2"]),
    ]));
    assert_eq!(split.unusable, None);
    assert_eq!(split.shared, by_worker.shared);
    assert_eq!(split.whole(), parsed.log);
    let files: Vec<(&str, BTreeSet<String>)> = split
        .files
        .iter()
        .map(|(file, log)| (file.as_str(), opened_in_repo(log)))
        .collect();
    assert_eq!(
        files,
        [
            (r"C:\repo\a.test.js", paths(&["a.json", "a_dom.json"])),
            (r"C:\repo\b.test.js", paths(&["b.json"])),
        ]
    );
}

#[test]
fn by_test_file_refuses_every_file_that_is_not_clear() {
    let parsed = parse_vitest(&[
        ("200.log", worker("200@10", "110@2", &["1"], "a.json")),
        ("300.log", worker("300@12", "110@2", &["2"], "b.json")),
    ]);
    let cases: [(&[FileWorkers], &str); 4] = [
        (
            &[("a.test.js", &["1"]), ("b.test.js", &["3"])],
            "no process has the number 3 of the worker that ran b.test.js",
        ),
        (
            &[("a.test.js", &["1"]), ("b.test.js", &[])],
            "no worker process is known for b.test.js",
        ),
        (
            &[("a.test.js", &["1"]), ("b.test.js", &["1"])],
            "the worker process with the number 1 ran both a.test.js and b.test.js",
        ),
        (
            &[("a.test.js", &["1"])],
            "the worker process with the number 2 ran no test file of the call",
        ),
    ];
    for (files, reason) in cases {
        let split = parsed.split_by_worker().by_test_file(&workers_of(files));
        assert_eq!(
            split,
            SplitTrace::not_split(parsed.log.clone(), None, reason)
        );
    }

    // A run that is not split at all keeps its own reason.
    let not_split = SplitTrace::not_split(parsed.log.clone(), None, "two numbers");
    let files = workers_of(&[("a.test.js", &["1"])]);
    assert_eq!(not_split.clone().by_test_file(&files), not_split);
}

/// Starts a worker for each argument `<name>:<numbers>` as Vitest does: it gets
/// its numbers in a message after the start and is killed when it is done.
const NODE_MAIN: &str = r"
const { execFileSync, fork } = require('node:child_process');
const { readFileSync } = require('node:fs');

readFileSync('main.txt');
execFileSync('cmd', ['/d', '/c', 'type', 'tool.txt']);

async function run(argument) {
  const [name, numbers] = argument.split(':');
  const worker = fork('worker.js');
  const exited = new Promise((resolve) => worker.once('exit', resolve));
  const answer = new Promise((resolve) => worker.once('message', resolve));
  worker.send({ name, numbers: numbers.split(',') });
  if (await Promise.race([answer, exited]) !== 'done') {
    throw new Error(`the worker of ${argument} failed`);
  }
  worker.kill();
  await exited;
}

Promise.all(process.argv.slice(2).map(run)).catch((error) => {
  console.error(error);
  process.exit(1);
});
";

const NODE_WORKER: &str = r"
const { execFileSync } = require('node:child_process');
const { readFileSync } = require('node:fs');

process.on('message', ({ name, numbers }) => {
  process.env.PHASE_TEST_OTHER = 'not for the log';
  for (const number of numbers) {
    process.env.VITEST_WORKER_ID = number;
    process.env.VITEST_WORKER_ID = number;
  }
  readFileSync(`${name}.txt`);
  execFileSync('cmd', ['/d', '/c', 'type', `${name}_child.txt`]);
  process.send('done');
});
";

/// Runs `node <args>` traced and split by worker, in a folder with the scripts
/// `main.js`, `worker.js` and `thread.js` and the files they read. Returns the
/// raw logs, the parsed ones and the split run; `None` without Node.
fn run_node_workers(args: &str) -> Option<(String, ParsedTrace, SplitTrace)> {
    if !prints_ok("node", &["-e", "console.log('ok')"]) {
        eprintln!("skipped: Node is not installed");
        return None;
    }
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let logs = TempDir::new().unwrap();
    let log_dir = logs.path().join("log");
    for name in ["main", "tool", "a", "a_child", "b", "b_child"] {
        fs::write(work.path().join(format!("{name}.txt")), "x\r\n").unwrap();
    }
    fs::write(work.path().join("main.js"), NODE_MAIN).unwrap();
    fs::write(work.path().join("worker.js"), NODE_WORKER).unwrap();
    fs::write(
        work.path().join("thread.js"),
        "process.env.VITEST_WORKER_ID = '1';\nrequire('node:fs').readFileSync('a.txt');\n",
    )
    .unwrap();

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");
    let (outcome, split) = tracer
        .run_split_by_worker(
            &format!("node {args}"),
            &RunOptions::new().cwd(work.path()),
            &log_dir,
        )
        .expect("traced run should succeed");
    assert!(
        outcome.success(),
        "expected exit 0, got {}: stdout={} stderr={}",
        outcome.exit_code,
        outcome.stdout,
        outcome.stderr
    );
    let parsed = parse_log_dir(&log_dir).unwrap();
    assert_eq!(parsed.log.untraceable, None);
    Some((raw_logs(&log_dir), parsed, split))
}

/// The files of [`run_node_workers`] that a log has as opened.
fn opened_texts(log: &TraceLog) -> BTreeSet<&'static str> {
    [
        "main.txt",
        "tool.txt",
        "a.txt",
        "a_child.txt",
        "b.txt",
        "b_child.txt",
    ]
    .into_iter()
    .filter(|name| contains_path_ending_with(&log.opened, name))
    .collect()
}

#[test]
fn traced_node_workers_split_the_run_by_their_number() {
    let Some((raw, _, split)) = run_node_workers("main.js a:1 b:2") else {
        return;
    };
    assert_eq!(split.unusable, None);
    let numbers: Vec<&str> = split.files.keys().map(String::as_str).collect();
    assert_eq!(numbers, ["1", "2"]);
    for (log, own) in [
        (&split.files["1"], ["a.txt", "a_child.txt"]),
        (&split.files["2"], ["b.txt", "b_child.txt"]),
        (&split.shared, ["main.txt", "tool.txt"]),
    ] {
        assert_eq!(opened_texts(log), BTreeSet::from(own));
    }

    // One line for each number, although each worker set it twice and its child
    // inherited it, and none for the other variable.
    let mut lines: Vec<&str> = raw.lines().filter(|line| line.starts_with("V ")).collect();
    lines.sort_by_key(|line| line.rsplit(' ').next().map(str::to_string));
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].ends_with(" 1") && lines[1].ends_with(" 2"));
    assert!(!raw.contains("not for the log"));
    assert!(!raw.contains("PHASE_TEST_OTHER"));

    let files = workers_of(&[("a.test.js", &["1"]), ("b.test.js", &["2"])]);
    let by_file = split.clone().by_test_file(&files);
    assert_eq!(by_file.unusable, None);
    assert_eq!(by_file.files["a.test.js"], split.files["1"]);
    assert_eq!(by_file.files["b.test.js"], split.files["2"]);
}

#[test]
fn traced_node_workers_with_unclear_numbers_are_not_split() {
    for (args, reasons) in [
        (
            "main.js a:1,3 b:2",
            ["worker process ", " has more than one number: 1 and 3"],
        ),
        (
            "main.js a:1 b:1",
            ["worker processes ", " have the same number 1"],
        ),
    ] {
        let Some((_, parsed, split)) = run_node_workers(args) else {
            return;
        };
        let reason = split.unusable.as_deref().unwrap_or_default();
        assert!(
            reason.starts_with(reasons[0]) && reason.ends_with(reasons[1]),
            "{args}: {reason}"
        );
        assert!(split.files.is_empty(), "{:?}", split.files.keys());
        assert_eq!(split.shared, parsed.log);
        assert_eq!(opened_texts(&split.shared).len(), 6);
    }
}

#[test]
fn traced_node_thread_with_a_number_has_no_process_of_its_own() {
    // A thread only gets a copy of the variables of its process.
    let start = "-e \"new (require('node:worker_threads').Worker)('./thread.js')\"";
    let Some((raw, parsed, split)) = run_node_workers(start) else {
        return;
    };
    assert!(!raw.lines().any(|line| line.starts_with("V ")), "{raw}");
    assert_eq!(split.unusable, None);
    assert!(split.files.is_empty(), "{:?}", split.files.keys());
    assert_eq!(opened_texts(&split.shared), BTreeSet::from(["a.txt"]));

    let split = split.by_test_file(&workers_of(&[("a.test.js", &["1"])]));
    assert_eq!(
        split,
        SplitTrace::not_split(
            parsed.log,
            None,
            "no process has the number 1 of the worker that ran a.test.js"
        )
    );
}

// ---- devices that are no files (GitHub #47, FND-056) ---------------------

#[test]
fn traced_net_use_is_traceable() {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");

    let (outcome, trace_log) = tracer
        .run(
            "net use",
            &RunOptions::new().cwd(work.path()),
            log_dir.path(),
        )
        .expect("traced run should succeed");

    assert!(outcome.success(), "stderr={}", outcome.stderr);
    assert_eq!(trace_log.untraceable, None);
}

/// Opens `\\.\PhysicalDrive0` in a traced Python with `access`. Returns what
/// the script printed (`opened` or `refused`) and the trace.
fn traced_open_of_the_first_disk(python: &str, access: &str) -> (String, TraceLog) {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();
    fs::write(
        work.path().join("disk.py"),
        format!(
            "import ctypes\n\
             create = ctypes.WinDLL('kernel32').CreateFileW\n\
             create.restype = ctypes.c_void_p\n\
             create.argtypes = [ctypes.c_wchar_p, ctypes.c_uint32, ctypes.c_uint32,\n    \
             ctypes.c_void_p, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_void_p]\n\
             handle = create(r'\\\\.\\PhysicalDrive0', {access}, 3, None, 3, 0, None)\n\
             print('refused' if handle == ctypes.c_void_p(-1).value else 'opened')\n"
        ),
    )
    .unwrap();

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");

    let (outcome, trace_log) = tracer
        .run(
            &format!("{python} disk.py"),
            &RunOptions::new().cwd(work.path()),
            log_dir.path(),
        )
        .expect("traced python run should succeed");

    assert!(outcome.success(), "stderr={}", outcome.stderr);
    (outcome.stdout.trim().to_string(), trace_log)
}

#[test]
fn traced_open_of_a_disk_without_data_access_is_traceable() {
    let Some(python) = find_working_python() else {
        return;
    };
    let (printed, trace_log) = traced_open_of_the_first_disk(python, "0");
    assert_eq!(printed, "opened");
    assert_eq!(trace_log.untraceable, None);
}

#[test]
fn traced_open_of_a_disk_for_reading_is_untraceable_or_refused() {
    let Some(python) = find_working_python() else {
        return;
    };
    // GENERIC_READ: Windows refuses it without administrator rights.
    let (printed, trace_log) = traced_open_of_the_first_disk(python, "0x80000000");
    if printed != "refused" {
        assert!(
            trace_log
                .untraceable
                .as_deref()
                .is_some_and(|reason| reason.contains("PhysicalDrive0")),
            "unexpected untraceable: {:?}",
            trace_log.untraceable
        );
    }
}

// ---- Git Bash (GitHub #47, FND-056) --------------------------------------

/// `usr\bin\bash.exe` of Git for Windows, the program itself: the
/// `bin\bash.exe` next to it only starts it. Never WSL's `bash.exe`.
fn find_git_bash() -> Option<PathBuf> {
    let out = Command::new("git").arg("--exec-path").output().ok()?;
    let exec_path = String::from_utf8(out.stdout).ok()?;
    Path::new(exec_path.trim())
        .ancestors()
        .map(|dir| dir.join("usr").join("bin").join("bash.exe"))
        .find(|bash| bash.is_file())
}

/// Runs `command` traced in `work`; it must succeed. Returns its standard
/// output and the parsed logs.
fn run_traced(work: &Path, command: &str) -> (String, ParsedTrace) {
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();
    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");

    let (outcome, _) = tracer
        .run(command, &RunOptions::new().cwd(work), log_dir.path())
        .expect("traced run should succeed");
    assert!(
        outcome.success(),
        "expected exit 0, got {}: stdout={} stderr={}",
        outcome.exit_code,
        outcome.stdout,
        outcome.stderr
    );
    (outcome.stdout, parse_log_dir(log_dir.path()).unwrap())
}

/// The traced processes that opened a file with this name.
fn readers<'a>(parsed: &'a ParsedTrace, file: &str) -> Vec<&'a TracedProcess> {
    parsed
        .processes
        .iter()
        .filter(|process| contains_path_ending_with(&process.log.opened, file))
        .collect()
}

fn is_program(process: &TracedProcess, name: &str) -> bool {
    Path::new(&process.exe)
        .file_name()
        .is_some_and(|file| file.eq_ignore_ascii_case(name))
}

#[test]
fn traced_git_bash_reports_the_file_it_reads() {
    let Some(bash) = find_git_bash() else {
        eprintln!("skipped: Git for Windows is not installed");
        return;
    };
    let work = TempDir::new().unwrap();
    fs::write(work.path().join("a.txt"), "read by bash\n").unwrap();

    let (stdout, parsed) = run_traced(
        work.path(),
        &format!("\"{}\" -c \"read x < a.txt; echo $x\"", bash.display()),
    );
    assert_eq!(stdout.trim(), "read by bash");
    assert_eq!(parsed.log.untraceable, None);
    let readers = readers(&parsed, "a.txt");
    assert!(
        readers
            .iter()
            .any(|process| is_program(process, "bash.exe")),
        "{readers:?}"
    );
}

#[test]
fn traced_git_bash_subshell_reports_the_file_it_reads() {
    let Some(bash) = find_git_bash() else {
        eprintln!("skipped: Git for Windows is not installed");
        return;
    };
    let work = TempDir::new().unwrap();
    fs::write(work.path().join("b.txt"), "read by a copy\n").unwrap();
    fs::write(work.path().join("c.txt"), "read by cat\n").unwrap();

    // The subshell is a copy of bash (fork), and so is what becomes cat.
    let (stdout, parsed) = run_traced(
        work.path(),
        &format!(
            "\"{}\" -c \"(read x < b.txt; echo $x; cat c.txt); echo end\"",
            bash.display()
        ),
    );
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        ["read by a copy", "read by cat", "end"]
    );
    assert_eq!(parsed.log.untraceable, None);

    let bash_pids: BTreeSet<u32> = parsed
        .processes
        .iter()
        .filter(|process| is_program(process, "bash.exe"))
        .map(|process| process.id.pid)
        .collect();
    let b_readers = readers(&parsed, "b.txt");
    assert!(
        b_readers
            .iter()
            .any(|process| is_program(process, "bash.exe")
                && bash_pids.contains(&process.parent.pid)),
        "expected a bash started by bash to read b.txt: {b_readers:?}"
    );
    let c_readers = readers(&parsed, "c.txt");
    assert!(
        c_readers
            .iter()
            .any(|process| is_program(process, "cat.exe")),
        "{c_readers:?}"
    );
}

#[test]
fn traced_git_commit_reports_the_file_its_hook_reads() {
    if find_git_bash().is_none() {
        eprintln!("skipped: Git for Windows is not installed");
        return;
    }
    let work = TempDir::new().unwrap();
    fs::write(work.path().join("a.txt"), "committed\n").unwrap();
    fs::write(work.path().join("rules.txt"), "read by the hook\n").unwrap();
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "test@example.com"],
        &["config", "user.name", "Test User"],
        &["config", "commit.gpgsign", "false"],
        &["config", "core.hooksPath", "hooks"],
        &["add", "a.txt"],
    ] {
        let out = Command::new("git")
            .args(args)
            .current_dir(work.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }
    fs::create_dir(work.path().join("hooks")).unwrap();
    fs::write(
        work.path().join("hooks").join("pre-commit"),
        "#!/bin/sh\nread x < rules.txt\necho \"$x\" > seen.txt\n",
    )
    .unwrap();

    let (_, parsed) = run_traced(work.path(), "git commit -m one");
    assert_eq!(
        fs::read_to_string(work.path().join("seen.txt")).unwrap(),
        "read by the hook\n",
        "the hook should have run"
    );
    assert_eq!(parsed.log.untraceable, None);
    assert!(
        !readers(&parsed, "rules.txt").is_empty(),
        "expected rules.txt in opened, got: {:?}",
        parsed.log.opened
    );
}

/// True when Detours gives up on this program, see
/// `reserve_block_detours_stops_at` in `hook.cpp`.
fn detours_gives_up_on(exe: &Path) -> bool {
    let bytes = fs::read(exe).unwrap();
    let number = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let optional_header = number(0x3c) as usize + 24;
    // The sizes of code, initialized and uninitialized data, and the code base.
    let end = [4, 8, 12, 20]
        .map(|field| number(optional_header + field))
        .into_iter()
        .fold(0, u32::wrapping_add);
    (1..0x1000).contains(&(end % 0x1_0000))
}

#[test]
fn traced_run_names_the_program_it_lost() {
    // The 64-bit tracer DLL knows how to enter bash.exe, the 32-bit one does
    // not. So a bash.exe that a 32-bit program starts runs without the DLL.
    let Some(bash) = find_git_bash().filter(|bash| detours_gives_up_on(bash)) else {
        eprintln!("skipped: no bash.exe of Git for Windows that Detours gives up on");
        return;
    };
    let phase_dir = TempDir::new().unwrap();
    let bins = WindowsTracer::in_dir(phase_dir.path())
        .ensure_extracted()
        .unwrap();
    if bins.dll32.is_none() {
        eprintln!("skipped: this phase has no 32-bit tracer DLL");
        return;
    }
    let work = TempDir::new().unwrap();
    let root = std::env::var("SystemRoot").unwrap();
    let (stdout, parsed) = run_traced(
        work.path(),
        &format!(
            "{root}\\SysWOW64\\cmd.exe /d /s /c \"\"{}\" -c \"echo it ran\"\"",
            bash.display()
        ),
    );
    assert_eq!(stdout.trim(), "it ran");

    let is_bash = |line: &&ProcessLine| {
        let image = line.image.as_deref().unwrap_or_default();
        image.to_lowercase().ends_with("\\bash.exe")
    };
    let lost = parsed.children.iter().find(is_bash).unwrap();
    assert!(!lost.ready, "{lost:?}");
    let reasons = parsed.log.untraceable.clone().unwrap_or_default();
    let name = format!("{} ({})", lost.id.pid, lost.image.as_deref().unwrap());
    for reason in [
        format!("child {name} could not get tracer DLL"),
        format!("child {name} was not traced"),
        format!("process {name} was started outside the traced path"),
    ] {
        assert!(reasons.contains(&reason), "{reason}: {reasons}");
    }
}

// ---- programs without a log (GitHub #63) ---------------------------------

/// Runs a Python `script` traced in a folder of its own, see [`run_traced`].
fn run_traced_script(python: &str, script: &str, args: &str) -> (String, ParsedTrace) {
    let work = TempDir::new().unwrap();
    fs::write(work.path().join("script.py"), script).unwrap();
    run_traced(work.path(), &format!("{python} script.py {args}"))
}

#[test]
fn traced_programs_that_are_ended_at_once_leave_the_trace_complete() {
    let Some(python) = find_working_python() else {
        return;
    };
    let (_, parsed) = run_traced_script(
        python,
        r"
import os, subprocess

system = os.path.join(os.environ['SystemRoot'], 'System32')
CREATE_SUSPENDED = 4
child = subprocess.Popen([os.path.join(system, 'where.exe'), 'cmd'], creationflags=CREATE_SUSPENDED)
child.kill()
child.wait()

ping = [os.path.join(system, 'ping.exe'), '-n', '30', '127.0.0.1']
for _ in range(20):
    try:
        subprocess.run(ping, timeout=0.001, stdout=subprocess.DEVNULL)
    except subprocess.TimeoutExpired:
        pass
",
        "",
    );
    assert_eq!(parsed.log.untraceable, None);
    for program in ["where.exe", "ping.exe"] {
        assert!(
            contains_path_ending_with(&parsed.log.opened, program),
            "expected {program} in opened, got: {:?}",
            parsed.log.opened
        );
    }
    // The suspended program never ran, so only its program file is known.
    let ran = parsed.processes.iter().find(|p| is_program(p, "where.exe"));
    assert_eq!(ran, None);
}

#[test]
fn traced_child_whose_log_cannot_be_written_is_untraceable() {
    let Some(python) = find_working_python() else {
        return;
    };
    // The child runs to its end with exit code 0, but its log cannot be opened
    // (a folder has its name) or not be written (another handle has locked it).
    let script = r"
import ctypes, os, subprocess, sys
from ctypes import wintypes

CREATE_SUSPENDED = 4
child = subprocess.Popen(['cmd', '/d', '/c', 'exit 0'], creationflags=CREATE_SUSPENDED)
log = os.path.join(os.environ['PHASE_TRACE_DIR'], f'{child.pid}.log')
if sys.argv[1] == 'open':
    os.mkdir(log)
else:
    kernel32 = ctypes.WinDLL('kernel32')
    create, lock = kernel32.CreateFileW, kernel32.LockFile
    create.restype = wintypes.HANDLE
    create.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, wintypes.LPVOID,
                       wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE]
    lock.argtypes = [wintypes.HANDLE] + 4 * [wintypes.DWORD]
    GENERIC_READ_WRITE, SHARE_ALL, OPEN_ALWAYS = 0xC0000000, 7, 4
    file = create(log, GENERIC_READ_WRITE, SHARE_ALL, None, OPEN_ALWAYS, 0, None)
    if not lock(file, 0, 0, 0xFFFFFFFF, 0x7FFFFFFF):
        sys.exit('cannot lock the log')
ctypes.WinDLL('ntdll').NtResumeProcess(wintypes.HANDLE(int(child._handle)))
sys.exit(child.wait())
";
    for what in ["open", "write"] {
        let (_, parsed) = run_traced_script(python, script, what);
        assert_eq!(
            parsed.log.untraceable.as_deref(),
            Some("a traced process could not write its log"),
            "{what}"
        );
    }
}

#[test]
fn traced_program_that_windows_cannot_load_is_untraceable() {
    let Some(python) = find_working_python() else {
        return;
    };
    // Windows looks for all DLLs of a program before it runs the first one, so
    // the tracer DLL does not run and no log names the missing DLL.
    let (stdout, parsed) = run_traced_script(
        python,
        r"
import ctypes, os, shutil, subprocess, sys

NO_MESSAGE_BOXES = 0x8003
ctypes.WinDLL('kernel32').SetErrorMode(NO_MESSAGE_BOXES)
lonely = os.path.abspath(shutil.copy(sys._base_executable, 'lonely.exe'))
env = {'SystemRoot': os.environ['SystemRoot'], 'PATH': ''}
print(hex(subprocess.call([lonely, '-c', 'pass'], env=env) & 0xFFFFFFFF))
",
        "",
    );
    assert_eq!(stdout.trim(), "0xc0000135", "STATUS_DLL_NOT_FOUND");
    let reasons = parsed.log.untraceable.unwrap_or_default();
    assert!(
        reasons.contains("\\lonely.exe) was not traced"),
        "{reasons}"
    );
}

#[test]
fn traced_run_fails_when_the_launcher_cannot_write_its_log() {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();
    fs::create_dir(log_dir.path().join("launch.log")).unwrap();

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");
    let (outcome, trace_log) = tracer
        .run(
            "exit 0",
            &RunOptions::new().cwd(work.path()),
            log_dir.path(),
        )
        .expect("traced run should complete");

    assert!(!outcome.success());
    assert!(
        outcome.stderr.contains("cannot write launch.log"),
        "stderr={}",
        outcome.stderr
    );
    assert_eq!(
        trace_log.untraceable.as_deref(),
        Some("the launcher of the tracer could not write its log")
    );
}

#[test]
#[ignore = "needs npm and the network and takes about a minute; run it by hand"]
fn real_vitest_project_selects_nothing_in_a_second_run() {
    let work = TempDir::new().unwrap();
    let tools = TempDir::new().unwrap();
    let app = work.path();
    fs::write(
        app.join("package.json"),
        r#"{"name":"demo","private":true,"type":"module","devDependencies":{"vitest":"^2.0.0"}}"#,
    )
    .unwrap();
    fs::write(app.join(".gitignore"), "node_modules/\n").unwrap();
    fs::write(app.join("phase.toml"), "live_check_cmd = \"exit 0\"\n").unwrap();
    fs::write(app.join("a.js"), "export const a = 1;\n").unwrap();
    fs::write(
        app.join("a.test.js"),
        "import { expect, test } from 'vitest';\nimport { a } from './a.js';\n\
         test('a', () => expect(a).toBe(1));\n",
    )
    .unwrap();

    let options = RunOptions::new().cwd(app);
    let install = phase::runner::run_shell("npm install", &options).unwrap();
    assert!(install.success(), "{}{}", install.stdout, install.stderr);
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "test@example.com"],
        &["config", "user.name", "Test User"],
        &["add", "."],
        &["commit", "-m", "initial commit"],
    ] {
        let status = Command::new("git")
            .args(args)
            .current_dir(app)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    let phase = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_phase"))
            .arg("--dir")
            .arg(app)
            .args(args)
            .env("PHASE_QUEUE_DIR", tools.path().join("queue"))
            .env_remove("PHASE_QUEUE_TOKEN")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success(),
            "{text}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        text
    };

    phase(&["test-changed"]);
    let dry: serde_json::Value =
        serde_json::from_str(&phase(&["--json", "test-changed", "--dry-run"])).unwrap();
    assert_eq!(
        dry["data"]["selected"].as_array().map(Vec::len),
        Some(0),
        "{dry}"
    );
}

// ---- a folder searched with a pattern (GitHub #65) -----------------------

/// `UNICODE_STRING`.
#[repr(C)]
struct NtString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryDirectoryFile(
        file: *mut c_void,
        event: *mut c_void,
        apc_routine: *mut c_void,
        apc_context: *mut c_void,
        io_status: *mut [usize; 2],
        information: *mut c_void,
        length: u32,
        information_class: i32,
        return_single_entry: u8,
        file_name: *const NtString,
        restart_scan: u8,
    ) -> i32;
}

/// The names in `folder` that NT itself finds with `pattern`. Win32 would change
/// some of the signs on the way.
fn nt_finds(folder: &Path, pattern: &str) -> BTreeSet<String> {
    const FILE_NAMES_INFORMATION: i32 = 12;
    let opened = fs::OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)
        .unwrap();
    let units: Vec<u16> = pattern.encode_utf16().collect();
    let bytes = u16::try_from(units.len() * 2).unwrap();
    let name = NtString {
        length: bytes,
        maximum_length: bytes,
        buffer: units.as_ptr(),
    };
    let mut found = BTreeSet::new();
    let mut buffer = vec![0_u64; 8192];
    let mut file_name: *const NtString = &raw const name;
    loop {
        let mut io_status = [0_usize; 2];
        // SAFETY: the handle is open for listing, and every pointer is null or
        // points to a live value of the size given.
        let status = unsafe {
            NtQueryDirectoryFile(
                opened.as_raw_handle(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &raw mut io_status,
                buffer.as_mut_ptr().cast(),
                u32::try_from(buffer.len() * 8).unwrap(),
                FILE_NAMES_INFORMATION,
                0,
                file_name,
                0,
            )
        };
        if status != 0 {
            // STATUS_NO_MORE_FILES or STATUS_NO_SUCH_FILE.
            let status = status.cast_unsigned();
            assert!(
                [0x8000_0006, 0xC000_000F].contains(&status),
                "{pattern:?}: {status:#x}"
            );
            return found;
        }
        let bytes: Vec<u8> = buffer.iter().flat_map(|part| part.to_le_bytes()).collect();
        let number = |at: usize| {
            let four = bytes[at..at + 4].try_into().unwrap();
            usize::try_from(u32::from_le_bytes(four)).unwrap()
        };
        // NextEntryOffset, FileIndex, FileNameLength, FileName.
        let mut at = 0;
        loop {
            let name = &bytes[at + 12..at + 12 + number(at + 8)];
            let (pairs, _) = name.as_chunks();
            let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
            found.insert(String::from_utf16(&units).unwrap());
            if number(at) == 0 {
                break;
            }
            at += number(at);
        }
        found.remove(".");
        found.remove("..");
        file_name = std::ptr::null();
    }
}

/// A name that NT finds and phase does not would leave out a test that must run.
#[test]
fn a_search_finds_every_name_that_nt_finds() {
    let work = TempDir::new().unwrap();
    // In this spelling Win32 takes a name with a dot at the end as it is.
    let folder = fs::canonicalize(work.path()).unwrap().join("d");
    fs::create_dir(&folder).unwrap();
    let names = [
        "pnpm",
        "pnpm.cmd",
        "PNPM.ps1",
        "pnpmx.cmd",
        "phase.exe",
        "phase.old.exe",
        "a",
        "ab",
        "abc",
        "a.b",
        "a.b.c",
        "a..b",
        ".git",
        ".a.b",
        "x.html",
        "y.htm",
        "longer name.html",
        "long-file-name.text",
        "\u{e4}rger.txt",
        "\u{c4}RGER2.txt",
        "\u{43f}.txt",
        "\u{1F600}.txt",
        "a+b,c.txt",
        "abcdefghi.j",
        "end.",
    ];
    for name in names {
        fs::write(folder.join(name), "").unwrap();
    }
    let ours = |pattern: &str| -> BTreeSet<String> {
        let found = names.iter().copied();
        found
            .filter(|name| search_finds(pattern, &folder.join(name)))
            .map(str::to_string)
            .collect()
    };

    // What Win32 makes of `pnpm.*`, `*.txt`, `*.*x`, `a??`, `??.txt` and others.
    for pattern in [
        "pnpm\"*", "phase\"*", "<.txt", "<.htm", "<.html", "*~1*", "<\"*x", "a>>", ">>.txt",
        "\u{c4}*", "\u{e4}*", "\u{41f}*", "a*", "*b*", "**", "<<",
    ] {
        assert_eq!(ours(pattern), nt_finds(&folder, pattern), "{pattern:?}");
    }
    for pattern in [
        "*.*",
        "*\"*",
        "<\"*",
        "\"*",
        "*\"",
        "???",
        "a?",
        "a??",
        "?.txt",
        ">.txt",
        ">>>",
        ">>>\">>>",
        ">>.>",
        "<",
        "<.",
        "<*",
        "*<",
        "<>",
        "<>>",
        "<b",
        "a<b",
        "a<<c",
        "a\"b",
        "a\"\"",
        "end\"",
        "end>",
        "end>>",
        "end<",
        "end?",
        "phase<exe",
        "phase<.exe",
        "p<<<e",
        ">\"<",
        ".*",
        "\"a\"b",
    ] {
        let missing: Vec<String> = nt_finds(&folder, pattern)
            .difference(&ours(pattern))
            .cloned()
            .collect();
        assert!(missing.is_empty(), "{pattern:?} also finds {missing:?}");
    }

    // NT keeps the name of the first query, also one without wildcards.
    assert_eq!(
        nt_finds(&folder, "pnpm.cmd"),
        BTreeSet::from(["pnpm.cmd".to_string()])
    );

    // The digest is made of the same names, those with an 8.3 name included.
    let universe = FileUniverse::from_entries(Vec::<(&str, &str)>::new());
    let context = DigestContext::new(work.path(), &universe);
    let abs = |folder: &Path| format!("abs:{}", folder.display());
    for (index, pattern) in ["pnpm\"*", "<.htm", "*~1*"].into_iter().enumerate() {
        let copy = folder.with_file_name(index.to_string());
        fs::create_dir(&copy).unwrap();
        for name in nt_finds(&folder, pattern) {
            fs::write(copy.join(name), "").unwrap();
        }
        let search = Observation::Searched {
            folder: abs(&folder),
            pattern: pattern.to_string(),
        };
        assert_eq!(
            digest(&search, &context).unwrap(),
            digest(&Observation::Listed(abs(&copy)), &context).unwrap(),
            "{pattern:?}"
        );
        fs::remove_dir_all(&copy).unwrap();
    }
    assert!(!matches_pattern("<.htm", "x.html"));

    fs::remove_file(folder.join("end.")).unwrap();
}

/// What `log` observed in the repository `work`, and of the rest the paths that
/// contain `outside`.
fn observed_in(work: &Path, log: &TraceLog, outside: &str) -> BTreeSet<Observation> {
    let universe = FileUniverse::from_entries(Vec::<(&str, &str)>::new());
    let roots = TraceRoots::new(work).with_repo_alias(fs::canonicalize(work).unwrap());
    let observed = normalize(log, &roots, &universe);
    assert_eq!(observed.untraceable, None);
    let all = observed.observations.into_iter();
    all.filter(|seen| !seen.is_outside_repo() || seen.path().contains(outside))
        .collect()
}

fn digests_now(work: &Path, all: &BTreeSet<Observation>) -> BTreeMap<Observation, String> {
    let universe = FileUniverse::from_entries(Vec::<(&str, &str)>::new());
    digest_all(all, &DigestContext::new(work, &universe)).unwrap()
}

#[test]
fn traced_start_of_a_program_depends_only_on_its_name_in_each_path_folder() {
    let work = TempDir::new().unwrap();
    let tools = TempDir::new().unwrap();
    let first = tools.path().join("first");
    let second = tools.path().join("second");
    for folder in [&first, &second] {
        fs::create_dir(folder).unwrap();
        fs::write(folder.join("phase.exe"), "").unwrap();
    }
    fs::write(second.join("tool.cmd"), "@echo it ran\r\n").unwrap();

    let command = format!(
        "set \"PATH={};{}\" && tool",
        first.display(),
        second.display()
    );
    let (stdout, parsed) = run_traced(work.path(), &command);
    assert!(stdout.contains("it ran"), "{stdout}");
    let own_name = tools.path().file_name().unwrap().to_string_lossy();
    let mut all = observed_in(work.path(), &parsed.log, &own_name);
    all.retain(Observation::is_outside_repo);
    let listed: Vec<&Observation> = all
        .iter()
        .filter(|seen| matches!(seen, Observation::Listed(_)))
        .collect();
    assert!(listed.is_empty(), "{listed:?}");
    let search = all
        .iter()
        .find(|seen| seen.shown().ends_with(r"\first (tool.*)"))
        .unwrap_or_else(|| panic!("no search of the first folder: {all:?}"));

    let before = digests_now(work.path(), &all);
    // Another program in the folder, as after an update of phase.
    fs::write(first.join("phase.old.exe"), "").unwrap();
    fs::write(first.join("tools.cmd"), "").unwrap();
    assert_eq!(digests_now(work.path(), &all), before);
    // A program that would be found before the one that ran.
    fs::write(first.join("tool.exe"), "").unwrap();
    assert_ne!(digests_now(work.path(), &all)[search], before[search]);
}

#[test]
fn traced_dir_with_a_pattern_depends_only_on_the_names_that_match() {
    let work = TempDir::new().unwrap();
    let root = work.path();
    let git_init = Command::new("git")
        .args(["init", "-q"])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(git_init.success());
    fs::write(root.join(".gitignore"), "skip.txt\n").unwrap();
    fs::create_dir(root.join("web")).unwrap();
    fs::write(root.join("web").join("a.txt"), "").unwrap();
    fs::write(root.join("web").join("b.md"), "").unwrap();

    let (stdout, parsed) = run_traced(root, r"dir /b web\*.txt");
    assert_eq!(stdout.trim(), "a.txt");
    let mut all = observed_in(root, &parsed.log, "no folder outside");
    all.retain(|seen| seen.pattern().is_some());
    let search = Observation::Searched {
        folder: "web".to_string(),
        pattern: "<.txt".to_string(),
    };
    assert_eq!(all, BTreeSet::from([search]));

    let before = digests_now(root, &all);
    // Another kind of file, and one that git ignores.
    fs::write(root.join("web").join("c.md"), "").unwrap();
    fs::write(root.join("web").join("skip.txt"), "").unwrap();
    assert_eq!(digests_now(root, &all), before);
    fs::write(root.join("web").join("d.txt"), "").unwrap();
    assert_ne!(digests_now(root, &all), before);

    // The whole folder and a part of it: the whole one counts.
    let (_, parsed) = run_traced(root, r"dir /b web & dir /b web\*.txt");
    let mut all = observed_in(root, &parsed.log, "no folder outside");
    all.retain(|seen| seen.pattern().is_some());
    assert_eq!(
        all,
        BTreeSet::from([Observation::Listed("web".to_string())])
    );
}

#[test]
fn traced_later_queries_of_an_open_folder_keep_the_first_pattern() {
    let Some(python) = find_working_python() else {
        return;
    };
    let work = TempDir::new().unwrap();
    for folder in ["next", "again", "whole", "exact", "all"] {
        fs::create_dir(work.path().join(folder)).unwrap();
        for name in ["a1", "a2", "b1"] {
            fs::write(work.path().join(folder).join(name), "").unwrap();
        }
    }
    fs::write(
        work.path().join("script.py"),
        r"
import ctypes
from ctypes import wintypes

class String(ctypes.Structure):
    _fields_ = [('length', wintypes.USHORT), ('maximum', wintypes.USHORT), ('text', wintypes.LPWSTR)]

kernel32 = ctypes.WinDLL('kernel32')
kernel32.CreateFileW.restype = wintypes.HANDLE
kernel32.CreateFileW.argtypes = [
    wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, ctypes.c_void_p,
    wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE]
query_directory = ctypes.WinDLL('ntdll').NtQueryDirectoryFile
query_directory.argtypes = [
    wintypes.HANDLE, wintypes.HANDLE, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p,
    ctypes.c_void_p, wintypes.ULONG, ctypes.c_int, wintypes.BOOLEAN, ctypes.c_void_p,
    wintypes.BOOLEAN]

def ask(folder, *queries):
    FILE_LIST_DIRECTORY, SYNCHRONIZE, SHARE_ALL, OPEN_EXISTING = 1, 0x100000, 7, 3
    BACKUP_SEMANTICS, FILE_NAMES_INFORMATION = 0x02000000, 12
    handle = kernel32.CreateFileW(
        folder, FILE_LIST_DIRECTORY | SYNCHRONIZE, SHARE_ALL, None, OPEN_EXISTING, BACKUP_SEMANTICS, None)
    buffer = ctypes.create_string_buffer(4096)
    status = (ctypes.c_void_p * 2)()
    for name, restart in queries:
        text = None if name is None else ctypes.byref(String(len(name) * 2, len(name) * 2, name))
        query_directory(
            handle, None, None, None, status, buffer, len(buffer), FILE_NAMES_INFORMATION, True, text, restart)
    kernel32.CloseHandle(wintypes.HANDLE(handle))

ask('next', ('a*', False), (None, False), ('b*', False), (None, False))
ask('again', ('a*', False), (None, False), ('b*', True), (None, False))
ask('whole', ('a*', False), (None, True))
ask('exact', ('a1', False), (None, False))
ask('all', ('*', False), (None, False))
",
    )
    .unwrap();
    let (_, parsed) = run_traced(work.path(), &format!("{python} script.py"));
    let mut all = observed_in(work.path(), &parsed.log, "no folder outside");
    all.retain(|seen| {
        let folders = ["next", "again", "whole", "exact", "all"];
        seen.path()
            .split('/')
            .next()
            .is_some_and(|first| folders.contains(&first))
    });
    let shown: Vec<String> = all.iter().map(ToString::to_string).collect();
    assert_eq!(
        shown,
        [
            // The folder itself was only opened, its one file was asked for.
            "read exact",
            "read exact/a1",
            "listed all",
            "listed whole",
            "searched again (a*)",
            "searched again (b*)",
            "searched next (a*)",
        ]
    );
}
