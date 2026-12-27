//! One-at-a-time marks of Vitest files that come from separate calls do not keep
//! the files out of the shared call (GitHub #71).

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;
#[path = "support/vitest.rs"]
mod vitest;

use phase::cli::TestChangedArgs;
use phase::select::store::{CLASH_RULE, PassStore, SerialCause};
use serde_json::{Value, json};
use support1::*;
use support2::*;
use support3::*;
use vitest::*;

const NAMES: [&str; 4] = ["a", "b", "c", "d"];
const OUT: &str = "state/out.json";

/// `state` in which the test files `names` write [`OUT`] themselves.
fn writing(project: &ListProject, names: &[&str]) -> FakeState {
    let written = names.iter().map(|name| (js_test(name), strings(&[OUT])));
    FakeState {
        written: written.collect(),
        ..state(project, &NAMES)
    }
}

/// A tracer in whose shared call only the processes of Vitest itself use [`OUT`].
fn only_vitest_uses_it(project: &ListProject) -> VitestTracer {
    VitestTracer::new(FakeState {
        shared_reads: strings(&["vitest.config.js", OUT]),
        ..state(project, &NAMES)
    })
}

fn project() -> ListProject {
    let project = vitest_project(&NAMES, SHARED);
    project.write(OUT, "{}\n");
    project
}

fn cause(project: &ListProject, name: &str) -> Option<SerialCause> {
    let store = PassStore::load(&project.repo.phase_dir()).expect("load store");
    store.serial_cause(&js_ids(&[name])[0]).cloned()
}

fn mark(project: &ListProject, name: &str, cause: SerialCause) {
    let mut store = PassStore::load(&project.repo.phase_dir()).expect("load store");
    store.mark_serial_because(&js_ids(&[name])[0], cause);
    store.save().expect("save store");
}

/// The mark of a file that wrote [`OUT`] in a shared call.
fn wrote_in_shared_call() -> SerialCause {
    let cause = json!({ "clash": {
        "path": OUT, "kind": "wrote", "rule": CLASH_RULE, "own_call": false,
    }});
    serde_json::from_value(cause).expect("a cause")
}

/// `one_at_a_time` of each file in a preview of all of them.
fn previewed(project: &ListProject, tracer: &VitestTracer) -> Vec<Value> {
    let args = TestChangedArgs {
        all: true,
        ..dry_run()
    };
    let report = run(project, &args, tracer);
    let has_text = report.human.contains("one at a time");
    let units = report.data["selected"].as_array().expect("units").iter();
    let causes: Vec<Value> = units.map(|unit| unit["one_at_a_time"].clone()).collect();
    let has_cause = causes.iter().any(|cause| !cause.is_null());
    assert_eq!(has_text, has_cause, "{}", report.human);
    causes
}

#[test]
fn a_file_marked_in_a_call_of_its_own_joins_the_shared_call_again() {
    let project = project();
    let mut threads = VitestTracer::new(writing(&project, &["a", "b"]));
    threads.threads = js_tests(&NAMES);
    passes(&project, &args(), &threads);
    assert_eq!(threads.calls(1), ["a b c d", "a", "b", "c", "d"]);
    assert_eq!(serial(&project), js_ids(&["a", "b"]));
    assert_eq!(cause(&project, "a"), Some(wrote(OUT)));

    // The pool is forks now.
    let forks = only_vitest_uses_it(&project);
    assert_eq!(previewed(&project, &forks), vec![Value::Null; 4]);
    for _ in 0..2 {
        passes(&project, &all_args(), &forks);
        assert_eq!(serial(&project), NONE);
    }
    assert_eq!(forks.calls(2), ["a b c d", "a b c d"]);
}

#[test]
fn a_file_with_an_old_mark_joins_the_shared_call_again() {
    for rule in ["", r#","rule":1"#] {
        let project = project();
        let old = format!(r#"{{"clash":{{"path":"{OUT}","kind":"read"{rule}}}}}"#);
        mark(&project, "a", serde_json::from_str(&old).expect("a cause"));
        let tracer = only_vitest_uses_it(&project);
        passes(&project, &all_args(), &tracer);
        assert_eq!(tracer.calls(1), ["a b c d"], "{rule}");
        assert_eq!(serial(&project), NONE, "{rule}");
    }
}

#[test]
fn a_marked_file_that_the_call_says_nothing_about_runs_one_at_a_time() {
    let project = project();
    for name in ["a", "b"] {
        mark(&project, name, wrote(OUT));
    }
    let mut tracer = VitestTracer::new(writing(&project, &["a", "b"]));
    tracer.threads = js_tests(&NAMES);
    passes(&project, &all_args(), &tracer);
    // The unmarked files run first, and nothing runs beside a marked one.
    let calls = tracer.calls(5);
    assert_eq!(calls[0], "a b c d");
    assert_eq!(calls[3..], ["a", "b"]);
    let runs = tracer.fake.calls();
    assert!(runs[3..].iter().all(|call| !call.concurrent), "{runs:?}");
    assert_eq!(cause(&project, "a"), Some(wrote(OUT)));
    assert_eq!(cause(&project, "b"), Some(wrote(OUT)));
}

#[test]
fn files_that_write_one_path_in_the_shared_call_stay_marked() {
    let project = project();
    // `a` was marked before, `b` was not.
    mark(&project, "a", wrote(OUT));
    let tracer = VitestTracer::new(writing(&project, &["a", "b"]));
    for _ in 0..2 {
        passes(&project, &all_args(), &tracer);
        for name in ["a", "b"] {
            assert_eq!(cause(&project, name), Some(wrote_in_shared_call()));
        }
    }
    assert_eq!(tracer.calls(4), ["a b c d", "c d", "a", "b"]);
    let shown = json!({ "path": OUT, "kind": "wrote" });
    let expected = [shown.clone(), shown, Value::Null, Value::Null];
    assert_eq!(previewed(&project, &tracer), expected);
}

#[test]
fn a_mark_stays_when_the_file_itself_uses_the_path_or_fails_in_the_shared_call() {
    let project = project();
    for name in ["a", "b"] {
        mark(&project, name, wrote(OUT));
    }
    let tracer = VitestTracer::new(FakeState {
        fail_when_shared: js_tests(&["b"]),
        ..writing(&project, &["a"])
    });
    passes(&project, &all_args(), &tracer);
    assert_eq!(tracer.calls(2), ["a b c d", "b"]);
    for name in ["a", "b"] {
        assert_eq!(cause(&project, name), Some(wrote_in_shared_call()));
    }
}

/// The warning for two files that marks keep out of the shared call (T-429).
const KEPT_OUT: &str =
    "warning: 2 Vitest files run one at a time and not in the shared call: they use state/out.json";

#[test]
fn two_files_that_marks_keep_out_of_the_shared_call_are_named_in_a_warning() {
    let project = project();
    for name in ["a", "b"] {
        mark(&project, name, wrote_in_shared_call());
    }
    let tracer = VitestTracer::new(writing(&project, &["a", "b"]));
    let report = passes(&project, &all_args(), &tracer);
    assert!(report.human.contains(KEPT_OUT), "{}", report.human);
    let warnings = report.data["warnings"].as_array().expect("warnings");
    assert!(warnings.contains(&json!(KEPT_OUT)), "{warnings:?}");
}

#[test]
fn the_warning_also_comes_when_marks_leave_no_shared_call() {
    let project = project();
    for name in NAMES {
        mark(&project, name, wrote_in_shared_call());
    }
    let tracer = VitestTracer::new(writing(&project, &NAMES));
    let report = passes(&project, &all_args(), &tracer);
    let line = KEPT_OUT.replace("2 Vitest", "4 Vitest");
    assert!(report.human.contains(&line), "{}", report.human);
}

#[test]
fn a_run_without_marks_says_nothing_about_files_kept_out_of_the_shared_call() {
    let project = project();
    let tracer = VitestTracer::new(writing(&project, &["a", "b"]));
    let report = passes(&project, &all_args(), &tracer);
    assert!(
        !report
            .human
            .contains("one at a time and not in the shared call"),
        "{}",
        report.human
    );
}
