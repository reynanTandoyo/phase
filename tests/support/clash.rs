//! Two Python tests that write the same files, for the `test_changed_*clash*` tests.

use super::support1::*;
use super::support2::*;
use super::support3::*;
use phase::cmd::Report;

/// A project with `test_a.py`, `test_b.py` and `[test_select]` with two jobs
/// and the lines `select`.
pub fn clash_project(select: &str) -> PyProject {
    PyProject::new(
        &[],
        Some(&format!(
            "live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\n{select}\n"
        )),
    )
}

/// Runs every unit; both test files write the repository paths `written` and
/// the absolute paths `raw`.
pub fn run_both_writing(
    project: &PyProject,
    written: &[&str],
    raw: &[&str],
) -> (Report, FakeTracer) {
    let both = |paths: &[&str]| {
        ["a", "b"]
            .map(|name| (format!("tests/test_{name}.py"), strings(paths)))
            .into()
    };
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        written: both(written),
        raw_written: both(raw),
        ..FakeState::default()
    });
    let report = project
        .run_with(
            &all_args(),
            &tracer.factory(),
            &FakeUntraced::new(&[]).runner(),
        )
        .expect("run");
    assert!(report.failed.is_none(), "{}", report.human);
    (report, tracer)
}
