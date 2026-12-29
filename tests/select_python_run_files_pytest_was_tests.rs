#[path = "support/select_python_run.rs"]
mod support;

use phase::git::Repo;
use phase::runner::{RunOptions, run_shell};
use phase::select::python_run::PythonRunner;
use phase::select::{StackRunner, UnitCommand};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use support::*;
use tempfile::TempDir;

// ------------------------------- only the files pytest was asked to run (T-374)

/// A git repository with a flat `tests` folder and the traced command that
/// runs `tests/test_a.py` with the real pytest.
struct FlatProject {
    dir: TempDir,
    runner: PythonRunner,
}

impl FlatProject {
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
        for (file, text) in [
            ("pyproject.toml", "[tool.pytest.ini_options]\n"),
            ("README.md", "read me\n"),
            ("tests/conftest.py", "VALUE = 1\n"),
            ("tests/test_a.py", test_a),
            ("tests/test_b.py", "def test_b():\n    assert True\n"),
        ] {
            fs::write(root.join(file), text).unwrap();
        }
        Some(Self {
            dir,
            runner: PythonRunner::new(Some(format!("{python} -m pytest"))),
        })
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    /// The folder phase keeps the reports in.
    fn report_root(&self) -> PathBuf {
        let repo = Repo::discover(self.root()).unwrap();
        repo.phase_dir().join("test-select")
    }

    fn command(&self) -> UnitCommand {
        let unit = make_unit("", "tests/test_a.py");
        let project = make_project("", vec![unit.clone()]);
        let report_dir = self.report_root().join("trace").join("1");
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
}

fn options_of(command: &UnitCommand) -> RunOptions {
    command
        .env
        .iter()
        .fold(RunOptions::new().cwd(&command.cwd), |options, (k, v)| {
            options.env(k, v)
        })
}

/// The names of the files of the project that a traced run of
/// `tests/test_a.py` opened, or `None` without pytest.
#[cfg(windows)]
fn traced_files(test_a: &str) -> Option<Vec<&'static str>> {
    use phase::select::trace::Tracer;
    use phase::select::trace_windows::WindowsTracer;

    let project = FlatProject::new(test_a)?;
    let command = project.command();
    let phase_dir = TempDir::new().unwrap();
    let log_dir = TempDir::new().unwrap();
    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");
    let (outcome, log) = tracer
        .run(&command.command, &options_of(&command), log_dir.path())
        .unwrap();
    assert!(outcome.success(), "{}{}", outcome.stdout, outcome.stderr);
    assert_eq!(log.untraceable, None);
    let opened: Vec<String> = log
        .opened
        .iter()
        .map(|path| path.replace('\\', "/").to_ascii_lowercase())
        .collect();
    Some(
        [
            "/README.md",
            "/tests/conftest.py",
            "/tests/test_a.py",
            "/tests/test_b.py",
        ]
        .into_iter()
        .filter(|name| {
            let end = name.to_ascii_lowercase();
            opened.iter().any(|path| path.ends_with(&end))
        })
        .collect(),
    )
}

#[test]
fn a_run_of_one_file_loads_the_plugin_from_its_own_folder() {
    let Some(project) = FlatProject::new("def test_a():\n    assert True\n") else {
        return;
    };
    let command = project.command();
    assert!(
        command
            .command
            .contains(" -m pytest -p phase_pytest -p no:cacheprovider "),
        "{}",
        command.command
    );
    let [(name, value), (listings, _)] = command.env.as_slice() else {
        panic!("expected two variables: {:?}", command.env);
    };
    assert_eq!(name, "PYTHONPATH");
    assert_eq!(listings, "PHASE_PYTEST_LISTINGS");
    let folder = std::env::split_paths(value).next().unwrap();
    assert_eq!(folder, project.report_root().join("pytest-plugin"));
    assert!(folder.join("phase_pytest.py").is_file());
    // The question whether pytest can load it leaves no answer file behind.
    let left: Vec<_> = fs::read_dir(project.report_root())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".answer"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_pytest_that_cannot_load_the_plugin_runs_as_before() {
    let Some(python) = find_python_with_pytest() else {
        return;
    };
    let Some(mut project) = FlatProject::new("def test_a():\n    assert True\n") else {
        return;
    };
    // `-E` makes Python ignore PYTHONPATH, so it does not find the plugin.
    project.runner = PythonRunner::new(Some(format!("{python} -E -m pytest")));
    let command = project.command();
    assert!(!command.command.contains("phase_pytest"), "{command:?}");
    assert!(command.env.is_empty(), "{command:?}");
    let outcome = run_shell(&command.command, &options_of(&command)).unwrap();
    assert!(outcome.success(), "{}{}", outcome.stdout, outcome.stderr);
}

#[test]
fn a_test_and_its_programs_see_the_environment_without_the_plugin() {
    let test = r#"
import os, subprocess, sys

def test_a():
    assert os.environ.get("PYTHONPATH") == os.environ.get("EXPECTED_PYTHONPATH")
    assert not [p for p in sys.path if "pytest-plugin" in p]
    code = "import sys; print(sys.path)"
    out = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True)
    assert out.returncode == 0 and "pytest-plugin" not in out.stdout
"#;
    let Some(project) = FlatProject::new(test) else {
        return;
    };
    let command = project.command();
    let plugin = std::env::split_paths(&command.env[0].1).next().unwrap();

    for inherited in [None, Some(vec!["one"]), Some(vec!["one", "two"])] {
        let mut folders = vec![plugin.clone()];
        let mut options = RunOptions::new()
            .cwd(&command.cwd)
            .unset("EXPECTED_PYTHONPATH");
        if let Some(names) = &inherited {
            let own: Vec<_> = names.iter().map(|name| project.root().join(name)).collect();
            options = options.env("EXPECTED_PYTHONPATH", std::env::join_paths(&own).unwrap());
            folders.extend(own);
        }
        let options = options.env("PYTHONPATH", std::env::join_paths(folders).unwrap());
        let outcome = run_shell(&command.command, &options).unwrap();
        assert!(
            outcome.success(),
            "{inherited:?}: {}{}",
            outcome.stdout,
            outcome.stderr
        );
    }
}

#[test]
fn a_named_folder_is_still_collected_whole() {
    let Some(project) = FlatProject::new("def test_a():\n    assert True\n") else {
        return;
    };
    let command = project.command();
    let base = command
        .command
        .split(" -p no:cacheprovider")
        .next()
        .unwrap();
    let outcome = run_shell(&format!("{base} tests"), &options_of(&command)).unwrap();
    assert!(outcome.stdout.contains("2 passed"), "{}", outcome.stdout);
}

/// pytest 7 makes a package from the `__init__.py` it finds next to the named
/// file, so the plugin must not hide that one.
#[test]
fn the_setup_of_a_package_still_runs() {
    let test_a = "import tests\n\ndef test_a():\n    assert tests.READY\n";
    let Some(project) = FlatProject::new(test_a) else {
        return;
    };
    fs::write(
        project.root().join("tests/__init__.py"),
        "READY = False\n\ndef setup_module():\n    global READY\n    READY = True\n",
    )
    .unwrap();
    let command = project.command();
    let outcome = run_shell(&command.command, &options_of(&command)).unwrap();
    assert!(outcome.success(), "{}{}", outcome.stdout, outcome.stderr);
}

#[cfg(windows)]
#[test]
fn a_traced_run_of_one_file_does_not_look_at_the_files_next_to_it() {
    if let Some(files) = traced_files("def test_a():\n    assert True\n") {
        assert_eq!(files, ["/tests/conftest.py", "/tests/test_a.py"]);
    }
}

#[cfg(windows)]
#[test]
fn a_test_that_opens_the_file_next_to_it_still_has_it_as_input() {
    let test = r#"
import pathlib

def test_a():
    assert pathlib.Path(__file__).with_name("test_b.py").read_text()
"#;
    if let Some(files) = traced_files(test) {
        assert_eq!(
            files,
            ["/tests/conftest.py", "/tests/test_a.py", "/tests/test_b.py"]
        );
    }
}
