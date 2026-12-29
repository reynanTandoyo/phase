//! A finished run of `phase test-changed` for the `select_covered_*` tests. A
//! test file that uses it also declares `support/select_rust.rs` as `support`.

#![allow(dead_code)]

use crate::support::*;
use phase::select::covered::Proof;
use phase::select::rust::RustGraph;
use phase::select::{Deps, Project, RunSpec, Stack, StackGraph, TestUnit};
use std::collections::BTreeSet;
use tempfile::TempDir;

pub const TEST: &str = "#[test]\nfn works() {}\n";
pub const LIB_WITH_TESTS: &str = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn works() {}\n}\n";

/// A finished run in a temporary folder. Every unit passed, except `failed`.
pub struct Run {
    pub dir: TempDir,
    pub projects: Vec<Project>,
    pub failed: Option<&'static str>,
    pub without_unit: BTreeSet<&'static str>,
    pub rust_args: Vec<String>,
    pub python_runner: Option<&'static str>,
    pub js_runner: Option<&'static str>,
}

impl Run {
    pub fn new(dir: TempDir, projects: Vec<Project>) -> Self {
        Self {
            dir,
            projects,
            failed: None,
            without_unit: BTreeSet::new(),
            rust_args: Vec::new(),
            python_runner: None,
            js_runner: None,
        }
    }

    /// The Cargo workspace of `files`, as phase finds it.
    pub fn cargo(files: &[(&str, &str)]) -> Self {
        let dir = TempDir::new().unwrap();
        let universe = write_crate(dir.path(), files);
        let projects = RustGraph::default()
            .discover(&universe, dir.path())
            .unwrap();
        Self::new(dir, projects)
    }

    pub fn proof(&self) -> Proof<'_> {
        Proof {
            root: self.dir.path(),
            projects: &self.projects,
            passed: self
                .projects
                .iter()
                .flat_map(unit_ids)
                .filter(|id| Some(*id) != self.failed)
                .collect(),
            failed: self.failed.into_iter().collect(),
            without_unit: self.without_unit.clone(),
            rust_args: &self.rust_args,
            python_runner: self.python_runner,
            js_runner: self.js_runner,
        }
    }

    /// The ids of the units that `command` runs, sorted, also as `covers` sees it.
    pub fn units(&self, command: &str) -> Option<Vec<String>> {
        let proof = self.proof();
        let units = proof
            .units_of(command)
            .ok()
            .map(|units| units.iter().map(|unit| unit.id.clone()).collect());
        assert_eq!(proof.covers(command), units.is_some(), "{command}");
        units.map(|units: BTreeSet<String>| units.into_iter().collect())
    }

    #[track_caller]
    pub fn assert_units(&self, command: &str, expected: &[&str]) {
        assert_eq!(self.units(command), Some(strings(expected)), "{command}");
    }

    #[track_caller]
    pub fn assert_refused(&self, commands: &[&str]) {
        for command in commands {
            assert_eq!(self.units(command), None, "{command}");
        }
    }
}

/// Package `app` in the root, with `core-lib` as a second member.
pub fn workspace() -> Run {
    let manifest = format!(
        "{}\n[workspace]\nmembers = [\"crates/core\"]\nexclude = [\"vendor\"]\n",
        package_manifest("app")
    );
    Run::cargo(&[
        ("Cargo.toml", &manifest),
        ("src/lib.rs", "pub mod a;\n"),
        ("src/a.rs", LIB_WITH_TESTS),
        ("src/main.rs", "fn main() {}\n"),
        ("tests/a_test.rs", TEST),
        ("tests/b_test.rs", TEST),
        ("crates/core/Cargo.toml", &package_manifest("core-lib")),
        ("crates/core/src/lib.rs", LIB_WITH_TESTS),
        // Not a member, but with the name of one.
        ("vendor/app/Cargo.toml", &package_manifest("app")),
        ("vendor/app/src/lib.rs", LIB_WITH_TESTS),
    ])
}

pub const APP: [&str; 6] = [
    "rust:app:bin:app",
    "rust:app:doc",
    "rust:app:lib",
    "rust:app:lib:a::tests",
    "rust:app:test:a_test",
    "rust:app:test:b_test",
];
pub const CORE: [&str; 3] = [
    "rust:core-lib:doc",
    "rust:core-lib:lib",
    "rust:core-lib:lib:tests",
];

pub const PY: &str = "def test_it():\n    pass\n";
pub const VITEST: &str = r#"{"devDependencies":{"vitest":"^5.0.0"}}"#;

impl Run {
    /// Adds a project in `dir` with its config file and its test files.
    pub fn add(
        mut self,
        stack: Stack,
        dir: &str,
        config: (&str, &str),
        tests: &[(&str, &str)],
    ) -> Self {
        let path = |file: &str| format!("{dir}/{file}").trim_start_matches('/').to_string();
        for (file, text) in tests.iter().chain([&config]) {
            write_crate(self.dir.path(), &[(&path(file), text)]);
        }
        let unit = |file: &str| TestUnit {
            id: format!("{stack}:{}", path(file)),
            stack,
            project_dir: dir.to_string(),
            run: RunSpec {
                kind: "file".to_string(),
                target: if stack == Stack::Python {
                    path(file)
                } else {
                    file.to_string()
                },
                ..RunSpec::default()
            },
            deps: Deps::Global,
        };
        self.projects.push(Project {
            dir: dir.to_string(),
            stack,
            units: tests.iter().map(|(file, _)| unit(file)).collect(),
            global_files: BTreeSet::new(),
            toolchain: String::new(),
            left_out_targets: Vec::new(),
            workspace_features: Default::default(),
            workspace_features_unknown: None,
        });
        self
    }

    /// One project each with pytest, Vitest and Jest.
    pub fn files() -> Self {
        let web = [
            "src/a.test.ts",
            "src/a.test.tsx",
            "src/b.test.ts",
            "my b.test.ts",
        ];
        let old = ["a-test.js", "a.test.js", "b.test.js"].map(|file| (file, ""));
        let python = ("pyproject.toml", "");
        Self::new(TempDir::new().unwrap(), Vec::new())
            .add(
                Stack::Js,
                "web",
                ("package.json", VITEST),
                &web.map(|file| (file, "")),
            )
            .add(Stack::Js, "old", ("package.json", "{}"), &old)
            .add(Stack::Python, "", python, &[("tests/test_a.py", PY)])
    }
}
