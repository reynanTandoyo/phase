//! Integration tests for the Python import graph (T-182).

#[path = "support/select_python.rs"]
mod support;

use phase::cli::TestChangedArgs;
use phase::cmd::{Ctx, Report, test_changed::run_with_tracer};
use phase::error::PhaseError;
use phase::git::Repo;
use phase::runner::{RunOptions, RunOutcome};
use phase::select::Stack;
use phase::select::trace::{TraceLog, Tracer};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use support::*;
use tempfile::TempDir;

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
            priority: None,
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
