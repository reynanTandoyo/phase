#![cfg(windows)]

#[path = "support/select_trace_windows.rs"]
mod support;

use phase::runner::RunOptions;
use phase::select::trace::Tracer;
use phase::select::trace_windows::WindowsTracer;
use std::fs;
use support::*;
use tempfile::TempDir;

#[test]
#[ignore = "needs the Flutter SDK on PATH and takes about a minute; run it by hand"]
fn real_flutter_test_call_is_split_by_test_file() {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let logs = TempDir::new().unwrap();
    // The space and the umlaut must survive the URI in listener.dart.
    let app = work.path().join("my \u{fc} app");
    let test_dir = app.join("test");
    fs::create_dir_all(&test_dir).unwrap();
    fs::write(
        app.join("pubspec.yaml"),
        "name: split_app\npublish_to: none\nenvironment:\n  sdk: ^3.0.0\n\
         dependencies:\n  flutter:\n    sdk: flutter\n\
         dev_dependencies:\n  flutter_test:\n    sdk: flutter\n",
    )
    .unwrap();
    let names = ["a", "b", "c"];
    for name in names {
        fs::write(test_dir.join(format!("{name}.txt")), name).unwrap();
        fs::write(
            test_dir.join(format!("{name}_test.dart")),
            format!(
                "import 'dart:io';\nimport 'package:flutter_test/flutter_test.dart';\n\
                 void main() {{\n  test('{name}', () {{\n    \
                 expect(File('test/{name}.txt').readAsStringSync(), '{name}');\n  }});\n}}\n"
            ),
        )
        .unwrap();
    }

    let options = RunOptions::new().cwd(&app);
    let pub_get = phase::runner::run_shell("flutter pub get", &options).unwrap();
    assert!(pub_get.success(), "{}{}", pub_get.stdout, pub_get.stderr);

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");
    let (outcome, split) = tracer
        .run_split(
            "flutter test --reporter json test/a_test.dart test/b_test.dart test/c_test.dart",
            &options,
            &logs.path().join("log"),
        )
        .expect("traced run should succeed");

    assert!(outcome.success(), "{}{}", outcome.stdout, outcome.stderr);
    assert_eq!(split.unusable, None);
    assert_eq!(split.files.len(), names.len(), "{:?}", split.files.keys());
    for name in names {
        let suffix = format!("my \u{fc} app\\test\\{name}_test.dart");
        let (_, log) = split
            .files
            .iter()
            .find(|(path, _)| path.ends_with(&suffix))
            .unwrap_or_else(|| panic!("no log for {suffix}: {:?}", split.files.keys()));
        assert_eq!(log.untraceable, None);
        for other in names {
            assert_eq!(
                contains_path_ending_with(&log.opened, &format!("test\\{other}.txt")),
                other == name,
                "{name} and {other}.txt"
            );
        }
    }
    assert_eq!(split.shared.untraceable, None);
}
