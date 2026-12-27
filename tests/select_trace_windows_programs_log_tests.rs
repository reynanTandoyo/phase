#![cfg(windows)]

#[path = "support/select_trace_windows.rs"]
mod support;

use phase::runner::RunOptions;
use phase::select::trace::Tracer;
use phase::select::trace_windows::{ParsedTrace, WindowsTracer};
use std::fs;
use support::*;
use tempfile::TempDir;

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
