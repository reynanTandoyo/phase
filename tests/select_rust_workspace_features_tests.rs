//! Integration tests for the features that a Cargo workspace turns on in its
//! members (`src/select/rust.rs`, T-415, GitHub #67).

#[path = "support/select_rust.rs"]
mod support;

use phase::select::rust::RustGraph;
use phase::select::{Project, StackGraph};
use std::process::Command;
use support::*;

/// The features of `core` in every workspace of this file.
const CORE_FEATURES: &str = "\n[features]\nparallel = []\nextra = []\n";

/// A test target of `core` that needs `parallel`.
const GATED_TEST: &str = "\n[[test]]\nname = \"gated\"\nrequired-features = [\"parallel\"]\n";

/// Finds the workspace with `members`, each a package name and the end of its
/// manifest. Every member has an empty library, a build script and the test
/// `gated`.
fn discover(members: &[(&str, &str)], lock: bool, args: &[&str]) -> Project {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let names: Vec<&str> = members.iter().map(|(name, _)| *name).collect();
    let mut files = vec![(
        "Cargo.toml".to_string(),
        format!("[workspace]\nresolver = \"2\"\nmembers = {names:?}\n"),
    )];
    for (name, rest) in members {
        let manifest = format!("{}{rest}", package_manifest(name));
        files.push((format!("{name}/Cargo.toml"), manifest));
        files.push((format!("{name}/src/lib.rs"), String::new()));
        files.push((format!("{name}/build.rs"), "fn main() {}\n".to_string()));
        let test = "#[test]\nfn t() {}\n".to_string();
        files.push((format!("{name}/tests/gated.rs"), test));
    }
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let universe = write_crate(root, &files);
    if lock {
        let output = Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(root)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    let mut projects = RustGraph::new(strings(args))
        .discover(&universe, root)
        .unwrap();
    assert_eq!(projects.len(), 1, "{projects:?}");
    assert_eq!(root.join("Cargo.lock").exists(), lock);
    projects.remove(0)
}

/// The workspace features as `package: feature feature`.
fn named(project: &Project) -> Vec<String> {
    project
        .workspace_features
        .iter()
        .map(|(package, features)| format!("{package}: {}", features.join(" ")))
        .collect()
}

/// A dependency table `kind` with `core` and `features`.
fn on_core(kind: &str, features: &str) -> String {
    format!("\n[{kind}]\ncore = {{ path = \"../core\", features = [{features}] }}\n")
}

#[test]
fn a_dependency_with_features_turns_them_on() {
    let app = on_core("dependencies", "\"parallel\", \"extra\"");
    let project = discover(&[("app", &app), ("core", CORE_FEATURES)], true, &[]);
    assert_eq!(named(&project), ["core: extra parallel"]);
    assert_eq!(project.workspace_features_unknown, None);
    assert!(
        project
            .toolchain
            .ends_with(" workspace features core (extra, parallel)"),
        "{}",
        project.toolchain
    );
}

#[test]
fn a_dev_dependency_with_features_turns_them_on() {
    let app = on_core("dev-dependencies", "\"parallel\"");
    let project = discover(&[("app", &app), ("core", CORE_FEATURES)], true, &[]);
    assert_eq!(named(&project), ["core: parallel"]);
}

#[test]
fn a_feature_of_another_member_counts_when_it_is_on() {
    let app = format!(
        "\n[features]\nfast = [\"core/parallel\"]\n{}",
        on_core("dependencies", "")
    );
    let members = [("app", app.as_str()), ("core", CORE_FEATURES)];
    let off = discover(&members, true, &[]);
    assert!(off.workspace_features.is_empty(), "{:?}", named(&off));
    assert!(
        !off.toolchain.contains("workspace features"),
        "{}",
        off.toolchain
    );

    // `fast` itself is on through the option, not through the workspace.
    let on = discover(&members, true, &["--features", "app/fast"]);
    assert_eq!(named(&on), ["core: parallel"]);

    let app = app.replace("[features]\n", "[features]\ndefault = [\"fast\"]\n");
    let on = discover(&[("app", &app), ("core", CORE_FEATURES)], true, &[]);
    assert_eq!(named(&on), ["core: parallel"]);
}

#[test]
fn a_build_dependency_does_not_count() {
    let app = on_core("build-dependencies", "\"parallel\"");
    let project = discover(&[("app", &app), ("core", CORE_FEATURES)], true, &[]);
    assert!(
        project.workspace_features.is_empty(),
        "{:?}",
        named(&project)
    );
    assert_eq!(project.workspace_features_unknown, None);
}

#[test]
fn a_build_dependency_does_not_count_next_to_a_proc_macro() {
    // Cargo shows both copies of `core` then: the tests' and that of the build
    // script and the proc macro.
    let build = on_core("build-dependencies", "\"parallel\"");
    let makro = format!(
        "\n[lib]\nproc-macro = true\n{}",
        on_core("dependencies", "")
    );
    let members = [
        ("app", build.as_str()),
        ("core", CORE_FEATURES),
        ("makro", makro.as_str()),
    ];
    let project = discover(&members, true, &[]);
    assert!(
        project.workspace_features.is_empty(),
        "{:?}",
        named(&project)
    );

    let both = format!("{build}{}", on_core("dependencies", "\"extra\""));
    let members = [
        ("app", both.as_str()),
        ("core", CORE_FEATURES),
        ("makro", makro.as_str()),
    ];
    assert_eq!(named(&discover(&members, true, &[])), ["core: extra"]);
}

#[test]
fn a_dev_dependency_on_itself_is_no_work_of_the_workspace() {
    let core = format!(
        "{CORE_FEATURES}{GATED_TEST}{}",
        on_core("dev-dependencies", "\"parallel\"")
    );
    let app = on_core("dependencies", "\"extra\"");
    let project = discover(&[("app", &app), ("core", &core)], true, &[]);
    assert_eq!(named(&project), ["core: extra"]);
    // The features of the package itself still count for its targets.
    find_unit(&project, "rust:core:test:gated");

    let project = discover(&[("app", ""), ("core", &core)], true, &[]);
    assert!(
        project.workspace_features.is_empty(),
        "{:?}",
        named(&project)
    );
    find_unit(&project, "rust:core:test:gated");
}

#[test]
fn with_all_features_nothing_is_extra() {
    let app = on_core("dependencies", "\"parallel\"");
    let members = [("app", app.as_str()), ("core", CORE_FEATURES)];
    let project = discover(&members, true, &["--all-features"]);
    assert!(
        project.workspace_features.is_empty(),
        "{:?}",
        named(&project)
    );
    assert!(
        project
            .toolchain
            .ends_with(" rust_args [\"--all-features\"]"),
        "{}",
        project.toolchain
    );
}

#[test]
fn a_target_with_a_feature_of_the_workspace_gets_a_unit() {
    let core = format!("{CORE_FEATURES}{GATED_TEST}");
    let app = on_core("dependencies", "\"parallel\"");
    let project = discover(&[("app", &app), ("core", &core)], true, &[]);
    find_unit(&project, "rust:core:test:gated");
    assert!(
        project.left_out_targets.is_empty(),
        "{:?}",
        project.left_out_targets
    );

    let project = discover(&[("app", ""), ("core", &core)], true, &[]);
    assert!(!unit_ids(&project).contains(&"rust:core:test:gated"));
    assert_eq!(project.left_out_targets.len(), 1);
}

#[test]
fn without_a_lock_file_the_features_are_unknown() {
    let app = on_core("dependencies", "\"parallel\"");
    let project = discover(&[("app", &app), ("core", CORE_FEATURES)], false, &[]);
    assert!(project.workspace_features.is_empty());
    let reason = project.workspace_features_unknown.unwrap();
    assert!(reason.starts_with("error"), "{reason}");
    assert!(reason.contains("lock file"), "{reason}");
    assert!(!reason.contains('\n'), "{reason}");

    // No member can turn on a feature of another one, so nothing is missing.
    let project = discover(&[("app", ""), ("core", CORE_FEATURES)], false, &[]);
    assert_eq!(project.workspace_features_unknown, None);
}
