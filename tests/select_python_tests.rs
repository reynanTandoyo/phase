//! Integration tests for the Python import graph (T-182).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use phase::cli::TestChangedArgs;
use phase::cmd::{Ctx, Report, test_changed::run_with_tracer};
use phase::error::PhaseError;
use phase::git::Repo;
use phase::runner::{RunOptions, RunOutcome};
use phase::select::python::{PythonGraph, python_version_command};
use phase::select::trace::{TraceLog, Tracer};
use phase::select::{
    Deps, FileUniverse, PassStore, Project, Stack, StackGraph, TestList, TestUnit, digest, select,
};
use serde_json::json;
use tempfile::TempDir;

/// Writes `files` into `root` and returns a [`FileUniverse`] containing them.
fn write_project(root: &Path, files: &[(&str, &str)]) -> FileUniverse {
    let mut entries = Vec::with_capacity(files.len());
    for (idx, (rel, content)) in files.iter().enumerate() {
        let full = root.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&full, content).unwrap();
        entries.push(((*rel).to_string(), format!("blob-{idx}")));
    }
    FileUniverse::from_entries(entries)
}

fn graph() -> PythonGraph {
    PythonGraph::default().with_toolchain("Python 3.12.0")
}

fn unit_by_id<'a>(project: &'a Project, id: &str) -> &'a TestUnit {
    project
        .units
        .iter()
        .find(|u| u.id == id)
        .unwrap_or_else(|| panic!("missing unit {id} in {:?}", project.units))
}

fn deps_set(unit: &TestUnit) -> BTreeSet<String> {
    match &unit.deps {
        Deps::Files(files) => files.clone(),
        Deps::Global => panic!("expected Deps::Files for {}, got Deps::Global", unit.id),
    }
}

#[test]
fn discovers_projects_outermost_wins_and_separate_siblings() {
    let tmp = tempfile::tempdir().unwrap();
    let uni = write_project(
        tmp.path(),
        &[
            ("pyproject.toml", "[project]\nname = 'root'\n"),
            ("sub/pyproject.toml", "[project]\nname = 'nested'\n"),
            ("sub/tests/test_nested.py", "def test_ok(): pass\n"),
            ("tests/test_root.py", "def test_ok(): pass\n"),
        ],
    );
    let projects = graph().discover(&uni, tmp.path()).unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].dir, "");
    assert_eq!(projects[0].stack, Stack::Python);
    let ids: Vec<&str> = projects[0].units.iter().map(|u| u.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "python:sub/tests/test_nested.py",
            "python:tests/test_root.py"
        ]
    );

    // Without a root marker, sibling projects are discovered independently.
    let tmp2 = tempfile::tempdir().unwrap();
    let uni2 = write_project(
        tmp2.path(),
        &[
            ("svc_a/setup.py", "from setuptools import setup\nsetup()\n"),
            ("svc_a/tests/test_a.py", "def test_a(): pass\n"),
            ("svc_b/pytest.ini", "[pytest]\n"),
            ("svc_b/b_test.py", "def test_b(): pass\n"),
        ],
    );
    let projects2 = graph().discover(&uni2, tmp2.path()).unwrap();
    let dirs: Vec<&str> = projects2.iter().map(|p| p.dir.as_str()).collect();
    assert_eq!(dirs, vec!["svc_a", "svc_b"]);
    assert_eq!(projects2[0].units[0].id, "python:svc_a/tests/test_a.py");
    assert_eq!(projects2[0].units[0].run.kind, "file");
    assert_eq!(projects2[0].units[0].run.target, "svc_a/tests/test_a.py");
    assert_eq!(projects2[1].units[0].id, "python:svc_b/b_test.py");
}

#[test]
fn testpaths_honored_in_pyproject_pytest_ini_setup_cfg_and_tox_ini() {
    // 1. pyproject.toml [tool.pytest.ini_options]
    let tmp = tempfile::tempdir().unwrap();
    let uni = write_project(
        tmp.path(),
        &[
            (
                "pyproject.toml",
                "[tool.pytest.ini_options]\ntestpaths = [\"unit\"]\n",
            ),
            ("unit/test_in.py", "def test_in(): pass\n"),
            ("other/test_out.py", "def test_out(): pass\n"),
            ("unit/helper.py", "X = 1\n"),
        ],
    );
    let projects = graph().discover(&uni, tmp.path()).unwrap();
    let ids: Vec<&str> = projects[0].units.iter().map(|u| u.id.as_str()).collect();
    assert_eq!(ids, vec!["python:unit/test_in.py"]);

    // 2. pytest.ini
    let tmp = tempfile::tempdir().unwrap();
    let uni = write_project(
        tmp.path(),
        &[
            (
                "pytest.ini",
                "[pytest]\ntestpaths =\n    suite_a\n    suite_b\n",
            ),
            ("suite_a/a_test.py", "def test_a(): pass\n"),
            ("suite_b/test_b.py", "def test_b(): pass\n"),
            ("ignored/test_c.py", "def test_c(): pass\n"),
        ],
    );
    let projects = graph().discover(&uni, tmp.path()).unwrap();
    let ids: Vec<&str> = projects[0].units.iter().map(|u| u.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["python:suite_a/a_test.py", "python:suite_b/test_b.py"]
    );

    // 3. setup.cfg [tool:pytest]
    let tmp = tempfile::tempdir().unwrap();
    let uni = write_project(
        tmp.path(),
        &[
            ("setup.cfg", "[tool:pytest]\ntestpaths = spec\n"),
            ("spec/test_s.py", "def test_s(): pass\n"),
            ("extra/test_e.py", "def test_e(): pass\n"),
        ],
    );
    let projects = graph().discover(&uni, tmp.path()).unwrap();
    let ids: Vec<&str> = projects[0].units.iter().map(|u| u.id.as_str()).collect();
    assert_eq!(ids, vec!["python:spec/test_s.py"]);

    // 4. tox.ini [pytest]
    let tmp = tempfile::tempdir().unwrap();
    let uni = write_project(
        tmp.path(),
        &[
            ("pyproject.toml", "[project]\nname = 'app'\n"),
            ("tox.ini", "[pytest]\ntestpaths = checks\n"),
            ("checks/test_ok.py", "def test_ok(): pass\n"),
            ("misc/test_skip.py", "def test_skip(): pass\n"),
        ],
    );
    let projects = graph().discover(&uni, tmp.path()).unwrap();
    let ids: Vec<&str> = projects[0].units.iter().map(|u| u.id.as_str()).collect();
    assert_eq!(ids, vec!["python:checks/test_ok.py"]);
}

#[test]
fn parses_all_import_forms_and_skips_comments_and_strings() {
    let tmp = tempfile::tempdir().unwrap();
    let uni = write_project(
        tmp.path(),
        &[
            ("pyproject.toml", "[project]\nname = 'demo'\n"),
            ("pkg/__init__.py", ""),
            ("pkg/sub/__init__.py", ""),
            ("pkg/sub/a.py", "from pkg.deep import leaf\n"),
            ("pkg/deep.py", "leaf = 1\n"),
            ("pkg/b.py", "B = 2\n"),
            ("pkg/c.py", "C = 3\n"),
            ("pkg/d.py", "D = 4\n"),
            ("pkg/lazy.py", "L = 5\n"),
            ("pkg/typed.py", "T = 6\n"),
            ("pkg/unused.py", "U = 7\n"),
            (
                "tests/test_imports.py",
                r#"
# import pkg.unused
"""
from pkg import unused
import pkg.unused
"""
DOC = "import pkg.unused"

from typing import TYPE_CHECKING
import pkg.sub.a as aliased
from pkg import (
    b,
    c as c_mod,
)
from pkg import \
    d

if TYPE_CHECKING:
    from pkg.typed import T

def test_lazy():
    import pkg.lazy
    assert aliased and b and c_mod and d and pkg.lazy
"#,
            ),
        ],
    );

    let projects = graph().discover(&uni, tmp.path()).unwrap();
    let unit = unit_by_id(&projects[0], "python:tests/test_imports.py");
    let deps = deps_set(unit);

    for expected in [
        "tests/test_imports.py",
        "pkg/__init__.py",
        "pkg/sub/__init__.py",
        "pkg/sub/a.py",
        "pkg/deep.py",
        "pkg/b.py",
        "pkg/c.py",
        "pkg/d.py",
        "pkg/lazy.py",
        "pkg/typed.py",
    ] {
        assert!(deps.contains(expected), "missing {expected} in {deps:?}");
    }
    assert!(
        !deps.contains("pkg/unused.py"),
        "comment/string import should not be in deps: {deps:?}"
    );
}

#[test]
fn resolves_relative_imports() {
    let tmp = tempfile::tempdir().unwrap();
    let uni = write_project(
        tmp.path(),
        &[
            ("pyproject.toml", "[project]\nname = 'rel'\n"),
            ("pkg/__init__.py", ""),
            ("pkg/common.py", "VAL = 1\n"),
            ("pkg/sub/__init__.py", ""),
            ("pkg/sub/sibling.py", "S = 2\n"),
            (
                "pkg/sub/mod.py",
                "from . import sibling\nfrom ..common import VAL\n",
            ),
            ("pkg/unrelated.py", "X = 0\n"),
            ("tests/test_rel.py", "from pkg.sub import mod\n"),
        ],
    );

    let projects = graph().discover(&uni, tmp.path()).unwrap();
    let unit = unit_by_id(&projects[0], "python:tests/test_rel.py");
    let deps = deps_set(unit);

    for expected in [
        "tests/test_rel.py",
        "pkg/__init__.py",
        "pkg/sub/__init__.py",
        "pkg/sub/mod.py",
        "pkg/sub/sibling.py",
        "pkg/common.py",
    ] {
        assert!(deps.contains(expected), "missing {expected} in {deps:?}");
    }
    assert!(!deps.contains("pkg/unrelated.py"));
}

#[test]
fn resolves_src_layout_pythonpath_and_extra_python_roots() {
    let tmp = tempfile::tempdir().unwrap();
    let uni = write_project(
        tmp.path(),
        &[
            (
                "pyproject.toml",
                "[tool.pytest.ini_options]\npythonpath = [\"custom_path\"]\n",
            ),
            ("src/mylib/__init__.py", ""),
            ("src/mylib/core.py", "CORE = 1\n"),
            ("custom_path/helper.py", "H = 2\n"),
            ("extra_root/plugin.py", "P = 3\n"),
            (
                "tests/test_roots.py",
                "import mylib.core\nimport helper\nimport plugin\n",
            ),
        ],
    );

    let g = PythonGraph::new(vec!["extra_root".to_string()], None).with_toolchain("Python 3.12.0");
    let projects = g.discover(&uni, tmp.path()).unwrap();
    let unit = unit_by_id(&projects[0], "python:tests/test_roots.py");
    let deps = deps_set(unit);

    assert!(deps.contains("src/mylib/__init__.py"));
    assert!(deps.contains("src/mylib/core.py"));
    assert!(deps.contains("custom_path/helper.py"));
    assert!(deps.contains("extra_root/plugin.py"));
}

#[test]
fn includes_conftest_chain_and_pytest_plugins() {
    let tmp = tempfile::tempdir().unwrap();
    let uni = write_project(
        tmp.path(),
        &[
            ("pyproject.toml", "[project]\nname = 'conf'\n"),
            ("shared/__init__.py", ""),
            ("shared/root_helper.py", "R = 1\n"),
            ("shared/unit_helper.py", "U = 2\n"),
            ("shared/plugin_mod.py", "from shared.plugin_dep import D\n"),
            ("shared/plugin_dep.py", "D = 3\n"),
            ("shared/other_helper.py", "O = 4\n"),
            (
                "conftest.py",
                "import shared.root_helper\npytest_plugins = [\"shared.plugin_mod\"]\n",
            ),
            ("tests/conftest.py", "# middle conftest\n"),
            ("tests/unit/conftest.py", "import shared.unit_helper\n"),
            ("tests/other/conftest.py", "import shared.other_helper\n"),
            ("tests/unit/test_one.py", "def test_one(): pass\n"),
        ],
    );

    let projects = graph().discover(&uni, tmp.path()).unwrap();
    let unit = unit_by_id(&projects[0], "python:tests/unit/test_one.py");
    let deps = deps_set(unit);

    for expected in [
        "tests/unit/test_one.py",
        "tests/unit/conftest.py",
        "tests/conftest.py",
        "conftest.py",
        "shared/__init__.py",
        "shared/root_helper.py",
        "shared/unit_helper.py",
        "shared/plugin_mod.py",
        "shared/plugin_dep.py",
    ] {
        assert!(deps.contains(expected), "missing {expected} in {deps:?}");
    }
    assert!(!deps.contains("tests/other/conftest.py"));
    assert!(!deps.contains("shared/other_helper.py"));
}

#[test]
fn resolves_mock_patch_dotted_string_literals() {
    let tmp = tempfile::tempdir().unwrap();
    let uni = write_project(
        tmp.path(),
        &[
            ("pyproject.toml", "[project]\nname = 'mockdemo'\n"),
            ("pkg/__init__.py", ""),
            ("pkg/mod.py", "def target(): return 1\n"),
            ("pkg/unused.py", "X = 0\n"),
            (
                "tests/test_mock.py",
                r#"
from unittest import mock

def test_patched():
    with mock.patch("pkg.mod.target", return_value=2):
        with mock.patch("os.path.join"):
            assert "not.a.local.module"
"#,
            ),
        ],
    );

    let projects = graph().discover(&uni, tmp.path()).unwrap();
    let unit = unit_by_id(&projects[0], "python:tests/test_mock.py");
    let deps = deps_set(unit);

    assert!(deps.contains("pkg/__init__.py"));
    assert!(deps.contains("pkg/mod.py"));
    assert!(!deps.contains("pkg/unused.py"));
}

#[test]
fn literal_and_non_literal_dynamic_imports() {
    let tmp = tempfile::tempdir().unwrap();
    let uni = write_project(
        tmp.path(),
        &[
            ("pyproject.toml", "[project]\nname = 'dyn'\n"),
            ("pkg/__init__.py", ""),
            ("pkg/one.py", "ONE = 1\n"),
            ("pkg/two.py", "TWO = 2\n"),
            (
                "tests/test_literal.py",
                r#"
import importlib
m1 = importlib.import_module("pkg.one")
m2 = __import__("pkg.two")
"#,
            ),
            (
                "tests/test_var_import_module.py",
                r#"
import importlib
name = "pkg.one"
importlib.import_module(name)
"#,
            ),
            (
                "tests/test_fstring_import_module.py",
                r#"
import importlib
sub = "one"
importlib.import_module(f"pkg.{sub}")
"#,
            ),
            (
                "tests/test_var_dunder_import.py",
                r#"
name = "pkg.two"
__import__(name)
"#,
            ),
        ],
    );

    let projects = graph().discover(&uni, tmp.path()).unwrap();
    let lit = unit_by_id(&projects[0], "python:tests/test_literal.py");
    let lit_deps = deps_set(lit);
    assert!(lit_deps.contains("pkg/__init__.py"));
    assert!(lit_deps.contains("pkg/one.py"));
    assert!(lit_deps.contains("pkg/two.py"));

    assert_eq!(
        unit_by_id(&projects[0], "python:tests/test_var_import_module.py").deps,
        Deps::Global
    );
    assert_eq!(
        unit_by_id(&projects[0], "python:tests/test_fstring_import_module.py").deps,
        Deps::Global
    );
    assert_eq!(
        unit_by_id(&projects[0], "python:tests/test_var_dunder_import.py").deps,
        Deps::Global
    );
}

#[test]
fn unresolved_local_becomes_global_and_third_party_is_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    let uni = write_project(
        tmp.path(),
        &[
            ("pyproject.toml", "[project]\nname = 'res'\n"),
            ("pkg/__init__.py", ""),
            ("pkg/real.py", "OK = True\n"),
            (
                "tests/test_third_party.py",
                "import os\nimport json\nimport requests\nfrom pkg import real\n",
            ),
            (
                "tests/test_missing_local.py",
                "import pkg.generated_at_runtime\n",
            ),
        ],
    );

    let projects = graph().discover(&uni, tmp.path()).unwrap();
    let third = unit_by_id(&projects[0], "python:tests/test_third_party.py");
    let third_deps = deps_set(third);
    assert!(third_deps.contains("pkg/__init__.py"));
    assert!(third_deps.contains("pkg/real.py"));

    let missing = unit_by_id(&projects[0], "python:tests/test_missing_local.py");
    assert_eq!(missing.deps, Deps::Global);
}

#[test]
fn global_files_toolchain_commands_and_engine_selection() {
    let tmp = tempfile::tempdir().unwrap();
    let files = [
        ("pyproject.toml", "[project]\nname = 'app'\n"),
        ("uv.lock", "version = 1\n"),
        ("requirements.txt", "pytest\n"),
        ("requirements-dev.txt", "ruff\n"),
        ("pkg/__init__.py", ""),
        ("pkg/a.py", "A = 1\n"),
        ("pkg/b.py", "B = 2\n"),
        ("tests/test_a.py", "from pkg import a\n"),
        ("tests/test_b.py", "from pkg import b\n"),
    ];
    let uni = write_project(tmp.path(), &files);
    let projects = graph().discover(&uni, tmp.path()).unwrap();
    let project = &projects[0];

    for g in [
        "pyproject.toml",
        "uv.lock",
        "requirements.txt",
        "requirements-dev.txt",
    ] {
        assert!(
            project.global_files.contains(g),
            "missing global file {g} in {:?}",
            project.global_files
        );
    }

    // Verify toolchain command derivation.
    assert_eq!(
        python_version_command(None, true),
        vec!["uv", "run", "python", "--version"]
    );
    assert_eq!(
        python_version_command(None, false),
        vec!["python", "--version"]
    );
    assert_eq!(
        python_version_command(Some("poetry run pytest -q"), false),
        vec!["poetry", "run", "python", "--version"]
    );
    assert_eq!(
        python_version_command(Some("python3 -m pytest"), false),
        vec!["python3", "--version"]
    );

    // End-to-end check with the selection engine: changing pkg/a.py selects only test_a.py.
    let mut store = PassStore::empty(tmp.path().join("passes.json"));
    let initial = select(&projects, &uni, &[], &[], &store, true);
    for choice in &initial.selected {
        store.record_result(choice, true, "11111111", "2026-12-16T21:00:00Z");
    }

    let mut modified: BTreeMap<String, String> = uni
        .iter()
        .map(|(p, b)| (p.to_string(), b.to_string()))
        .collect();
    modified.insert("pkg/a.py".to_string(), "blob-changed".to_string());
    let uni2 = FileUniverse::from_entries(modified.clone());
    let sel = select(&projects, &uni2, &[], &[], &store, false);
    assert_eq!(sel.selected_ids(), vec!["python:tests/test_a.py"]);
    assert_eq!(sel.skipped_ids(), vec!["python:tests/test_b.py"]);

    // Changing a global file selects every test in the project.
    modified.insert(
        "pkg/a.py".to_string(),
        uni.blob("pkg/a.py").unwrap().to_string(),
    );
    modified.insert("uv.lock".to_string(), "lock-v2".to_string());
    let uni3 = FileUniverse::from_entries(modified);
    let sel_global = select(&projects, &uni3, &[], &[], &store, false);
    assert_eq!(
        sel_global.selected_ids(),
        vec!["python:tests/test_a.py", "python:tests/test_b.py"]
    );
}

// ---------------------------------------------------------------------------
// Test files that only pytest knows (T-355, DEC-081)
// ---------------------------------------------------------------------------

fn write_repo(files: &[(&str, &str)]) -> (TempDir, FileUniverse) {
    let dir = TempDir::new().unwrap();
    let uni = write_project(dir.path(), files);
    (dir, uni)
}

fn requests_for(
    files: &[(&str, &str)],
    runner: Option<&str>,
) -> BTreeMap<String, BTreeMap<String, String>> {
    let (dir, uni) = write_repo(files);
    PythonGraph::new(Vec::new(), runner.map(str::to_string))
        .with_toolchain("Python 3.12.0")
        .list_requests(&uni, dir.path())
        .unwrap()
        .into_iter()
        .map(|req| (req.dir, req.inputs))
        .collect()
}

fn discover_listed(files: &[(&str, &str)], lists: &[(&str, &[&str])]) -> Vec<Project> {
    let (dir, uni) = write_repo(files);
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(status.success());
    let phase_dir = Repo::discover(dir.path()).unwrap().phase_dir();
    let mut store = PassStore::load(&phase_dir).unwrap();
    for (project_dir, paths) in lists {
        let list = TestList {
            files: paths.iter().map(ToString::to_string).collect(),
            ..TestList::default()
        };
        store.record_test_list(Stack::Python, project_dir, list);
    }
    store.save().unwrap();
    graph().discover(&uni, dir.path()).unwrap()
}

#[test]
fn list_requests_holds_names_configs_and_py_content_only_when_doctest_configured() {
    // Without any doctest option, regular .py files only contribute their names,
    // while config, lock, requirements and conftest.py files contribute content.
    let files = [
        ("pyproject.toml", "[project]\nname = 'demo'\n"),
        ("uv.lock", "version = 1\n"),
        ("requirements-dev.txt", "pytest\n"),
        ("conftest.py", "collect_ignore = []\n"),
        ("src/m.py", "def f(): return 1\n"),
        ("tests/test_a.py", "def test_a(): pass\n"),
        ("docs/guide.txt", "plain text\n"),
    ];
    let (dir, uni) = write_repo(&files);
    let reqs = graph().list_requests(&uni, dir.path()).unwrap();
    assert_eq!(reqs.len(), 1);
    let inputs = &reqs[0].inputs;
    for content_file in [
        "pyproject.toml",
        "uv.lock",
        "requirements-dev.txt",
        "conftest.py",
    ] {
        assert_eq!(
            inputs.get(content_file).map(String::as_str),
            uni.blob(content_file),
            "expected blob for {content_file}"
        );
    }
    for name_only in ["src/m.py", "tests/test_a.py", "docs/guide.txt"] {
        assert_eq!(
            inputs.get(name_only).map(String::as_str),
            Some(""),
            "expected name-only entry for {name_only}"
        );
    }

    // Doctest options configured via addopts in every config file phase reads
    // (pyproject.toml string & array, native [tool.pytest], pytest.ini, tox.ini,
    // setup.cfg) and via python_runner cause all .py files to contribute content.
    let config_cases: &[(&str, &str, Option<&str>)] = &[
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\naddopts = \"--doctest-modules\"\n",
            None,
        ),
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\naddopts = [\"-ra\", \"--doctest-modules\"]\n",
            None,
        ),
        (
            "pyproject.toml",
            "[tool.pytest]\naddopts = [\"--doctest-modules\"]\n",
            None,
        ),
        (
            "pytest.ini",
            "[pytest]\naddopts =\n    --doctest-modules\n",
            None,
        ),
        ("tox.ini", "[pytest]\naddopts = --doctest-modules\n", None),
        (
            "setup.cfg",
            "[tool:pytest]\naddopts = --doctest-modules\n",
            None,
        ),
        (
            "pyproject.toml",
            "[project]\nname = 'demo'\n",
            Some("pytest --doctest-modules"),
        ),
    ];

    for (cfg_file, cfg_content, runner) in config_cases {
        let mut case_files = vec![
            (*cfg_file, *cfg_content),
            ("src/m.py", "def f(): return 1\n"),
            ("docs/notes.txt", "notes\n"),
        ];
        if *cfg_file == "tox.ini" {
            case_files.push(("pyproject.toml", "[project]\nname = 'demo'\n"));
        }
        let asked = requests_for(&case_files, *runner);
        let root_inputs = &asked[""];
        assert!(
            !root_inputs["src/m.py"].is_empty(),
            "expected .py blob for {cfg_file} (runner={runner:?}): {root_inputs:?}"
        );
        assert_eq!(
            root_inputs["docs/notes.txt"], "",
            "non-matching .txt should stay name-only for {cfg_file}"
        );
    }

    // With --doctest-glob=*.txt (or quoted / separate-arg form), both .py files
    // and matching .txt files contribute content, while unrelated files stay name-only.
    for addopts in [
        "addopts = \"--doctest-glob=*.txt\"",
        "addopts = \"--doctest-glob='*.txt'\"",
        "addopts = [\"--doctest-glob\", \"docs/*.txt\"]",
    ] {
        let toml = format!("[tool.pytest.ini_options]\n{addopts}\n");
        let asked = requests_for(
            &[
                ("pyproject.toml", &toml),
                ("src/m.py", "X = 1\n"),
                ("docs/guide.txt", ">>> 1 + 1\n2\n"),
                ("data/config.json", "{}\n"),
            ],
            None,
        );
        let root_inputs = &asked[""];
        assert!(!root_inputs["src/m.py"].is_empty(), "{addopts}");
        assert!(!root_inputs["docs/guide.txt"].is_empty(), "{addopts}");
        assert_eq!(root_inputs["data/config.json"], "", "{addopts}");
    }

    // Changing python_runner changes the list request toolchain.
    let tc = |runner: Option<&str>| {
        PythonGraph::new(Vec::new(), runner.map(str::to_string))
            .with_toolchain("Python 3.12.0")
            .list_requests(&uni, dir.path())
            .unwrap()[0]
            .toolchain
            .clone()
    };
    assert_eq!(tc(None), tc(None));
    assert_ne!(tc(None), tc(Some("pytest -c other.ini")));
    assert!(tc(None).contains("Python 3.12.0"));
}

#[test]
fn listed_doctest_py_file_gets_normal_python_import_graph_and_python_files_work_as_today() {
    let projects = discover_listed(
        &[
            (
                "pyproject.toml",
                "[tool.pytest.ini_options]\naddopts = \"--doctest-modules\"\n",
            ),
            ("pkg/__init__.py", ""),
            ("pkg/helper.py", "def val(): return 1\n"),
            ("pkg/unused.py", "UNUSED = 0\n"),
            (
                "pkg/m.py",
                "from pkg.helper import val\n\ndef f():\n    \"\"\"\n    >>> f()\n    1\n    \"\"\"\n    return val()\n",
            ),
            ("tests/test_normal.py", "def test_ok(): assert True\n"),
        ],
        // `deleted.py` no longer exists; `tests/test_normal.py` is known by
        // `python_files` even if omitted from the stored list.
        &[("", &["pkg/m.py", "pkg/deleted.py"])],
    );
    assert_eq!(projects.len(), 1);
    let ids: Vec<&str> = projects[0].units.iter().map(|u| u.id.as_str()).collect();
    assert_eq!(ids, vec!["python:pkg/m.py", "python:tests/test_normal.py"]);

    let doc_unit = unit_by_id(&projects[0], "python:pkg/m.py");
    assert_eq!(doc_unit.run.kind, "file");
    assert_eq!(doc_unit.run.target, "pkg/m.py");
    let deps = deps_set(doc_unit);
    assert!(deps.contains("pkg/m.py"));
    assert!(deps.contains("pkg/__init__.py"));
    assert!(deps.contains("pkg/helper.py"));
    assert!(!deps.contains("pkg/unused.py"));
}

#[test]
fn listed_doctest_glob_txt_file_gets_a_unit_and_selects_on_change() {
    let files = [
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\naddopts = \"--doctest-glob=*.txt\"\n",
        ),
        ("pkg/calc.py", "def add(a, b): return a + b\n"),
        (
            "docs/guide.txt",
            ">>> from pkg.calc import add\n>>> add(1, 2)\n3\n",
        ),
    ];
    let projects = discover_listed(&files, &[("", &["docs/guide.txt"])]);
    assert_eq!(projects.len(), 1);
    let ids: Vec<&str> = projects[0].units.iter().map(|u| u.id.as_str()).collect();
    assert_eq!(ids, vec!["python:docs/guide.txt"]);

    let txt_unit = unit_by_id(&projects[0], "python:docs/guide.txt");
    assert_eq!(txt_unit.run.target, "docs/guide.txt");
    assert_eq!(txt_unit.deps, Deps::Global);

    // Selecting after a recorded pass: editing pkg/calc.py or docs/guide.txt selects it.
    let (_dir, uni) = write_repo(&files);
    let mut store = PassStore::empty(_dir.path().join("passes.json"));
    let initial = select(&projects, &uni, &[], &[], &store, true);
    for choice in &initial.selected {
        store.record_result(choice, true, "11111111", "2026-12-27T00:00:00Z");
    }
    let unchanged = select(&projects, &uni, &[], &[], &store, false);
    assert!(unchanged.selected.is_empty());

    let mut changed_py: BTreeMap<String, String> = uni
        .iter()
        .map(|(p, b)| (p.to_string(), b.to_string()))
        .collect();
    changed_py.insert("pkg/calc.py".to_string(), "blob-new".to_string());
    let uni_py = FileUniverse::from_entries(changed_py);
    let sel_py = select(&projects, &uni_py, &[], &[], &store, false);
    assert_eq!(sel_py.selected_ids(), vec!["python:docs/guide.txt"]);
}

#[test]
fn new_doctest_in_existing_py_changes_list_digest_only_when_doctest_configured() {
    let before_no_opt = [
        ("pyproject.toml", "[project]\nname = 'demo'\n"),
        ("m.py", "def f(): return 1\n"),
        ("test_a.py", "def test_a(): pass\n"),
    ];
    let after_no_opt = [
        ("pyproject.toml", "[project]\nname = 'demo'\n"),
        (
            "m.py",
            "def f():\n    '''>>> f()\n    1\n    '''\n    return 1\n",
        ),
        ("test_a.py", "def test_a(): pass\n"),
    ];
    let digest_of = |files: &[(&str, &str)]| {
        let dir = TempDir::new().unwrap();
        let entries: Vec<(String, String)> = files
            .iter()
            .map(|(rel, content)| {
                let full = dir.path().join(rel);
                if let Some(parent) = full.parent() {
                    fs::create_dir_all(parent).unwrap();
                }
                fs::write(&full, content).unwrap();
                // Deterministic content-derived blob id.
                ((*rel).to_string(), format!("blob:{content}"))
            })
            .collect();
        let uni = FileUniverse::from_entries(entries);
        let req = graph().list_requests(&uni, dir.path()).unwrap().remove(0);
        digest(&req.inputs, &req.toolchain)
    };

    assert_eq!(digest_of(&before_no_opt), digest_of(&after_no_opt));

    let before_doc = [
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\naddopts = \"--doctest-modules\"\n",
        ),
        ("m.py", "def f(): return 1\n"),
    ];
    let after_doc = [
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\naddopts = \"--doctest-modules\"\n",
        ),
        (
            "m.py",
            "def f():\n    '''>>> f()\n    1\n    '''\n    return 1\n",
        ),
    ];
    assert_ne!(digest_of(&before_doc), digest_of(&after_doc));
}

// ---------------------------------------------------------------------------
// End-to-end `phase test-changed` with a fake pytest collector (T-355)
// ---------------------------------------------------------------------------

struct PyFakeTracer {
    root: PathBuf,
}

fn split_shell_args(command: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in command.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => current.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            None => current.push(ch),
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

impl Tracer for PyFakeTracer {
    fn check(&self) -> Result<(), String> {
        Ok(())
    }

    fn run(
        &self,
        command: &str,
        _options: &RunOptions,
        _log_dir: &Path,
    ) -> Result<(RunOutcome, TraceLog), PhaseError> {
        let tokens = split_shell_args(command);
        let report = tokens
            .iter()
            .find_map(|tok| tok.strip_prefix("--junitxml="))
            .expect("junitxml arg");
        let target = tokens.last().expect("test target");
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><testsuites><testsuite name=\"pytest\"><testcase classname=\"t\" name=\"ok\" file=\"{target}\" line=\"1\" time=\"0.01\"/></testsuite></testsuites>"
        );
        if let Some(parent) = Path::new(report).parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(report, xml)?;
        let mut log = TraceLog::default();
        log.opened
            .insert(self.root.join(target).to_string_lossy().into_owned());
        Ok((
            RunOutcome {
                exit_code: 0,
                stdout: String::new(),
                stderr: String::new(),
                duration_ms: 10,
                cpu_ms: None,
                peak_memory_bytes: None,
                timed_out: false,
            },
            log,
        ))
    }
}

struct PyListFixture {
    dir: TempDir,
    tools: TempDir,
    repo: Repo,
}

impl PyListFixture {
    fn new(files: &[(&str, &str)]) -> Self {
        let dir = TempDir::new().unwrap();
        let tools = TempDir::new().unwrap();
        let root = dir.path();
        for args in [
            &["init", "-b", "main"][..],
            &["config", "user.email", "test@example.com"],
            &["config", "user.name", "Test User"],
        ] {
            assert!(
                Command::new("git")
                    .arg("-C")
                    .arg(root)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        for (rel, content) in files {
            let full = root.join(rel);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&full, content).unwrap();
        }
        let file = |name: &str| tools.path().join(name).to_string_lossy().into_owned();
        let (calls, out_file, code_file) =
            (file("calls.txt"), file("stdout.txt"), file("code.txt"));
        fs::write(&out_file, "").unwrap();
        fs::write(&code_file, "5").unwrap();
        let (script, text, start) = if cfg!(windows) {
            let text = format!(
                "@echo off\r\nif \"%~1\"==\"--version\" (\r\n  echo Python 3.12.0\r\n  exit /b 0\r\n)\r\n>>\"{calls}\" echo %*\r\nset /p CODE=<\"{code_file}\"\r\ntype \"{out_file}\"\r\nexit /b %CODE%\r\n"
            );
            ("fake_pytest.cmd", text, "")
        } else {
            let text = format!(
                "if [ \"$1\" = \"--version\" ]; then\n  echo 'Python 3.12.0'\n  exit 0\nfi\necho \"$*\" >> '{calls}'\ncat '{out_file}'\nexit \"$(cat '{code_file}')\"\n"
            );
            ("fake_pytest.sh", text, "sh ")
        };
        let script_path = tools.path().join(script);
        fs::write(&script_path, text).unwrap();
        let runner = format!("{start}\"{}\"", script_path.display());
        fs::write(
            root.join("phase.toml"),
            format!("live_check_cmd = \"true\"\n\n[test_select]\npython_runner = {runner:?}\n"),
        )
        .unwrap();
        assert!(
            Command::new("git")
                .arg("-C")
                .arg(root)
                .args(["add", "."])
                .status()
                .unwrap()
                .success()
        );
        assert!(
            Command::new("git")
                .arg("-C")
                .arg(root)
                .args(["commit", "-m", "init"])
                .status()
                .unwrap()
                .success()
        );
        let repo = Repo::discover(root).unwrap();
        Self { dir, tools, repo }
    }

    fn write(&self, rel: &str, content: &str) {
        let full = self.dir.path().join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&full, content).unwrap();
    }

    fn respond(&self, stdout: &str, exit_code: i32) {
        fs::write(self.tools.path().join("stdout.txt"), stdout).unwrap();
        fs::write(self.tools.path().join("code.txt"), exit_code.to_string()).unwrap();
    }

    /// How often pytest was asked for its test files. The short call that asks
    /// whether it can load phase's plugin does not count.
    fn asked(&self) -> usize {
        let calls = fs::read_to_string(self.tools.path().join("calls.txt")).unwrap_or_default();
        calls
            .lines()
            .filter(|line| line.contains("--collect-only"))
            .count()
    }

    fn run(&self, all: bool) -> Report {
        let root = self.repo.root().to_path_buf();
        let ctx = Ctx {
            json: true,
            dir: self.dir.path().to_path_buf(),
            quiet: true,
        };
        let args = TestChangedArgs {
            all,
            dry_run: false,
            explain: Vec::new(),
            audit: false,
            no_wait: false,
        };
        let report = run_with_tracer(&args, &ctx, &move || {
            Box::new(PyFakeTracer { root: root.clone() })
        })
        .unwrap();
        assert!(report.failed.is_none(), "{}", report.human);
        report
    }

    fn selected_ids(report: &Report) -> Vec<String> {
        report.data["selected"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_string())
            .collect()
    }
}

#[test]
fn test_changed_discovers_doctests_reasks_on_new_doctest_and_warns_on_collection_error() {
    // 1. doctest-modules + python_files as today + new doctest in a known project.
    let fx = PyListFixture::new(&[
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\naddopts = \"--doctest-modules\"\n",
        ),
        (
            "m.py",
            "def f():\n    '''>>> f()\n    1\n    '''\n    return 1\n",
        ),
        ("other.py", "def g(): return 2\n"),
        ("tests/test_a.py", "def test_a(): assert True\n"),
    ]);
    fx.respond(
        "m.py::m.f\ntests/test_a.py::test_a\n\n2 tests collected in 0.01s\n",
        0,
    );

    let first = fx.run(false);
    assert_eq!(
        PyListFixture::selected_ids(&first),
        vec!["python:m.py", "python:tests/test_a.py"]
    );
    assert_eq!(fx.asked(), 1);

    // Nothing changed -> runner is not asked again, all units skipped.
    let second = fx.run(false);
    assert!(PyListFixture::selected_ids(&second).is_empty());
    assert_eq!(fx.asked(), 1);

    // Adding a doctest to existing `other.py` (no new file name) invalidates
    // the list digest because `--doctest-modules` is configured -> re-asks pytest!
    fx.write(
        "other.py",
        "def g():\n    '''>>> g()\n    2\n    '''\n    return 2\n",
    );
    fx.respond(
        "m.py::m.f\nother.py::other.g\ntests/test_a.py::test_a\n\n3 tests collected in 0.01s\n",
        0,
    );
    let third = fx.run(false);
    assert_eq!(PyListFixture::selected_ids(&third), vec!["python:other.py"]);
    assert_eq!(fx.asked(), 2);

    // 2. Collection error (exit code 2): warning with last lines of pytest, not cached,
    //    and --all reports not_proven.
    fx.write("other.py", "def broken(:\n");
    fx.respond(
        "=== ERRORS ===\nE   SyntaxError: invalid syntax\n=== short test summary info ===\nERROR other.py\n!!! Interrupted: 1 error during collection !!!\n1 error in 0.02s\n",
        2,
    );
    let failed_list = fx.run(false);
    assert!(
        failed_list.human.contains("cannot list its test files"),
        "{}",
        failed_list.human
    );
    assert!(
        failed_list.human.contains("ERROR other.py"),
        "{}",
        failed_list.human
    );
    assert!(
        failed_list.human.contains("SyntaxError: invalid syntax"),
        "{}",
        failed_list.human
    );
    assert_eq!(fx.asked(), 3);

    // Failure is not cached -> next run asks again; --all marks not_proven.
    let all_run = fx.run(true);
    assert_eq!(fx.asked(), 4);
    assert_eq!(
        all_run.data["not_proven"],
        json!(["the python project in the repository root"])
    );
}

#[test]
fn test_changed_discovers_doctest_glob_txt_file_and_counts_stack_in_rule() {
    let fx = PyListFixture::new(&[
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\naddopts = \"--doctest-glob=*.txt\"\n",
        ),
        ("docs/guide.txt", ">>> 1 + 1\n2\n"),
        ("docs/more.txt", "plain notes\n"),
    ]);
    fx.respond(
        "docs/guide.txt::guide.txt\n\n1 test collected in 0.01s\n",
        0,
    );

    let has_python = || {
        let config = phase::config::load_discovered(fx.repo.root())
            .unwrap()
            .unwrap();
        phase::select::rule::found_stacks(fx.repo.root(), &config, |_| true)
            .unwrap()
            .iter()
            .any(|found| found.stack == Stack::Python)
    };

    assert!(!has_python());
    let first = fx.run(false);
    assert_eq!(
        PyListFixture::selected_ids(&first),
        vec!["python:docs/guide.txt"]
    );
    assert!(has_python());
    assert_eq!(fx.asked(), 1);

    // Adding a doctest to an existing matching .txt file re-asks pytest.
    fx.write("docs/more.txt", ">>> 2 + 2\n4\n");
    fx.respond(
        "docs/guide.txt::guide.txt\ndocs/more.txt::more.txt\n\n2 tests collected in 0.01s\n",
        0,
    );
    let second = fx.run(false);
    assert_eq!(
        PyListFixture::selected_ids(&second),
        vec!["python:docs/more.txt"]
    );
    assert_eq!(fx.asked(), 2);
}

#[test]
fn only_a_project_that_shows_its_use_of_pytest_is_asked() {
    let plain = ("tool/pyproject.toml", "[project]\nname = 'tool'\n");
    let source = ("tool/main.py", "print('hi')\n");
    let asked = |extra: Option<(&str, &str)>, runner: Option<&str>| {
        let files: Vec<(&str, &str)> = [plain, source].into_iter().chain(extra).collect();
        !requests_for(&files, runner).is_empty()
    };
    assert!(!asked(None, None));
    assert!(asked(None, Some("pytest")));
    for file in [
        ("tool/test_main.py", "def test_ok(): pass\n"),
        ("tool/conftest.py", ""),
        ("tool/docs/test_guide.txt", "text\n"),
        ("tool/requirements-dev.txt", "pytest>=8\n"),
        ("tool/pytest.ini", "[pytest]\n"),
    ] {
        assert!(asked(Some(file), None), "{}", file.0);
    }
}

#[test]
fn a_first_doctest_in_an_ignored_document_asks_pytest_again() {
    let fx = PyListFixture::new(&[
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\naddopts = \"--doctest-glob=docs/*.md\"\n",
        ),
        ("docs/guide.md", "plain notes\n"),
        ("tests/test_a.py", "def test_a(): assert True\n"),
    ]);
    fx.respond("tests/test_a.py::test_a\n", 0);
    fx.run(false);
    fx.run(false);
    assert_eq!(fx.asked(), 1);

    fx.write("docs/guide.md", ">>> 1 + 1\n2\n");
    fx.respond("docs/guide.md::guide.md\ntests/test_a.py::test_a\n", 0);
    let report = fx.run(false);
    assert_eq!(fx.asked(), 2);
    assert_eq!(
        PyListFixture::selected_ids(&report),
        vec!["python:docs/guide.md"]
    );
}

#[test]
fn a_runner_path_keeps_its_quotes_and_backslashes() {
    use phase::select::python::python_version_command;
    assert_eq!(
        python_version_command(Some(r#""\\srv\it's here\python.exe" -m pytest"#), false),
        [r"\\srv\it's here\python.exe", "--version"]
    );
}
