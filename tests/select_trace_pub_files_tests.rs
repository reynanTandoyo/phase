//! A new build number in the files that pub writes selects no test (T-450, GitHub #79).

#[path = "support/select_trace.rs"]
mod support;

use phase::select::FileUniverse;
use phase::select::trace::{DigestContext, digest_matches};
use std::fs;
use std::path::Path;
use std::time::Duration;
use support::*;

fn abs(path: &Path) -> String {
    format!("abs:{}", path.display())
}

/// Writes `content` with a modification time that differs from the earlier one.
fn rewrite(path: &Path, content: &str) {
    let before = fs::metadata(path).unwrap().modified().unwrap();
    fs::write(path, content).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(before + Duration::from_secs(2))
        .unwrap();
}

fn matches_now(root: &Path, recorded: &str, path: &str) -> bool {
    let universe = FileUniverse::from_git(root).unwrap();
    digest_matches(recorded, path, &DigestContext::new(root, &universe))
}

fn package_graph(
    roots: &[&str],
    app_version: &str,
    dep_version: &str,
    app_deps: &[&str],
) -> String {
    serde_json::json!({
        "roots": roots,
        "packages": [
            {
                "name": "my_app",
                "version": app_version,
                "dependencies": app_deps,
            },
            {
                "name": "path",
                "version": dep_version,
                "dependencies": [],
            },
        ],
        "configVersion": 1,
    })
    .to_string()
}

fn flutter_plugins_deps(date: &str, plugin_path: &str) -> String {
    serde_json::json!({
        "info": "This is a generated file; do not edit or check into version control.",
        "plugins": {
            "windows": [
                {
                    "name": "path_provider_windows",
                    "path": plugin_path,
                    "native_build": true,
                    "dependencies": [],
                }
            ]
        },
        "date_created": date,
        "version": "3.27.0",
    })
    .to_string()
}

#[test]
fn a_longer_version_of_the_root_package_matches() {
    let tmp = repo();
    let outside = tempfile::tempdir().unwrap();
    let dart_tool = outside.path().join(".dart_tool");
    fs::create_dir_all(&dart_tool).unwrap();
    let graph = dart_tool.join("package_graph.json");
    fs::write(
        &graph,
        package_graph(&["my_app"], "1.0.0+9", "1.9.0", &["path"]),
    )
    .unwrap();

    let path = abs(&graph);
    let recorded = digest_of(tmp.path(), &read(&path));
    assert!(recorded.starts_with("json:"), "{recorded}");
    assert_eq!(recorded.len(), "json:".len() + 64, "{recorded}");

    rewrite(
        &graph,
        &package_graph(&["my_app"], "1.0.0+10", "1.9.0", &["path"]),
    );
    assert!(matches_now(tmp.path(), &recorded, &path));

    if cfg!(windows) {
        let upper_dir = outside.path().join("win").join(".Dart_Tool");
        fs::create_dir_all(&upper_dir).unwrap();
        let upper = upper_dir.join("Package_Graph.JSON");
        fs::write(
            &upper,
            package_graph(&["my_app"], "1.0.0+9", "1.9.0", &["path"]),
        )
        .unwrap();
        let upper_path = abs(&upper);
        let upper_recorded = digest_of(tmp.path(), &read(&upper_path));
        assert!(upper_recorded.starts_with("json:"), "{upper_recorded}");
        rewrite(
            &upper,
            &package_graph(&["my_app"], "1.0.0+100", "1.9.0", &["path"]),
        );
        assert!(matches_now(tmp.path(), &upper_recorded, &upper_path));
    }
}

#[test]
fn the_order_of_the_packages_and_roots_does_not_count() {
    let tmp = repo();
    let outside = tempfile::tempdir().unwrap();
    let dart_tool = outside.path().join(".dart_tool");
    fs::create_dir_all(&dart_tool).unwrap();
    let graph = dart_tool.join("package_graph.json");
    let text = package_graph(&["my_app", "tool"], "1.0.0+9", "1.9.0", &["path"]);
    fs::write(&graph, &text).unwrap();
    let path = abs(&graph);
    let recorded = digest_of(tmp.path(), &read(&path));

    let mut other: serde_json::Value = serde_json::from_str(&text).unwrap();
    for list in ["packages", "roots"] {
        other[list].as_array_mut().unwrap().reverse();
    }
    rewrite(&graph, &other.to_string());
    assert!(matches_now(tmp.path(), &recorded, &path));
}

#[test]
fn another_package_version_a_new_dependency_and_a_new_root_do_not_match() {
    let tmp = repo();
    let outside = tempfile::tempdir().unwrap();
    let dart_tool = outside.path().join(".dart_tool");
    fs::create_dir_all(&dart_tool).unwrap();
    let graph = dart_tool.join("package_graph.json");
    fs::write(
        &graph,
        package_graph(&["my_app"], "1.0.0+9", "1.9.0", &["path"]),
    )
    .unwrap();

    let path = abs(&graph);
    let recorded = digest_of(tmp.path(), &read(&path));

    // A changed version of a non-root package does not match.
    rewrite(
        &graph,
        &package_graph(&["my_app"], "1.0.0+9", "1.9.1", &["path"]),
    );
    assert!(!matches_now(tmp.path(), &recorded, &path));

    // A new dependency does not match.
    rewrite(
        &graph,
        &package_graph(&["my_app"], "1.0.0+9", "1.9.0", &["path", "meta"]),
    );
    assert!(!matches_now(tmp.path(), &recorded, &path));

    // A new root does not match.
    rewrite(
        &graph,
        &package_graph(&["my_app", "path"], "1.0.0+9", "1.9.0", &["path"]),
    );
    assert!(!matches_now(tmp.path(), &recorded, &path));
}

#[test]
fn another_date_in_flutter_plugins_dependencies_matches_and_another_plugin_path_does_not() {
    let tmp = repo();
    let outside = tempfile::tempdir().unwrap();
    let deps = outside.path().join(".flutter-plugins-dependencies");
    fs::write(
        &deps,
        flutter_plugins_deps("2026-12-27 10:00:00.000000", "C:\\pub\\p-2.3.0\\"),
    )
    .unwrap();

    let path = abs(&deps);
    let recorded = digest_of(tmp.path(), &read(&path));
    assert!(recorded.starts_with("json:"), "{recorded}");

    // Another date (even with a different length) matches.
    rewrite(
        &deps,
        &flutter_plugins_deps("2026-12-29 11:22:33.444444555", "C:\\pub\\p-2.3.0\\"),
    );
    assert!(matches_now(tmp.path(), &recorded, &path));

    // Another plugin path does not match.
    rewrite(
        &deps,
        &flutter_plugins_deps("2026-12-29 11:22:33.444444555", "C:\\pub\\p-2.3.1\\"),
    );
    assert!(!matches_now(tmp.path(), &recorded, &path));
}

#[test]
fn broken_json_counts_by_its_bytes() {
    let tmp = repo();
    let outside = tempfile::tempdir().unwrap();
    let dart_tool = outside.path().join(".dart_tool");
    fs::create_dir_all(&dart_tool).unwrap();

    let graph = dart_tool.join("package_graph.json");
    fs::write(&graph, "{broken").unwrap();
    let graph_path = abs(&graph);
    let graph_recorded = digest_of(tmp.path(), &read(&graph_path));
    rewrite(&graph, "{broken");
    assert!(matches_now(tmp.path(), &graph_recorded, &graph_path));
    rewrite(&graph, "{broken!");
    assert!(!matches_now(tmp.path(), &graph_recorded, &graph_path));

    // A JSON object without the expected package_graph shape also counts by its bytes.
    fs::write(&graph, r#"{"roots":"not-an-array"}"#).unwrap();
    let bad_shape_recorded = digest_of(tmp.path(), &read(&graph_path));
    rewrite(&graph, r#"{"roots": "not-an-array"}"#);
    assert!(!matches_now(tmp.path(), &bad_shape_recorded, &graph_path));

    let deps = outside.path().join(".flutter-plugins-dependencies");
    fs::write(&deps, "{broken").unwrap();
    let deps_path = abs(&deps);
    let deps_recorded = digest_of(tmp.path(), &read(&deps_path));
    rewrite(&deps, "{broken");
    assert!(matches_now(tmp.path(), &deps_recorded, &deps_path));
    rewrite(&deps, "{broken!");
    assert!(!matches_now(tmp.path(), &deps_recorded, &deps_path));
}

#[test]
fn package_graph_outside_dart_tool_and_package_config_count_by_their_bytes() {
    let tmp = repo();
    let outside = tempfile::tempdir().unwrap();

    // package_graph.json outside .dart_tool counts by its bytes.
    let plain = outside.path().join("package_graph.json");
    fs::write(
        &plain,
        package_graph(&["my_app"], "1.0.0+9", "1.9.0", &["path"]),
    )
    .unwrap();
    let plain_path = abs(&plain);
    let plain_recorded = digest_of(tmp.path(), &read(&plain_path));
    assert!(plain_recorded.starts_with("len:"), "{plain_recorded}");
    rewrite(
        &plain,
        &package_graph(&["my_app"], "1.0.0+10", "1.9.0", &["path"]),
    );
    assert!(!matches_now(tmp.path(), &plain_recorded, &plain_path));

    // package_graph.json nested below .dart_tool (not directly in it) counts by its bytes.
    let nested_dir = outside.path().join(".dart_tool").join("sub");
    fs::create_dir_all(&nested_dir).unwrap();
    let nested = nested_dir.join("package_graph.json");
    fs::write(
        &nested,
        package_graph(&["my_app"], "1.0.0+9", "1.9.0", &["path"]),
    )
    .unwrap();
    let nested_path = abs(&nested);
    let nested_recorded = digest_of(tmp.path(), &read(&nested_path));
    assert!(nested_recorded.starts_with("len:"), "{nested_recorded}");
    rewrite(
        &nested,
        &package_graph(&["my_app"], "1.0.0+10", "1.9.0", &["path"]),
    );
    assert!(!matches_now(tmp.path(), &nested_recorded, &nested_path));

    // package_config.json stays as it is.
    let config = outside
        .path()
        .join(".dart_tool")
        .join("package_config.json");
    fs::write(&config, r#"{"configVersion":2,"packages":[]}"#).unwrap();
    let config_path = abs(&config);
    let config_recorded = digest_of(tmp.path(), &read(&config_path));
    assert!(config_recorded.starts_with("len:"), "{config_recorded}");
    rewrite(&config, r#"{"configVersion":2,"packages":[{"name":"a"}]}"#);
    assert!(!matches_now(tmp.path(), &config_recorded, &config_path));
}

#[test]
fn an_older_len_digest_keeps_its_meaning() {
    let tmp = repo();
    let outside = tempfile::tempdir().unwrap();
    let dart_tool = outside.path().join(".dart_tool");
    fs::create_dir_all(&dart_tool).unwrap();
    let graph = dart_tool.join("package_graph.json");
    let content = package_graph(&["my_app"], "1.0.0+9", "1.9.0", &["path"]);
    fs::write(&graph, &content).unwrap();

    let meta = fs::metadata(&graph).unwrap();
    let ns = meta
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let old_recorded = format!("len:{}:mtime:{ns}", content.len());
    let path = abs(&graph);

    // Unchanged len and mtime: still matches without forcing a rerun.
    assert!(matches_now(tmp.path(), &old_recorded, &path));

    // Once the version length changes, the old len: record does not match
    // (the unit runs once more and records json:<sha256>).
    rewrite(
        &graph,
        &package_graph(&["my_app"], "1.0.0+10", "1.9.0", &["path"]),
    );
    assert!(!matches_now(tmp.path(), &old_recorded, &path));
}
