//! Integration tests for the Rust import graph (`src/select/rust.rs`, T-180).

#[path = "support/select_rust.rs"]
mod support;

use phase::select::rust::RustGraph;
use phase::select::{Project, StackGraph};
use support::*;

// ----------------- features that other packages turn on (T-393)

/// The package `app` with the feature `outer` that turns on `inner`, a test
/// that needs `inner` and one that needs `unused`, then `rest`.
fn gated_app(resolver: &str, rest: &str) -> String {
    format!(
        r#"[package]
name = "app"
version = "0.1.0"
edition = "2021"

[workspace]
resolver = "{resolver}"
exclude = ["helper", "deep"]

[features]
outer = ["inner"]
inner = []
unused = []

[[test]]
name = "gated"
required-features = ["inner"]

[[test]]
name = "never"
required-features = ["unused"]

{rest}"#
    )
}

/// The ids of the test targets of [`gated_app`] with `extra` files, as both
/// discoveries give them.
fn gated_ids(manifest: &str, extra: &[(&str, &str)], lock: bool, args: &[&str]) -> Vec<String> {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut files = vec![
        ("Cargo.toml", manifest),
        ("src/lib.rs", "pub fn ok() {}\n"),
        ("tests/gated.rs", "#[test]\nfn t() {}\n"),
        ("tests/never.rs", "#[test]\nfn t() {}\n"),
    ];
    files.extend_from_slice(extra);
    let universe = write_crate(root, &files);
    if lock {
        let output = std::process::Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(root)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    let graph = RustGraph::new(strings(args));
    let test_ids = |projects: Vec<Project>| -> Vec<String> {
        let app = projects.into_iter().find(|p| p.dir.is_empty()).unwrap();
        app.units
            .into_iter()
            .map(|unit| unit.id)
            .filter(|id| id.contains(":test:"))
            .collect()
    };
    let ids = test_ids(graph.discover(&universe, root).unwrap());
    let for_rule = test_ids(graph.discover_for_rule(&universe, root).unwrap());
    assert_eq!(ids, for_rule);
    assert_eq!(root.join("Cargo.lock").exists(), lock);
    ids
}

// ----------------- files that no target reaches (T-367)

#[test]
fn files_no_target_reaches_are_global_files() {
    let tmp = tempfile::tempdir().unwrap();
    let project = discover_one(
        tmp.path(),
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "app"
version = "0.1.0"
edition = "2024"

[workspace]
exclude = ["nested"]

[features]
extra = []

[[bin]]
name = "off"
path = "src/bin/off.rs"
required-features = ["extra"]
"#,
            ),
            (
                "src/lib.rs",
                "pub mod normal;\nmacro_rules! declare { ($n:ident) => { mod $n; } }\ndeclare!(hidden);\n",
            ),
            ("src/normal.rs", "pub fn ok() {}\n"),
            ("src/hidden.rs", "pub fn ok() {}\n"),
            (
                "src/bin/tool/main.rs",
                "macro_rules! declare { ($n:ident) => { mod $n; } }\ndeclare!(secret);\nfn main() {}\n",
            ),
            ("src/bin/tool/secret.rs", "pub fn ok() {}\n"),
            ("src/bin/off.rs", "fn main() {}\n"),
            ("examples/plain.rs", "fn main() {}\n"),
            (
                "nested/Cargo.toml",
                "[package]\nname = \"nested\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            ),
            ("nested/src/stray.rs", "pub fn ok() {}\n"),
            ("nested/src/lib.rs", "pub fn ok() {}\n"),
        ],
    );

    let global = &project.global_files;
    assert!(global.contains("src/hidden.rs"), "{global:?}");
    assert!(global.contains("src/bin/tool/secret.rs"), "{global:?}");
    for reached in [
        "src/lib.rs",
        "src/normal.rs",
        "src/bin/off.rs",
        "examples/plain.rs",
        "nested/src/stray.rs",
        "nested/src/lib.rs",
    ] {
        assert!(!global.contains(reached), "{reached}: {global:?}");
    }
}

#[test]
fn a_dependency_feature_required_by_a_bin_counts_as_on() {
    let tmp = tempfile::tempdir().unwrap();
    let manifest = format!(
        "{}\n[dependencies]\ndep = {{ path = \"dep\" }}\n\n[workspace]\nexclude = [\"dep\"]\n\n[[bin]]\nname = \"needs\"\npath = \"src/main.rs\"\nrequired-features = [\"dep/feat\"]\n",
        package_manifest("app")
    );
    let universe = write_crate(
        tmp.path(),
        &[
            ("Cargo.toml", &manifest),
            ("src/main.rs", "fn main() {}\n"),
            (
                "dep/Cargo.toml",
                "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[features]\nfeat = []\n",
            ),
            ("dep/src/lib.rs", "pub fn ok() {}\n"),
        ],
    );
    let projects = RustGraph::default()
        .discover(&universe, tmp.path())
        .unwrap();
    assert_eq!(unit_ids(&projects[0]), ["rust:app:bin:needs"]);
}

#[test]
fn a_dev_dependency_on_itself_turns_on_required_features() {
    for resolver in ["1", "2"] {
        let manifest = gated_app(resolver, SELF_DEPENDENCY);
        assert_eq!(
            gated_ids(&manifest, &[], true, &[]),
            ["rust:app:test:gated"],
            "resolver {resolver}"
        );
    }
    // Options that `cargo tree` gets from phase already, or does not know.
    let manifest = gated_app("2", SELF_DEPENDENCY);
    assert_eq!(
        gated_ids(
            &manifest,
            &[],
            true,
            &["--locked", "--offline", "--jobs", "1", "-Funused"]
        ),
        ["rust:app:test:gated", "rust:app:test:never"]
    );
}

#[test]
fn a_helper_crate_turns_on_required_features() {
    let manifest = gated_app("2", "[dev-dependencies]\nhelper = { path = \"helper\" }\n");
    let direct = format!(
        "{}\n[dependencies]\napp = {{ path = \"..\", features = [\"outer\"] }}\n",
        package_manifest("helper")
    );
    let direct = [
        ("helper/Cargo.toml", direct.as_str()),
        ("helper/src/lib.rs", ""),
    ];
    assert_eq!(
        gated_ids(&manifest, &direct, true, &[]),
        ["rust:app:test:gated"]
    );

    // The helper of the helper depends on `app`.
    let helper = format!(
        "{}\n[dependencies]\ndeep = {{ path = \"../deep\" }}\n",
        package_manifest("helper")
    );
    let deep = format!(
        "{}\n[dependencies]\napp = {{ path = \"..\", features = [\"outer\"] }}\n",
        package_manifest("deep")
    );
    let indirect = [
        ("helper/Cargo.toml", helper.as_str()),
        ("helper/src/lib.rs", ""),
        ("deep/Cargo.toml", deep.as_str()),
        ("deep/src/lib.rs", ""),
    ];
    assert_eq!(
        gated_ids(&manifest, &indirect, true, &[]),
        ["rust:app:test:gated"]
    );
}

#[test]
fn a_feature_only_for_a_build_script_or_proc_macro_gives_no_unit() {
    let manifest = gated_app("2", "[dev-dependencies]\nhelper = { path = \"helper\" }\n");
    let app = "app = { path = \"..\", features = [\"outer\"] }\n";
    let build = format!(
        "{}\n[build-dependencies]\n{app}",
        package_manifest("helper")
    );
    let proc_macro = format!(
        "{}\n[lib]\nproc-macro = true\n\n[dependencies]\n{app}",
        package_manifest("helper")
    );
    for helper in [&build, &proc_macro] {
        let files = [
            ("helper/Cargo.toml", helper.as_str()),
            ("helper/src/lib.rs", ""),
            ("helper/build.rs", "fn main() {}\n"),
        ];
        assert!(gated_ids(&manifest, &files, true, &[]).is_empty());
    }
}

#[test]
fn a_dependency_of_another_platform_counts_only_with_resolver_1() {
    let other = if cfg!(windows) { "unix" } else { "windows" };
    let rest = format!(
        "[target.'cfg({other})'.dev-dependencies]\napp = {{ path = \".\", features = [\"outer\"] }}\n"
    );
    assert!(gated_ids(&gated_app("2", &rest), &[], true, &[]).is_empty());
    assert_eq!(
        gated_ids(&gated_app("1", &rest), &[], true, &[]),
        ["rust:app:test:gated"]
    );
}

#[test]
fn without_a_lock_file_the_features_of_the_package_itself_decide() {
    let manifest = gated_app("2", SELF_DEPENDENCY);
    assert!(gated_ids(&manifest, &[], false, &[]).is_empty());
    assert_eq!(
        gated_ids(&manifest, &[], false, &["--features", "outer"]),
        ["rust:app:test:gated"]
    );
}

#[test]
fn left_out_targets_are_named_with_their_missing_features() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let universe = write_crate(
        root,
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"gated\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[features]\nx = []\n\n[[bin]]\nname = \"gated_bin\"\npath = \"src/bin/gated_bin.rs\"\nrequired-features = [\"x\"]\n\n[[bin]]\nname = \"untested_bin\"\npath = \"src/bin/untested_bin.rs\"\ntest = false\nrequired-features = [\"x\"]\n\n[[test]]\nname = \"gated_it\"\nrequired-features = [\"x\"]\n",
            ),
            ("src/lib.rs", "#[test]\nfn t() {}\n"),
            ("src/bin/gated_bin.rs", "fn main() {}\n"),
            ("src/bin/untested_bin.rs", "fn main() {}\n"),
            ("tests/gated_it.rs", "#[test]\nfn t() {}\n"),
            ("tests/plain.rs", "#[test]\nfn t() {}\n"),
        ],
    );
    let left_out = |args: &[&str]| -> Vec<(String, Vec<String>)> {
        let projects = RustGraph::new(strings(args))
            .discover(&universe, root)
            .unwrap();
        projects[0]
            .left_out_targets
            .iter()
            .map(|left| (left.target.clone(), left.features.clone()))
            .collect()
    };

    assert_eq!(
        left_out(&[]),
        vec![
            ("gated_bin".to_string(), strings(&["x"])),
            ("gated_it".to_string(), strings(&["x"])),
        ]
    );
    assert!(left_out(&["--features", "x"]).is_empty());
}
