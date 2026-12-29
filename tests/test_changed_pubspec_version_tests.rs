//! The app's version line in `pubspec.yaml` selects only tests that read the
//! file themselves (T-452, GitHub #79).

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::select::dart::DartGraph;
use phase::select::engine::{Reason, TraceContext, select_traced};
use phase::select::trace::{
    ABS_PREFIX, DigestContext, Observation, WITHOUT_VERSION, current_env_snapshot, digest_matches,
    digest_without_version,
};
use phase::select::{FileUniverse, StackGraph};
use serde_json::json;
use std::fs;
use std::path::Path;
use support1::*;
use support2::*;
use support3::*;

/// Body of `pubspec.yaml` after `name: demo\n` (matches `FlutterProject::with_pubspec`).
fn pubspec_body(
    version: &str,
    sdk: &str,
    extra_dep: &str,
    extra_asset: &str,
    nested_version: &str,
) -> String {
    format!(
        "version: {version}\n\
         environment:\n  sdk: {sdk}\n\
         dependencies:\n  flutter:\n    sdk: flutter\n{extra_dep}\
         flutter:\n  assets:\n    - assets/logo.png\n{extra_asset}\
         meta:\n  version: {nested_version}\n"
    )
}

fn default_pubspec() -> String {
    pubspec_body("1.0.0+9", "^3.5.0", "", "", "1")
}

fn write_pubspec(root: &Path, body: &str) {
    write(root, "pubspec.yaml", &format!("name: demo\n{body}"));
}

fn recorded_digest(project: &FlutterProject, unit_id: &str, path: &str) -> String {
    let store = project.store();
    let record = store
        .get(unit_id)
        .unwrap_or_else(|| panic!("no record for {unit_id}"));
    let traced = record.trace.as_ref().expect("a traced pass");
    assert_eq!(traced.untraceable, None, "{unit_id}");
    traced
        .observations
        .get(&Observation::Read(path.to_string()))
        .unwrap_or_else(|| panic!("{unit_id} did not observe read of {path}"))
        .clone()
}

#[test]
fn new_version_line_selects_only_the_unit_that_reads_pubspec_itself() {
    let names = ["a", "b", "c"];
    let project = FlutterProject::with_pubspec(&names, "jobs = 4", &default_pubspec());
    let mut state = project.state(&names);
    // `a` reads pubspec.yaml in its own test process; `b` and `c` only get it
    // from the shared flutter tool process.
    state
        .runtime_reads
        .insert(test_file("a"), strings(&["pubspec.yaml"]));
    let tracer = FakeTracer::new(state);
    let untraced = FakeUntraced::new(&[]);

    let first = project.run(&args(), &tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);
    assert!(first.data["warning"].is_null(), "{}", first.data);
    assert_eq!(calls_of(&tracer), ["a b c"]);
    assert_eq!(project.serial(), Vec::<String>::new());

    let digest_a = recorded_digest(&project, &dart_id("a"), "pubspec.yaml");
    let digest_b = recorded_digest(&project, &dart_id("b"), "pubspec.yaml");
    let digest_c = recorded_digest(&project, &dart_id("c"), "pubspec.yaml");
    assert!(!digest_a.starts_with(WITHOUT_VERSION), "{digest_a}");
    assert!(digest_b.starts_with(WITHOUT_VERSION), "{digest_b}");
    assert_eq!(digest_b.len(), WITHOUT_VERSION.len() + 64, "{digest_b}");
    assert_eq!(digest_b, digest_c);

    // Right after the run, none is taken as changed.
    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert!(ids(&dry, "selected").is_empty(), "{}", dry.human);

    // Bumping the top-level version line (including changing its length)
    // selects only `a`.
    write_pubspec(
        project.root(),
        &pubspec_body("1.0.0+100", "^3.5.0", "", "", "1"),
    );
    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), [dart_id("a")], "{}", dry.human);
    assert_eq!(ids(&dry, "skipped"), dart_ids(&["b", "c"]), "{}", dry.human);
    assert_eq!(
        reason_of(&dry, "selected", &dart_id("a")),
        "changed: pubspec.yaml"
    );

    let second = project.run(&args(), &tracer, &untraced);
    assert!(second.failed.is_none(), "{}", second.human);
    assert_eq!(calls_of(&tracer), ["a b c", "a"]);
    assert!(
        ids(&project.run(&dry_run(), &tracer, &untraced), "selected").is_empty(),
        "nothing should stay selected"
    );

    // Running `b` alone still keeps its without-version digest.
    write(project.root(), "lib/b.dart", "int value() => 2;\n");
    let third = project.run(&args(), &tracer, &untraced);
    assert!(third.failed.is_none(), "{}", third.human);
    assert_eq!(calls_of(&tracer), ["a b c", "a", "b"]);
    assert!(recorded_digest(&project, &dart_id("b"), "pubspec.yaml").starts_with(WITHOUT_VERSION));

    write_pubspec(
        project.root(),
        &pubspec_body("1.0.0+101", "^3.5.0", "", "", "1"),
    );
    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), [dart_id("a")], "{}", dry.human);
    assert_eq!(ids(&dry, "skipped"), dart_ids(&["b", "c"]), "{}", dry.human);
}

#[test]
fn dependency_asset_sdk_and_indented_version_changes_select_all_units() {
    let names = ["a", "b"];
    let project = FlutterProject::with_pubspec(&names, "jobs = 4", &default_pubspec());
    let tracer = FakeTracer::new(project.state(&names));
    let untraced = FakeUntraced::new(&[]);

    let first = project.run(&args(), &tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);
    assert!(
        ids(&project.run(&dry_run(), &tracer, &untraced), "selected").is_empty(),
        "nothing should be selected before edits"
    );

    let cases = [
        (
            "new dependency",
            pubspec_body("1.0.0+9", "^3.5.0", "  http: ^1.2.0\n", "", "1"),
        ),
        (
            "new asset",
            pubspec_body("1.0.0+9", "^3.5.0", "", "    - assets/extra.png\n", "1"),
        ),
        (
            "changed sdk constraint",
            pubspec_body("1.0.0+9", "^3.6.0", "", "", "1"),
        ),
        (
            "indented version line",
            pubspec_body("1.0.0+9", "^3.5.0", "", "", "2"),
        ),
    ];
    for (label, content) in cases {
        write_pubspec(project.root(), &content);
        let dry = project.run(&dry_run(), &tracer, &untraced);
        assert_eq!(
            ids(&dry, "selected"),
            dart_ids(&names),
            "{label}: {}",
            dry.human
        );
        for name in names {
            assert_eq!(
                reason_of(&dry, "selected", &dart_id(name)),
                "changed: pubspec.yaml",
                "{label} ({name})"
            );
        }
    }

    // Restoring the non-version content with a brand-new top-level version
    // makes all units skipped again.
    write_pubspec(
        project.root(),
        &pubspec_body("9.9.9+999", "^3.5.0", "", "", "1"),
    );
    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert!(ids(&dry, "selected").is_empty(), "{}", dry.human);
}

#[test]
fn only_the_projects_own_pubspec_gets_without_version_not_path_deps_or_lock() {
    let names = ["a", "b"];
    let root_body =
        format!("version: 1.0.0+1\n{FLUTTER_PUBSPEC}  core:\n    path: packages/core\n");
    let project = FlutterProject::with_pubspec(&names, "jobs = 4", &root_body);
    let app_body = format!("version: 2.0.0+1\n{FLUTTER_PUBSPEC}");
    project.add_package("app/", &["x", "y"], &app_body);

    let root = project.root();
    write(
        root,
        "packages/core/pubspec.yaml",
        "name: core\nversion: 0.1.0+1\n",
    );
    write(root, "pubspec.lock", "packages:\n  core:\nversion: 0.1.0\n");
    write(
        root,
        "app/pubspec.lock",
        "packages:\n  demo:\nversion: 2.0.0\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add path dep and lockfiles"]);

    let mut state = project.state(&names);
    state.shared_reads.extend(strings(&[
        "pubspec.lock",
        "packages/core/pubspec.yaml",
        "app/pubspec.yaml",
        "app/pubspec.lock",
    ]));
    for name in ["x", "y"] {
        state.reads.insert(
            test_file(name),
            vec![
                format!("app/lib/{name}.dart"),
                format!("app/test/fixtures/{name}.json"),
            ],
        );
    }
    let tracer = FakeTracer::new(state);
    let untraced = FakeUntraced::new(&[]);

    let first = project.run(&args(), &tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);

    let app_x = "dart:app/test/x_test.dart";
    let app_y = "dart:app/test/y_test.dart";
    let all_units = vec![
        app_x.to_string(),
        app_y.to_string(),
        dart_id("a"),
        dart_id("b"),
    ];

    // Root units get without-version only for `pubspec.yaml`.
    assert!(recorded_digest(&project, &dart_id("a"), "pubspec.yaml").starts_with(WITHOUT_VERSION));
    assert!(
        !recorded_digest(&project, &dart_id("a"), "app/pubspec.yaml").starts_with(WITHOUT_VERSION)
    );
    assert!(
        !recorded_digest(&project, &dart_id("a"), "packages/core/pubspec.yaml")
            .starts_with(WITHOUT_VERSION)
    );
    assert!(!recorded_digest(&project, &dart_id("a"), "pubspec.lock").starts_with(WITHOUT_VERSION));

    // `app/` units get without-version only for `app/pubspec.yaml`.
    assert!(recorded_digest(&project, app_x, "app/pubspec.yaml").starts_with(WITHOUT_VERSION));
    assert!(!recorded_digest(&project, app_x, "pubspec.yaml").starts_with(WITHOUT_VERSION));
    assert!(
        !recorded_digest(&project, app_x, "packages/core/pubspec.yaml")
            .starts_with(WITHOUT_VERSION)
    );
    assert!(!recorded_digest(&project, app_x, "app/pubspec.lock").starts_with(WITHOUT_VERSION));

    // Bumping the version of `app/pubspec.yaml` skips `app/` units, while root
    // units (for which it is not their own pubspec) are selected.
    write(
        root,
        "app/pubspec.yaml",
        &format!("name: demo\nversion: 2.0.0+2\n{FLUTTER_PUBSPEC}"),
    );
    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), dart_ids(&names), "{}", dry.human);
    write(root, "app/pubspec.yaml", &format!("name: demo\n{app_body}"));

    // Bumping the version of a path dependency's pubspec.yaml selects all.
    write(
        root,
        "packages/core/pubspec.yaml",
        "name: core\nversion: 0.1.0+2\n",
    );
    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), all_units, "{}", dry.human);
    write(
        root,
        "packages/core/pubspec.yaml",
        "name: core\nversion: 0.1.0+1\n",
    );

    // Changing a top-level `version:` line in `pubspec.lock` selects all.
    write(root, "pubspec.lock", "packages:\n  core:\nversion: 0.1.1\n");
    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), all_units, "{}", dry.human);
}

#[test]
fn deleted_pubspec_selects_all_units_and_does_not_match() {
    let names = ["a", "b"];
    let project = FlutterProject::with_pubspec(&names, "jobs = 4", &default_pubspec());
    let mut state = project.state(&names);
    state
        .runtime_reads
        .insert(test_file("a"), strings(&["pubspec.yaml"]));
    let tracer = FakeTracer::new(state);
    let untraced = FakeUntraced::new(&[]);

    let first = project.run(&args(), &tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);

    let root = project.repo.root();
    let universe_before = FileUniverse::from_git(root).unwrap();
    let projects = DartGraph::new(false)
        .discover(&universe_before, root)
        .unwrap();
    let digest_b = recorded_digest(&project, &dart_id("b"), "pubspec.yaml");
    assert!(digest_b.starts_with(WITHOUT_VERSION), "{digest_b}");

    // Delete pubspec.yaml: neither unit matches and both are selected with
    // `changed: pubspec.yaml`.
    fs::remove_file(root.join("pubspec.yaml")).unwrap();
    let universe_after = FileUniverse::from_git(root).unwrap();
    let ctx = DigestContext::new(root, &universe_after);
    assert!(!digest_matches(&digest_b, "pubspec.yaml", &ctx));

    let env = current_env_snapshot();
    let selection = select_traced(
        &projects,
        &universe_after,
        &[],
        &[],
        &project.store(),
        false,
        TraceContext::with_env(root, &env),
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(selection.selected_ids(), dart_ids(&names));
    assert!(selection.skipped.is_empty());
    for choice in &selection.selected {
        assert_eq!(
            choice.reason,
            Reason::Changed {
                paths: vec!["pubspec.yaml".to_string()],
                more: 0,
            }
        );
    }

    // Also verify digest_matches for an untracked/outside file that is deleted.
    let outside = tempfile::tempdir().unwrap();
    let ext = outside.path().join("pubspec.yaml");
    fs::write(&ext, "name: ext\nversion: 1.0.0+1\n").unwrap();
    let ext_path = format!("{ABS_PREFIX}{}", ext.display());
    let ext_digest = digest_without_version(&ext).unwrap();
    fs::write(&ext, "name: ext\nversion: 1.0.0+2\n").unwrap();
    let ctx = DigestContext::new(root, &universe_after);
    assert!(digest_matches(&ext_digest, &ext_path, &ctx));
    fs::remove_file(&ext).unwrap();
    let ctx = DigestContext::new(root, &universe_after);
    assert!(!digest_matches(&ext_digest, &ext_path, &ctx));
}

#[test]
fn unsplit_flutter_call_and_plain_dart_package_keep_whole_file_digest() {
    // When a Flutter call cannot be split, nobody knows which unit read
    // pubspec.yaml itself, so all keep the full digest.
    let names = ["a", "b"];
    let project = FlutterProject::with_pubspec(&names, "jobs = 4", &default_pubspec());
    let tracer = FakeTracer::new(FakeState {
        split_error: Some("this tracer cannot split".to_string()),
        ..project.state(&names)
    });
    let untraced = FakeUntraced::new(&[]);
    let first = project.run(&args(), &tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);
    for name in names {
        let recorded = recorded_digest(&project, &dart_id(name), "pubspec.yaml");
        assert!(!recorded.starts_with(WITHOUT_VERSION), "{name}: {recorded}");
    }
    write_pubspec(
        project.root(),
        &pubspec_body("1.0.0+10", "^3.5.0", "", "", "1"),
    );
    let dry = project.run(&dry_run(), &tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), dart_ids(&names), "{}", dry.human);

    // A plain Dart package (`dart test`) has no process per file, so it keeps
    // the full digest too.
    let dart_project = FlutterProject::with_pubspec(
        &names,
        "jobs = 4",
        "version: 1.0.0+9\nenvironment:\n  sdk: ^3.5.0\n",
    );
    let mut dart_state = dart_project.state(&names);
    dart_state.shared_written.clear();
    let dart_tracer = FakeTracer::new(dart_state);
    let first = dart_project.run(&args(), &dart_tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);
    for name in names {
        let recorded = recorded_digest(&dart_project, &dart_id(name), "pubspec.yaml");
        assert!(!recorded.starts_with(WITHOUT_VERSION), "{name}: {recorded}");
    }
    write(
        dart_project.root(),
        "pubspec.yaml",
        "name: demo\nversion: 1.0.0+10\nenvironment:\n  sdk: ^3.5.0\n",
    );
    let dry = dart_project.run(&dry_run(), &dart_tracer, &untraced);
    assert_eq!(ids(&dry, "selected"), dart_ids(&names), "{}", dry.human);
}

#[test]
fn explain_names_pubspec_correctly_for_both_units() {
    let names = ["a", "b"];
    let project = FlutterProject::with_pubspec(&names, "jobs = 4", &default_pubspec());
    let mut state = project.state(&names);
    state
        .runtime_reads
        .insert(test_file("a"), strings(&["pubspec.yaml"]));
    let tracer = FakeTracer::new(state);
    let untraced = FakeUntraced::new(&[]);

    let first = project.run(&args(), &tracer, &untraced);
    assert!(first.failed.is_none(), "{}", first.human);

    // Unchanged: neither unit is selected, both report `read it`.
    let report = project.run(&explain(&["pubspec.yaml"]), &tracer, &untraced);
    assert_eq!(report.data["explain"][0]["path"], "pubspec.yaml");
    assert_eq!(
        explained(&report, 0),
        [
            pair(&dart_id("a"), "read it"),
            pair(&dart_id("b"), "read it")
        ]
    );
    let units = report.data["explain"][0]["units"].as_array().unwrap();
    assert_eq!(units[0]["selected"], false);
    assert_eq!(units[0]["how"], json!(["read"]));
    assert_eq!(units[1]["selected"], false);
    assert_eq!(units[1]["how"], json!(["read"]));

    // After a top-level version bump: `a` is selected with `changed: pubspec.yaml`,
    // `b` stays skipped (not taken as changed).
    write_pubspec(
        project.root(),
        &pubspec_body("1.0.0+10", "^3.5.0", "", "", "1"),
    );
    let report = project.run(&explain(&["pubspec.yaml"]), &tracer, &untraced);
    let units = report.data["explain"][0]["units"].as_array().unwrap();
    assert_eq!(units[0]["id"], dart_id("a"));
    assert_eq!(units[0]["selected"], true);
    assert_eq!(units[0]["reason"], "changed: pubspec.yaml");
    assert_eq!(units[1]["id"], dart_id("b"));
    assert_eq!(units[1]["selected"], false);
    assert!(
        units[1]["reason"]
            .as_str()
            .is_some_and(|reason| reason.starts_with("unchanged since it passed at ")),
        "{}",
        units[1]
    );
    assert!(
        report.human.contains(&format!(
            "{}: read it (selected: changed: pubspec.yaml)",
            dart_id("a")
        )),
        "{}",
        report.human
    );
    assert!(
        report.human.contains(&format!(
            "{}: read it (skipped: unchanged since it passed at ",
            dart_id("b")
        )),
        "{}",
        report.human
    );

    // After a dependency change: both units are selected naming `pubspec.yaml`.
    write_pubspec(
        project.root(),
        &pubspec_body("1.0.0+10", "^3.5.0", "  http: ^1.2.0\n", "", "1"),
    );
    let report = project.run(&explain(&["pubspec.yaml"]), &tracer, &untraced);
    let units = report.data["explain"][0]["units"].as_array().unwrap();
    for unit in units {
        assert_eq!(unit["selected"], true, "{unit}");
        assert_eq!(unit["reason"], "changed: pubspec.yaml", "{unit}");
    }
}
