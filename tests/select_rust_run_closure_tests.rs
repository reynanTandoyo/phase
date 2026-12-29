//! The inputs of one package in the output of a cargo call for several (T-456).
//! No test here starts cargo: its output and its files are written by hand.

#[path = "support/select_rust_run.rs"]
mod support;

use phase::select::rust_run::{BuildReport, PackageGraph, RustBuild};
use phase::select::{FileUniverse, TestUnit};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::env::consts::EXE_SUFFIX;
use std::path::Path;
use support::*;
use tempfile::TempDir;

fn id(name: &str) -> String {
    format!("path+file:///w/{name}#0.1.0")
}

/// One entry of `resolve.nodes[].deps`; the kind `null` is a normal dependency.
fn dep(name: &str, kinds: &[Value]) -> Value {
    let kinds: Vec<Value> = kinds
        .iter()
        .map(|kind| json!({"kind": kind, "target": null}))
        .collect();
    json!({"name": name, "pkg": id(name), "dep_kinds": kinds})
}

/// `cargo metadata` for the packages `a`, `b`, `low` and `mid`: `a` uses `low`,
/// `b` uses `low` and (in its build script) `mid`, the tests of `low` use `b`.
fn metadata() -> Value {
    let nodes = [
        ("a", vec![dep("low", &[json!(null)])]),
        (
            "b",
            vec![
                dep("low", &[json!("dev"), json!(null)]),
                dep("mid", &[json!("build")]),
            ],
        ),
        ("low", vec![dep("b", &[json!("dev")])]),
        ("mid", vec![]),
    ];
    let ids: Vec<String> = nodes.iter().map(|(name, _)| id(name)).collect();
    let packages: Vec<Value> = nodes
        .iter()
        .map(|(name, _)| json!({"name": name, "id": id(name)}))
        .collect();
    let nodes: Vec<Value> = nodes
        .iter()
        .map(|(name, deps)| json!({"id": id(name), "deps": deps}))
        .collect();
    json!({"packages": packages, "workspace_members": ids, "resolve": {"nodes": nodes}})
}

fn graph() -> PackageGraph {
    PackageGraph::read(&metadata())
}

/// Writes the file `file` of `package` with its dep-info, which lists `source`;
/// returns the message of cargo about it.
fn artifact(
    root: &Path,
    package: &str,
    (kind, name, test): (&str, &str, bool),
    file: &str,
    source: &str,
) -> String {
    let file = format!("target/debug/{file}");
    let (stem, extension) = file.rsplit_once('.').unwrap_or((&file, ""));
    let stem = stem.replace("deps/lib", "deps/");
    write_file(root, &file, "");
    write_file(root, source, "");
    write_file(root, &format!("{package}/Cargo.toml"), "");
    write_file(root, &format!("{stem}.d"), &format!("{file}: {source}\n"));
    let path = root.join(&file);
    let executable = (extension != "rlib").then_some(&path);
    json!({
        "reason": "compiler-artifact",
        "package_id": id(package),
        "manifest_path": root.join(package).join("Cargo.toml"),
        "target": {"kind": [kind], "name": name},
        "profile": {"test": test},
        "filenames": [path],
        "executable": executable,
    })
    .to_string()
}

/// The output of one build of the lib tests of `a`, `b` and `low`, where `b` has
/// the program `tool` and `mid` a build script.
fn output(root: &Path) -> String {
    let mut lines = Vec::new();
    for name in ["low", "mid"] {
        let file = format!("deps/lib{name}-1.rlib");
        let source = format!("{name}/src/lib.rs");
        lines.push(artifact(root, name, ("lib", name, false), &file, &source));
    }
    let script = format!("build/mid-1/build-script-build{EXE_SUFFIX}");
    let target = ("custom-build", "build-script-build", false);
    lines.push(artifact(root, "mid", target, &script, "mid/build.rs"));
    let run = "target/debug/build/mid-2";
    write_file(root, "mid/gen.txt", "");
    write_file(
        root,
        &format!("{run}/output"),
        "cargo:rerun-if-changed=gen.txt\n",
    );
    let out = root.join(run).join("out");
    lines.push(
        json!({
            "reason": "build-script-executed",
            "package_id": id("mid"),
            "linked_paths": [format!("native={}", out.display())],
            "env": [["MID", "1"]],
            "out_dir": out,
        })
        .to_string(),
    );
    let tool = format!("tool{EXE_SUFFIX}");
    let target = ("bin", "tool", false);
    lines.push(artifact(root, "b", target, &tool, "b/src/main.rs"));
    // The programs of the other packages stand before that of `a`.
    for name in ["low", "b", "a"] {
        let file = format!("deps/{name}-2{EXE_SUFFIX}");
        let source = format!("{name}/src/tests.rs");
        lines.push(artifact(root, name, ("lib", name, true), &file, &source));
    }
    lines.join("\n")
}

/// `package/target name` of every artifact, with `*` for a test program.
fn artifact_names(report: &BuildReport) -> Vec<String> {
    let name = |id: &str| {
        id.trim_end_matches("#0.1.0")
            .rsplit('/')
            .next()
            .map(String::from)
    };
    report
        .artifacts
        .iter()
        .map(|found| {
            let mark = if found.test { "*" } else { "" };
            format!("{}/{}{mark}", name(&found.package_id).unwrap(), found.name)
        })
        .collect()
}

const ALL: [&str; 7] = [
    "low/low",
    "mid/mid",
    "mid/build-script-build",
    "b/tool",
    "low/low*",
    "b/b*",
    "a/a*",
];

#[test]
fn dev_dependencies_count_only_for_the_package_itself() {
    let graph = graph();
    let closure = |name: &str| graph.closure(&id(name));
    let ids = |names: &[&str]| -> BTreeSet<String> { names.iter().map(|name| id(name)).collect() };
    for (name, expected) in [
        ("a", ids(&["a", "low"])),
        ("b", ids(&["b", "low", "mid"])),
        ("low", ids(&["low", "b", "mid"])),
        ("mid", ids(&["mid"])),
    ] {
        let found = closure(name).unwrap();
        assert_eq!(
            found,
            expected.iter().map(String::as_str).collect(),
            "{name}"
        );
    }
    assert_eq!(closure("other"), None);
}

#[test]
fn a_package_gets_only_the_inputs_of_what_it_uses() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let report = BuildReport::read(&output(root));
    let units = ["a", "b"].map(|name| make_unit(&format!("rust:{name}:lib"), "lib", name, ""));
    let project = demo_project(units.to_vec());
    let mut build = RustBuild::default();
    for name in ["a", "b"] {
        let universe = FileUniverse::default();
        build.add_package(root, &project, &universe, name, &report, &graph());
    }
    let inputs = |unit: &TestUnit| {
        let inputs = build.unit_inputs(unit);
        assert_eq!(inputs.untraceable, None);
        inputs
    };
    let [a, b] = [&units[0], &units[1]].map(inputs);

    let program = |name: &str| root.join(format!("target/debug/deps/{name}-2{EXE_SUFFIX}"));
    assert_eq!(a.executable, Some(program("a")));
    assert_eq!(b.executable, Some(program("b")));
    let of_a = [
        "Cargo.lock",
        "Cargo.toml",
        "a/Cargo.toml",
        "a/src/tests.rs",
        "low/Cargo.toml",
        "low/src/lib.rs",
    ];
    assert_eq!(below(root, &a.files), names(&of_a));
    let of_b = [
        "Cargo.lock",
        "Cargo.toml",
        "b/Cargo.toml",
        "b/src/main.rs",
        "b/src/tests.rs",
        "low/Cargo.toml",
        "low/src/lib.rs",
        "mid/Cargo.toml",
        "mid/build.rs",
        "mid/gen.txt",
        "mid/src/lib.rs",
    ];
    assert_eq!(below(root, &b.files), names(&of_b));

    // The build script of `mid`: its folder and its library folder.
    let out = root.join("target/debug/build/mid-2/out");
    let profile = root.join("target/debug");
    let deps = profile.join("deps");
    assert!(a.out_dirs.is_empty(), "{:?}", a.out_dirs);
    assert_eq!(a.library_dirs, [profile.clone(), deps.clone()]);
    assert_eq!(b.out_dirs, BTreeSet::from([out.clone()]));
    assert_eq!(b.library_dirs, [out, profile, deps]);
}

#[test]
fn the_messages_of_a_package_keep_their_order() {
    let tmp = TempDir::new().unwrap();
    let report = BuildReport::read(&output(tmp.path()));
    assert_eq!(artifact_names(&report), ALL);
    for (name, artifacts, scripts) in [
        ("a", vec![ALL[0], ALL[6]], 0),
        ("b", vec![ALL[0], ALL[1], ALL[2], ALL[3], ALL[5]], 1),
        ("low", ALL[..5].to_vec(), 1),
    ] {
        let part = report.of_package(&graph(), name);
        assert_eq!(artifact_names(&part), artifacts, "{name}");
        assert_eq!(part.scripts.len(), scripts, "{name}");
    }
}

#[test]
fn an_unknown_id_keeps_everything() {
    let tmp = TempDir::new().unwrap();
    let report = BuildReport::read(&output(tmp.path()));
    // `cargo metadata` failed, or does not list the package.
    assert_eq!(report.of_package(&PackageGraph::default(), "a"), report);
    assert_eq!(report.of_package(&graph(), "other"), report);

    // Without `low` the closure of `a` is not known; without `mid` it is, but the
    // graph is not that of the build. The test programs of others never count.
    for missing in ["low", "mid"] {
        let mut metadata = metadata();
        let nodes = metadata["resolve"]["nodes"].as_array_mut().unwrap();
        nodes.retain(|node| node["id"] != json!(id(missing)));
        let part = report.of_package(&PackageGraph::read(&metadata), "a");
        let expected = [ALL[0], ALL[1], ALL[2], ALL[3], ALL[6]];
        assert_eq!(artifact_names(&part), expected, "{missing}");
        assert_eq!(part.scripts, report.scripts, "{missing}");
    }
}
