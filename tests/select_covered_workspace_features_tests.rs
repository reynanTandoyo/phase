//! A task check that names one package is not covered when the workspace turns
//! on features of it (`src/select/covered.rs`, T-418).

#[path = "support/select_rust.rs"]
mod support;

#[path = "support/covered.rs"]
mod covered;

use covered::*;
use std::collections::BTreeMap;
use support::*;

/// The libraries `app` and `core`, the workspace turns on a feature of
/// `featured`. `root` is the manifest beside which the check starts.
fn run(root: &str, featured: &str) -> Run {
    let mut run = Run::cargo(&[
        ("Cargo.toml", root),
        ("app/Cargo.toml", &package_manifest("app")),
        ("app/src/lib.rs", LIB_WITH_TESTS),
        ("core/Cargo.toml", &package_manifest("core")),
        ("core/src/lib.rs", LIB_WITH_TESTS),
    ]);
    run.projects[0].workspace_features =
        BTreeMap::from([(featured.to_string(), strings(&["parallel"]))]);
    run
}

const VIRTUAL: &str = "[workspace]\nmembers = [\"app\", \"core\"]\n";

const APP_LIB: [&str; 2] = ["rust:app:lib", "rust:app:lib:tests"];
const LIBS: [&str; 4] = [
    "rust:app:lib",
    "rust:app:lib:tests",
    "rust:core:lib",
    "rust:core:lib:tests",
];

#[test]
fn a_call_of_the_whole_workspace_is_covered() {
    let run = run(VIRTUAL, "core");
    run.assert_units("cargo test --workspace --lib", &LIBS);
    run.assert_units("cargo test --lib", &LIBS);
}

#[test]
fn a_call_that_names_a_package_with_such_features_is_not_covered() {
    run(VIRTUAL, "core").assert_refused(&[
        "cargo test -p core --lib",
        "cargo test -p core -p app --lib",
        "cd core && cargo test --lib",
    ]);
}

#[test]
fn a_call_that_names_only_other_packages_is_covered() {
    run(VIRTUAL, "core").assert_units("cargo test -p app --lib", &APP_LIB);
}

#[test]
fn a_plain_call_beside_a_root_package_is_not_covered() {
    let root = format!(
        "{}\n[workspace]\nmembers = [\"app\"]\n",
        package_manifest("core")
    );
    let mut run = Run::cargo(&[
        ("Cargo.toml", &root),
        ("src/lib.rs", LIB_WITH_TESTS),
        ("app/Cargo.toml", &package_manifest("app")),
        ("app/src/lib.rs", LIB_WITH_TESTS),
    ]);
    run.projects[0].workspace_features =
        BTreeMap::from([("core".to_string(), strings(&["parallel"]))]);
    run.assert_refused(&["cargo test --lib"]);
    run.assert_units("cargo test --workspace --lib", &LIBS);
}
