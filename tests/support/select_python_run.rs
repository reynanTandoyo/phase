//! Shared helpers of the `select_python_run_*` tests.

#![allow(dead_code)]

use phase::runner::RunOutcome;
use phase::select::{Deps, Project, RunSpec, Stack, TestUnit};
use std::collections::BTreeSet;
use std::process::{Command, Stdio};

pub fn make_unit(project_dir: &str, repo_rel: &str) -> TestUnit {
    TestUnit {
        id: format!("python:{repo_rel}"),
        stack: Stack::Python,
        project_dir: project_dir.to_string(),
        run: RunSpec {
            kind: "file".to_string(),
            package: String::new(),
            target: repo_rel.to_string(),
            args: Vec::new(),
        },
        deps: Deps::Files(BTreeSet::from([repo_rel.to_string()])),
    }
}

pub fn make_project(project_dir: &str, units: Vec<TestUnit>) -> Project {
    Project {
        dir: project_dir.to_string(),
        stack: Stack::Python,
        units,
        global_files: BTreeSet::new(),
        toolchain: "Python 3.12.0".to_string(),
        left_out_targets: Vec::new(),
        workspace_features: Default::default(),
        workspace_features_unknown: None,
    }
}

pub fn find_python_with_pytest() -> Option<&'static str> {
    for candidate in ["python", "python3"] {
        let ok = Command::new(candidate)
            .args(["-m", "pytest", "--version"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if ok {
            return Some(candidate);
        }
    }
    None
}

pub fn outcome(exit_code: i32) -> RunOutcome {
    RunOutcome {
        exit_code,
        stdout: String::new(),
        stderr: String::new(),
        duration_ms: 1500,
        cpu_ms: None,
        peak_memory_bytes: None,
        timed_out: false,
    }
}
