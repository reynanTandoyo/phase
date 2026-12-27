//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cli::TestChangedArgs;
use phase::cmd::Report;

use serde_json::json;
use std::collections::BTreeMap;
use support1::*;
use support2::*;
use support3::*;

// ------------------------- Dart import path & config hint (T-330)

fn explain_unit<'a>(report: &'a Report, path_index: usize, id: &str) -> &'a serde_json::Value {
    report.data["explain"][path_index]["units"]
        .as_array()
        .unwrap_or_else(|| panic!("no units: {}", report.data))
        .iter()
        .find(|unit| unit["id"] == id)
        .unwrap_or_else(|| panic!("unit {id} missing: {}", report.data))
}

#[test]
fn explain_shows_dart_import_path_for_direct_three_files_and_flutter_test_config() {
    let project = FlutterProject::new(&["a", "b"], "jobs = 4");
    let root = project.root();

    write(
        root,
        "test/flutter_test_config.dart",
        "import 'package:demo/library_access.dart';\n",
    );
    write(
        root,
        "lib/library_access.dart",
        "import 'package:demo/settings.dart';\n",
    );
    write(root, "lib/settings.dart", "const setting = 1;\n");
    write(root, "lib/step1.dart", "import 'step2.dart';\n");
    write(root, "lib/step2.dart", "import 'step3.dart';\n");
    write(root, "lib/step3.dart", "const s3 = 3;\n");
    write(
        root,
        "test/a_test.dart",
        "import 'package:demo/a.dart';\n\
         import 'package:demo/step1.dart';\n\
         void main() {}\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add import chains and config"]);

    let mut state = project.state(&["a", "b"]);
    state.shared_reads.extend(strings(&[
        "test/flutter_test_config.dart",
        "lib/library_access.dart",
        "lib/settings.dart",
        "lib/step1.dart",
        "lib/step2.dart",
        "lib/step3.dart",
    ]));
    let tracer = FakeTracer::new(state);
    let untraced = FakeUntraced::new(&[]);

    // Before any pass (untraced static explanation: `a dependency of the unit`).
    let before = project.run(
        &explain(&[
            "lib/a.dart",
            "lib/step3.dart",
            "lib/settings.dart",
            "test/a_test.dart",
            "pubspec.yaml",
        ]),
        &tracer,
        &untraced,
    );

    // Direct import.
    let direct = explain_unit(&before, 0, &dart_id("a"));
    assert_eq!(
        direct["why"],
        "a dependency of the unit, via test/a_test.dart -> lib/a.dart"
    );
    assert_eq!(
        direct["import_path"],
        json!(["test/a_test.dart", "lib/a.dart"])
    );
    assert!(
        before.human.contains("via test/a_test.dart -> lib/a.dart"),
        "{}",
        before.human
    );

    // Path over three imported files.
    let three = explain_unit(&before, 1, &dart_id("a"));
    assert_eq!(
        three["why"],
        "a dependency of the unit, via test/a_test.dart -> lib/step1.dart -> lib/step2.dart -> lib/step3.dart"
    );
    assert_eq!(
        three["import_path"],
        json!([
            "test/a_test.dart",
            "lib/step1.dart",
            "lib/step2.dart",
            "lib/step3.dart"
        ])
    );

    // Path over flutter_test_config.dart (both units).
    for name in ["a", "b"] {
        let cfg = explain_unit(&before, 2, &dart_id(name));
        assert_eq!(
            cfg["why"],
            "a dependency of the unit, via test/flutter_test_config.dart -> lib/library_access.dart -> lib/settings.dart"
        );
        assert_eq!(
            cfg["import_path"],
            json!([
                "test/flutter_test_config.dart",
                "lib/library_access.dart",
                "lib/settings.dart"
            ])
        );
    }
    assert!(
        before.human.contains(
            "via test/flutter_test_config.dart -> lib/library_access.dart -> lib/settings.dart"
        ),
        "{}",
        before.human
    );

    // The unit's own test file and a global file carry no `via` or `import_path`.
    let own = explain_unit(&before, 3, &dart_id("a"));
    assert_eq!(own["why"], "a dependency of the unit");
    assert!(own.get("import_path").is_none(), "{own}");

    let global = explain_unit(&before, 4, &dart_id("a"));
    assert_eq!(global["why"], "a global file of the project");
    assert!(global.get("import_path").is_none(), "{global}");

    // After a traced pass: traced facts and import path appear together; a
    // runtime-only fixture has no import path.
    let first = project.run(&args(), &tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);

    let after = project.run(
        &explain(&["lib/settings.dart", "test/fixtures/a.json"]),
        &tracer,
        &untraced,
    );
    let traced_cfg = explain_unit(&after, 0, &dart_id("b"));
    assert_eq!(
        traced_cfg["why"],
        "read it, static import, via test/flutter_test_config.dart -> lib/library_access.dart -> lib/settings.dart"
    );
    assert_eq!(
        traced_cfg["import_path"],
        json!([
            "test/flutter_test_config.dart",
            "lib/library_access.dart",
            "lib/settings.dart"
        ])
    );
    let fixture = explain_unit(&after, 1, &dart_id("a"));
    assert_eq!(fixture["why"], "read it");
    assert!(fixture.get("import_path").is_none(), "{fixture}");
}

#[test]
fn dry_run_hints_for_flutter_test_config_and_stays_quiet_for_ordinary_shared_file() {
    let names = ["settings", "a", "b"];
    let project = FlutterProject::new(&names, "jobs = 4");
    let root = project.root();

    write(
        root,
        "test/flutter_test_config.dart",
        "import 'package:demo/library_access.dart';\n",
    );
    write(
        root,
        "lib/library_access.dart",
        "import 'package:demo/settings.dart';\n",
    );
    write(root, "lib/shared.dart", "const shared = 1;\n");
    for name in names {
        write(
            root,
            &format!("test/{name}_test.dart"),
            &format!(
                "import 'package:demo/{name}.dart';\n\
                 import 'package:demo/shared.dart';\n\
                 void main() {{}}\n"
            ),
        );
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add config chain and shared file"]);

    let mut state = project.state(&names);
    state.shared_reads.extend(strings(&[
        "test/flutter_test_config.dart",
        "lib/library_access.dart",
        "lib/settings.dart",
        "lib/shared.dart",
    ]));
    let tracer = FakeTracer::new(state);
    let untraced = FakeUntraced::new(&[]);

    let first = project.run(&args(), &tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);

    // 1. Editing `lib/settings.dart` selects every unit (`settings_test` directly,
    // `a_test` and `b_test` only through `flutter_test_config.dart`): one hint line.
    write(root, "lib/settings.dart", "int value() => 2;\n");
    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), dart_ids(&["a", "b", "settings"]));
    let hints = dry.data["hints"].as_array().expect("hints array");
    assert_eq!(hints.len(), 1, "{}", dry.data);
    assert_eq!(hints[0]["project"], "");
    assert_eq!(hints[0]["file"], "lib/settings.dart");
    assert_eq!(hints[0]["config"], "test/flutter_test_config.dart");
    assert_eq!(hints[0]["import"], "lib/library_access.dart");
    assert_eq!(
        hints[0]["import_path"],
        json!([
            "test/flutter_test_config.dart",
            "lib/library_access.dart",
            "lib/settings.dart"
        ])
    );
    let expected_hint = "hint: lib/settings.dart selects all 3 test units via test/flutter_test_config.dart -> lib/library_access.dart -> lib/settings.dart";
    assert_eq!(hints[0]["message"], expected_hint);
    let hint_lines: Vec<&str> = dry
        .human
        .lines()
        .filter(|line| line.starts_with("hint:"))
        .collect();
    assert_eq!(hint_lines, [expected_hint], "{}", dry.human);

    // 2. Reverting `lib/settings.dart` and editing an ordinary shared file
    // (`lib/shared.dart`) selects every unit too, but prints no hint.
    write(root, "lib/settings.dart", "int value() => 1;\n");
    write(root, "lib/shared.dart", "const shared = 2;\n");
    let shared_dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(
        ids(&shared_dry, "selected"),
        dart_ids(&["a", "b", "settings"])
    );
    assert_eq!(shared_dry.data["hints"], json!([]), "{}", shared_dry.data);
    assert!(!shared_dry.human.contains("hint:"), "{}", shared_dry.human);

    // 3. Editing `test/flutter_test_config.dart` itself prints no hint.
    write(root, "lib/shared.dart", "const shared = 1;\n");
    write(
        root,
        "test/flutter_test_config.dart",
        "import 'package:demo/library_access.dart';\n// edited\n",
    );
    let config_dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(
        ids(&config_dry, "selected"),
        dart_ids(&["a", "b", "settings"])
    );
    assert_eq!(config_dry.data["hints"], json!([]), "{}", config_dry.data);
    assert!(!config_dry.human.contains("hint:"), "{}", config_dry.human);

    // 4. `--dry-run --all` with nothing changed prints no hint.
    write(
        root,
        "test/flutter_test_config.dart",
        "import 'package:demo/library_access.dart';\n",
    );
    let all_dry = project.run(
        &TestChangedArgs {
            dry_run: true,
            ..all_args()
        },
        &tracer,
        &untraced,
    );
    assert_eq!(all_dry.data["hints"], json!([]), "{}", all_dry.data);
    assert!(!all_dry.human.contains("hint:"), "{}", all_dry.human);
}

#[test]
fn dry_run_hints_also_work_without_pass_history_on_a_feature_branch() {
    let project = FlutterProject::new(&["a", "b"], "jobs = 4");
    let root = project.root();

    write(
        root,
        "test/flutter_test_config.dart",
        "import 'package:demo/library_access.dart';\n",
    );
    write(
        root,
        "lib/library_access.dart",
        "import 'package:demo/settings.dart';\n",
    );
    write(root, "lib/settings.dart", "const setting = 1;\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add config chain"]);

    git(root, &["checkout", "-b", "feature"]);
    write(root, "lib/settings.dart", "const setting = 2;\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "edit settings"]);

    let tracer = FakeTracer::new(project.state(&["a", "b"]));
    let untraced = FakeUntraced::new(&[]);
    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), dart_ids(&["a", "b"]));
    let hints = dry.data["hints"].as_array().expect("hints array");
    assert_eq!(hints.len(), 1, "{}", dry.data);
    assert_eq!(hints[0]["config"], "test/flutter_test_config.dart");
    assert_eq!(hints[0]["import"], "lib/library_access.dart");
    assert!(
        dry.human.contains(
            "hint: lib/settings.dart selects all 2 test units via test/flutter_test_config.dart -> lib/library_access.dart -> lib/settings.dart"
        ),
        "{}",
        dry.human
    );
}

#[test]
fn other_stacks_are_unchanged_by_dart_import_path_and_config_hints() {
    // Rust: `--explain` has no `via` / `import_path`, `--dry-run` has no hints.
    let rust_project = Project::new();
    let rust_explain = rust_project
        .run(&explain(&["src/a.rs"]))
        .expect("rust explain");
    let rust_unit = explain_unit(&rust_explain, 0, A_TEST);
    assert_eq!(rust_unit["why"], "a dependency of the unit");
    assert!(rust_unit.get("import_path").is_none(), "{rust_unit}");
    assert!(
        !rust_explain.human.contains("via "),
        "{}",
        rust_explain.human
    );
    let rust_dry = rust_project.run(&dry_run()).expect("rust dry run");
    assert_eq!(rust_dry.data["hints"], json!([]), "{}", rust_dry.data);
    assert!(!rust_dry.human.contains("hint:"), "{}", rust_dry.human);

    // Python: editing a shared file imported by every unit produces no hint
    // and no `import_path` in `--explain`.
    let py = PyProject::new(&[], None);
    let root = py.root();
    write(root, "src/shared.py", "V = 1\n");
    write(
        root,
        "tests/test_a.py",
        "from src import shared\ndef test_it():\n    assert shared.V == 1\n",
    );
    write(
        root,
        "tests/test_b.py",
        "from src import shared\ndef test_it():\n    assert shared.V == 1\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "shared python file"]);

    let tracer = FakeTracer::new(FakeState {
        root: py.repo.root().to_path_buf(),
        reads: BTreeMap::from([
            (
                "tests/test_a.py".to_string(),
                vec!["src/shared.py".to_string()],
            ),
            (
                "tests/test_b.py".to_string(),
                vec!["src/shared.py".to_string()],
            ),
        ]),
        ..FakeState::default()
    });
    py.run(&args(), &tracer.factory()).expect("first run");

    write(root, "src/shared.py", "V = 2\n");
    let py_dry = py.run(&dry_run(), &tracer.factory()).expect("py dry run");
    assert_eq!(ids(&py_dry, "selected"), [PY_A, PY_B]);
    assert_eq!(py_dry.data["hints"], json!([]), "{}", py_dry.data);
    assert!(!py_dry.human.contains("hint:"), "{}", py_dry.human);

    let py_explain = py
        .run(&explain(&["src/shared.py"]), &tracer.factory())
        .expect("py explain");
    for id in [PY_A, PY_B] {
        let unit = explain_unit(&py_explain, 0, id);
        assert_eq!(unit["why"], "read it, static import");
        assert!(unit.get("import_path").is_none(), "{unit}");
    }
    assert!(!py_explain.human.contains("via "), "{}", py_explain.human);
}
