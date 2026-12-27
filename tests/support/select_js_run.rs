//! Shared helpers of the `select_js_run_*` tests.

#![allow(dead_code)]

use phase::select::{Deps, RunSpec, Stack, TestUnit};
use std::collections::BTreeSet;

pub fn make_unit(project_dir: &str, proj_rel: &str) -> TestUnit {
    let repo_rel = if project_dir.is_empty() {
        proj_rel.to_string()
    } else {
        format!("{project_dir}/{proj_rel}")
    };
    TestUnit {
        id: format!("js:{repo_rel}"),
        stack: Stack::Js,
        project_dir: project_dir.to_string(),
        run: RunSpec {
            kind: "file".to_string(),
            package: String::new(),
            target: proj_rel.to_string(),
            args: Vec::new(),
        },
        deps: Deps::Files(BTreeSet::from([repo_rel])),
    }
}

pub fn js_report(name: &str, status: &str) -> String {
    format!(
        r#"{{"testResults":[{{"name":"{name}","status":"{status}","startTime":1000,"endTime":1250,"assertionResults":[]}}]}}"#
    )
}
