//! Shared helpers of the `select_dart_run_*` tests.

#![allow(dead_code)]

use phase::select::{Deps, Project, RunSpec, Stack, TestUnit};
use std::collections::BTreeSet;

pub fn make_unit(project_dir: &str, proj_rel: &str) -> TestUnit {
    let repo_rel = if project_dir.is_empty() {
        proj_rel.to_string()
    } else {
        format!("{project_dir}/{proj_rel}")
    };
    TestUnit {
        id: format!("dart:{repo_rel}"),
        stack: Stack::Dart,
        project_dir: project_dir.to_string(),
        run: RunSpec {
            kind: "file".to_string(),
            package: "demo".to_string(),
            target: proj_rel.to_string(),
            args: Vec::new(),
        },
        deps: Deps::Files(BTreeSet::from([repo_rel])),
    }
}

pub fn make_project(project_dir: &str, units: Vec<TestUnit>) -> Project {
    Project {
        dir: project_dir.to_string(),
        stack: Stack::Dart,
        units,
        global_files: BTreeSet::new(),
        toolchain: "Dart SDK version: 3.5.0".to_string(),
        left_out_targets: Vec::new(),
        workspace_features: Default::default(),
        workspace_features_unknown: None,
    }
}

/// A `dart test --reporter json` stream: `a_test` passes (one test skipped),
/// `b_test` has a failing test, `c_test` fails to load.
pub const MIXED_STREAM: &str = r#"Resolving dependencies...
{"protocolVersion":"0.1.1","runnerVersion":"1.25.8","pid":4242,"type":"start","time":0}
{"suite":{"id":0,"platform":"vm","path":"test/a_test.dart"},"type":"suite","time":1}
{"test":{"id":1,"name":"loading test/a_test.dart","suiteID":0,"groupIDs":[],"metadata":{"skip":false,"skipReason":null},"line":null,"column":null,"url":null},"type":"testStart","time":2}
{"count":2,"time":3,"type":"allSuites"}
{"testID":1,"result":"success","skipped":false,"hidden":true,"type":"testDone","time":500}
{"group":{"id":2,"suiteID":0,"parentID":null,"name":"","metadata":{"skip":false,"skipReason":null},"testCount":2,"line":null,"column":null,"url":null},"type":"group","time":501}
{"test":{"id":3,"name":"adds","suiteID":0,"groupIDs":[2],"metadata":{"skip":false,"skipReason":null},"line":3,"column":3,"url":"file:///work/demo/test/a_test.dart"},"type":"testStart","time":502}
{"testID":3,"messageType":"print","message":"hello","type":"print","time":503}
{"testID":3,"result":"success","skipped":false,"hidden":false,"type":"testDone","time":600}
{"test":{"id":4,"name":"later","suiteID":0,"groupIDs":[2],"metadata":{"skip":true,"skipReason":"todo"},"line":8,"column":3,"url":null},"type":"testStart","time":601}
{"testID":4,"result":"success","skipped":true,"hidden":false,"type":"testDone","time":602}
{"suite":{"id":5,"platform":"vm","path":"test/b_test.dart"},"type":"suite","time":700}
{"test":{"id":6,"name":"loading test/b_test.dart","suiteID":5,"groupIDs":[],"metadata":{"skip":false,"skipReason":null},"line":null,"column":null,"url":null},"type":"testStart","time":701}
{"testID":6,"result":"success","skipped":false,"hidden":true,"type":"testDone","time":800}
{"test":{"id":7,"name":"breaks","suiteID":5,"groupIDs":[],"metadata":{"skip":false,"skipReason":null},"line":4,"column":3,"url":null},"type":"testStart","time":801}
{"testID":7,"error":"Expected: <2>\n  Actual: <3>\n","stackTrace":"...","isFailure":true,"type":"error","time":900}
{"testID":7,"result":"failure","skipped":false,"hidden":false,"type":"testDone","time":901}
{"suite":{"id":8,"platform":"vm","path":"test/c_test.dart"},"type":"suite","time":950}
{"test":{"id":9,"name":"loading test/c_test.dart","suiteID":8,"groupIDs":[],"metadata":{"skip":false,"skipReason":null},"line":null,"column":null,"url":null},"type":"testStart","time":951}
{"testID":9,"error":"Failed to load \"test/c_test.dart\": Compilation failed","stackTrace":"","isFailure":false,"type":"error","time":1000}
{"testID":9,"result":"error","skipped":false,"hidden":true,"type":"testDone","time":1001}
{"success":false,"type":"done","time":1100}
"#;
