//! Completeness tests for traced test selection (M25, T-209): every way a
//! test can reach a file is caught, with the real tracer of the OS.
//!
//! Each case builds a temporary git repository, runs `phase test-changed`
//! (the real binary, the real tracer, real `python -m pytest` or `cargo
//! test`), changes the one thing the test observed, and asserts that
//! `phase test-changed --dry-run` selects the unit; it then runs the unit
//! again and asserts that nothing is selected any more. These are the ways
//! the import graph missed (FND-026): a child process, a folder listing, a
//! lookup of a missing path, a module imported by a computed name, a file
//! read through a computed path, an environment variable and an
//! `include_str!`ed file. A change to a file no test observed selects
//! nothing.
//!
//! The Python cases skip with a printed note when `python -m pytest` does not
//! work; every case skips with a note when the tracer of this system fails
//! its check (it only exists on Windows for now).

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use phase::select::trace::tracer;
use serde_json::Value;
use tempfile::TempDir;

/// The environment variable the environment case changes.
const MODE_VAR: &str = "COMPLETENESS_MODE";

fn git(dir: &Path, args: &[&str]) {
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
fn init_tool(dir: &Path, program: &str, args: &[&str]) {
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

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, content).expect("write file");
}

/// Why the real tracer cannot be used, `None` when it works.
fn tracer_problem() -> Option<String> {
    tracer().check().err()
}

/// True when `python -m pytest` works.
fn pytest_works() -> bool {
    Command::new("python")
        .args(["-m", "pytest", "--version"])
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|output| output.status.success())
}

/// Prints the skip note and returns true when a Python case cannot run.
fn skip_python(case: &str) -> bool {
    if !pytest_works() {
        eprintln!("skipping {case}: `python -m pytest` is not available");
        return true;
    }
    skip_tracer(case)
}

/// Prints the skip note and returns true when the tracer does not work.
fn skip_tracer(case: &str) -> bool {
    if let Some(problem) = tracer_problem() {
        eprintln!("skipping {case}: the tracer of this system does not work ({problem})");
        return true;
    }
    false
}

/// A temporary git repository that `phase test-changed` runs in.
struct Repo {
    dir: TempDir,
}

impl Repo {
    /// A repository with `files` committed.
    fn new(files: &[(&str, &str)]) -> Self {
        let dir = TempDir::new().expect("tempdir");
        let root = dir.path();
        git(root, &["init", "-b", "main"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "Test User"]);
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
    fn python(test_file: &str, test_source: &str, extra: &[(&str, &str)]) -> Self {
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
    fn cargo() -> Self {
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

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn commit(&self) {
        git(self.root(), &["add", "."]);
        git(self.root(), &["commit", "-m", "initial commit"]);
    }

    fn write(&self, rel: &str, content: &str) {
        write(self.root(), rel, content);
    }

    /// Runs `phase --json --dir <repo> test-changed <args>` with the extra
    /// environment `env`; returns the exit code and the JSON envelope.
    fn phase(&self, args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, Value) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_phase"));
        command
            .arg("--json")
            .arg("--dir")
            .arg(self.root())
            .arg("test-changed")
            .args(args)
            // The nested cargo of a Rust case builds in the repository.
            .env_remove("CARGO_TARGET_DIR")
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
    fn run_and_expect_pass(&self, unit: &str, env: &[(&str, &str)]) {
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
    fn dry_run(&self, env: &[(&str, &str)]) -> Vec<String> {
        let (code, envelope) = self.phase(&["--dry-run"], env);
        assert_eq!(code, Some(0), "dry run should succeed: {envelope}");
        assert_eq!(
            envelope["data"]["traced"], true,
            "the selection must be traced: {envelope}"
        );
        selected(&envelope)
    }

    /// Asserts that `--dry-run` would run exactly `unit`.
    fn expect_selected(&self, unit: &str, what: &str, env: &[(&str, &str)]) {
        let ids = self.dry_run(env);
        assert!(
            ids.iter().any(|id| id == unit),
            "{what}: {unit} should be selected, got {ids:?}"
        );
    }

    /// Asserts that `--dry-run` would run nothing.
    fn expect_nothing_selected(&self, what: &str, env: &[(&str, &str)]) {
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
    fn completeness(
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
fn selected(envelope: &Value) -> Vec<String> {
    envelope["data"]["selected"]
        .as_array()
        .unwrap_or_else(|| panic!("data.selected is not an array: {envelope}"))
        .iter()
        .map(|item| item["id"].as_str().expect("unit id").to_string())
        .collect()
}

/// The ids of `data.skipped`.
fn skipped(envelope: &Value) -> Vec<String> {
    envelope["data"]["skipped"]
        .as_array()
        .unwrap_or_else(|| panic!("data.skipped is not an array: {envelope}"))
        .iter()
        .map(|item| item["id"].as_str().expect("unit id").to_string())
        .collect()
}

/// A Python test that reads `src/data.py` in a child Python process.
const CHILD_PROCESS_TEST: &str = r#"import pathlib
import subprocess
import sys


def test_child_process_reads_the_file_by_path():
    data = pathlib.Path(__file__).resolve().parent.parent / "src" / "data.py"
    result = subprocess.run(
        [sys.executable, "-c", "import sys; print(open(sys.argv[1]).read())", str(data)],
        capture_output=True,
        text=True,
        check=True,
    )
    assert "VALUE" in result.stdout
"#;

/// A Python test that lists `src/`.
const LISTING_TEST: &str = r#"import os
import pathlib


def test_lists_the_source_folder():
    src = pathlib.Path(__file__).resolve().parent.parent / "src"
    assert "data.py" in os.listdir(src)
"#;

/// A Python test that looks for `src/flag.txt`, which does not exist at
/// first; it passes whether the file exists or not.
const LOOKUP_TEST: &str = r#"import os
import pathlib


def test_looks_for_a_flag_file():
    flag = pathlib.Path(__file__).resolve().parent.parent / "src" / "flag.txt"
    assert os.path.exists(flag) in (True, False)
"#;

/// A Python test that imports `src/plugin_alpha.py` under a name it builds at
/// run time.
const COMPUTED_IMPORT_TEST: &str = r#"import importlib
import pathlib
import sys


def test_imports_a_module_by_a_computed_name():
    sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent / "src"))
    name = "plugin_" + "".join(["al", "pha"])
    module = importlib.import_module(name)
    assert module.LEVEL >= 1
"#;

/// A Python test that reads `src/config_v1.txt` through a path it builds at
/// run time.
const COMPUTED_PATH_TEST: &str = r#"import os


def test_reads_a_file_through_a_computed_path():
    base = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    folder = "s" + "rc"
    name = "_".join(["config", "v1"]) + ".txt"
    with open(os.path.join(base, folder, name)) as handle:
        assert handle.read().strip() != ""
"#;

/// A Python test that reads an environment variable.
const ENV_TEST: &str = r#"import os


def test_reads_an_environment_variable():
    assert os.environ.get("COMPLETENESS_MODE", "") in ("alpha", "beta")
"#;

/// A Python test that imports `src/data.py` and reads nothing under `docs/`.
const PLAIN_TEST: &str = r#"import pathlib
import sys


def test_imports_data():
    sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent / "src"))
    import data

    assert data.VALUE >= 1
"#;

#[test]
fn a_child_process_that_reads_a_file_by_path_is_caught() {
    if skip_python("child process") {
        return;
    }
    let repo = Repo::python("test_child.py", CHILD_PROCESS_TEST, &[]);
    repo.completeness(
        "python:tests/test_child.py",
        |repo| repo.write("src/data.py", "VALUE = 2\n"),
        &[],
        &[],
    );
}

#[test]
fn a_folder_listing_sees_a_file_added_to_the_folder() {
    if skip_python("folder listing") {
        return;
    }
    let repo = Repo::python("test_listing.py", LISTING_TEST, &[]);
    repo.completeness(
        "python:tests/test_listing.py",
        |repo| repo.write("src/added_later.py", "ADDED = True\n"),
        &[],
        &[],
    );
}

#[test]
fn a_lookup_of_a_missing_path_sees_the_file_created() {
    if skip_python("missing path") {
        return;
    }
    let repo = Repo::python("test_lookup.py", LOOKUP_TEST, &[]);
    repo.completeness(
        "python:tests/test_lookup.py",
        |repo| repo.write("src/flag.txt", "on\n"),
        &[],
        &[],
    );
}

#[test]
fn a_module_imported_by_a_computed_name_is_caught() {
    if skip_python("computed import") {
        return;
    }
    let repo = Repo::python(
        "test_computed_import.py",
        COMPUTED_IMPORT_TEST,
        &[("src/plugin_alpha.py", "LEVEL = 1\n")],
    );
    repo.completeness(
        "python:tests/test_computed_import.py",
        |repo| repo.write("src/plugin_alpha.py", "LEVEL = 2\n"),
        &[],
        &[],
    );
}

#[test]
fn a_file_read_through_a_computed_path_is_caught() {
    if skip_python("computed path") {
        return;
    }
    let repo = Repo::python(
        "test_computed_path.py",
        COMPUTED_PATH_TEST,
        &[("src/config_v1.txt", "setting = 1\n")],
    );
    repo.completeness(
        "python:tests/test_computed_path.py",
        |repo| repo.write("src/config_v1.txt", "setting = 2\n"),
        &[],
        &[],
    );
}

#[test]
fn a_changed_environment_variable_is_caught() {
    if skip_python("environment variable") {
        return;
    }
    let repo = Repo::python("test_env.py", ENV_TEST, &[]);
    repo.completeness(
        "python:tests/test_env.py",
        |_| {},
        &[(MODE_VAR, "alpha")],
        &[(MODE_VAR, "beta")],
    );
}

#[test]
fn a_change_to_a_file_no_test_observed_selects_nothing() {
    if skip_python("unobserved file") {
        return;
    }
    let repo = Repo::python("test_plain.py", PLAIN_TEST, &[]);
    let unit = "python:tests/test_plain.py";
    repo.run_and_expect_pass(unit, &[]);
    repo.expect_nothing_selected("right after the first passing run", &[]);

    // A tracked file and a new file in a folder nobody listed.
    repo.write("docs/notes.txt", "notes v2\n");
    repo.write("docs/more/other.txt", "another file\n");
    repo.expect_nothing_selected("after changing files no test observed", &[]);

    let (code, envelope) = repo.phase(&[], &[]);
    assert_eq!(code, Some(0), "run should pass: {envelope}");
    assert!(
        selected(&envelope).is_empty(),
        "no unit should run: {envelope}"
    );
    assert!(
        skipped(&envelope).iter().any(|id| id == unit),
        "{unit} should be skipped: {envelope}"
    );
}

#[test]
fn a_rust_test_that_includes_a_file_reruns_when_the_file_changes() {
    if skip_tracer("rust include_str") {
        return;
    }
    let repo = Repo::cargo();
    repo.completeness(
        "rust:completeness:test:data_test",
        |repo| repo.write("tests/data.txt", "second\n"),
        &[],
        &[],
    );
}
