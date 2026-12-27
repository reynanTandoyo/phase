#[path = "support/select_dart_run.rs"]
mod support;

use phase::runner::{Echo, RunOutcome};
use phase::select::dart_run::{DartRunner, MAX_COMMAND_CHARS, build_dart_command};
use phase::select::{StackRunner, TestUnit, UnitCommand};
use std::fs;
use std::path::Path;
use support::*;
use tempfile::TempDir;

// ------------------------------------------ several files in one call (DEC-078)

const FLUTTER_PUBSPEC: &str = "name: demo\ndev_dependencies:\n  flutter_test:\n    sdk: flutter\n";

const DART_PUBSPEC: &str = "name: demo\ndev_dependencies:\n  test: ^1.25.0\n";

/// The shared commands of `units` in a package `app` with this pubspec: the
/// command line and the test files of each.
fn shared(share_calls: bool, pubspec: &str, units: &[TestUnit]) -> Vec<(String, Vec<String>)> {
    let tmp = TempDir::new().unwrap();
    let app = tmp.path().join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("pubspec.yaml"), pubspec).unwrap();
    let project = make_project("app", units.to_vec());
    let units: Vec<&TestUnit> = units.iter().collect();
    DartRunner::new(share_calls)
        .shared_commands(tmp.path(), &project, &units)
        .expect("shared commands")
        .into_iter()
        .map(|shared| {
            assert_eq!(shared.command.cwd, app);
            assert_eq!(shared.command.report, None);
            let files = shared
                .units
                .iter()
                .map(|unit| unit.run.target.clone())
                .collect();
            (shared.command.command, files)
        })
        .collect()
}

/// The results of `files` after one call wrote `stdout` and ended with
/// `exit_code`.
fn shared_results(files: &[&str], stdout: &str, exit_code: i32) -> Option<Vec<(bool, f64)>> {
    let units: Vec<TestUnit> = files.iter().map(|file| make_unit("app", file)).collect();
    let units: Vec<&TestUnit> = units.iter().collect();
    let command = UnitCommand {
        command: build_dart_command(true, "app", &units),
        cwd: Path::new("/work/app").to_path_buf(),
        report: None,
        env: Vec::new(),
    };
    let outcome = RunOutcome {
        exit_code,
        stdout: stdout.to_string(),
        stderr: String::new(),
        duration_ms: 1200,
        cpu_ms: None,
        peak_memory_bytes: None,
        timed_out: false,
    };
    let results = DartRunner::new(true).shared_results(&units, &command, &outcome, Echo::Silent)?;
    let ids: Vec<&str> = results.iter().map(|result| result.id.as_str()).collect();
    let expected: Vec<&str> = units.iter().map(|unit| unit.id.as_str()).collect();
    assert_eq!(ids, expected);
    Some(
        results
            .into_iter()
            .map(|result| (result.passed, result.seconds))
            .collect(),
    )
}

#[test]
fn only_the_files_of_a_flutter_package_share_a_command() {
    let a = make_unit("app", "test/a_test.dart");
    let b = make_unit("app", "test/b_test.dart");
    let units = [a.clone(), b];

    assert_eq!(
        shared(true, FLUTTER_PUBSPEC, &units),
        [(
            "flutter test --reporter json test/a_test.dart test/b_test.dart".to_string(),
            vec![
                "test/a_test.dart".to_string(),
                "test/b_test.dart".to_string()
            ]
        )]
    );
    assert_eq!(shared(false, FLUTTER_PUBSPEC, &units), []);
    assert_eq!(shared(true, DART_PUBSPEC, &units), []);
    assert_eq!(shared(true, FLUTTER_PUBSPEC, &[a]), []);
}

#[test]
fn integration_tests_and_files_with_other_arguments_do_not_share_a_command() {
    let mut slow_one = make_unit("app", "test/slow_1_test.dart");
    slow_one.run.args = vec!["--timeout=5x".to_string()];
    let mut slow_two = make_unit("app", "test/slow_2_test.dart");
    slow_two.run.args = slow_one.run.args.clone();
    let units = [
        make_unit("app", "test/a_test.dart"),
        slow_one,
        make_unit("app", "integration_test/one_test.dart"),
        make_unit("app", "test/b_test.dart"),
        slow_two,
        make_unit("app", "integration_test/two_test.dart"),
    ];

    let commands: Vec<String> = shared(true, FLUTTER_PUBSPEC, &units)
        .into_iter()
        .map(|(command, _)| command)
        .collect();
    assert_eq!(
        commands,
        [
            "flutter test --reporter json test/a_test.dart test/b_test.dart",
            "flutter test --reporter json --timeout=5x test/slow_1_test.dart test/slow_2_test.dart",
        ]
    );
}

#[test]
fn a_long_list_of_files_becomes_several_commands_that_fit() {
    let units: Vec<TestUnit> = (0..400)
        .map(|n| make_unit("app", &format!("test/feature {n:03}/some_page_test.dart")))
        .collect();
    let calls = shared(true, FLUTTER_PUBSPEC, &units);

    let longest = calls.iter().map(|(command, _)| command.len()).max();
    assert!(longest <= Some(MAX_COMMAND_CHARS), "{longest:?}");
    // Full calls: only as many as the length needs.
    let total: usize = calls.iter().map(|(command, _)| command.len()).sum();
    assert_eq!(calls.len(), total.div_ceil(MAX_COMMAND_CHARS));
    let files: Vec<String> = calls.into_iter().flat_map(|(_, files)| files).collect();
    let expected: Vec<String> = units.iter().map(|unit| unit.run.target.clone()).collect();
    assert_eq!(files, expected, "every file is in one call, in order");
}

#[test]
fn a_shared_call_gives_each_file_its_own_result_and_the_time_of_its_suite() {
    let files = ["test/a_test.dart", "test/b_test.dart", "test/c_test.dart"];
    let results = shared_results(&files, MIXED_STREAM, 1).expect("the call finished");
    // b has a failing test and c does not compile; a passes all the same.
    let passed: Vec<bool> = results.iter().map(|(passed, _)| *passed).collect();
    assert_eq!(passed, [true, false, false]);
    // From the first test start to the last test end: a 2..602, b 701..901.
    for ((_, seconds), expected) in results.iter().zip([0.6, 0.2, 0.05]) {
        assert!((seconds - expected).abs() < 1e-6, "{results:?}");
    }

    // A file the call does not report has failed.
    let files = ["test/a_test.dart", "test/b_test.dart", "test/d_test.dart"];
    let stream: String = MIXED_STREAM
        .lines()
        .filter(|line| !line.contains("c_test.dart") && !line.contains("\"testID\":9"))
        .map(|line| format!("{line}\n"))
        .collect();
    let results = shared_results(&files, &stream, 1).expect("the call finished");
    let passed: Vec<bool> = results.iter().map(|(passed, _)| *passed).collect();
    assert_eq!(passed, [true, false, false]);
}

#[test]
fn a_shared_call_that_failed_as_a_whole_says_nothing_about_its_files() {
    let files = ["test/a_test.dart", "test/b_test.dart"];
    let stream = r#"{"suite":{"id":0,"platform":"vm","path":"test/a_test.dart"},"type":"suite","time":0}
{"test":{"id":1,"name":"t","suiteID":0,"groupIDs":[]},"type":"testStart","time":1}
{"testID":1,"result":"success","skipped":false,"hidden":false,"type":"testDone","time":2}
{"suite":{"id":2,"platform":"vm","path":"test/b_test.dart"},"type":"suite","time":0}
{"test":{"id":3,"name":"t","suiteID":2,"groupIDs":[]},"type":"testStart","time":1}
{"testID":3,"result":"success","skipped":false,"hidden":false,"type":"testDone","time":2}
"#;
    let done =
        |success: bool| format!("{stream}{{\"success\":{success},\"type\":\"done\",\"time\":3}}\n");

    assert!(shared_results(&files, &done(true), 0).is_some());
    // The run died: no `done` event.
    assert_eq!(shared_results(&files, stream, 0), None);
    assert_eq!(shared_results(&files, "", 1), None);
    // Every file passed, but the call did not.
    assert_eq!(shared_results(&files, &done(true), 1), None);
    // A test of no known file failed.
    let orphan = r#"{"test":{"id":9,"name":"orphan","suiteID":99,"groupIDs":[]},"type":"testStart","time":1}
{"testID":9,"result":"failure","skipped":false,"hidden":false,"type":"testDone","time":2}
"#;
    let orphan = format!("{orphan}{}", done(false));
    assert_eq!(shared_results(&files, &orphan, 1), None);
}
