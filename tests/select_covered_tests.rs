//! Which task checks a run of `phase test-changed` covered
//! (`src/select/covered.rs`, T-386, DEC-087).

#[path = "support/select_rust.rs"]
mod support;

use phase::select::covered::{Proof, passed_units};
use phase::select::js::NODE_KIND;
use phase::select::rust::RustGraph;
use phase::select::{
    Choice, Deps, LeftOutTarget, Project, Reason, RunSpec, Selection, Stack, StackGraph, TestUnit,
    UnitResult,
};
use std::collections::{BTreeMap, BTreeSet};
use support::*;
use tempfile::TempDir;

const TEST: &str = "#[test]\nfn works() {}\n";
const LIB_WITH_TESTS: &str = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn works() {}\n}\n";

/// A finished run in a temporary folder. Every unit passed, except `failed`.
struct Run {
    dir: TempDir,
    projects: Vec<Project>,
    failed: Option<&'static str>,
    without_unit: BTreeSet<&'static str>,
    rust_args: Vec<String>,
    python_runner: Option<&'static str>,
    js_runner: Option<&'static str>,
}

impl Run {
    fn new(dir: TempDir, projects: Vec<Project>) -> Self {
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
    fn cargo(files: &[(&str, &str)]) -> Self {
        let dir = TempDir::new().unwrap();
        let universe = write_crate(dir.path(), files);
        let projects = RustGraph::default()
            .discover(&universe, dir.path())
            .unwrap();
        Self::new(dir, projects)
    }

    fn proof(&self) -> Proof<'_> {
        Proof {
            root: self.dir.path(),
            projects: &self.projects,
            passed: self
                .projects
                .iter()
                .flat_map(unit_ids)
                .filter(|id| Some(*id) != self.failed)
                .collect(),
            without_unit: self.without_unit.clone(),
            rust_args: &self.rust_args,
            python_runner: self.python_runner,
            js_runner: self.js_runner,
        }
    }

    /// The ids of the units that `command` runs, sorted, also as `covers` sees it.
    fn units(&self, command: &str) -> Option<Vec<String>> {
        let proof = self.proof();
        let units = proof
            .units_of(command)
            .map(|units| units.iter().map(|unit| unit.id.clone()).collect());
        assert_eq!(proof.covers(command), units.is_some(), "{command}");
        units.map(|units: BTreeSet<String>| units.into_iter().collect())
    }

    #[track_caller]
    fn assert_units(&self, command: &str, expected: &[&str]) {
        assert_eq!(self.units(command), Some(strings(expected)), "{command}");
    }

    #[track_caller]
    fn assert_refused(&self, commands: &[&str]) {
        for command in commands {
            assert_eq!(self.units(command), None, "{command}");
        }
    }
}

/// Package `app` in the root, with `core-lib` as a second member.
fn workspace() -> Run {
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

const APP: [&str; 6] = [
    "rust:app:bin:app",
    "rust:app:doc",
    "rust:app:lib",
    "rust:app:lib:a::tests",
    "rust:app:test:a_test",
    "rust:app:test:b_test",
];
const CORE: [&str; 3] = [
    "rust:core-lib:doc",
    "rust:core-lib:lib",
    "rust:core-lib:lib:tests",
];

#[test]
fn every_form_of_cargo_test_names_its_units() {
    let run = workspace();
    let [bin, _, lib, module, a, b] = APP;
    let everything = [APP.as_slice(), &CORE].concat();

    run.assert_units("cargo test -p app --test a_test", &[a]);
    run.assert_units(
        "cargo test --package app --test=a_test --test b_test",
        &[a, b],
    );
    run.assert_units("cargo test --package=app --lib", &[lib, module]);
    run.assert_units("cargo test --bin app --lib", &[bin, lib, module]);
    run.assert_units("cargo test -p core-lib", &CORE);
    run.assert_units("cargo test -p app -p core-lib", &everything);
    run.assert_units("cargo test --workspace", &everything);
    run.assert_units(
        "cargo test --workspace --lib",
        &[lib, module, CORE[1], CORE[2]],
    );
    // Without a package cargo takes the one of the folder.
    run.assert_units("cargo test", &APP);
    run.assert_units("cd crates/core && cargo test", &CORE);
    run.assert_units("cd ./crates/core/; cargo test -p app --test a_test", &[a]);
    run.assert_units("cd crates/core && cargo test --workspace", &everything);
    // Several calls, and quotes that only hold a word together.
    run.assert_units(
        "cargo test --test a_test&&cargo test -p core-lib ; cargo test --test \"b_test\"",
        &[a, b, CORE[0], CORE[1], CORE[2]],
    );
}

#[test]
fn a_cargo_call_with_anything_else_is_refused() {
    let run = workspace();
    run.assert_refused(&[
        // Only some of the tests of a target.
        "cargo test a_is_positive",
        "cargo test --lib a::",
        "cargo test --lib a",
        "cargo test --test a_test works",
        "cargo test --test a_test -- --ignored",
        "cargo test --test a_test -- works",
        // Other options and targets.
        "cargo test --release",
        "cargo test --all-features",
        "cargo test --manifest-path crates/core/Cargo.toml",
        "cargo test --tests",
        "cargo test --doc",
        "cargo test --all",
        "cargo test --test 'a_*'",
        "cargo test --lib=app",
        "cargo test -p",
        "cargo test -p --lib",
        "cargo test --workspace -p app",
        // Nothing of this name has a unit.
        "cargo test --test missing",
        "cargo test --bin missing",
        "cargo test -p missing",
        "cargo test -p app@0.1.0",
        // Named, cargo also runs a target with `test = false`, which has no unit.
        "cargo test --workspace --test a_test",
        "cargo test -p app -p core-lib --bin app",
    ]);
}

#[test]
fn a_check_with_another_program_or_shell_syntax_is_refused() {
    let run = workspace();
    run.assert_refused(&[
        "",
        ";",
        "cargo",
        "cargo build && cargo test",
        "cargo test && cargo clippy",
        "cargo nextest run",
        "cargo +nightly test",
        "cargo test &&",
        "cargo test ;; cargo test",
        "cargo test || true",
        "cargo test | tee log.txt",
        "cargo test & cargo test",
        "cargo test > log.txt",
        "(cargo test)",
        "`cargo test`",
        "$(cargo test)",
        "$env:CI=1; cargo test",
        "CI=1 cargo test",
        "cargo test --test $NAME",
        "cargo test --test %NAME%",
        "cargo test # all",
        "cargo test\ncargo test",
        "\"cargo\" test",
        "cargo test --test \"a_test",
        "cargo test --test \"\"",
        "cargo test --test a\"_test\"",
        "cargo test --test \"$NAME\"",
        "bash -c \"cargo test\"",
        "manual: run cargo test and look",
    ]);
}

#[test]
fn only_one_cd_into_a_folder_of_the_repository_is_understood() {
    let run = workspace();
    run.assert_refused(&[
        "cd crates/core",
        "cd && cargo test",
        "cd - && cargo test",
        "cd / && cargo test",
        "cd /crates/core && cargo test",
        "cd C:/other && cargo test",
        "cd .. && cargo test",
        "cd crates/../crates/core && cargo test",
        "cd crates/core && cd ../.. && cargo test",
        "cargo test && cd crates/core && cargo test",
        // No crate, and one that is no member of the workspace.
        "cd crates && cargo test",
        "cd crates && cargo test -p app",
        "cd vendor/app && cargo test",
        "cd vendor/app && cargo test -p app",
    ]);
}

#[test]
fn the_options_must_be_the_rust_args() {
    let mut run = workspace();
    run.rust_args = strings(&["--all-features", "--profile", "ci"]);

    let a = [APP[4]];
    run.assert_units("cargo test --all-features --profile ci --test a_test", &a);
    run.assert_units("cargo test --test a_test --profile=ci --all-features", &a);
    run.assert_refused(&[
        "cargo test --test a_test",
        "cargo test --all-features --test a_test",
        "cargo test --all-features --profile dev --test a_test",
        "cargo test --all-features --profile ci --locked --test a_test",
    ]);
}

#[test]
fn a_workspace_without_a_package_runs_every_member_unless_it_names_default_ones() {
    let manifest = |rest: &str| format!("[workspace]\nmembers = [\"a\", \"b\"]\n{rest}");
    let run = |manifest: &str| {
        Run::cargo(&[
            ("Cargo.toml", manifest),
            ("a/Cargo.toml", &package_manifest("a")),
            ("a/src/lib.rs", LIB_WITH_TESTS),
            ("b/Cargo.toml", &package_manifest("b")),
            ("b/src/lib.rs", LIB_WITH_TESTS),
        ])
    };
    let libs = [
        "rust:a:lib",
        "rust:a:lib:tests",
        "rust:b:lib",
        "rust:b:lib:tests",
    ];

    run(&manifest("")).assert_units("cargo test --lib", &libs);

    let mut run = run(&manifest("default-members = [\"a\"]\n"));
    run.assert_refused(&["cargo test --lib", "cargo test"]);
    run.assert_units("cargo test --workspace --lib", &libs);
    run.assert_units("cargo test -p a --lib", &libs[..2]);

    // Another package may turn on the feature of a target that phase left out.
    run.projects[0].left_out_targets.push(LeftOutTarget {
        package: "b".to_string(),
        target: "extra".to_string(),
        features: strings(&["extra"]),
    });
    run.assert_refused(&["cargo test --workspace", "cargo test -p b --test extra"]);
    run.assert_units("cargo test -p a --lib", &libs[..2]);
    run.assert_units("cargo test -p b --lib", &libs[2..]);
}

// ---------------------------------------------- Vitest, Jest and their runners

const PY: &str = "def test_it():\n    pass\n";
const VITEST: &str = r#"{"devDependencies":{"vitest":"^5.0.0"}}"#;

impl Run {
    /// Adds a project in `dir` with its config file and its test files.
    fn add(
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
        });
        self
    }

    /// One project each with pytest, Vitest and Jest.
    fn files() -> Self {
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

#[test]
fn vitest_and_jest_name_the_units_that_their_filters_take() {
    let run = Run::files();
    let b = "js:web/src/b.test.ts";
    run.assert_units("cd web && vitest run src/b.test.ts", &[b]);
    run.assert_units("cd web; pnpm exec vitest run ./src/b.test.ts", &[b]);
    run.assert_units(
        "cd web && npx vitest run 'my b.test.ts'",
        &["js:web/my b.test.ts"],
    );
    // The file is a filter, which also takes the second one. For Jest it is a
    // pattern, in which a dot is any character.
    let both = ["js:web/src/a.test.ts", "js:web/src/a.test.tsx"];
    run.assert_units("cd web && npx vitest run src/a.test.ts", &both);
    run.assert_units("cd old && npx jest b.test.js", &["js:old/b.test.js"]);
    let both = ["js:old/a-test.js", "js:old/a.test.js"];
    run.assert_units("cd old && npx jest a.test.js", &both);
}

#[test]
fn a_call_of_vitest_or_jest_with_anything_else_is_refused() {
    Run::files().assert_refused(&[
        "cd web && npx vitest run",
        "cd web && npx vitest run src",
        "cd web && npx vitest run my b.test.ts",
        "cd web && npx vitest src/b.test.ts",
        "cd web && npx vitest run --project unit src/b.test.ts",
        "cd web && npx --yes vitest run src/b.test.ts",
        "cd web && pnpm test src/b.test.ts",
        "npx vitest run web/src/b.test.ts",
        // The other of the two runners.
        "cd web && npx jest src/b.test.ts",
        "cd old && npx vitest run b.test.js",
    ]);
}

#[test]
fn a_configured_runner_must_be_a_plain_call_of_the_program() {
    let mut run = Run::files();
    let (python, js) = (
        "pytest tests/test_a.py",
        "cd web && npx vitest run src/b.test.ts",
    );
    for (python_runner, js_runner) in [
        ("uv run pytest", "pnpm exec vitest"),
        (r".venv\Scripts\python.exe -m pytest", "vitest"),
    ] {
        run.python_runner = Some(python_runner);
        run.js_runner = Some(js_runner);
        assert!(run.units(python).is_some(), "{python_runner}");
        assert!(run.units(js).is_some(), "{js_runner}");
    }
    for (python_runner, js_runner) in [
        ("uv run pytest -m fast", "npx vitest --project unit"),
        (
            "python scripts/run.py pytest",
            "node scripts/run.mjs vitest",
        ),
    ] {
        run.python_runner = Some(python_runner);
        run.js_runner = Some(js_runner);
        run.assert_refused(&[python, js]);
    }
}

#[test]
fn a_file_that_the_runner_may_judge_in_another_way_is_refused() {
    let mut run = Run::files();
    run.without_unit = BTreeSet::from(["vendor/src/b.test.ts"]);
    run.assert_refused(&["cd web && npx vitest run src/b.test.ts"]);
    // `node --test` ran this one.
    run.projects[1].units[2].run.kind = NODE_KIND.to_string();
    run.assert_refused(&["cd old && npx jest b.test.js"]);
}

// ------------------------------------------------------------- what has passed

#[test]
fn a_failed_unit_leaves_every_check_that_names_it_open() {
    let mut run = workspace();
    run.failed = Some("rust:app:lib:a::tests");
    let proof = run.proof();

    for open in [
        "cargo test",
        "cargo test --lib",
        "cargo test --workspace",
        "cargo test --test a_test && cargo test --lib",
    ] {
        assert!(!proof.covers(open), "{open}");
    }
    assert!(proof.covers("cargo test --test a_test"));
    assert!(proof.covers("cargo test -p core-lib"));
}

#[test]
fn a_unit_counts_when_it_passed_or_is_unchanged_since_its_last_pass() {
    let choice = |id: &str, reason: Reason| Choice {
        id: id.to_string(),
        stack: Stack::Rust,
        project_dir: String::new(),
        reason,
        inputs: BTreeMap::new(),
        toolchain: String::new(),
        digest: String::new(),
    };
    let sha = "0123456789abcdef".to_string();
    let selection = Selection {
        selected: ["ran", "failed", "no-result"]
            .map(|id| choice(id, Reason::All))
            .to_vec(),
        skipped: vec![
            choice("unchanged", Reason::Unchanged { sha: sha.clone() }),
            choice("never-passed", Reason::NoHistoryUnchanged { since: sha }),
        ],
    };
    let result = |id: &str, passed| UnitResult {
        id: id.to_string(),
        passed,
        seconds: 1.0,
    };

    assert_eq!(
        passed_units(&selection, &[result("ran", true), result("failed", false)]),
        BTreeSet::from(["ran", "unchanged"])
    );
}
