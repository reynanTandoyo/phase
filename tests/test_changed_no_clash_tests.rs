//! Files that two tests may both write without a clash (`phase test-changed`).

#[path = "support/clash.rs"]
mod clash;
#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use clash::*;
use support1::*;
use support2::*;
use support3::*;

#[test]
fn files_that_disturb_no_test_are_no_clash() {
    // Repository paths: ignore, shared_files and the lock of a Python
    // environment, which is one only with a pyvenv.cfg beside it.
    let project = clash_project("ignore = [\"logs/\"]\nshared_files = [\"debug.log\"]");
    write(project.root(), ".venv/pyvenv.cfg", "home = x\n");
    let harmless = ["logs/run.txt", "web/debug.log", ".venv/.lock"];
    let (report, _) = run_both_writing(&project, &harmless, &[]);
    assert!(project.store().serial().is_empty(), "{}", report.human);
    assert!(report.data["warning"].is_null(), "{}", report.data);

    // What every Vitest process makes for itself.
    let vitest = [
        "web/node_modules/.vite",
        "web/node_modules/.vite/vitest",
        "web/node_modules/.vite/vitest/da39a3ee",
        "web/node_modules/.vitest-cache",
        "web/node_modules/.vitest-cache/1e23f49f",
    ];
    for folder in vitest {
        let (report, _) = run_both_writing(&project, &[folder], &[]);
        assert!(project.store().serial().is_empty(), "{}", report.human);
    }

    run_both_writing(&project, &["other/.lock"], &[]);
    assert_eq!(
        project.store().serial_cause(PY_A),
        Some(&wrote("other/.lock"))
    );

    // What Vite itself keeps beside them is no such folder.
    let project = clash_project("");
    let bundled = "web/node_modules/.vite/deps/a.js";
    run_both_writing(&project, &[bundled], &[]);
    assert_eq!(project.store().serial_cause(PY_A), Some(&wrote(bundled)));
}

#[cfg(windows)]
#[test]
fn absolute_files_that_disturb_no_test_are_no_clash() {
    let project = clash_project("shared_files = [\"Q:/Cache/**\"]");
    // Every `uv run` writes these in its own cache (GitHub #60).
    let local = std::env::var("LOCALAPPDATA").expect("LOCALAPPDATA");
    let uv = [r"uv\cache\.lock", r"uv\cache\sdists-v9\.git"];
    let uv = uv.map(|file| format!(r"{local}\{file}"));
    let harmless = [
        uv[0].as_str(),
        uv[1].as_str(),
        r"C:\ProgramData\NVIDIA Corporation\Drs\nvAppTimestamps",
        r"C:\Users\x\AppData\Local\ms-playwright\chromium-1200\chrome-win\debug.log",
        r"q:\cache\sub\state.bin",
    ];
    let (report, _) = run_both_writing(&project, &[], &harmless);
    assert!(project.store().serial().is_empty(), "{}", report.human);

    // The same names elsewhere do clash, and the warning shows the path in the
    // form that shared_files takes.
    let (report, _) = run_both_writing(&project, &[], &[r"Q:\other\debug.log"]);
    assert!(project.store().is_serial(PY_A));
    assert!(
        report
            .human
            .contains("they all write Q:/other/debug.log (if"),
        "{}",
        report.human
    );
}
