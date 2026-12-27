//! Integration tests for the Python import graph (T-182).

#[path = "support/select_python.rs"]
mod support;

use phase::select::python::PythonGraph;

use phase::select::{Deps, Stack, StackGraph};
use support::*;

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
