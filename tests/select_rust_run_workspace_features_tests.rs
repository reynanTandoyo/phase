//! Every `cargo test` call of a package gets the features that the workspace
//! turns on in it (`src/select/rust_run.rs`, T-416, GitHub #67).

#[path = "support/select_rust.rs"]
mod support;

use phase::runner::Echo;
use phase::select::rust::RustGraph;
use phase::select::rust_run::{RustBuild, RustRunner};
use phase::select::{FileUniverse, Project, StackGraph, StackRunner, TestUnit};
use std::path::Path;
use std::process::Command;
use support::*;
use tempfile::TempDir;

/// One test behind the feature, which leaves a marker file, and one without
/// the feature, which fails.
fn gated_tests(marker: &str) -> String {
    format!(
        r#"#[cfg(feature = "parallel")]
#[test]
fn with_parallel() {{
    std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/{marker}"), "").unwrap();
}}

#[cfg(not(feature = "parallel"))]
#[test]
fn without_parallel() {{
    panic!("the feature is off");
}}
"#
    )
}

/// `core` (package `kern`, as `core` is a built-in crate) has the optional
/// feature `parallel`; `app` depends on it with that feature.
fn write_workspace(root: &Path) -> Project {
    let lib = format!(
        r#"/// ```
/// std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/ran_doc"), "").unwrap();
/// ```
#[cfg(feature = "parallel")]
pub fn with_parallel() {{}}

/// ```
/// panic!("the feature is off");
/// ```
#[cfg(not(feature = "parallel"))]
pub fn without_parallel() {{}}

#[cfg(test)]
mod tests {{
{}}}
"#,
        gated_tests("ran_lib")
    );
    let core = format!("{}\n[features]\nparallel = []\n", package_manifest("kern"));
    let app = format!(
        "{}\n[dependencies]\nkern = {{ path = \"../core\", features = [\"parallel\"] }}\n",
        package_manifest("app")
    );
    let test = gated_tests("ran_test");
    let universe = write_crate(
        root,
        &[
            (
                "Cargo.toml",
                "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"core\"]\n",
            ),
            ("core/Cargo.toml", &core),
            ("core/src/lib.rs", &lib),
            ("core/tests/g.rs", &test),
            ("app/Cargo.toml", &app),
            ("app/src/lib.rs", ""),
        ],
    );
    let output = Command::new("cargo")
        .args(["generate-lockfile", "--offline"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let mut projects = RustGraph::default().discover(&universe, root).unwrap();
    assert_eq!(projects.len(), 1, "{projects:?}");
    let project = projects.remove(0);
    assert_eq!(project.workspace_features["kern"], ["parallel"]);
    project
}

fn unit<'a>(project: &'a Project, kind: &str, target: &str) -> &'a TestUnit {
    project
        .units
        .iter()
        .find(|u| u.run.package == "kern" && u.run.kind == kind && u.run.target == target)
        .unwrap_or_else(|| panic!("no {kind} unit {target:?} in {:?}", project.units))
}

#[test]
fn traced_builds_compile_with_the_features_of_the_workspace() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let project = write_workspace(root);
    let test = unit(&project, "test", "g");
    let lib = unit(&project, "lib", "tests");

    let build = RustBuild::build(
        root,
        &project,
        &[test, lib],
        &FileUniverse::default(),
        &[],
        Echo::Silent,
    )
    .unwrap();

    for (unit, name) in [(test, "with_parallel"), (lib, "tests::with_parallel")] {
        assert_eq!(build.failed(unit), None);
        let binary = build.binary(unit).expect("test executable");
        let output = Command::new(&binary.executable)
            .args(["--list", "--format", "terse"])
            .output()
            .unwrap();
        let listed = String::from_utf8_lossy(&output.stdout);
        assert_eq!(listed.trim(), format!("{name}: test"));
    }
}

#[test]
fn untraced_runs_compile_with_the_features_of_the_workspace() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let project = write_workspace(root);
    let units = [
        unit(&project, "test", "g"),
        unit(&project, "lib", "tests"),
        unit(&project, "doc", ""),
    ];

    let results = RustRunner::new(Vec::new())
        .run(root, &project, &units, Echo::Silent)
        .unwrap();

    assert_eq!(results.len(), units.len());
    for result in &results {
        assert!(result.passed, "{result:?}");
    }
    for marker in ["ran_test", "ran_lib", "ran_doc"] {
        assert!(root.join("core").join(marker).exists(), "{marker}");
    }
}
