//! Tests for the Dart/Flutter import graph (T-184).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use phase::select::dart::{DartGraph, flutter_config_only_path, parse_dart_file, parse_pubspec};
use phase::select::js::JsGraph;
use phase::select::python::PythonGraph;
use phase::select::{Deps, FileUniverse, Project, Stack, StackGraph, TestUnit};
use tempfile::TempDir;

const DART_TC: &str = "Dart SDK version: 3.7.0";
const FLUTTER_TC: &str = "Flutter 3.29.0";

fn write_files(root: &Path, files: &[(&str, &str)]) -> FileUniverse {
    let mut entries = Vec::with_capacity(files.len());
    for (idx, (rel, content)) in files.iter().enumerate() {
        let full = root.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&full, content).expect("write test file");
        entries.push(((*rel).to_string(), format!("blob{idx}")));
    }
    FileUniverse::from_entries(entries)
}

fn unit_deps(project: &Project, id: &str) -> BTreeSet<String> {
    let unit = project
        .units
        .iter()
        .find(|u| u.id == id)
        .unwrap_or_else(|| panic!("unit {id} not found"));
    match &unit.deps {
        Deps::Files(set) => set.clone(),
        Deps::Global => panic!("expected Deps::Files for {id}"),
    }
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

#[test]
fn relative_and_package_imports_and_third_party_ignored() {
    let tmp = TempDir::new().expect("tempdir");
    let universe = write_files(
        tmp.path(),
        &[
            (
                "pubspec.yaml",
                "name: my_app\ndependencies:\n  http: ^1.0.0\n",
            ),
            ("pubspec.lock", "packages:\n  http:\n"),
            (
                "analysis_options.yaml",
                "include: package:lints/core.yaml\n",
            ),
            (
                "lib/my_app.dart",
                "import 'dart:async';\nimport 'package:http/http.dart';\nexport 'src/helper.dart';\n",
            ),
            ("lib/src/helper.dart", "int add(int a, int b) => a + b;\n"),
            ("lib/unused.dart", "int nope() => 0;\n"),
            (
                "test/app_test.dart",
                "import 'package:my_app/my_app.dart';\nimport 'support/util.dart';\nvoid main() {}\n",
            ),
            ("test/support/util.dart", "const k = 1;\n"),
        ],
    );

    let graph = DartGraph::with_toolchains(false, DART_TC, FLUTTER_TC);
    let projects = graph.discover(&universe, tmp.path()).expect("discover");
    assert_eq!(projects.len(), 1);
    let proj = &projects[0];
    assert_eq!(proj.stack, Stack::Dart);
    assert_eq!(proj.dir, "");
    assert_eq!(proj.toolchain, DART_TC);
    assert_eq!(
        proj.global_files,
        set(&["pubspec.yaml", "pubspec.lock", "analysis_options.yaml"])
    );

    assert_eq!(proj.units.len(), 1);
    assert_eq!(
        unit_deps(proj, "dart:test/app_test.dart"),
        set(&[
            "test/app_test.dart",
            "test/support/util.dart",
            "lib/my_app.dart",
            "lib/src/helper.dart",
        ])
    );
}

#[test]
fn path_dependency_resolution_and_global_files() {
    let tmp = TempDir::new().expect("tempdir");
    let universe = write_files(
        tmp.path(),
        &[
            ("packages/core/pubspec.yaml", "name: core_pkg\n"),
            ("packages/core/pubspec.lock", "packages: {}\n"),
            ("packages/core/lib/core.dart", "export 'src/math.dart';\n"),
            ("packages/core/lib/src/math.dart", "int two() => 2;\n"),
            (
                "packages/app/pubspec.yaml",
                "name: app_pkg\ndependencies:\n  core_pkg:\n    path: ../core\n",
            ),
            ("packages/app/pubspec.lock", "packages: {}\n"),
            (
                "packages/app/test/core_use_test.dart",
                "import 'package:core_pkg/core.dart';\nvoid main() {}\n",
            ),
        ],
    );

    let graph = DartGraph::with_toolchains(false, DART_TC, FLUTTER_TC);
    let projects = graph.discover(&universe, tmp.path()).expect("discover");
    let app = projects
        .iter()
        .find(|p| p.dir == "packages/app")
        .expect("app project");

    assert_eq!(
        app.global_files,
        set(&[
            "packages/app/pubspec.yaml",
            "packages/app/pubspec.lock",
            "packages/core/pubspec.yaml",
            "packages/core/pubspec.lock",
        ])
    );
    assert_eq!(
        unit_deps(app, "dart:packages/app/test/core_use_test.dart"),
        set(&[
            "packages/app/test/core_use_test.dart",
            "packages/core/lib/core.dart",
            "packages/core/lib/src/math.dart",
        ])
    );
}

#[test]
fn part_and_part_of_directives() {
    let tmp = TempDir::new().expect("tempdir");
    let universe = write_files(
        tmp.path(),
        &[
            ("pubspec.yaml", "name: parts_pkg\n"),
            ("lib/model.dart", "part 'model.g.dart';\nclass Model {}\n"),
            ("lib/model.g.dart", "part of 'model.dart';\n// generated\n"),
            (
                "test/model_test.dart",
                "import 'package:parts_pkg/model.dart';\nvoid main() {}\n",
            ),
        ],
    );

    let graph = DartGraph::with_toolchains(false, DART_TC, FLUTTER_TC);
    let projects = graph.discover(&universe, tmp.path()).expect("discover");
    let proj = &projects[0];
    assert_eq!(
        unit_deps(proj, "dart:test/model_test.dart"),
        set(&["test/model_test.dart", "lib/model.dart", "lib/model.g.dart",])
    );
}

#[test]
fn conditional_imports_deferred_and_comments_ignored() {
    let tmp = TempDir::new().expect("tempdir");
    let universe = write_files(
        tmp.path(),
        &[
            ("pubspec.yaml", "name: cond_pkg\n"),
            (
                "lib/platform.dart",
                r#"
// import 'fake_comment.dart';
/* nested /* import 'fake_nested.dart'; */ import 'fake_block.dart'; */
import 'stub.dart'
    if (dart.library.io) 'io.dart'
    if (dart.library.html) 'web.dart';
import 'lazy.dart' deferred as lazy;
const s = "import 'fake_string.dart';";
const raw = r'import "fake_raw.dart";';
"#,
            ),
            ("lib/stub.dart", "const p = 'stub';\n"),
            ("lib/io.dart", "const p = 'io';\n"),
            ("lib/web.dart", "const p = 'web';\n"),
            ("lib/lazy.dart", "const l = 1;\n"),
            ("lib/fake_comment.dart", ""),
            ("lib/fake_nested.dart", ""),
            ("lib/fake_block.dart", ""),
            ("lib/fake_string.dart", ""),
            ("lib/fake_raw.dart", ""),
            (
                "test/platform_test.dart",
                "import 'package:cond_pkg/platform.dart';\nvoid main() {}\n",
            ),
        ],
    );

    let graph = DartGraph::with_toolchains(false, DART_TC, FLUTTER_TC);
    let projects = graph.discover(&universe, tmp.path()).expect("discover");
    let proj = &projects[0];
    assert_eq!(
        unit_deps(proj, "dart:test/platform_test.dart"),
        set(&[
            "test/platform_test.dart",
            "lib/platform.dart",
            "lib/stub.dart",
            "lib/io.dart",
            "lib/web.dart",
            "lib/lazy.dart",
        ])
    );
}

#[test]
fn flutter_test_config_chain_goldens_l10n_and_flutter_toolchain() {
    let tmp = TempDir::new().expect("tempdir");
    let universe = write_files(
        tmp.path(),
        &[
            (
                "pubspec.yaml",
                "name: fl_app\ndependencies:\n  flutter:\n    sdk: flutter\ndev_dependencies:\n  flutter_test:\n    sdk: flutter\n",
            ),
            ("l10n.yaml", "arb-dir: lib/l10n\n"),
            ("lib/l10n/app_en.arb", "{\"hello\": \"Hello\"}\n"),
            ("flutter_test_config.dart", "// root config\n"),
            (
                "test/flutter_test_config.dart",
                "import 'config_helper.dart';\n",
            ),
            ("test/config_helper.dart", "void setup() {}\n"),
            (
                "test/widgets/flutter_test_config.dart",
                "// nested config\n",
            ),
            ("test/widgets/goldens/btn.png", "PNG"),
            (
                "test/widgets/btn_test.dart",
                "void main() {\n  matchesGoldenFile('goldens/btn.png');\n}\n",
            ),
            ("test/other/plain_test.dart", "void main() {}\n"),
        ],
    );

    let graph = DartGraph::with_toolchains(false, DART_TC, FLUTTER_TC);
    let projects = graph.discover(&universe, tmp.path()).expect("discover");
    assert_eq!(projects.len(), 1);
    let proj = &projects[0];
    assert_eq!(proj.toolchain, FLUTTER_TC);
    assert_eq!(
        proj.global_files,
        set(&["pubspec.yaml", "l10n.yaml", "lib/l10n/app_en.arb"])
    );

    assert_eq!(
        unit_deps(proj, "dart:test/widgets/btn_test.dart"),
        set(&[
            "test/widgets/btn_test.dart",
            "test/widgets/goldens/btn.png",
            "test/widgets/flutter_test_config.dart",
            "test/flutter_test_config.dart",
            "test/config_helper.dart",
            "flutter_test_config.dart",
        ])
    );

    // `test/other/plain_test.dart` should NOT get `test/widgets/flutter_test_config.dart`.
    assert_eq!(
        unit_deps(proj, "dart:test/other/plain_test.dart"),
        set(&[
            "test/other/plain_test.dart",
            "test/flutter_test_config.dart",
            "test/config_helper.dart",
            "flutter_test_config.dart",
        ])
    );
}

#[test]
fn integration_tests_off_and_on() {
    let tmp = TempDir::new().expect("tempdir");
    let universe = write_files(
        tmp.path(),
        &[
            ("pubspec.yaml", "name: it_app\n"),
            ("test/unit_test.dart", "void main() {}\n"),
            ("integration_test/e2e_test.dart", "void main() {}\n"),
        ],
    );

    let off = DartGraph::with_toolchains(false, DART_TC, FLUTTER_TC)
        .discover(&universe, tmp.path())
        .expect("discover off");
    let off_ids: Vec<&str> = off[0].units.iter().map(|u| u.id.as_str()).collect();
    assert_eq!(off_ids, vec!["dart:test/unit_test.dart"]);

    let on = DartGraph::with_toolchains(true, DART_TC, FLUTTER_TC)
        .discover(&universe, tmp.path())
        .expect("discover on");
    let on_ids: Vec<&str> = on[0].units.iter().map(|u| u.id.as_str()).collect();
    assert_eq!(
        on_ids,
        vec![
            "dart:integration_test/e2e_test.dart",
            "dart:test/unit_test.dart",
        ]
    );
}

#[test]
fn parser_handles_part_of_and_pubspec_inline_path() {
    let parsed = parse_dart_file("part of 'parent.dart';\n");
    assert_eq!(parsed.uris, vec!["parent.dart"]);

    let pubspec = parse_pubspec(
        "name: demo\ndependencies:\n  local_a: { path: ../a }\n",
        "pkgs/demo",
    );
    assert_eq!(pubspec.name, "demo");
    assert_eq!(
        pubspec.path_deps.get("local_a").map(String::as_str),
        Some("pkgs/a")
    );
    assert!(!pubspec.is_flutter);
}

fn find_unit<'a>(project: &'a Project, id: &str) -> &'a TestUnit {
    project
        .units
        .iter()
        .find(|u| u.id == id)
        .unwrap_or_else(|| panic!("unit {id} not found"))
}

fn vec_str(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

#[test]
fn import_path_direct_three_files_shortest_and_cycles() {
    let tmp = TempDir::new().expect("tempdir");
    let universe = write_files(
        tmp.path(),
        &[
            ("pubspec.yaml", "name: chain_app\n"),
            ("lib/direct.dart", "const d = 1;\n"),
            ("lib/a.dart", "import 'b.dart';\n"),
            ("lib/b.dart", "import 'c.dart';\n"),
            ("lib/c.dart", "import 'a.dart';\nconst c = 3;\n"),
            // Diamond: long branch declared before shorter branch.
            ("lib/long1.dart", "import 'long2.dart';\n"),
            ("lib/long2.dart", "import 'target.dart';\n"),
            ("lib/short.dart", "import 'target.dart';\n"),
            ("lib/target.dart", "const t = 1;\n"),
            ("lib/unused.dart", "const u = 0;\n"),
            (
                "test/direct_test.dart",
                "import 'package:chain_app/direct.dart';\nvoid main() {}\n",
            ),
            (
                "test/chain_test.dart",
                "import 'package:chain_app/a.dart';\n\
                 import 'package:chain_app/long1.dart';\n\
                 import 'package:chain_app/short.dart';\n\
                 void main() {}\n",
            ),
        ],
    );

    let graph = DartGraph::with_toolchains(false, DART_TC, FLUTTER_TC);
    let projects = graph.discover(&universe, tmp.path()).expect("discover");
    let proj = &projects[0];

    let direct_unit = find_unit(proj, "dart:test/direct_test.dart");
    let chain_unit = find_unit(proj, "dart:test/chain_test.dart");

    // Direct import.
    assert_eq!(
        graph.import_path(&universe, tmp.path(), direct_unit, "lib/direct.dart"),
        Some(vec_str(&["test/direct_test.dart", "lib/direct.dart"]))
    );
    // Own test file, global file, and unrelated file have no import path.
    assert_eq!(
        graph.import_path(&universe, tmp.path(), direct_unit, "test/direct_test.dart"),
        None
    );
    assert_eq!(
        graph.import_path(&universe, tmp.path(), direct_unit, "pubspec.yaml"),
        None
    );
    assert_eq!(
        graph.import_path(&universe, tmp.path(), direct_unit, "lib/unused.dart"),
        None
    );

    // Path over three imported files (with a cycle `c -> a`).
    assert_eq!(
        graph.import_path(&universe, tmp.path(), chain_unit, "lib/c.dart"),
        Some(vec_str(&[
            "test/chain_test.dart",
            "lib/a.dart",
            "lib/b.dart",
            "lib/c.dart",
        ]))
    );

    // Shortest path wins even when the longer branch is imported first.
    assert_eq!(
        graph.import_path(&universe, tmp.path(), chain_unit, "lib/target.dart"),
        Some(vec_str(&[
            "test/chain_test.dart",
            "lib/short.dart",
            "lib/target.dart",
        ]))
    );
}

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
