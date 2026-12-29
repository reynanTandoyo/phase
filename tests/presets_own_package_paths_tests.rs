#[path = "support/presets.rs"]
mod support;

use phase::presets::{LandCheckDependency, ReferencedPath, SkipReason, StackPreset};
use support::*;
use tempfile::TempDir;

/// The manifest of the package `vendor/tauri`, whose build script reads its own files.
const TAURI_MANIFEST: (&str, &str) = (
    "vendor/tauri/Cargo.toml",
    "[package]\nname = \"tauri\"\nversion = \"2.0.0\"\nedition = \"2024\"\n",
);

/// A file of the package `vendor/tauri` with `expr` as its only path. The
/// `.parent()` call makes the file one that can leave its package.
fn tauri_build(expr: &str) -> String {
    format!(
        "fn main() {{\n    let dir = std::path::Path::new(env!(\"CARGO_MANIFEST_DIR\"));\n    let _ = dir.parent();\n    let _ = {expr};\n}}\n"
    )
}

/// A file of the package `vendor/tauri` that the repository holds.
const BUNDLE: (&str, &str) = ("vendor/tauri/scripts/bundle.global.js", "");

/// A file of the same path at the repository root.
const ROOT_BUNDLE: (&str, &str) = ("scripts/bundle.global.js", "");

/// Judges one changed path in a repository without a root manifest that holds
/// `files`.
fn judge_files(files: &[(&str, &str)], changed: &str) -> LandCheckDependency {
    let dir = TempDir::new().unwrap();
    for (rel, content) in files {
        write_file(dir.path(), rel, content);
    }
    StackPreset::Rust.land_check_dependency(
        dir.path(),
        &strings(&[changed]),
        &default_clean_ignore(),
    )
}

/// Judges one changed path in the package `vendor/tauri`, whose build script is
/// `build`, next to the extra `files`.
fn judge_tauri(build: &str, files: &[(&str, &str)], changed: &str) -> LandCheckDependency {
    let mut all = vec![TAURI_MANIFEST, ("vendor/tauri/build.rs", build)];
    all.extend_from_slice(files);
    judge_files(&all, changed)
}

fn referenced(path: &str, named_by: &str) -> LandCheckDependency {
    LandCheckDependency::Referenced(vec![ReferencedPath {
        path: path.to_owned(),
        named_by: named_by.to_owned(),
    }])
}

fn independent(path: &str) -> LandCheckDependency {
    LandCheckDependency::Independent(SkipReason::OutsideRustPackages(strings(&[path])))
}

#[test]
fn a_build_script_path_inside_its_own_package_references_nothing_at_the_root() {
    let build = tauri_build("std::path::PathBuf::from(\"./scripts/bundle.global.js\")");
    assert_eq!(
        judge_tauri(&build, &[BUNDLE], "scripts/y.mjs"),
        independent("scripts/y.mjs")
    );
    // Without the leading `./` the literal names the package file just the same.
    let plain = tauri_build("std::path::PathBuf::from(\"scripts/bundle.global.js\")");
    assert_eq!(
        judge_tauri(&plain, &[BUNDLE], "scripts/y.mjs"),
        independent("scripts/y.mjs")
    );
    // A changed file of the package itself is affected, as before.
    assert_eq!(
        judge_tauri(&build, &[BUNDLE], "vendor/tauri/scripts/bundle.global.js"),
        LandCheckDependency::Affected(strings(&["vendor/tauri/scripts/bundle.global.js"]))
    );
}

#[test]
fn a_build_script_path_missing_from_its_own_package_still_references_the_root() {
    let build = tauri_build("std::path::PathBuf::from(\"./scripts/bundle.global.js\")");
    assert_eq!(
        judge_tauri(&build, &[], "scripts/y.mjs"),
        referenced("scripts/y.mjs", "vendor/tauri/build.rs")
    );
    // The same path at the root means the literal may name the root, so it stays.
    assert_eq!(
        judge_tauri(&build, &[BUNDLE, ROOT_BUNDLE], "scripts/y.mjs"),
        referenced("scripts/y.mjs", "vendor/tauri/build.rs")
    );
}

#[test]
fn a_build_script_single_word_or_climbing_path_still_references_the_root() {
    // A single word such as `scripts` joined onto a folder names the root folder.
    let join = tauri_build("dir.join(\"scripts\")");
    assert_eq!(
        judge_tauri(&join, &[BUNDLE], "scripts/y.mjs"),
        referenced("scripts/y.mjs", "vendor/tauri/build.rs")
    );
    // A literal that climbs out of the package names the root.
    let climbs = tauri_build("std::path::PathBuf::from(\"../../scripts/x.js\")");
    assert_eq!(
        judge_tauri(&climbs, &[BUNDLE], "scripts/y.mjs"),
        referenced("scripts/y.mjs", "vendor/tauri/build.rs")
    );
}
