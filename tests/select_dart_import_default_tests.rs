//! Tests for the Dart/Flutter import graph (T-184).

#[path = "support/select_dart.rs"]
mod support;

use phase::select::StackGraph;
use phase::select::dart::{DartGraph, flutter_config_only_path};
use phase::select::js::JsGraph;
use phase::select::python::PythonGraph;
use support::*;
use tempfile::TempDir;

#[test]
fn import_path_and_config_only_helper_over_flutter_test_config() {
    let tmp = TempDir::new().expect("tempdir");
    let universe = write_files(
        tmp.path(),
        &[
            (
                "pubspec.yaml",
                "name: fl_app\ndependencies:\n  flutter:\n    sdk: flutter\n",
            ),
            (
                "test/flutter_test_config.dart",
                "import 'package:fl_app/library_access.dart';\n\
                 import 'package:fl_app/shared.dart';\n",
            ),
            (
                "lib/library_access.dart",
                "import 'package:fl_app/settings.dart';\n",
            ),
            ("lib/settings.dart", "const s = 1;\n"),
            ("lib/shared.dart", "const sh = 1;\n"),
            ("lib/hop1.dart", "import 'hop2.dart';\n"),
            ("lib/hop2.dart", "import 'shared.dart';\n"),
            (
                "test/settings_test.dart",
                "import 'package:fl_app/settings.dart';\n\
                 import 'package:fl_app/shared.dart';\n\
                 void main() {}\n",
            ),
            (
                "test/other_test.dart",
                "import 'package:fl_app/hop1.dart';\nvoid main() {}\n",
            ),
        ],
    );

    let graph = DartGraph::with_toolchains(false, DART_TC, FLUTTER_TC);
    let projects = graph.discover(&universe, tmp.path()).expect("discover");
    let proj = &projects[0];

    let settings_unit = find_unit(proj, "dart:test/settings_test.dart");
    let other_unit = find_unit(proj, "dart:test/other_test.dart");

    // `other_test` reaches `lib/settings.dart` through `flutter_test_config.dart`.
    assert_eq!(
        graph.import_path(&universe, tmp.path(), other_unit, "lib/settings.dart"),
        Some(vec_str(&[
            "test/flutter_test_config.dart",
            "lib/library_access.dart",
            "lib/settings.dart",
        ]))
    );
    // `flutter_test_config.dart` itself is reported for units under `test/`.
    assert_eq!(
        graph.import_path(
            &universe,
            tmp.path(),
            other_unit,
            "test/flutter_test_config.dart"
        ),
        Some(vec_str(&["test/flutter_test_config.dart"]))
    );
    // `settings_test` imports `lib/settings.dart` directly (shorter than config chain).
    assert_eq!(
        graph.import_path(&universe, tmp.path(), settings_unit, "lib/settings.dart"),
        Some(vec_str(&["test/settings_test.dart", "lib/settings.dart"]))
    );

    // `lib/settings.dart` reaches `other_test` only through `flutter_test_config.dart`.
    assert_eq!(
        flutter_config_only_path(&universe, tmp.path(), "", &proj.units, "lib/settings.dart"),
        Some(vec_str(&[
            "test/flutter_test_config.dart",
            "lib/library_access.dart",
            "lib/settings.dart",
        ]))
    );
    // A slice containing only `settings_test` reaches `lib/settings.dart` directly: no hint.
    assert_eq!(
        flutter_config_only_path(
            &universe,
            tmp.path(),
            "",
            std::slice::from_ref(settings_unit),
            "lib/settings.dart"
        ),
        None
    );
    // `lib/shared.dart` is reachable without `flutter_test_config.dart` from every unit
    // (even though `other_test` takes 3 hops while `flutter_test_config.dart` takes 1).
    assert_eq!(
        flutter_config_only_path(&universe, tmp.path(), "", &proj.units, "lib/shared.dart"),
        None
    );
    // Editing `flutter_test_config.dart` itself has no hidden import to hint about.
    assert_eq!(
        flutter_config_only_path(
            &universe,
            tmp.path(),
            "",
            &proj.units,
            "test/flutter_test_config.dart"
        ),
        None
    );
}

#[test]
fn other_stack_graphs_keep_default_none_for_import_path() {
    let tmp = TempDir::new().expect("tempdir");
    let universe = write_files(
        tmp.path(),
        &[
            ("pyproject.toml", "[project]\nname = \"demo\"\n"),
            ("src/__init__.py", ""),
            ("src/a.py", "X = 1\n"),
            ("tests/test_a.py", "from src import a\n"),
            ("package.json", "{\"name\":\"demo\"}\n"),
            ("src/a.js", "export const x = 1;\n"),
            ("src/a.test.js", "import { x } from './a.js';\n"),
        ],
    );

    let py = PythonGraph::default().with_toolchain("Python 3.12");
    let py_projects = py.discover(&universe, tmp.path()).expect("discover py");
    assert_eq!(
        py.import_path(&universe, tmp.path(), &py_projects[0].units[0], "src/a.py"),
        None
    );

    let js = JsGraph::with_toolchain("v22.0.0");
    let js_projects = js.discover(&universe, tmp.path()).expect("discover js");
    assert_eq!(
        js.import_path(&universe, tmp.path(), &js_projects[0].units[0], "src/a.js"),
        None
    );
}
