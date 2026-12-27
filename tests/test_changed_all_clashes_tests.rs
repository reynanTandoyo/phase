//! A one-at-a-time mark and its warning name every clashing file (GitHub #70).

#[path = "support/clash.rs"]
mod clash;
#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use clash::*;
use phase::cli::TestChangedArgs;
use phase::select::store::SerialCause;
use serde_json::json;
use std::collections::BTreeMap;
use std::time::Duration;
use support1::*;
use support2::*;
use support3::*;

const FILES: [&str; 3] = ["shared/a.txt", "shared/b.txt", "shared/c.txt"];

/// What a preview says about why `test_a.py` runs one at a time.
fn previewed(project: &PyProject) -> serde_json::Value {
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        ..FakeState::default()
    });
    let args = TestChangedArgs {
        all: true,
        ..dry_run()
    };
    let report = project.run(&args, &tracer.factory()).expect("dry run");
    report.data["selected"][0]["one_at_a_time"].clone()
}

fn share(project: &PyProject, files: &str) {
    write(
        project.root(),
        "phase.toml",
        &format!(
            "live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\nshared_files = [{files}]\n"
        ),
    );
}

#[test]
fn every_clashing_file_is_named_and_all_must_be_shared() {
    let project = clash_project("");
    let (report, _) = run_both_writing(&project, &FILES, &[]);
    let line = "warning: 2 units run one at a time from now on: they all write shared/a.txt \
                (they also share: shared/b.txt, shared/c.txt) (if that disturbs no test, add \
                the files to [test_select] shared_files)";
    assert_eq!(report.human.matches(line).count(), 1, "{}", report.human);
    assert_eq!(
        report.human.matches("one at a time from now on").count(),
        1,
        "{}",
        report.human
    );
    let expected: Vec<_> = FILES
        .iter()
        .map(|path| json!({ "path": path, "units": 2 }))
        .collect();
    assert_eq!(report.data["clashes"], json!(expected));

    share(&project, "\"shared/a.txt\"");
    assert_eq!(
        previewed(&project),
        json!({ "path": "shared/b.txt", "kind": "wrote" })
    );

    share(&project, "\"shared/\"");
    assert!(previewed(&project).is_null());
    let written = ["a", "b"]
        .map(|name| (format!("tests/test_{name}.py"), strings(&FILES)))
        .into_iter()
        .collect::<BTreeMap<_, _>>();
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        written,
        delay: Duration::from_millis(200),
        meet_first: 2,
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
    assert_eq!(tracer.peak(), 2);
    assert_eq!(report.data["clashes"], json!([]));
    assert!(project.store().serial().is_empty(), "{}", report.human);
}

#[test]
fn an_old_mark_without_other_paths_still_works() {
    let project = clash_project("");
    run_both_writing(&project, &[], &[]);
    let old = r#"{"clash":{"path":"shared/a.txt","kind":"wrote","rule":1}}"#;
    let cause: SerialCause = serde_json::from_str(old).expect("a cause");
    let SerialCause::Clash {
        rule,
        own_call,
        more,
        ..
    } = &cause
    else {
        panic!("{cause:?}");
    };
    assert_eq!((*rule, *own_call, more.len()), (1, false, 0));
    let mut store = project.store();
    store.mark_serial_because(PY_A, cause);
    store.save().expect("save");
    assert_eq!(
        previewed(&project),
        json!({ "path": "shared/a.txt", "kind": "wrote" })
    );
}
