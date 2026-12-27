//! Shared helpers of the `select_completeness_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use phase::select::trace::tracer;
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

pub fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Runs `program args` in `dir` and fails the test when it fails: phase
/// refuses every command until `todo` and `dossier` are initialized (DEC-012).
pub fn init_tool(dir: &Path, program: &str, args: &[&str]) {
    let output = Command::new(program)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap_or_else(|err| panic!("{program} must be installed to run phase: {err}"));
    assert!(
        output.status.success(),
        "{program} {args:?} failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

pub fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, content).expect("write file");
}

/// Why the real tracer cannot be used, `None` when it works.
pub fn tracer_problem() -> Option<String> {
    tracer().check().err()
}

/// True when `python -m pytest` works.
pub fn pytest_works() -> bool {
    Command::new("python")
        .args(["-m", "pytest", "--version"])
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|output| output.status.success())
}

/// Prints the skip note and returns true when a Python case cannot run.
pub fn skip_python(case: &str) -> bool {
    if !pytest_works() {
        eprintln!("skipping {case}: `python -m pytest` is not available");
        return true;
    }
    skip_tracer(case)
}

/// Prints the skip note and returns true when the tracer does not work.
pub fn skip_tracer(case: &str) -> bool {
    if let Some(problem) = tracer_problem() {
        eprintln!("skipping {case}: the tracer of this system does not work ({problem})");
        return true;
    }
    false
}

/// A temporary git repository that `phase test-changed` runs in.
pub struct Repo {
    pub dir: TempDir,
}

impl Repo {
    /// A repository with `files` committed.
    pub fn new(files: &[(&str, &str)]) -> Self {
        let dir = TempDir::new().expect("tempdir");
        let root = dir.path();
        new_repo(
            root,
            &[
                ("user.email", "test@example.com"),
                ("user.name", "Test User"),
            ],
        );
        init_tool(root, "todo", &["init"]);
        init_tool(root, "dossier", &["init", "--code", "CMP"]);
        write(
            root,
            ".gitignore",
            "__pycache__/\n.pytest_cache/\ntarget/\n",
        );
        for (rel, content) in files {
            write(root, rel, content);
        }
        Self { dir }
    }

    /// A repository with a Python project: a `src/` folder with `data.py`,
    /// the one test file `tests/<test_file>` and a docs file no test reads.
    pub fn python(test_file: &str, test_source: &str, extra: &[(&str, &str)]) -> Self {
        let test_rel = format!("tests/{test_file}");
        let mut files = vec![
            (
                "pyproject.toml",
                "[tool.pytest.ini_options]\ntestpaths = [\"tests\"]\n",
            ),
            ("src/data.py", "VALUE = 1\n"),
            ("docs/notes.txt", "notes v1\n"),
            (test_rel.as_str(), test_source),
        ];
        files.extend_from_slice(extra);
        let repo = Self::new(&files);
        repo.commit();
        repo
    }

    /// A repository with a Cargo package whose one integration test embeds
    /// `tests/data.txt` with `include_str!`.
    pub fn cargo() -> Self {
        let repo = Self::new(&[
            (
                "Cargo.toml",
                "[package]\nname = \"completeness\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\ndoctest = false\n",
            ),
            (
                "src/lib.rs",
                "pub fn one() -> i32 {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn one_is_one() {\n        assert_eq!(super::one(), 1);\n    }\n}\n",
            ),
            (
                "tests/data_test.rs",
                "#[test]\nfn data_is_not_empty() {\n    assert!(!include_str!(\"data.txt\").trim().is_empty());\n}\n",
            ),
            ("tests/data.txt", "first\n"),
        ]);
        // Cargo writes Cargo.lock on first use; make it exist up front so it
        // is not a change between two runs.
        let output = Command::new("cargo")
            .arg("generate-lockfile")
            .current_dir(repo.root())
            .output()
            .expect("run cargo");
        assert!(
            output.status.success(),
            "cargo generate-lockfile failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        repo.commit();
        repo
    }

    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    pub fn commit(&self) {
        git(self.root(), &["add", "."]);
        git(self.root(), &["commit", "-m", "initial commit"]);
    }

    pub fn write(&self, rel: &str, content: &str) {
        write(self.root(), rel, content);
    }

    /// Runs `phase --json --dir <repo> test-changed <args>` with the extra
    /// environment `env`; returns the exit code and the JSON envelope.
    pub fn phase(&self, args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, Value) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_phase"));
        command
            .arg("--json")
            .arg("--dir")
            .arg(self.root())
            .arg("test-changed")
            .args(args)
            // The nested cargo of a Rust case builds in the repository.
            .env_remove("CARGO_TARGET_DIR")
            // Not the queue of this PC: other tests and projects are in it.
            .env("PHASE_QUEUE_DIR", self.root().join(".git/queue"))
            .stdin(Stdio::null());
        for (name, value) in env {
            command.env(name, value);
        }
        let output = command.output().expect("run phase");
        let envelope: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "stdout is not JSON ({error}): {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code(), envelope)
    }

    /// `phase test-changed`: runs the selected units and asserts that the
    /// run passed, traced, and ran `unit`.
    pub fn run_and_expect_pass(&self, unit: &str, env: &[(&str, &str)]) {
        let (code, envelope) = self.phase(&[], env);
        let data = &envelope["data"];
        assert_eq!(code, Some(0), "run should pass: {envelope}");
        assert_eq!(
            data["traced"], true,
            "the run must be traced (a real tracer): {envelope}"
        );
        assert!(
            selected(&envelope).iter().any(|id| id == unit),
            "{unit} should have run: {envelope}"
        );
        let passed = data["results"]
            .as_array()
            .expect("results array")
            .iter()
            .any(|result| result["id"] == unit && result["passed"] == true);
        assert!(passed, "{unit} should have passed: {envelope}");
    }

    /// `phase test-changed --dry-run`: the ids it would run.
    pub fn dry_run(&self, env: &[(&str, &str)]) -> Vec<String> {
        let (code, envelope) = self.phase(&["--dry-run"], env);
        assert_eq!(code, Some(0), "dry run should succeed: {envelope}");
        assert_eq!(
            envelope["data"]["traced"], true,
            "the selection must be traced: {envelope}"
        );
        selected(&envelope)
    }

    /// Asserts that `--dry-run` would run exactly `unit`.
    pub fn expect_selected(&self, unit: &str, what: &str, env: &[(&str, &str)]) {
        let ids = self.dry_run(env);
        assert!(
            ids.iter().any(|id| id == unit),
            "{what}: {unit} should be selected, got {ids:?}"
        );
    }

    /// Asserts that `--dry-run` would run nothing.
    pub fn expect_nothing_selected(&self, what: &str, env: &[(&str, &str)]) {
        let (_, envelope) = self.phase(&["--dry-run"], env);
        let ids = selected(&envelope);
        assert!(
            ids.is_empty(),
            "{what}: nothing should be selected, got {ids:?}: {envelope}"
        );
    }

    /// The whole completeness cycle for one unit: run it traced, check that
    /// nothing is selected, `change` the world, check that the unit is
    /// selected, run it again and check that nothing is selected.
    pub fn completeness(
        &self,
        unit: &str,
        change: impl FnOnce(&Repo),
        env_before: &[(&str, &str)],
        env_after: &[(&str, &str)],
    ) {
        self.run_and_expect_pass(unit, env_before);
        self.expect_nothing_selected("right after the first passing run", env_before);

        change(self);
        self.expect_selected(unit, "after the change", env_after);

        self.run_and_expect_pass(unit, env_after);
        self.expect_nothing_selected("after the unit ran again", env_after);
    }
}

/// The ids of `data.selected`.
pub fn selected(envelope: &Value) -> Vec<String> {
    envelope["data"]["selected"]
        .as_array()
        .unwrap_or_else(|| panic!("data.selected is not an array: {envelope}"))
        .iter()
        .map(|item| item["id"].as_str().expect("unit id").to_string())
        .collect()
}
