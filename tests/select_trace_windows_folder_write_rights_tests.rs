#![cfg(windows)]
//! Write rights on a folder that was already there write nothing (GitHub #68).

#[path = "support/select_trace_windows.rs"]
mod support;

use phase::runner::RunOptions;
use phase::select::trace::{TraceLog, Tracer};
use phase::select::trace_windows::WindowsTracer;
use std::fs;
use support::*;
use tempfile::TempDir;

/// Opens the folders `plain` and `deletable` with write rights, the second one
/// also with `DELETE`, makes the folder `new` and creates a file in `plain`.
const SCRIPT: &str = r"
import ctypes, os
create = ctypes.WinDLL('kernel32').CreateFileW
create.restype = ctypes.c_void_p
create.argtypes = [ctypes.c_wchar_p, ctypes.c_uint32, ctypes.c_uint32,
    ctypes.c_void_p, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_void_p]
close = ctypes.WinDLL('kernel32').CloseHandle
close.argtypes = [ctypes.c_void_p]
rights = 0x00120089 | 0x00120116
for name, access in (('plain', rights), ('deletable', rights | 0x00010000)):
    # OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS
    handle = create(os.path.abspath(name), access, 7, None, 3, 0x02000000, None)
    assert handle != ctypes.c_void_p(-1).value, name
    close(handle)
os.mkdir('new')
with open(os.path.join('plain', 'file.txt'), 'w') as file:
    file.write('x')
";

fn run_script(python: &str) -> TraceLog {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();
    for folder in ["plain", "deletable"] {
        fs::create_dir(work.path().join(folder)).unwrap();
    }
    fs::write(work.path().join("folders.py"), SCRIPT).unwrap();

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");
    let (outcome, trace_log) = tracer
        .run(
            &format!("{python} folders.py"),
            &RunOptions::new().cwd(work.path()),
            log_dir.path(),
        )
        .expect("traced python run should succeed");
    assert!(outcome.success(), "stderr={}", outcome.stderr);
    trace_log
}

#[test]
fn traced_write_rights_on_an_existing_folder_are_no_write() {
    let Some(python) = find_working_python() else {
        return;
    };
    let log = run_script(python);

    assert!(contains_path_ending_with(&log.opened, "plain"));
    assert!(!contains_path_ending_with(&log.written, "plain"));
    assert!(contains_path_ending_with(&log.written, "deletable"));
    assert!(contains_path_ending_with(&log.written, "new"));
    assert!(contains_path_ending_with(&log.written, "plain\\file.txt"));
}
