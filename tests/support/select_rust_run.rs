//! Shared helpers of the `select_rust_run_*` tests.

#![allow(dead_code)]

use phase::select::rust_run::Artifact;
use phase::select::{Deps, Project, RunSpec, Stack, TestUnit};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

pub fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

pub fn demo_project(units: Vec<TestUnit>) -> Project {
    Project {
        dir: String::new(),
        stack: Stack::Rust,
        units,
        global_files: BTreeSet::new(),
        toolchain: String::new(),
        left_out_targets: Vec::new(),
        workspace_features: Default::default(),
        workspace_features_unknown: None,
    }
}

pub fn make_unit(id: &str, kind: &str, package: &str, target: &str) -> TestUnit {
    TestUnit {
        id: id.to_string(),
        stack: Stack::Rust,
        project_dir: String::new(),
        run: RunSpec {
            kind: kind.to_string(),
            package: package.to_string(),
            target: target.to_string(),
            args: Vec::new(),
        },
        deps: Deps::Files(BTreeSet::new()),
    }
}

// ------------------------------------------------- traced runs (T-205)

pub fn has_file(files: &BTreeSet<std::path::PathBuf>, rel: &str) -> bool {
    files
        .iter()
        .any(|path| path.is_absolute() && path.ends_with(rel))
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    fs::canonicalize(a).unwrap() == fs::canonicalize(b).unwrap()
}

// ------------------------------------- the dep-info of a program (T-284)

/// The artifact of the program `demo-app`, with the mixed `/` and `\` cargo
/// reports on Windows.
pub fn program_artifact(root: &Path) -> Artifact {
    let reported = if cfg!(windows) {
        format!("{}/target\\debug/demo-app.exe", root.display())
    } else {
        format!("{}/target/debug/demo-app", root.display())
    };
    Artifact {
        package_id: "path+file:///C:/w#demo-app@0.1.0".to_string(),
        manifest_path: root.join("Cargo.toml"),
        kinds: vec!["bin".to_string()],
        name: "demo-app".to_string(),
        test: false,
        filenames: vec![reported.clone().into()],
        executable: Some(reported.into()),
    }
}

/// Writes one hash folder of the cargo 1.100 layout; returns its program and
/// its dep-info file.
pub fn write_hash_folder(
    root: &Path,
    hash: &str,
    program: &str,
    source: &str,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let out = format!("target/debug/build/demo-app/{hash}/out");
    let exe = format!("{out}/demo_app{}", std::env::consts::EXE_SUFFIX);
    let dep_info = format!("{out}/demo_app.d");
    write_file(root, &exe, program);
    write_file(root, &dep_info, &format!("{exe}: {source}\n\n{source}:\n"));
    (root.join(exe), root.join(dep_info))
}

/// Every `VAR|name=value` line of `output` whose variable cargo sets for a
/// test program.
pub fn cargo_vars(output: &str) -> BTreeSet<String> {
    output
        .lines()
        .filter_map(|line| line.split_once("VAR|").map(|(_, var)| var.to_string()))
        .collect()
}

// ------------------------------------- [test_select] rust_args (T-327)

/// A crate whose tests in the lib, in `tests/` and in the docs exist only
/// with the feature `x`; they and the program use `src/extra.rs`.
pub fn write_feature_demo(root: &Path) {
    write_file(
        root,
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\nx = []\n\n[[test]]\nname = \"needs_x\"\nrequired-features = [\"x\"]\n",
    );
    write_file(
        root,
        "src/lib.rs",
        "#[cfg(feature = \"x\")]\npub mod extra;\n\n#[cfg(all(test, feature = \"x\"))]\nmod tests {\n    #[test]\n    fn uses_extra() { assert_eq!(crate::extra::two(), 2); }\n}\n",
    );
    write_file(
        root,
        "src/extra.rs",
        "/// ```\n/// assert_eq!(demo::extra::two(), 2);\n/// ```\npub fn two() -> i32 { 2 }\n",
    );
    write_file(
        root,
        "src/main.rs",
        "#[cfg(feature = \"x\")]\nmod tool;\n\nfn main() {\n    #[cfg(feature = \"x\")]\n    tool::go();\n}\n",
    );
    write_file(root, "src/tool.rs", "pub fn go() { println!(\"x\"); }\n");
    write_file(
        root,
        "tests/needs_x.rs",
        "#[test]\nfn uses_extra() { assert_eq!(demo::extra::two(), 2); }\n",
    );
}

// ------------------------------ what a build depends on (T-399)

/// Those of `paths` that lie below `root`, relative to it with `/`.
pub fn below(root: &Path, paths: &BTreeSet<PathBuf>) -> BTreeSet<String> {
    paths
        .iter()
        .filter_map(|path| path.strip_prefix(root).ok())
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect()
}

pub fn names(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(ToString::to_string).collect()
}
