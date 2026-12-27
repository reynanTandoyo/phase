//! Shared helpers of the `select_trace_windows_*` tests.

#![allow(dead_code)]

use phase::runner::RunOptions;
use phase::select::trace::{TraceLog, Tracer};
use phase::select::trace_windows::{
    ParsedTrace, ProcessLine, TracedProcess, WindowsTracer, parse_log_dir,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

/// The process IDs that `C` or `J` lines name.
pub fn line_pids(lines: &[ProcessLine]) -> BTreeSet<u32> {
    lines.iter().map(|line| line.id.pid).collect()
}

/// The image path in the `C` or `J` line of the process `pid`.
pub fn image_of(lines: &[ProcessLine], pid: u32) -> Option<&str> {
    let line = lines.iter().find(|line| line.id.pid == pid)?;
    line.image.as_deref()
}

/// The IDs of the traced processes that wrote an end marker, or that did not.
pub fn ended_pids(parsed: &ParsedTrace, ended: bool) -> BTreeSet<u32> {
    let processes = parsed.processes.iter();
    processes
        .filter(|process| process.ended == ended)
        .map(|process| process.id.pid)
        .collect()
}

pub fn contains_path_ending_with(paths: &BTreeSet<String>, suffix: &str) -> bool {
    let expected = suffix.to_ascii_lowercase();
    let backslash_suffix = format!("\\{expected}");
    let slash_suffix = format!("/{expected}");
    paths.iter().any(|path| {
        let lower = path.to_ascii_lowercase();
        lower.ends_with(&backslash_suffix) || lower.ends_with(&slash_suffix)
    })
}

/// True when `program` runs with `args` and prints `ok`.
pub fn prints_ok(program: &str, args: &[&str]) -> bool {
    let out = Command::new(program).args(args).output();
    out.is_ok_and(|out| out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "ok")
}

pub fn find_working_python() -> Option<&'static str> {
    ["python", "python3"]
        .into_iter()
        .find(|python| prints_ok(python, &["-c", "print('ok')"]))
}

pub fn system_conhost() -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    format!("{}\\System32\\conhost.exe", root.trim_end_matches('\\'))
}

pub fn write_traced_cmd_and_one_job_line(log_dir: &Path, job_line: &str) {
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

// ---- one flutter test call, split by test file (DEC-078) ----------------

pub const TESTER: &str = r"C:\flutter\bin\cache\artifacts\engine\windows-x64\flutter_tester.exe";

pub fn write_logs(logs: &[(&str, &str)]) -> TempDir {
    let log_dir = TempDir::new().unwrap();
    for (name, content) in logs {
        fs::write(log_dir.path().join(name), content).unwrap();
    }
    log_dir
}

/// A recorded `flutter test` call: cmd 100 starts dart 110, which starts the
/// compiler 120 and the testers 200, 300 and 400. Tester 200 has a child and a
/// grandchild, tester 300 has a child.
pub fn three_testers() -> Vec<(&'static str, String)> {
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
pub fn parse_three_testers(change: impl Fn(&mut Vec<(&'static str, String)>)) -> ParsedTrace {
    let mut logs = three_testers();
    change(&mut logs);
    let logs: Vec<(&str, &str)> = logs
        .iter()
        .map(|(name, content)| (*name, content.as_str()))
        .collect();
    parse_log_dir(write_logs(&logs).path()).unwrap()
}

pub fn append(logs: &mut [(&'static str, String)], name: &str, lines: &str) {
    let (_, content) = logs.iter_mut().find(|(log, _)| *log == name).unwrap();
    content.push_str(lines);
}

pub fn paths(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|path| (*path).to_string()).collect()
}

/// Checks that nothing was split and that nothing was lost.
pub fn assert_not_split(parsed: &ParsedTrace, reason: &str) {
    let split = parsed.split();
    assert_eq!(split.unusable.as_deref(), Some(reason));
    assert!(split.files.is_empty(), "{:?}", split.files);
    assert_eq!(split.shared, parsed.log);
}

/// The files of `C:\repo` that a log has as opened.
pub fn opened_in_repo(log: &TraceLog) -> BTreeSet<String> {
    let opened = log.opened.iter();
    opened
        .filter_map(|path| path.strip_prefix(r"C:\repo\"))
        .map(str::to_string)
        .collect()
}

/// The log of a tester that dart 110 started: it runs `<name>_test.dart` and
/// reads `C:\repo\<name>.json`.
pub fn tester(id: &str, name: &str, rest: &str) -> String {
    let (pid, _) = id.split_once('@').unwrap();
    format!(
        "P {id} 110@2 {TESTER}\nT {pid} file:///C:/repo/test/{name}_test.dart\n\
         O C:\\repo\\{name}.json\n{rest}E {pid}\n"
    )
}

/// The log of a program that `parent` started and that reads `C:\repo\<file>`.
pub fn tool(id: &str, parent: &str, file: &str) -> String {
    format!("P {id} {parent} C:\\tools\\tool.exe\nO C:\\repo\\{file}\n")
}

/// Parses a `flutter test` call with creation times, in which Windows gave some
/// process IDs away again: cmd 100 starts dart 110, which starts what `logs`
/// holds.
pub fn parse_reused(logs: &[(&str, String)]) -> ParsedTrace {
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
pub fn assert_split(parsed: &ParsedTrace, files: &[(&str, &[&str])], shared: &[&str]) {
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

/// Copies cmd.exe to `<work>\flutter_tester.exe`: a program with the name of
/// the tester that reads files and starts processes when told to.
pub fn install_fake_tester(work: &Path) {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    let cmd = Path::new(&root).join("System32").join("cmd.exe");
    fs::copy(cmd, work.join("flutter_tester.exe")).unwrap();
}

/// Writes `<work>\<folder>\listener.dart` as flutter test does and returns the
/// last argument of the tester, with the `/` flutter test puts in it.
pub fn write_listener(work: &Path, folder: &str, imports: &str) -> String {
    let dir = work.join(folder);
    fs::create_dir(&dir).unwrap();
    let text = format!(
        "// @dart=3.14\nimport 'dart:async';\nimport 'dart:convert';  // flutter_ignore\n\n{imports}\nvoid main() {{}}\n"
    );
    fs::write(dir.join("listener.dart"), text).unwrap();
    format!("\"{}/listener.dart.dill\"", dir.display())
}

pub fn raw_logs(log_dir: &Path) -> String {
    let mut all = String::new();
    for entry in fs::read_dir(log_dir).unwrap() {
        all.push_str(&String::from_utf8(fs::read(entry.unwrap().path()).unwrap()).unwrap());
    }
    all
}

// ---- one vitest call, split by worker process (DEC-084) ------------------

pub const NODE: &str = r"C:\node\node.exe";

/// The log of a worker that `parent` started: it gets `numbers` one after the
/// other and reads `C:\repo\<file>`. Vitest kills it, so there is no end marker.
pub fn worker(id: &str, parent: &str, numbers: &[&str], file: &str) -> String {
    let (pid, _) = id.split_once('@').unwrap();
    let mut log = format!("P {id} {parent} {NODE}\nO C:\\node\\preload.js\n");
    for number in numbers {
        log.push_str(&format!("V {pid} {number}\n"));
    }
    log + &format!("O C:\\repo\\{file}\n")
}

/// A test file of a Vitest call with the numbers of its workers.
pub type FileWorkers<'a> = (&'a str, &'a [&'a str]);

pub fn workers_of(files: &[FileWorkers]) -> BTreeMap<String, BTreeSet<String>> {
    files
        .iter()
        .map(|(file, numbers)| ((*file).to_string(), paths(numbers)))
        .collect()
}

/// Runs `command` traced in `work`; it must succeed. Returns its standard
/// output and the parsed logs.
pub fn run_traced(work: &Path, command: &str) -> (String, ParsedTrace) {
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

pub fn is_program(process: &TracedProcess, name: &str) -> bool {
    Path::new(&process.exe)
        .file_name()
        .is_some_and(|file| file.eq_ignore_ascii_case(name))
}
