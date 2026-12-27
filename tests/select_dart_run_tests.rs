use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use phase::config::{CompiledConfig, PhaseConfig};
use phase::runner::{Echo, RunOutcome};
use phase::select::dart_run::{
    DartRunner, MAX_COMMAND_CHARS, build_dart_command, evaluate_units, parse_dart_events,
};
use phase::select::{Deps, Project, RunSpec, Stack, StackRunner, TestUnit, UnitCommand, registry};
use tempfile::TempDir;

fn make_unit(project_dir: &str, proj_rel: &str) -> TestUnit {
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

fn make_project(project_dir: &str, units: Vec<TestUnit>) -> Project {
    Project {
        dir: project_dir.to_string(),
        stack: Stack::Dart,
        units,
        global_files: BTreeSet::new(),
        toolchain: "Dart SDK version: 3.5.0".to_string(),
        left_out_targets: Vec::new(),
    }
}

/// A `dart test --reporter json` stream: `a_test` passes (one test skipped),
/// `b_test` has a failing test, `c_test` fails to load.
const MIXED_STREAM: &str = r#"Resolving dependencies...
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

#[test]
fn parses_passed_skipped_failed_and_load_error_suites() {
    let report = parse_dart_events(MIXED_STREAM);
    assert_eq!(report.done, Some(false));
    assert!(!report.orphan_failure);
    assert_eq!(report.suites.len(), 3);

    let a = &report.suites[0];
    assert_eq!(a.path, "test/a_test.dart");
    assert!(a.passed, "a passes: one success and one skipped test");
    assert!(a.failures.is_empty());
    // loading 2..500, adds 502..600, later 601..602 -> 0.498 + 0.098 + 0.001
    assert!((a.seconds - 0.597).abs() < 1e-6, "got {}", a.seconds);
    assert_eq!(a.span, Some((0.002, 0.602)));

    let b = &report.suites[1];
    assert_eq!(b.path, "test/b_test.dart");
    assert!(!b.passed);
    assert_eq!(b.failures, vec!["breaks: Expected: <2>".to_string()]);

    let c = &report.suites[2];
    assert_eq!(c.path, "test/c_test.dart");
    assert!(!c.passed, "a load error fails the file");
    assert_eq!(c.failures.len(), 1);
    assert!(c.failures[0].contains("Failed to load"));
}

#[test]
fn skipped_only_suite_passes_and_missing_done_is_reported() {
    let stream = r#"{"suite":{"id":0,"platform":"vm","path":"test/s_test.dart"},"type":"suite","time":0}
{"test":{"id":1,"name":"skipped one","suiteID":0,"groupIDs":[]},"type":"testStart","time":1}
{"testID":1,"result":"success","skipped":true,"hidden":false,"type":"testDone","time":2}
"#;
    let report = parse_dart_events(stream);
    assert_eq!(report.done, None);
    assert_eq!(report.suites.len(), 1);
    assert!(report.suites[0].passed);
}

#[test]
fn unfinished_test_fails_its_suite_and_garbage_lines_are_ignored() {
    let stream = r#"not json at all
{broken json
{"suite":{"id":0,"platform":"vm","path":"test/h_test.dart"},"type":"suite","time":0}
{"test":{"id":1,"name":"hangs","suiteID":0,"groupIDs":[]},"type":"testStart","time":1}
{"test":{"id":2,"name":"orphan","suiteID":99,"groupIDs":[]},"type":"testStart","time":1}
{"testID":2,"result":"failure","skipped":false,"hidden":false,"type":"testDone","time":2}
"#;
    let report = parse_dart_events(stream);
    assert_eq!(report.suites.len(), 1);
    assert!(!report.suites[0].passed);
    assert_eq!(
        report.suites[0].failures,
        vec!["hangs: did not finish".to_string()]
    );
    assert!(report.orphan_failure);
}

#[test]
fn evaluate_maps_suites_to_units_in_a_package_dir() {
    let report = parse_dart_events(MIXED_STREAM);
    let a = make_unit("app", "test/a_test.dart");
    let b = make_unit("app", "test/b_test.dart");
    let c = make_unit("app", "test/c_test.dart");
    let d = make_unit("app", "test/d_test.dart");
    let results = evaluate_units("app", Path::new("/work/app"), &[&a, &b, &c, &d], &report, 1);
    assert_eq!(results.len(), 4);
    assert_eq!(results[0].id, "dart:app/test/a_test.dart");
    assert!(results[0].passed);
    assert!(!results[1].passed);
    assert!(!results[2].passed);
    // A selected file absent from the report fails.
    assert!(!results[3].passed);
}

#[test]
fn evaluate_matches_absolute_and_uri_suite_paths() {
    let stream = r#"{"suite":{"id":0,"platform":"vm","path":"/work/app/test/x_test.dart"},"type":"suite","time":0}
{"test":{"id":1,"name":"t","suiteID":0,"groupIDs":[]},"type":"testStart","time":1}
{"testID":1,"result":"success","skipped":false,"hidden":false,"type":"testDone","time":11}
{"suite":{"id":2,"platform":"vm","path":"C:\\work\\app\\test\\sub\\x_test.dart"},"type":"suite","time":12}
{"test":{"id":3,"name":"t","suiteID":2,"groupIDs":[]},"type":"testStart","time":13}
{"testID":3,"result":"failure","skipped":false,"hidden":false,"type":"testDone","time":33}
{"success":false,"type":"done","time":40}
"#;
    let report = parse_dart_events(stream);
    // Two files with one basename stay distinct (longest suffix wins).
    let top = make_unit("app", "test/x_test.dart");
    let sub = make_unit("app", "test/sub/x_test.dart");
    let results = evaluate_units("app", Path::new("/work/app"), &[&top, &sub], &report, 1);
    assert!(results[0].passed);
    assert!((results[0].seconds - 0.01).abs() < 1e-6);
    assert!(!results[1].passed);
    assert!((results[1].seconds - 0.02).abs() < 1e-6);
}

#[test]
fn nonzero_exit_without_a_failed_unit_fails_every_unit() {
    let stream = r#"{"suite":{"id":0,"platform":"vm","path":"test/a_test.dart"},"type":"suite","time":0}
{"test":{"id":1,"name":"t","suiteID":0,"groupIDs":[]},"type":"testStart","time":1}
{"testID":1,"result":"success","skipped":false,"hidden":false,"type":"testDone","time":2}
{"success":true,"type":"done","time":3}
"#;
    let report = parse_dart_events(stream);
    let a = make_unit("", "test/a_test.dart");
    let ok = evaluate_units("", Path::new("/p"), &[&a], &report, 0);
    assert!(ok[0].passed);
    let bad = evaluate_units("", Path::new("/p"), &[&a], &report, 1);
    assert!(!bad[0].passed);
}

#[test]
fn command_uses_dart_or_flutter_and_the_json_reporter() {
    let u1 = make_unit("app", "test/a_test.dart");
    let u2 = make_unit("app", "test/with space_test.dart");
    let units = [&u1, &u2];

    let dart = build_dart_command(false, "app", &units);
    assert!(dart.starts_with("dart test --reporter json "), "{dart}");
    assert!(dart.contains(" test/a_test.dart"));
    assert!(dart.contains("with space_test.dart"));
    assert!(!dart.contains("app/test"), "files are package-relative");

    let flutter = build_dart_command(true, "app", &units);
    assert!(
        flutter.starts_with("flutter test --reporter json "),
        "{flutter}"
    );
}

#[test]
fn registry_includes_dart_stack() {
    let raw = PhaseConfig {
        live_check_cmd: "true".to_string(),
        ..PhaseConfig::default()
    };
    let compiled = CompiledConfig::compile(raw).expect("valid config");
    let entries = registry(&compiled);
    assert!(entries.iter().any(|entry| entry.stack == Stack::Dart));
}

#[test]
fn missing_tool_fails_every_selected_unit() {
    // An empty temp dir has no pubspec, so the plain `dart` runner is used;
    // either `dart` is missing (shell error) or it finds no such test file.
    // In both cases the units must fail, never pass.
    let tmp = TempDir::new().unwrap();
    let u1 = make_unit("", "test/a_test.dart");
    let u2 = make_unit("", "test/b_test.dart");
    let project = make_project("", vec![u1.clone(), u2.clone()]);
    let results = DartRunner::new(true)
        .run(tmp.path(), &project, &[&u1, &u2], Echo::Silent)
        .expect("run succeeds with failed unit results");
    assert_eq!(results.len(), 2);
    assert!(!results[0].passed);
    assert!(!results[1].passed);
}

fn dart_available() -> bool {
    Command::new("dart")
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn end_to_end_dart_test_runs_a_passing_and_a_failing_file() {
    if !dart_available() {
        return;
    }

    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    // A local package that depends on nothing outside the SDK, and the test
    // package from the pub cache: skip when the dependency cannot be resolved.
    fs::write(
        root.join("pubspec.yaml"),
        "name: e2e_demo\nenvironment:\n  sdk: '>=3.0.0 <4.0.0'\ndev_dependencies:\n  test: any\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("test")).unwrap();
    fs::write(
        root.join("test/pass_test.dart"),
        "import 'package:test/test.dart';\nvoid main() {\n  test('ok', () => expect(1 + 1, 2));\n  test('skipped', () => fail('no'), skip: true);\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("test/fail_test.dart"),
        "import 'package:test/test.dart';\nvoid main() {\n  test('bad', () => expect(1 + 1, 3));\n}\n",
    )
    .unwrap();

    let pub_get = Command::new("dart")
        .args(["pub", "get"])
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !pub_get.is_ok_and(|s| s.success()) {
        // Offline or no pub cache: the real runner cannot be exercised here.
        return;
    }

    let u_pass = make_unit("", "test/pass_test.dart");
    let u_fail = make_unit("", "test/fail_test.dart");
    let project = make_project("", vec![u_pass.clone(), u_fail.clone()]);
    let results = DartRunner::new(true)
        .run(root, &project, &[&u_pass, &u_fail], Echo::Silent)
        .expect("e2e run");

    assert_eq!(results.len(), 2);
    assert_eq!(results[0].id, "dart:test/pass_test.dart");
    assert!(results[0].passed);
    assert_eq!(results[1].id, "dart:test/fail_test.dart");
    assert!(!results[1].passed);
}

#[test]
fn unit_command_runs_one_dart_or_flutter_file_from_package_dir() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    // Plain Dart package in a subdirectory.
    let dart_dir = root.join("packages/core");
    fs::create_dir_all(&dart_dir).unwrap();
    fs::write(
        dart_dir.join("pubspec.yaml"),
        "name: core\nenvironment:\n  sdk: '>=3.0.0 <4.0.0'\ndev_dependencies:\n  test: ^1.25.0\n",
    )
    .unwrap();
    let dart_unit = make_unit("packages/core", "test/a_test.dart");
    let dart_project = make_project("packages/core", vec![dart_unit.clone()]);
    let dart_cmd = DartRunner::new(true)
        .unit_command(root, &dart_project, &dart_unit, &root.join("reports"))
        .expect("unit_command")
        .expect("dart runner supports unit_command");
    assert_eq!(
        dart_cmd.command,
        "dart test --reporter json test/a_test.dart"
    );
    assert_eq!(dart_cmd.cwd, dart_dir);
    assert_eq!(dart_cmd.report, None);

    // Flutter package in a subdirectory.
    let flutter_dir = root.join("app");
    fs::create_dir_all(&flutter_dir).unwrap();
    fs::write(
        flutter_dir.join("pubspec.yaml"),
        "name: app\ndependencies:\n  flutter:\n    sdk: flutter\ndev_dependencies:\n  flutter_test:\n    sdk: flutter\n",
    )
    .unwrap();
    let flutter_unit = make_unit("app", "test/widget_test.dart");
    let flutter_project = make_project("app", vec![flutter_unit.clone()]);
    let flutter_cmd = DartRunner::new(true)
        .unit_command(root, &flutter_project, &flutter_unit, &root.join("reports"))
        .expect("unit_command")
        .expect("flutter runner supports unit_command");
    assert_eq!(
        flutter_cmd.command,
        "flutter test --reporter json test/widget_test.dart"
    );
    assert_eq!(flutter_cmd.cwd, flutter_dir);
    assert_eq!(flutter_cmd.report, None);
}

#[test]
fn unit_result_folds_single_file_json_events() {
    let unit = make_unit("app", "test/a_test.dart");
    let command = UnitCommand {
        command: "dart test --reporter json test/a_test.dart".to_string(),
        cwd: Path::new("/work/app").to_path_buf(),
        report: None,
        env: Vec::new(),
    };
    let runner = DartRunner::new(true);

    // Passing file with a skipped test.
    let pass_stream = r#"{"suite":{"id":0,"platform":"vm","path":"test/a_test.dart"},"type":"suite","time":0}
{"test":{"id":1,"name":"adds","suiteID":0,"groupIDs":[]},"type":"testStart","time":10}
{"testID":1,"result":"success","skipped":false,"hidden":false,"type":"testDone","time":110}
{"test":{"id":2,"name":"later","suiteID":0,"groupIDs":[]},"type":"testStart","time":120}
{"testID":2,"result":"success","skipped":true,"hidden":false,"type":"testDone","time":130}
{"success":true,"type":"done","time":150}
"#;
    let pass_outcome = RunOutcome {
        exit_code: 0,
        stdout: pass_stream.to_string(),
        stderr: String::new(),
        duration_ms: 200,
        cpu_ms: None,
        peak_memory_bytes: None,
        timed_out: false,
    };
    let res = runner.unit_result(&unit, &command, &pass_outcome, Echo::Silent);
    assert_eq!(res.id, "dart:app/test/a_test.dart");
    assert!(res.passed);
    assert!((res.seconds - 0.11).abs() < 1e-6, "got {}", res.seconds);

    // Failing file.
    let fail_stream = r#"{"suite":{"id":0,"platform":"vm","path":"test/a_test.dart"},"type":"suite","time":0}
{"test":{"id":1,"name":"breaks","suiteID":0,"groupIDs":[]},"type":"testStart","time":10}
{"testID":1,"error":"Expected: <2>\n  Actual: <3>","isFailure":true,"type":"error","time":50}
{"testID":1,"result":"failure","skipped":false,"hidden":false,"type":"testDone","time":60}
{"success":false,"type":"done","time":70}
"#;
    let fail_outcome = RunOutcome {
        exit_code: 1,
        stdout: fail_stream.to_string(),
        stderr: String::new(),
        duration_ms: 100,
        cpu_ms: None,
        peak_memory_bytes: None,
        timed_out: false,
    };
    let res = runner.unit_result(&unit, &command, &fail_outcome, Echo::Silent);
    assert!(!res.passed);
    assert!((res.seconds - 0.05).abs() < 1e-6, "got {}", res.seconds);

    // Truncated stream (missing `done` event) fails and uses wall time if no
    // test duration was recorded.
    let truncated_outcome = RunOutcome {
        exit_code: 0,
        stdout: String::new(),
        stderr: "dart crashed".to_string(),
        duration_ms: 350,
        cpu_ms: None,
        peak_memory_bytes: None,
        timed_out: false,
    };
    let res = runner.unit_result(&unit, &command, &truncated_outcome, Echo::Silent);
    assert!(!res.passed);
    assert!((res.seconds - 0.35).abs() < 1e-6, "got {}", res.seconds);

    // Non-zero exit code fails even when the stream reported success.
    let nonzero_outcome = RunOutcome {
        exit_code: 1,
        stdout: pass_stream.to_string(),
        stderr: String::new(),
        duration_ms: 200,
        cpu_ms: None,
        peak_memory_bytes: None,
        timed_out: false,
    };
    let res = runner.unit_result(&unit, &command, &nonzero_outcome, Echo::Silent);
    assert!(!res.passed);
}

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
