//! Tests for what a new Python test file changes in the folders that pytest
//! lists (T-375, DEC-085): which units have code that could look into a folder,
//! and the digest of a folder without the names of other test files.

#[path = "support/new_repo.rs"]
mod new_repo;
#[path = "support/select_python.rs"]
mod support;

use phase::select::python::{PytestListings, WITHOUT_TESTS, folders_to_test};
use phase::select::trace::{DigestContext, Observation, digest_all};
use phase::select::{Deps, FileUniverse, Project, StackGraph};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use support::*;

const PLAIN: &str = "def test_it():\n    pass\n";
const A: &str = "python:tests/test_a.py";

fn projects(root: &Path, universe: &FileUniverse) -> Vec<Project> {
    graph().discover(universe, root).unwrap()
}

/// Whether the code of the unit [`A`] could look into a folder in a project with
/// `files`, when its pytest process read `read`.
fn could_look(files: &[(&str, &str)], read: &[&str]) -> bool {
    let mut all = vec![("pyproject.toml", "[project]\nname = \"demo\"\n")];
    all.extend(files);
    let (dir, universe) = write_repo(&all);
    let projects = projects(dir.path(), &universe);
    let listings = PytestListings::new(dir.path(), &universe, &projects);
    listings.could_look_into_folders(unit_by_id(&projects[0], A), read.iter().copied())
}

#[test]
fn each_word_that_lists_a_folder_marks_the_test() {
    for code in [
        "import os\nNAMES = os.listdir('.')\n",
        "import os\nNAMES = [e.name for e in os.scandir('.')]\n",
        "import pathlib\nNAMES = list(pathlib.Path('.').iterdir())\n",
        "from glob import glob\nNAMES = glob('*.py')\n",
        "import pathlib\nNAMES = list(pathlib.Path('.').rglob('*.py'))\n",
        "import os\nNAMES = list(os.walk('.'))\n",
        "import os\nNAMES = list(os.fwalk('.'))\n",
        "import pkgutil\nNAMES = list(pkgutil.iter_modules(['.']))\n",
        "import pkgutil\nNAMES = list(pkgutil.walk_packages(['.']))\n",
        // Code in an f-string or behind getattr looks like a string.
        "import os\nNAMES = f\"{os.listdir('.')}\"\n",
        "import os\nNAMES = getattr(os, 'listdir')('.')\n",
    ] {
        assert!(could_look(&[("tests/test_a.py", code)], &[]), "{code}");
    }
}

#[test]
fn other_code_does_not_mark_the_test() {
    let code = "import os\ncollect_ignore_glob = []\nwalker = globals()\nopen(os.devnull)\n";
    assert!(!could_look(&[("tests/test_a.py", code)], &[]));
    // Files that the test does not use.
    let files = [
        ("tests/test_a.py", PLAIN),
        ("tests/test_b.py", "import os\nos.listdir('.')\n"),
        ("tests/sub/conftest.py", "import os\nos.listdir('.')\n"),
        ("tools/list.py", "import os\nos.listdir('.')\n"),
        ("notes.txt", "listdir\n"),
    ];
    assert!(!could_look(&files, &["notes.txt", "missing.py"]));
}

#[test]
fn a_conftest_an_import_and_an_unknown_import_mark_the_test() {
    let lists = "import os\n\ndef names():\n    return os.listdir('.')\n";
    assert!(could_look(
        &[("tests/test_a.py", PLAIN), ("conftest.py", lists)],
        &[]
    ));
    let imported = [
        ("tests/test_a.py", "from demo import one\n"),
        ("src/demo/__init__.py", ""),
        ("src/demo/one.py", "from demo import two\n"),
        ("src/demo/two.py", lists),
    ];
    assert!(could_look(&imported, &[]));
    let unknown = [(
        "tests/test_a.py",
        "import importlib, sys\nimportlib.import_module(sys.argv[0])\n",
    )];
    assert!(could_look(&unknown, &[]));
}

#[test]
fn a_module_next_to_the_test_marks_it_when_the_trace_shows_it() {
    // pytest puts the folder of the test file on sys.path. The import graph does
    // not know that, so only the trace tells which file was imported.
    let files = [
        ("tests/test_a.py", "import helpers\n"),
        ("tests/helpers.py", "import os\nNAMES = os.listdir('.')\n"),
    ];
    assert!(!could_look(&files, &[]));
    assert!(could_look(&files, &["tests/helpers.py"]));
}

#[test]
fn the_folders_of_a_test_start_at_its_project() {
    let (dir, universe) = write_repo(&[
        ("backend/pyproject.toml", "[project]\nname = \"demo\"\n"),
        ("backend/tests/api/test_a.py", PLAIN),
    ]);
    let projects = projects(dir.path(), &universe);
    let unit = unit_by_id(&projects[0], "python:backend/tests/api/test_a.py");
    let folders = ["backend/tests/api", "backend/tests", "backend"];
    assert_eq!(folders_to_test(unit), folders);

    let mut outside = unit.clone();
    outside.run.target = "shared/test_a.py".to_string();
    assert!(folders_to_test(&outside).is_empty());
}

// ------------------------------------------------- the digest of a folder

/// A git repository with a Python project, looked at again for each digest.
struct Folder {
    dir: tempfile::TempDir,
}

impl Folder {
    fn new(files: &[(&str, &str)]) -> Self {
        let dir = tempfile::TempDir::new().unwrap();
        new_repo::new_repo(dir.path(), &[]);
        let folder = Self { dir };
        folder.write("pyproject.toml", "[project]\nname = \"demo\"\n");
        folder.write(".gitignore", "*.log\nbuild/\n");
        for (path, text) in files {
            folder.write(path, text);
        }
        folder
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// The digest of `folder` for the unit [`A`], and that of the whole listing.
    fn digests(&self, folder: &str) -> (String, String) {
        let root = self.dir.path();
        let universe = FileUniverse::from_git(root).unwrap();
        let projects = projects(root, &universe);
        let listed = Observation::Listed(folder.to_string());
        let whole = digest_all([&listed], &DigestContext::new(root, &universe)).unwrap();
        let listings = PytestListings::new(root, &universe, &projects);
        let named = listings.named_tests(unit_by_id(&projects[0], A), []);
        let names = listings.names_in(&whole).unwrap();
        (names[folder].digest(&named), whole[&listed].clone())
    }
}

#[test]
fn only_the_names_of_other_test_files_are_left_out() {
    let folder = Folder::new(&[("tests/test_a.py", PLAIN), ("tests/data.json", "{}")]);
    let (first, whole) = folder.digests("tests");
    assert!(first.starts_with(WITHOUT_TESTS), "{first}");
    assert!(!whole.starts_with(WITHOUT_TESTS), "{whole}");

    folder.write("tests/test_new.py", PLAIN);
    folder.write("tests/new_test.py", PLAIN);
    let (with_tests, new_whole) = folder.digests("tests");
    assert_eq!(with_tests, first);
    assert_ne!(new_whole, whole);

    let mut seen = BTreeSet::from([first]);
    for name in ["conftest.py", "helpers.py", "more.json", "sub/test_c.py"] {
        folder.write(&format!("tests/{name}"), "");
        assert!(seen.insert(folder.digests("tests").0), "{name}");
    }
}

#[test]
fn a_name_that_git_does_not_list_counts_unless_git_ignores_it() {
    let folder = Folder::new(&[("tests/test_a.py", PLAIN)]);
    let (first, _) = folder.digests("tests");
    folder.write("tests/run.log", "x");
    folder.write("tests/build/out.txt", "x");
    folder.write("tests/__pycache__/test_a.cpython-313.pyc", "x");
    assert_eq!(folder.digests("tests").0, first);

    // Python can import an empty folder, and git does not list it.
    fs::create_dir(folder.dir.path().join("tests/empty")).unwrap();
    let (with_empty, _) = folder.digests("tests");
    assert_ne!(with_empty, first);
    folder.write("tests/other.log", "x");
    folder.write("tests/test_new.py", PLAIN);
    assert_eq!(folder.digests("tests").0, with_empty);
}

#[test]
fn the_name_of_a_test_file_that_the_code_names_counts() {
    let code = "try:\n    import test_new\nexcept ImportError:\n    test_new = None\n";
    let folder = Folder::new(&[("tests/test_a.py", code)]);
    let (first, _) = folder.digests("tests");
    folder.write("tests/test_other.py", PLAIN);
    assert_eq!(folder.digests("tests").0, first);
    folder.write("tests/test_new.py", PLAIN);
    assert_ne!(folder.digests("tests").0, first);
}

#[test]
fn a_file_of_the_same_kind_that_has_no_unit_counts() {
    // With `testpaths` a test file outside it is a file like any other.
    let toml = "[tool.pytest.ini_options]\ntestpaths = [\"tests\"]\n";
    let folder = Folder::new(&[("tests/test_a.py", PLAIN), ("pyproject.toml", toml)]);
    let (first, _) = folder.digests("");
    folder.write("test_new.py", PLAIN);
    assert_ne!(folder.digests("").0, first);
}

#[test]
fn a_folder_that_cannot_be_read_gets_no_digest() {
    let (dir, universe) = write_repo(&[("pyproject.toml", ""), ("tests/test_a.py", PLAIN)]);
    let projects = projects(dir.path(), &universe);
    let listings = PytestListings::new(dir.path(), &universe, &projects);
    let listed = BTreeMap::from([(
        Observation::Listed("missing".to_string()),
        "absent".to_string(),
    )]);
    assert!(listings.names_in(&listed).unwrap().is_empty());
    assert!(matches!(unit_by_id(&projects[0], A).deps, Deps::Files(_)));
}
