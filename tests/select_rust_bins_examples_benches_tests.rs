//! Integration tests for the Rust import graph (`src/select/rust.rs`, T-180).

#[path = "support/select_rust.rs"]
mod support;

use phase::select::StackGraph;
use phase::select::rust::RustGraph;
use support::*;

#[test]
fn bins_with_macro_hidden_or_no_tests_get_units_unless_test_is_false() {
    let tmp = tempfile::tempdir().unwrap();
    let project = discover_one(
        tmp.path(),
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "demo"
version = "0.1.0"
edition = "2024"
autobins = false

[[bin]]
name = "hidden"
path = "src/bin/hidden.rs"

[[bin]]
name = "plain"
path = "src/bin/plain.rs"

[[bin]]
name = "notest"
path = "src/bin/notest.rs"
test = false
"#,
            ),
            ("src/lib.rs", "pub mod used;\npub mod unused;\n"),
            ("src/used.rs", "pub fn val() -> i32 { 1 }\n"),
            ("src/unused.rs", "pub fn other() -> i32 { 2 }\n"),
            (
                "src/bin/hidden.rs",
                "macro_rules! declare {\n    ($name:ident) => {\n        mod $name;\n    };\n}\ndeclare!(checks);\nfn main() { let _ = demo::used::val(); }\n",
            ),
            (
                "src/bin/checks.rs",
                "#[cfg(test)]\nmod tests {\n    #[test]\n    fn hidden_test() {}\n}\n",
            ),
            ("src/bin/plain.rs", "fn main() {}\n"),
            (
                "src/bin/notest.rs",
                "fn main() {}\n#[test]\nfn skipped() {}\n",
            ),
        ],
    );

    let hidden = find_unit(&project, "rust:demo:bin:hidden");
    assert_eq!(hidden.run.kind, "bin");
    assert_eq!(hidden.run.target, "hidden");
    let hidden_deps = expect_files(hidden);
    assert!(hidden_deps.contains("src/bin/hidden.rs"));
    assert!(hidden_deps.contains("src/lib.rs"));
    assert!(hidden_deps.contains("src/used.rs"));
    assert!(!hidden_deps.contains("src/unused.rs"));

    let plain = find_unit(&project, "rust:demo:bin:plain");
    assert_eq!(plain.run.kind, "bin");
    assert_eq!(plain.run.target, "plain");
    let plain_deps = expect_files(plain);
    assert!(plain_deps.contains("src/bin/plain.rs"));
    assert!(!plain_deps.contains("src/unused.rs"));

    assert!(
        !unit_ids(&project).contains(&"rust:demo:bin:notest"),
        "bin with test = false must get no unit: {:?}",
        unit_ids(&project)
    );
    assert!(
        !unit_ids(&project).contains(&"rust:demo:bin:checks"),
        "helper module must not be a bin: {:?}",
        unit_ids(&project)
    );
}

#[test]
fn targets_whose_required_features_are_not_enabled_get_no_unit() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let universe = write_crate(
        root,
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "gated"
version = "0.1.0"
edition = "2024"

[features]
default = ["base"]
base = ["inner"]
inner = []
extra = []

[[bin]]
name = "needs_inner"
path = "src/bin/needs_inner.rs"
required-features = ["inner"]

[[bin]]
name = "needs_extra"
path = "src/bin/needs_extra.rs"
required-features = ["extra"]

[[bin]]
name = "needs_both"
path = "src/bin/needs_both.rs"
required-features = ["inner", "extra"]

[[test]]
name = "it_extra"
required-features = ["extra"]

[[example]]
name = "ex_extra"
test = true
required-features = ["extra"]

[[bench]]
name = "bench_extra"
test = true
required-features = ["extra"]
"#,
            ),
            ("src/bin/needs_inner.rs", "fn main() {}\n"),
            ("src/bin/needs_extra.rs", "fn main() {}\n"),
            ("src/bin/needs_both.rs", "fn main() {}\n"),
            ("tests/it_extra.rs", "#[test]\nfn t() {}\n"),
            ("examples/ex_extra.rs", "fn main() {}\n"),
            ("benches/bench_extra.rs", "#[test]\nfn b() {}\n"),
        ],
    );

    let discover_ids = |args: &[&str]| -> Vec<String> {
        let projects = RustGraph::new(strings(args))
            .discover(&universe, root)
            .unwrap();
        assert_eq!(projects.len(), 1);
        projects[0].units.iter().map(|u| u.id.clone()).collect()
    };

    // Default features turn on `base` -> `inner` only.
    assert_eq!(discover_ids(&[]), strings(&["rust:gated:bin:needs_inner"]));

    // Without default features no target has all required features.
    assert!(discover_ids(&["--no-default-features"]).is_empty());

    // Turning on `extra` on top of default features enables all six targets.
    assert_eq!(
        discover_ids(&["--features", "extra"]),
        strings(&[
            "rust:gated:bench:bench_extra",
            "rust:gated:bin:needs_both",
            "rust:gated:bin:needs_extra",
            "rust:gated:bin:needs_inner",
            "rust:gated:example:ex_extra",
            "rust:gated:test:it_extra",
        ])
    );

    // Without default features, `--features extra` enables only the `extra`-only targets.
    assert_eq!(
        discover_ids(&["--no-default-features", "-Fextra"]),
        strings(&[
            "rust:gated:bench:bench_extra",
            "rust:gated:bin:needs_extra",
            "rust:gated:example:ex_extra",
            "rust:gated:test:it_extra",
        ])
    );

    // `--all-features` enables every target even alongside `--no-default-features`.
    assert_eq!(
        discover_ids(&["--no-default-features", "--all-features"]),
        strings(&[
            "rust:gated:bench:bench_extra",
            "rust:gated:bin:needs_both",
            "rust:gated:bin:needs_extra",
            "rust:gated:bin:needs_inner",
            "rust:gated:example:ex_extra",
            "rust:gated:test:it_extra",
        ])
    );
}

#[test]
fn package_qualified_feature_enables_only_its_workspace_member() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let universe = write_crate(
        root,
        &[
            (
                "Cargo.toml",
                "[workspace]\nmembers = [\"crates/one\", \"crates/two\"]\nresolver = \"2\"\n",
            ),
            (
                "crates/one/Cargo.toml",
                "[package]\nname = \"one\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[features]\nx = []\n\n[[bin]]\nname = \"one_bin\"\npath = \"src/main.rs\"\nrequired-features = [\"x\"]\n",
            ),
            ("crates/one/src/main.rs", "fn main() {}\n"),
            (
                "crates/two/Cargo.toml",
                "[package]\nname = \"two\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[features]\nx = []\n\n[[bin]]\nname = \"two_bin\"\npath = \"src/main.rs\"\nrequired-features = [\"x\"]\n",
            ),
            ("crates/two/src/main.rs", "fn main() {}\n"),
        ],
    );

    let projects = RustGraph::new(strings(&["--features", "one/x"]))
        .discover(&universe, root)
        .unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(unit_ids(&projects[0]), ["rust:one:bin:one_bin"]);
}

#[test]
fn optional_dependency_feature_follows_weak_and_strong_dep_syntax() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let universe = write_crate(
        root,
        &[
            (
                "Cargo.toml",
                r#"[package]
name = "app"
version = "0.1.0"
edition = "2024"

[workspace]
exclude = ["opt"]

[dependencies]
opt = { path = "opt", optional = true }

[features]
strong = ["opt/sub"]
weak = ["opt?/sub"]

[[bin]]
name = "needs_opt"
path = "src/main.rs"
required-features = ["opt"]
"#,
            ),
            ("src/main.rs", "fn main() {}\n"),
            (
                "opt/Cargo.toml",
                "[package]\nname = \"opt\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[features]\nsub = []\n",
            ),
            ("opt/src/lib.rs", "pub fn ok() {}\n"),
        ],
    );

    let discover_ids = |args: &[&str]| -> Vec<String> {
        let projects = RustGraph::new(strings(args))
            .discover(&universe, root)
            .unwrap();
        assert_eq!(projects.len(), 1);
        projects[0].units.iter().map(|u| u.id.clone()).collect()
    };

    assert!(discover_ids(&[]).is_empty());
    assert!(discover_ids(&["--features", "weak"]).is_empty());
    assert_eq!(
        discover_ids(&["--features", "strong"]),
        strings(&["rust:app:bin:needs_opt"])
    );
    assert_eq!(
        discover_ids(&["--features", "opt"]),
        strings(&["rust:app:bin:needs_opt"])
    );
    assert_eq!(
        discover_ids(&["--features", "opt/sub"]),
        strings(&["rust:app:bin:needs_opt"])
    );
}

#[test]
fn discover_for_rule_omits_libraries_and_bins_without_visible_tests() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let universe = write_crate(
        root,
        &[
            (
                "Cargo.toml",
                &format!("{}\n[lib]\ndoctest = false\n", package_manifest("plain")),
            ),
            ("src/lib.rs", "pub fn ok() {}\n"),
            ("src/main.rs", "fn main() {}\n"),
        ],
    );

    let graph = RustGraph::default();
    let all = graph.discover(&universe, root).unwrap();
    assert_eq!(
        unit_ids(&all[0]),
        ["rust:plain:bin:plain", "rust:plain:lib"]
    );

    let for_rule = graph.discover_for_rule(&universe, root).unwrap();
    assert!(for_rule[0].units.is_empty(), "{:?}", for_rule[0].units);
}
