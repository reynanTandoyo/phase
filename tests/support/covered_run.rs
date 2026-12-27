//! The part of `phase run test` that a run of `phase test-changed` sees, for the
//! `test_changed_covered_*` tests.

#![allow(dead_code)]

use phase::cmd::Report;
use phase::select::covered::{COVERED_CHECKS_PATH_VAR, TASK_CHECKS_PATH_VAR};
use serde_json::json;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

const VARS: [&str; 2] = [TASK_CHECKS_PATH_VAR, COVERED_CHECKS_PATH_VAR];

/// The environment in which `phase run test` starts its commands. The tests of
/// a program run one at a time, because they share it.
pub struct RunTest {
    previous: [Option<OsString>; 2],
    _lock: MutexGuard<'static, ()>,
}

impl RunTest {
    /// Outside of a `phase run test`, also when one runs this test.
    pub fn new() -> Self {
        static LOCK: Mutex<()> = Mutex::new(());
        let lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let previous = VARS.map(std::env::var_os);
        set_vars([None, None]);
        Self {
            previous,
            _lock: lock,
        }
    }

    /// Lists `checks` as pending in `phase_dir`, each with its command as its
    /// task ID, and returns the report file.
    pub fn lists(&self, phase_dir: &Path, checks: &[&str]) -> CheckReport {
        let run_dir = phase_dir.join("run");
        fs::create_dir_all(&run_dir).expect("create the run folder");
        let list = run_dir.join("task-checks.jsonl");
        let lines: Vec<String> = checks
            .iter()
            .map(|check| json!({ "task": check, "verify": check }).to_string())
            .collect();
        fs::write(&list, lines.join("\n")).expect("write the list");
        let report = run_dir.join("covered-checks.txt");
        fs::write(&report, "").expect("write the report");
        set_vars([Some(list.into()), Some(report.clone().into())]);
        CheckReport(report)
    }
}

impl Drop for RunTest {
    fn drop(&mut self) {
        set_vars(std::mem::take(&mut self.previous));
    }
}

fn set_vars(values: [Option<OsString>; 2]) {
    for (name, value) in VARS.into_iter().zip(values) {
        // SAFETY: every test of the program holds the lock of `RunTest` from its
        // first line to its end, so no other one reads the environment.
        unsafe {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

/// The file that takes the IDs of the covered tasks.
pub struct CheckReport(pub PathBuf);

impl CheckReport {
    pub fn lines(&self) -> Vec<String> {
        let text = fs::read_to_string(&self.0).expect("read the report");
        let lines = text.lines().filter(|line| !line.is_empty());
        lines.map(str::to_string).collect()
    }

    /// Asserts that the run of `report` passed and added exactly `covered`, and
    /// empties the file.
    #[track_caller]
    pub fn assert_added(&self, report: &Report, covered: &[&str]) {
        assert!(report.failed.is_none(), "{}", report.human);
        assert_eq!(self.lines(), covered);
        assert_eq!(report.data["covered_checks"], json!(covered));
        let line = format!("Task checks covered by this run: {}", covered.join(", "));
        assert!(report.human.contains(&line), "{}", report.human);
        fs::write(&self.0, "").expect("empty the report");
    }

    #[track_caller]
    pub fn assert_nothing(&self, report: &Report) {
        assert_eq!(self.lines(), [""; 0]);
        assert!(report.data.get("covered_checks").is_none());
        assert!(!report.human.contains("Task checks covered"));
    }
}
