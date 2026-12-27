#![cfg(windows)]

#[path = "support/select_trace_windows.rs"]
mod support;

use phase::runner::RunOptions;
use phase::select::trace::{SplitTrace, TraceLog, Tracer};
use phase::select::trace_windows::{ParsedTrace, WindowsTracer, parse_log_dir};
use std::collections::BTreeSet;
use std::fs;
use support::*;
use tempfile::TempDir;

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

/// Opens `\\.\PhysicalDrive0` in a traced Python with `access`. Returns what
/// the script printed (`opened` or `refused`) and the trace.
fn traced_open_of_the_first_disk(python: &str, access: &str) -> (String, TraceLog) {
    traced_python(
        python,
        &format!(
            "import ctypes\n\
             create = ctypes.WinDLL('kernel32').CreateFileW\n\
             create.restype = ctypes.c_void_p\n\
             create.argtypes = [ctypes.c_wchar_p, ctypes.c_uint32, ctypes.c_uint32,\n    \
             ctypes.c_void_p, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_void_p]\n\
             handle = create(r'\\\\.\\PhysicalDrive0', {access}, 3, None, 3, 0, None)\n\
             print('refused' if handle == ctypes.c_void_p(-1).value else 'opened')\n"
        ),
    )
}

/// Opens the first volume interface path `\\?\STORAGE#Volume#...` in a traced
/// Python without access to its data. Prints `none` when there is no such path.
const OPEN_VOLUME_INTERFACE: &str = r"
import ctypes, uuid
cfg = ctypes.WinDLL('cfgmgr32')
guid = (ctypes.c_ubyte * 16)(*uuid.UUID('53f5630d-b6bf-11d0-94f2-00a0c91efb8b').bytes_le)
length = ctypes.c_uint32()
assert cfg.CM_Get_Device_Interface_List_SizeW(ctypes.byref(length), guid, None, 0) == 0
names = ctypes.create_unicode_buffer(length.value)
assert cfg.CM_Get_Device_Interface_ListW(guid, None, names, length, 0) == 0
paths = [p for p in names[:].split('\0') if p[4:].upper().startswith('STORAGE#VOLUME#')]
if not paths:
    print('none')
else:
    create = ctypes.WinDLL('kernel32').CreateFileW
    create.restype = ctypes.c_void_p
    create.argtypes = [ctypes.c_wchar_p, ctypes.c_uint32, ctypes.c_uint32,
        ctypes.c_void_p, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_void_p]
    handle = create(paths[0], 0, 3, None, 3, 0, None)
    print('refused' if handle == ctypes.c_void_p(-1).value else 'opened')
";

/// Runs `script` in a traced Python. Returns what it printed and the trace.
fn traced_python(python: &str, script: &str) -> (String, TraceLog) {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();
    fs::write(work.path().join("device.py"), script).unwrap();

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");

    let (outcome, trace_log) = tracer
        .run(
            &format!("{python} device.py"),
            &RunOptions::new().cwd(work.path()),
            log_dir.path(),
        )
        .expect("traced python run should succeed");

    assert!(outcome.success(), "stderr={}", outcome.stderr);
    (outcome.stdout.trim().to_string(), trace_log)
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

#[test]
fn traced_open_of_a_volume_interface_without_data_access_is_traceable() {
    let Some(python) = find_working_python() else {
        return;
    };
    let (printed, trace_log) = traced_python(python, OPEN_VOLUME_INTERFACE);
    if printed == "none" {
        eprintln!("skipped: there is no volume interface path");
        return;
    }
    assert_eq!(printed, "opened");
    assert_eq!(trace_log.untraceable, None);
}
