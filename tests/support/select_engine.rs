//! Shared helpers of the `select_engine_*` tests.

#![allow(dead_code)]

use phase::select::store::{PassStore, TracedPassInput};
use phase::select::trace::{ABS_PREFIX, DigestContext, Observation, digest_all};
use phase::select::{
    Deps, FileUniverse, Project, RunSpec, Stack, TestUnit, default_ignore, select,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

pub const SHA_A: &str = "aaaaaaaa11111111aaaaaaaa11111111aaaaaaaa";

pub const SHA_B: &str = "bbbbbbbb22222222bbbbbbbb22222222bbbbbbbb";

pub const AT: &str = "2026-12-16T20:00:00Z";

pub fn files(paths: &[&str]) -> Deps {
    Deps::Files(paths.iter().map(|p| (*p).to_string()).collect())
}

pub fn unit(id: &str, project_dir: &str, deps: Deps) -> TestUnit {
    TestUnit {
        id: id.to_string(),
        stack: Stack::Rust,
        project_dir: project_dir.to_string(),
        run: RunSpec {
            kind: "test".to_string(),
            package: "demo".to_string(),
            target: id.to_string(),
            args: Vec::new(),
        },
        deps,
    }
}

pub fn project(dir: &str, units: Vec<TestUnit>, global: &[&str]) -> Project {
    Project {
        dir: dir.to_string(),
        stack: Stack::Rust,
        units,
        global_files: global.iter().map(|p| (*p).to_string()).collect(),
        toolchain: "rustc 1.89.0 (29483883e 2025-08-04)".to_string(),
        left_out_targets: Vec::new(),
        workspace_features: Default::default(),
        workspace_features_unknown: None,
    }
}

/// The standard fake repository: one Rust project at the root.
pub fn base_universe() -> BTreeMap<String, String> {
    [
        ("Cargo.toml", "c1"),
        ("Cargo.lock", "l1"),
        ("src/lib.rs", "lib1"),
        ("src/a.rs", "a1"),
        ("src/b.rs", "b1"),
        ("tests/a_tests.rs", "ta1"),
        ("tests/b_tests.rs", "tb1"),
        ("tests/all_tests.rs", "tall1"),
        ("tests/fixtures/data.json", "fx1"),
        ("README.md", "r1"),
        ("TODO.md", "todo1"),
        ("DOSSIER/decisions/DEC-001.yaml", "d1"),
        ("scripts/tool.py", "py1"),
    ]
    .into_iter()
    .map(|(p, b)| (p.to_string(), b.to_string()))
    .collect()
}

pub fn universe(map: &BTreeMap<String, String>) -> FileUniverse {
    FileUniverse::from_entries(map.clone())
}

pub fn base_projects() -> Vec<Project> {
    vec![project(
        "",
        vec![
            unit(
                "rust:demo:test:b_tests",
                "",
                files(&["src/lib.rs", "src/b.rs", "tests/b_tests.rs"]),
            ),
            unit(
                "rust:demo:test:a_tests",
                "",
                files(&["src/lib.rs", "src/a.rs", "tests/a_tests.rs"]),
            ),
            unit("rust:demo:test:all_tests", "", Deps::Global),
        ],
        &["Cargo.toml", "Cargo.lock"],
    )]
}

pub fn ignore() -> Vec<String> {
    default_ignore(&["TODO.md".to_string(), "DOSSIER/".to_string()])
}

pub fn store_in(dir: &Path) -> PassStore {
    PassStore::empty(dir.join("test-select").join("passes.json"))
}

/// Selects everything and records every unit as passed at `sha`.
pub fn pass_all(projects: &[Project], universe: &FileUniverse, store: &mut PassStore, sha: &str) {
    let selection = select(projects, universe, &ignore(), &[], store, true);
    for choice in &selection.selected {
        store.record_result(choice, true, sha, AT);
    }
}

pub fn selected(projects: &[Project], universe: &FileUniverse, store: &PassStore) -> Vec<String> {
    select(projects, universe, &ignore(), &[], store, false)
        .selected
        .iter()
        .map(|c| c.id.clone())
        .collect()
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Phase Test",
            "-c",
            "user.email=phase@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

// ---------------------------------------------------------------------------
// Pass store v2 and traced selection (M25, T-199)
// ---------------------------------------------------------------------------

pub fn py_unit(id: &str, project_dir: &str, test_file: &str, deps: Deps) -> TestUnit {
    TestUnit {
        id: id.to_string(),
        stack: Stack::Python,
        project_dir: project_dir.to_string(),
        run: RunSpec {
            kind: "file".to_string(),
            package: String::new(),
            target: test_file.to_string(),
            args: Vec::new(),
        },
        deps,
    }
}

pub fn py_project(dir: &str, units: Vec<TestUnit>, global: &[&str]) -> Project {
    Project {
        dir: dir.to_string(),
        stack: Stack::Python,
        units,
        global_files: global.iter().map(|p| (*p).to_string()).collect(),
        toolchain: "Python 3.13.0".to_string(),
        left_out_targets: Vec::new(),
        workspace_features: Default::default(),
        workspace_features_unknown: None,
    }
}

pub fn init_traced_repo() -> (tempfile::TempDir, tempfile::TempDir, std::path::PathBuf) {
    let repo_dir = tempfile::tempdir().unwrap();
    let root = repo_dir.path();
    git(root, &["init", "-q"]);
    git(root, &["config", "core.autocrlf", "false"]);
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("tests")).unwrap();
    fs::create_dir_all(root.join("fixtures")).unwrap();
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("src/used.py"), "X = 1\n").unwrap();
    fs::write(root.join("src/unused.py"), "Y = 1\n").unwrap();
    fs::write(root.join("tests/test_a.py"), "import used\n").unwrap();
    fs::write(root.join("fixtures/a.json"), "{}\n").unwrap();
    fs::write(root.join("docs/data.txt"), "note\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "init"]);

    let outside_dir = tempfile::tempdir().unwrap();
    let outside_file = outside_dir.path().join("external.cfg");
    fs::write(&outside_file, "v1\n").unwrap();

    (repo_dir, outside_dir, outside_file)
}

pub fn record_traced_py_pass(
    root: &Path,
    outside_file: &Path,
    project: &Project,
    unit: &TestUnit,
    env: &str,
    store: &mut PassStore,
) -> (FileUniverse, String) {
    let uni = FileUniverse::from_git(root).unwrap();
    let abs_outside = format!("{ABS_PREFIX}{}", outside_file.display());
    let obs_list = [
        Observation::Read("tests/test_a.py".to_string()),
        Observation::Read("src/used.py".to_string()),
        Observation::Listed("fixtures".to_string()),
        Observation::Absent("config.local.json".to_string()),
        Observation::Read(abs_outside.clone()),
    ];
    let ctx = DigestContext::new(root, &uni);
    let observations = digest_all(obs_list.iter(), &ctx).unwrap();
    store.record_traced_result(
        TracedPassInput {
            unit,
            toolchain: &project.toolchain,
            universe: &uni,
            observations,
            env: env.to_string(),
            untraceable: None,
            executable: None,
        },
        true,
        SHA_A,
        AT,
    );
    (uni, abs_outside)
}

pub fn bump_mtime(path: &Path, secs: u64) {
    let mtime = fs::metadata(path).unwrap().modified().unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(mtime + Duration::from_secs(secs))
        .unwrap();
}
