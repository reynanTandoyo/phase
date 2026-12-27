//! Completeness tests for traced test selection (M25, T-209): every way a

#[path = "support/select_completeness.rs"]
mod support;

use serde_json::Value;
use support::*;

/// The environment variable the environment case changes.
const MODE_VAR: &str = "COMPLETENESS_MODE";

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
