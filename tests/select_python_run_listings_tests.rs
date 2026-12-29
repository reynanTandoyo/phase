#[path = "support/select_python_run.rs"]
mod support;

use phase::git::Repo;
use phase::runner::{RunOptions, run_shell};
use phase::select::python_run::{PythonRunner, read_listings};
use phase::select::{StackRunner, UnitCommand};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use support::*;
use tempfile::TempDir;

// ------------------------- the folders that other code lists (GitHub #78)

/// A git repository with a flat `tests` folder holding `tests/test_a.py` and
/// the traced command that runs that file with the real pytest.
struct Listing {
    dir: TempDir,
    runner: PythonRunner,
}

impl Listing {
    /// `None` when there is no pytest on this computer.
    fn new(test_a: &str) -> Option<Self> {
        let python = find_python_with_pytest()?;
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let status = Command::new("git")
            .args(["init", "-q"])
            .current_dir(root)
            .status()
            .unwrap();
        assert!(status.success());
        fs::create_dir_all(root.join("tests")).unwrap();
        fs::write(root.join("pyproject.toml"), "[tool.pytest.ini_options]\n").unwrap();
        fs::write(root.join("tests/test_a.py"), test_a).unwrap();
        Some(Self {
            dir,
            runner: PythonRunner::new(Some(format!("{python} -m pytest"))),
        })
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    /// The folder in which phase keeps the report and the listings of a unit.
    fn report_dir(&self) -> PathBuf {
        let repo = Repo::discover(self.root()).unwrap();
        repo.phase_dir().join("test-select").join("trace").join("1")
    }

    /// The command of a run of `tests/test_a.py` alone, as phase makes it for
    /// a traced unit.
    fn command(&self) -> UnitCommand {
        let unit = make_unit("", "tests/test_a.py");
        let project = make_project("", vec![unit.clone()]);
        let report_dir = self.report_dir();
        let command = self
            .runner
            .unit_command(self.root(), &project, &unit, &report_dir)
            .unwrap()
            .expect("python runs one unit alone");
        // phase empties the folder of the run after it asked for the command.
        let _ = fs::remove_dir_all(&report_dir);
        fs::create_dir_all(&report_dir).unwrap();
        command
    }

    /// Runs `tests/test_a.py` and returns the folders that the plugin noted.
    fn listed(&self) -> Option<Vec<String>> {
        let command = self.command();
        let outcome = run_shell(&command.command, &options_of(&command)).unwrap();
        assert!(outcome.success(), "{}{}", outcome.stdout, outcome.stderr);
        read_listings(&self.report_dir().join("listings.txt"))
    }
}

fn options_of(command: &UnitCommand) -> RunOptions {
    command
        .env
        .iter()
        .fold(RunOptions::new().cwd(&command.cwd), |options, (k, v)| {
            options.env(k, v)
        })
}

/// Whether `listed` names `folder`, compared as the same folder on disk.
fn lists(listed: Option<&[String]>, folder: &Path) -> bool {
    let Some(paths) = listed else {
        return false;
    };
    let folder = fs::canonicalize(folder).unwrap();
    paths
        .iter()
        .any(|path| fs::canonicalize(path).is_ok_and(|path| path == folder))
}

/// Runs a test that lists its own folder and checks that the folder is noted.
fn notes_the_tests_folder(test: &str) {
    let Some(project) = Listing::new(test) else {
        return;
    };
    let listed = project.listed();
    assert!(
        lists(listed.as_deref(), &project.root().join("tests")),
        "{listed:?}"
    );
}

#[test]
fn a_plain_test_notes_no_folder() {
    let Some(project) = Listing::new("def test_a():\n    assert True\n") else {
        return;
    };
    assert_eq!(project.listed(), Some(Vec::new()));
}

/// pytest searches `sys.path` for plugins the same way at its start, which is no
/// listing by a test.
#[test]
fn a_test_that_looks_for_installed_packages_notes_its_folder() {
    notes_the_tests_folder(
        r#"
import importlib.metadata

def test_a():
    assert list(importlib.metadata.distributions())
"#,
    );
}

#[test]
fn a_test_that_globs_its_folder_notes_it() {
    notes_the_tests_folder(
        r#"
import glob
import os

def test_a():
    assert glob.glob(os.path.join(os.path.dirname(__file__), "*.py"))
"#,
    );
}

#[test]
fn a_test_that_walks_its_folder_notes_it() {
    notes_the_tests_folder(
        r#"
import os

def test_a():
    for _ in os.walk(os.path.dirname(__file__)):
        pass
"#,
    );
}

#[test]
fn a_test_that_iterates_its_folder_notes_it() {
    notes_the_tests_folder(
        r#"
import pathlib

def test_a():
    assert list(pathlib.Path(__file__).parent.iterdir())
"#,
    );
}

#[test]
fn a_test_that_finds_modules_in_its_folder_notes_it() {
    notes_the_tests_folder(
        r#"
import os
import pkgutil

def test_a():
    assert list(pkgutil.iter_modules([os.path.dirname(__file__)]))
"#,
    );
}

#[test]
fn a_test_sees_no_listings_variable() {
    let test = r#"
import os

def test_a():
    assert "PHASE_PYTEST_LISTINGS" not in os.environ
"#;
    let Some(project) = Listing::new(test) else {
        return;
    };
    // The plugin ran and wrote its answer, though the test lists nothing.
    assert!(project.listed().is_some());
}

#[test]
fn a_run_notes_its_listings_in_its_own_folder() {
    let Some(project) = Listing::new("def test_a():\n    assert True\n") else {
        return;
    };
    let command = project.command();
    let value = command
        .env
        .iter()
        .find(|(name, _)| name == "PHASE_PYTEST_LISTINGS")
        .map(|(_, value)| PathBuf::from(value));
    assert_eq!(value, Some(project.report_dir().join("listings.txt")));
}

/// A listings file with `text` in a new folder that lives as long as the result.
fn listings_file(text: &str) -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("listings.txt");
    fs::write(&path, text).unwrap();
    (dir, path)
}

#[test]
fn a_missing_listings_file_gives_no_listing() {
    let dir = TempDir::new().unwrap();
    assert_eq!(read_listings(&dir.path().join("listings.txt")), None);
}

#[test]
fn a_file_without_ok_gives_no_listing() {
    let (_dir, path) = listings_file("");
    assert_eq!(read_listings(&path), None);
    let (_dir, path) = listings_file("no\n\"/work/tests\"\n");
    assert_eq!(read_listings(&path), None);
}

#[test]
fn an_open_folder_gives_no_listing() {
    let (_dir, path) = listings_file("ok\n\"/work/tests\"\n*\n");
    assert_eq!(read_listings(&path), None);
}

#[test]
fn a_line_that_is_no_json_string_gives_no_listing() {
    let (_dir, path) = listings_file("ok\n/work/tests\n");
    assert_eq!(read_listings(&path), None);
}

#[test]
fn ok_alone_gives_an_empty_listing() {
    let (_dir, path) = listings_file("ok\n");
    assert_eq!(read_listings(&path), Some(Vec::new()));
}

#[test]
fn paths_with_a_space_and_an_umlaut_are_read_back() {
    // json.dumps writes the umlaut as an escape; the second line has it raw.
    let (_dir, path) = listings_file(
        "ok\n\"/work/a b/tests\"\n\"/work/M\\u00fcller/tests\"\n\"/work/Mü/tests\"\n",
    );
    assert_eq!(
        read_listings(&path),
        Some(vec![
            "/work/a b/tests".to_string(),
            "/work/Müller/tests".to_string(),
            "/work/Mü/tests".to_string(),
        ])
    );
}

#[test]
fn windows_line_endings_and_backslashes_are_read_back() {
    let (_dir, path) = listings_file("ok\r\n\"C:\\\\work\\\\tests\"\r\n");
    assert_eq!(
        read_listings(&path),
        Some(vec!["C:\\work\\tests".to_string()])
    );
}
