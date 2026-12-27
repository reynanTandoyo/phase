//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::select::dart_run::MAX_COMMAND_CHARS;
use phase::select::store::PassStore;

use serde_json::json;
use std::fs;
use std::time::Duration;
use support1::*;
use support2::*;
use support3::*;

#[test]
fn a_long_list_of_flutter_files_runs_in_several_calls_that_never_overlap() {
    let names: Vec<String> = (0..120)
        .map(|n| format!("some_feature_page_with_a_rather_long_name_and_number_{n:03}"))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let project = FlutterProject::new(&names, "jobs = 4");
    let tracer = FakeTracer::new(FakeState {
        delay: Duration::from_millis(100),
        ..project.state(&names)
    });

    let report = project.run(&args(), &tracer, &FakeUntraced::new(&[]));
    assert!(report.failed.is_none(), "{}", report.human);
    let calls = tracer.calls();
    assert!(calls.len() > 1, "{calls:?}");
    assert!(
        calls
            .iter()
            .all(|call| call.command.len() <= MAX_COMMAND_CHARS)
    );
    assert_eq!(tracer.peak(), 1, "two calls of one package overlapped");
    let mut files: Vec<String> = calls
        .iter()
        .flat_map(|call| FakeTracer::test_files(&call.command))
        .collect();
    files.sort();
    let expected: Vec<String> = names.iter().map(|name| test_file(name)).collect();
    assert_eq!(files, expected);
}

#[test]
fn dart_packages_and_dart_batch_off_keep_one_call_per_file() {
    let names = ["a", "b", "c"];
    let dart = "dev_dependencies:\n  test: ^1.25.0\n";
    for (select, pubspec, tool) in [
        ("jobs = 4", dart, "dart test "),
        (
            "jobs = 4\ndart_batch = false",
            FLUTTER_PUBSPEC,
            "flutter test ",
        ),
    ] {
        let project = FlutterProject::with_pubspec(&names, select, pubspec);
        let tracer = FakeTracer::new(project.state(&names));
        let report = project.run(&args(), &tracer, &FakeUntraced::new(&[]));
        assert!(report.failed.is_none(), "{}", report.human);
        assert_eq!(calls_of(&tracer), names, "{select}");
        assert_eq!(tracer.peak(), 1, "{select}");
        for call in tracer.calls() {
            assert!(call.command.starts_with(tool), "{}", call.command);
        }
        if pubspec == FLUTTER_PUBSPEC {
            // Every call writes the build cache of the package. Marked serial
            // for it, the files could not share a call later.
            assert_eq!(project.serial(), Vec::<String>::new());
        }
    }
}

#[test]
fn serial_marks_of_phase_1_8_do_not_keep_flutter_files_out_of_a_shared_call() {
    let names = ["a", "b", "c"];
    let project = FlutterProject::new(&names, "jobs = 4");
    let tracer = FakeTracer::new(project.state(&names));
    let untraced = FakeUntraced::new(&[]);
    project.run(&args(), &tracer, &untraced);

    let path = PassStore::path_in(&project.repo.phase_dir());
    let text = fs::read_to_string(&path).expect("the pass store");
    let mut store: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    store["serial"] = json!(dart_ids(&names));
    fs::write(&path, store.to_string()).expect("write the pass store");

    let report = project.run(&all_args(), &tracer, &untraced);
    assert!(report.failed.is_none(), "{}", report.human);
    assert_eq!(calls_of(&tracer), ["a b c", "a b c"]);
}
