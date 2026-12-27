//! Integration tests for the Python import graph (T-182).

#[path = "support/select_python.rs"]
mod support;

use phase::git::Repo;
use phase::select::python::PythonGraph;

use phase::select::{
    Deps, FileUniverse, PassStore, Project, Stack, StackGraph, TestList, digest, select,
};
use std::collections::BTreeMap;
use std::fs;
use std::process::Command;
use support::*;
use tempfile::TempDir;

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
