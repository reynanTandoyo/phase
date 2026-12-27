use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use phase::config::{CompiledConfig, PhaseConfig};
use phase::git::Repo;
use phase::runner::{Echo, RunOptions, RunOutcome, run_shell};
use phase::select::python_run::{
    PythonRunner, build_list_command, build_pytest_command, evaluate_units, parse_collected_files,
    parse_junit_xml,
};
use phase::select::{
    Deps, Project, RunSpec, Stack, StackRunner, TestFiles, TestUnit, UnitCommand, registry,
};
use tempfile::TempDir;

fn make_unit(project_dir: &str, repo_rel: &str) -> TestUnit {
    TestUnit {
        id: format!("python:{repo_rel}"),
        stack: Stack::Python,
        project_dir: project_dir.to_string(),
        run: RunSpec {
            kind: "file".to_string(),
            package: String::new(),
            target: repo_rel.to_string(),
            args: Vec::new(),
        },
        deps: Deps::Files(BTreeSet::from([repo_rel.to_string()])),
    }
}

fn make_project(project_dir: &str, units: Vec<TestUnit>) -> Project {
    Project {
        dir: project_dir.to_string(),
        stack: Stack::Python,
        units,
        global_files: BTreeSet::new(),
        toolchain: "Python 3.12.0".to_string(),
        left_out_targets: Vec::new(),
    }
}

#[test]
fn resolve_command_prefers_configured_then_uv_lock_then_default() {
    let tmp = TempDir::new().unwrap();

    // No uv.lock, no override -> python -m pytest
    let default_runner = PythonRunner::new(None);
    assert_eq!(
        default_runner.resolve_command(tmp.path()),
        "python -m pytest"
    );

    // With uv.lock, no override -> uv run pytest
    fs::write(tmp.path().join("uv.lock"), "# lock\n").unwrap();
    assert_eq!(default_runner.resolve_command(tmp.path()), "uv run pytest");

    // Explicit override wins even when uv.lock exists
    let custom_runner = PythonRunner::new(Some("poetry run pytest".to_string()));
    assert_eq!(
        custom_runner.resolve_command(tmp.path()),
        "poetry run pytest"
    );
}

#[test]
fn build_pytest_command_includes_xunit1_and_project_relative_files() {
    let u1 = make_unit("backend", "backend/tests/test_a.py");
    let u2 = make_unit("backend", "backend/tests/test_b.py");
    let units = [&u1, &u2];
    let cmd = build_pytest_command(
        "uv run pytest",
        Path::new("/repo/.git/phase/test-select/pytest.xml"),
        "backend",
        &units,
    );
    assert!(cmd.starts_with("uv run pytest -p no:cacheprovider -o junit_family=xunit1 "));
    assert!(cmd.contains("-p no:cacheprovider"));
    assert!(cmd.contains("--junitxml=/repo/.git/phase/test-select/pytest.xml"));
    assert!(cmd.contains("tests/test_a.py"));
    assert!(cmd.contains("tests/test_b.py"));
    assert!(!cmd.contains("backend/tests/test_a.py"));
}

#[test]
fn parse_junit_xml_handles_pass_skip_failure_error_and_cdata() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<testsuites>
  <testsuite name="pytest" errors="1" failures="1" skipped="1" tests="4" time="0.250">
    <testcase classname="tests.test_math" name="test_add" time="0.010" />
    <testcase classname="tests.test_math" name="test_skip" time="0.005">
      <skipped type="pytest.skip" message="not needed">skipped</skipped>
    </testcase>
    <testcase classname="tests.test_math" name="test_with_stdout" time="0.020">
      <system-out><![CDATA[<failure>not a real failure</failure>]]></system-out>
    </testcase>
    <testcase classname="tests.test_fail.TestSuite" name="test_bad" time="0.100">
      <failure message="AssertionError">assert 1 == 2</failure>
    </testcase>
    <testcase classname="tests.test_err" name="test_setup" time="0.050">
      <error message="fixture boom">RuntimeError</error>
    </testcase>
  </testsuite>
</testsuites>
"#;

    let cases = parse_junit_xml(xml).unwrap();
    assert_eq!(cases.len(), 5);
    assert!(cases[0].passed);
    assert!(cases[1].passed);
    assert!(cases[2].passed);
    assert!(!cases[3].passed);
    assert!(!cases[4].passed);

    let u_math = make_unit("", "tests/test_math.py");
    let u_fail = make_unit("", "tests/test_fail.py");
    let u_err = make_unit("", "tests/test_err.py");
    let units = [&u_math, &u_fail, &u_err];

    let results = evaluate_units("", &units, &cases, 1);
    assert_eq!(results.len(), 3);
    assert!(results[0].passed);
    assert!((results[0].seconds - 0.035).abs() < 1e-6);
    assert!(!results[1].passed);
    assert!((results[1].seconds - 0.100).abs() < 1e-6);
    assert!(!results[2].passed);
    assert!((results[2].seconds - 0.050).abs() < 1e-6);
}

#[test]
fn parse_junit_xml_rejects_empty_or_invalid_xml() {
    assert!(parse_junit_xml("").is_err());
    assert!(parse_junit_xml("   \n  ").is_err());
    assert!(parse_junit_xml("<html>not junit</html>").is_err());
}

#[test]
fn evaluate_units_treats_pytest_exit_5_as_passed() {
    let u1 = make_unit("", "tests/test_empty.py");
    let u2 = make_unit("", "tests/test_other_empty.py");
    let units = [&u1, &u2];

    let results = evaluate_units("", &units, &[], 5);
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|r| r.passed));
}

#[test]
fn evaluate_units_maps_subproject_and_file_attribute() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<testsuite name="pytest" tests="2" failures="1">
  <testcase classname="tests.test_api" file="tests/test_api.py" name="test_ok" time="0.02" />
  <testcase classname="tests.test_db" name="test_broken" time="0.03">
    <failure message="boom">trace</failure>
  </testcase>
</testsuite>
"#;
    let cases = parse_junit_xml(xml).unwrap();
    let u_api = make_unit("backend", "backend/tests/test_api.py");
    let u_db = make_unit("backend", "backend/tests/test_db.py");
    let units = [&u_api, &u_db];

    let results = evaluate_units("backend", &units, &cases, 1);
    assert!(results[0].passed);
    assert!(!results[1].passed);
}

#[test]
fn evaluate_units_fails_all_on_unmatched_failure_or_unexplained_nonzero_exit() {
    let u1 = make_unit("", "tests/test_a.py");
    let u2 = make_unit("", "tests/test_b.py");
    let units = [&u1, &u2];

    // Non-zero exit with no failing testcase recorded in XML.
    let results = evaluate_units("", &units, &[], 2);
    assert!(results.iter().all(|r| !r.passed));
}

#[test]
fn missing_junit_report_fails_every_selected_unit() {
    let tmp = TempDir::new().unwrap();
    let u1 = make_unit("", "tests/test_a.py");
    let u2 = make_unit("", "tests/test_b.py");
    let project = make_project("", vec![u1.clone(), u2.clone()]);

    // A command that succeeds without writing any JUnit XML file.
    let noop = if cfg!(windows) {
        "echo noop & rem"
    } else {
        "true #"
    };
    let runner = PythonRunner::new(Some(noop.to_string()));
    let unit_refs = [&u1, &u2];
    let results = runner
        .run(tmp.path(), &project, &unit_refs, Echo::Silent)
        .unwrap();

    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|r| !r.passed));
}

#[test]
fn registry_includes_python_stack() {
    let config = CompiledConfig::compile(PhaseConfig {
        live_check_cmd: "true".to_string(),
        ..PhaseConfig::default()
    })
    .unwrap();
    let entries = registry(&config);
    assert!(entries.iter().any(|entry| entry.stack == Stack::Python));
}

fn find_python_with_pytest() -> Option<&'static str> {
    for candidate in ["python", "python3"] {
        let ok = Command::new(candidate)
            .args(["-m", "pytest", "--version"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if ok {
            return Some(candidate);
        }
    }
    None
}

#[test]
fn end_to_end_pytest_runner_when_python_available() {
    let Some(python) = find_python_with_pytest() else {
        return;
    };

    let tmp = TempDir::new().unwrap();
    let tests_dir = tmp.path().join("tests");
    fs::create_dir_all(&tests_dir).unwrap();
    fs::write(
        tests_dir.join("test_ok.py"),
        "import pytest\n\ndef test_pass():\n    assert 1 + 1 == 2\n\n@pytest.mark.skip(reason='ok')\ndef test_skip():\n    assert False\n",
    )
    .unwrap();
    fs::write(
        tests_dir.join("test_fail.py"),
        "def test_broken():\n    assert 1 == 2\n",
    )
    .unwrap();
    fs::write(tests_dir.join("test_empty.py"), "# no tests here\n").unwrap();

    let u_ok = make_unit("", "tests/test_ok.py");
    let u_fail = make_unit("", "tests/test_fail.py");
    let u_empty = make_unit("", "tests/test_empty.py");
    let project = make_project("", vec![u_ok.clone(), u_fail.clone(), u_empty.clone()]);
    let runner = PythonRunner::new(Some(format!("{python} -m pytest")));

    let mixed = runner
        .run(tmp.path(), &project, &[&u_ok, &u_fail], Echo::Silent)
        .unwrap();
    assert_eq!(mixed.len(), 2);
    assert!(mixed[0].passed);
    assert!(!mixed[1].passed);

    // Running only the empty test file exits 5 (no tests collected) -> passed.
    let empty_only = runner
        .run(tmp.path(), &project, &[&u_empty], Echo::Silent)
        .unwrap();
    assert_eq!(empty_only.len(), 1);
    assert!(empty_only[0].passed);
}

fn outcome(exit_code: i32) -> RunOutcome {
    RunOutcome {
        exit_code,
        stdout: String::new(),
        stderr: String::new(),
        duration_ms: 1500,
        cpu_ms: None,
        peak_memory_bytes: None,
        timed_out: false,
    }
}

const PASSING_JUNIT: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<testsuites><testsuite name="pytest" errors="0" failures="0" skipped="0" tests="1" time="0.2">
<testcase classname="tests.test_a" name="test_one" file="tests/test_a.py" line="1" time="0.2"/>
</testsuite></testsuites>
"#;

const FAILING_JUNIT: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<testsuites><testsuite name="pytest" errors="0" failures="1" skipped="0" tests="1" time="0.2">
<testcase classname="tests.test_a" name="test_one" file="tests/test_a.py" line="1" time="0.2"><failure message="boom">assert 1 == 2</failure></testcase>
</testsuite></testsuites>
"#;

#[test]
fn unit_command_runs_one_test_file_with_its_own_junit_report() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let a = make_unit("backend", "backend/tests/test_a.py");
    let b = make_unit("backend", "backend/tests/test_b.py");
    let project = make_project("backend", vec![a.clone(), b.clone()]);
    let report_dir = root.join("trace").join("1");

    let runner = PythonRunner::new(Some("uv run pytest".to_string()));
    let command = runner
        .unit_command(root, &project, &a, &report_dir)
        .unwrap()
        .expect("python runs one unit alone");

    let report = report_dir.join("pytest.xml");
    assert_eq!(command.cwd, root.join("backend"));
    assert_eq!(command.report.as_deref(), Some(report.as_path()));
    // The same base command as the untraced run, for this one file only.
    assert_eq!(
        command.command,
        build_pytest_command("uv run pytest", &report, "backend", &[&a])
    );
    assert!(
        command
            .command
            .starts_with("uv run pytest -p no:cacheprovider -o junit_family=xunit1 "),
        "{}",
        command.command
    );
    assert!(command.command.contains("tests/test_a.py"));
    assert!(!command.command.contains("test_b.py"));
    assert!(command.command.contains("--junitxml="));

    // Another unit gets its own report in its own folder.
    let other_dir = root.join("trace").join("2");
    let other = runner
        .unit_command(root, &project, &b, &other_dir)
        .unwrap()
        .expect("python runs one unit alone");
    assert_eq!(other.report, Some(other_dir.join("pytest.xml")));
    assert_ne!(other.report, command.report);
}

#[test]
fn unit_result_reads_the_units_own_junit_report() {
    let tmp = TempDir::new().unwrap();
    let unit = make_unit("", "tests/test_a.py");
    let report = tmp.path().join("pytest.xml");
    let command = UnitCommand {
        command: "python -m pytest".to_string(),
        cwd: tmp.path().to_path_buf(),
        report: Some(report.clone()),
        env: Vec::new(),
    };
    let runner = PythonRunner::new(None);

    // No report: the unit fails, whatever the exit code.
    let missing = runner.unit_result(&unit, &command, &outcome(0), Echo::Silent);
    assert_eq!(missing.id, unit.id);
    assert!(!missing.passed);

    // Exit 5: nothing collected, which counts as passed.
    let empty = runner.unit_result(&unit, &command, &outcome(5), Echo::Silent);
    assert!(empty.passed);

    fs::write(&report, PASSING_JUNIT).unwrap();
    let passed = runner.unit_result(&unit, &command, &outcome(0), Echo::Silent);
    assert!(passed.passed);
    assert!((passed.seconds - 0.2).abs() < 1e-9, "{}", passed.seconds);

    fs::write(&report, FAILING_JUNIT).unwrap();
    let failed = runner.unit_result(&unit, &command, &outcome(1), Echo::Silent);
    assert!(!failed.passed);

    // A passing report with a non-zero exit (such as a crash after the
    // tests) still fails the unit.
    fs::write(&report, PASSING_JUNIT).unwrap();
    let crashed = runner.unit_result(&unit, &command, &outcome(3), Echo::Silent);
    assert!(!crashed.passed);
}

// ---------------------------------------------- the list of test files (T-355, DEC-081)

#[test]
fn build_list_command_uses_collect_only_quiet_without_cacheprovider() {
    assert_eq!(
        build_list_command("python -m pytest"),
        "python -m pytest -p no:cacheprovider --collect-only --verbosity=-1"
    );
    assert_eq!(
        build_list_command(" uv run pytest "),
        "uv run pytest -p no:cacheprovider --collect-only --verbosity=-1"
    );
}

#[test]
fn parse_collected_files_extracts_unique_files_before_first_double_colon() {
    let stdout = "\
m.py::m.f
pkg/mod.py::pkg.mod.Cls.method
docs/guide.txt::guide.txt
tests/test_a.py::TestA::test_param[a::b]
tests/test_a.py::test_other
checks/my test.py::test_space

6 tests collected in 0.02s
";
    assert_eq!(
        parse_collected_files(stdout),
        vec![
            "m.py",
            "pkg/mod.py",
            "docs/guide.txt",
            "tests/test_a.py",
            "checks/my test.py",
        ]
    );

    // Warnings summary lines with `::` after the items are ignored.
    let with_warnings = "\
m.py::m.f
tests/test_a.py::test_a

=============================== warnings summary ===============================
m.py:3: DeprecationWarning: use new::api
  warnings.warn(\"foo::bar\", DeprecationWarning)
-- Docs: https://docs.pytest.org/en/stable/how-to/capture-warnings.html
2 tests collected, 1 warning in 0.02s
";
    assert_eq!(
        parse_collected_files(with_warnings),
        vec!["m.py", "tests/test_a.py"]
    );

    // Double-quiet `-qq` output when `addopts` already includes `-q`.
    let double_quiet = "m.py: 1\ndocs/guide.txt: 2\ntests/test_a.py: 3\n";
    assert_eq!(
        parse_collected_files(double_quiet),
        vec!["m.py", "docs/guide.txt", "tests/test_a.py"]
    );

    // Empty or non-item output produces an empty list.
    for text in [
        "",
        "\n",
        "no tests ran in 0.01s\n",
        "{\"ok\": true, \"data\": {\"running_version\": \"99.0.0\"}}\n",
    ] {
        assert!(parse_collected_files(text).is_empty(), "{text:?}");
    }
}

/// Runs `list_test_files` for `project_dir` with a fake pytest script that
/// writes `stdout` to stdout, `stderr` to stderr and exits with `exit_code`.
fn list_with(
    root: &Path,
    project_dir: &str,
    stdout: &str,
    stderr: &str,
    exit_code: i32,
) -> TestFiles {
    let out_file = root.join("pytest_stdout.txt");
    let err_file = root.join("pytest_stderr.txt");
    fs::write(&out_file, stdout).unwrap();
    fs::write(&err_file, stderr).unwrap();
    let out_str = out_file.to_string_lossy();
    let err_str = err_file.to_string_lossy();
    let (script, text, start) = if cfg!(windows) {
        let mut text = String::from("@echo off\r\n");
        if !stdout.is_empty() {
            text.push_str(&format!("type \"{out_str}\"\r\n"));
        }
        if !stderr.is_empty() {
            text.push_str(&format!("type \"{err_str}\" 1>&2\r\n"));
        }
        text.push_str(&format!("exit /b {exit_code}\r\n"));
        ("fake_pytest.cmd", text, "")
    } else {
        let mut text = String::new();
        if !stdout.is_empty() {
            text.push_str(&format!("cat '{out_str}'\n"));
        }
        if !stderr.is_empty() {
            text.push_str(&format!("cat '{err_str}' >&2\n"));
        }
        text.push_str(&format!("exit {exit_code}\n"));
        ("fake_pytest.sh", text, "sh ")
    };
    let script_path = root.join(script);
    fs::write(&script_path, text).unwrap();
    if !project_dir.is_empty() {
        fs::create_dir_all(root.join(project_dir)).unwrap();
    }
    PythonRunner::new(Some(format!("{start}\"{}\"", script_path.display())))
        .list_test_files(root, project_dir)
        .unwrap()
}

#[test]
fn list_test_files_resolves_repo_relative_paths_and_treats_exit_5_as_empty() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let expected =
        |files: &[&str]| TestFiles::Listed(files.iter().map(ToString::to_string).collect());

    let collected = "\
m.py::m.f
docs/guide.txt::guide.txt
tests/test_a.py::test_ok
../shared/check.py::test_shared

4 tests collected in 0.01s
";
    assert_eq!(
        list_with(root, "backend", collected, "", 0),
        expected(&[
            "backend/docs/guide.txt",
            "backend/m.py",
            "backend/tests/test_a.py",
            "shared/check.py",
        ])
    );

    // Exit code 5 means no tests collected.
    assert_eq!(
        list_with(root, "backend", "no tests ran in 0.01s\n", "", 5),
        expected(&[])
    );

    // Without a config in the project folder pytest prints paths as seen from
    // the folder above it that has one.
    fs::create_dir_all(root.join("backend/tests")).unwrap();
    fs::write(root.join("backend/tests/test_b.py"), "").unwrap();
    assert_eq!(
        list_with(root, "backend", "backend/tests/test_b.py::test_b\n", "", 0),
        expected(&["backend/tests/test_b.py"])
    );

    // Output that names no file is no proof that there is none.
    let tree = "<Dir backend>\n  <Module m.py>\n    <Function test_m>\n";
    let TestFiles::Failed(reason) = list_with(root, "backend", tree, "", 0) else {
        panic!("expected TestFiles::Failed");
    };
    assert!(reason.contains("printed no list of files"), "{reason}");

    // A file outside the repository keeps its absolute path with `/`.
    let outside = TempDir::new().unwrap();
    let outside_file = outside.path().join("ext.py").to_string_lossy().into_owned();
    let TestFiles::Listed(files) = list_with(
        root,
        "backend",
        &format!("{outside_file}::test_ext\n"),
        "",
        0,
    ) else {
        panic!("expected TestFiles::Listed");
    };
    assert_eq!(files, BTreeSet::from([outside_file.replace('\\', "/")]));
}

#[test]
fn list_test_files_reports_errors_with_exit_code_and_last_lines_of_pytest() {
    let tmp = TempDir::new().unwrap();
    let reason = |stdout: &str, stderr: &str, code: i32| match list_with(
        tmp.path(),
        "",
        stdout,
        stderr,
        code,
    ) {
        TestFiles::Failed(reason) => reason,
        other => panic!("expected TestFiles::Failed, got {other:?}"),
    };

    // Exit code 2: collection error on stdout.
    let collection_err = "\
=================================== ERRORS ====================================
_______________________ ERROR collecting tests/bad.py _________________________
tests/bad.py:1: in <module>
    import missing_mod
E   ModuleNotFoundError: No module named 'missing_mod'
=========================== short test summary info ===========================
ERROR tests/bad.py
!!!!!!!!!!!!!!!!!!! Interrupted: 1 error during collection !!!!!!!!!!!!!!!!!!!!
1 error in 0.05s
";
    let r2 = reason(collection_err, "", 2);
    assert!(r2.contains("ended with exit code 2"), "{r2}");
    assert!(r2.contains("ModuleNotFoundError"), "{r2}");
    assert!(r2.contains("ERROR tests/bad.py"), "{r2}");
    assert!(r2.contains("1 error in 0.05s"), "{r2}");

    // Exit code 3: internal error.
    let r3 = reason("INTERNALERROR> RuntimeError: boom\n", "", 3);
    assert!(r3.contains("ended with exit code 3"), "{r3}");
    assert!(r3.contains("INTERNALERROR> RuntimeError: boom"), "{r3}");

    // Exit code 4: usage error on stderr.
    let usage_err = "\
ERROR: usage: pytest [options] [file_or_dir]
pytest: error: unrecognized arguments: --bogus
  inifile: /repo/pyproject.toml
";
    let r4 = reason("", usage_err, 4);
    assert!(r4.contains("ended with exit code 4"), "{r4}");
    assert!(r4.contains("unrecognized arguments: --bogus"), "{r4}");

    // Silent failure still reports the exit code cleanly.
    let silent = reason("", "", 2);
    assert!(silent.ends_with("ended with exit code 2"), "{silent}");
}

#[test]
fn build_command_and_evaluate_units_handle_doctests_txt_and_outside_paths() {
    let doc_py = make_unit("", "m.py");
    let doc_txt = make_unit("", "docs/guide.txt");
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<testsuites>
  <testsuite name="pytest" tests="2" failures="0">
    <testcase classname="m" name="m.f" file="m.py" line="1" time="0.01" />
    <testcase classname="docs.guide.txt" name="guide.txt" file="docs/guide.txt" line="0" time="0.02" />
  </testsuite>
</testsuites>
"#;
    let cases = parse_junit_xml(xml).unwrap();
    let results = evaluate_units("", &[&doc_py, &doc_txt], &cases, 0);
    assert!(results[0].passed);
    assert!(results[1].passed);

    // A listed file outside the project directory gets a `../` relative path.
    let outside = make_unit("backend", "shared/checks/a.py");
    let cmd = build_pytest_command(
        "pytest",
        Path::new("/repo/.git/phase/test-select/pytest.xml"),
        "backend",
        &[&outside],
    );
    assert!(cmd.contains("../shared/checks/a.py"), "{cmd}");

    let outside_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<testsuite name="pytest" tests="1">
  <testcase classname="shared.checks.a" name="test_ok" file="../shared/checks/a.py" time="0.01" />
</testsuite>
"#;
    let outside_cases = parse_junit_xml(outside_xml).unwrap();
    let outside_results = evaluate_units("backend", &[&outside], &outside_cases, 0);
    assert!(outside_results[0].passed);
}

#[test]
fn end_to_end_pytest_list_and_run_doctests_and_collection_error_when_python_available() {
    let Some(python) = find_python_with_pytest() else {
        return;
    };
    let runner = PythonRunner::new(Some(format!("{python} -m pytest")));

    // 1. doctest-modules + doctest-glob with .txt + regular python_files test.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::write(
        root.join("pyproject.toml"),
        "[tool.pytest.ini_options]\naddopts = \"-v --doctest-modules --doctest-glob=*.txt\"\n",
    )
    .unwrap();
    fs::write(
        root.join("m.py"),
        "def f():\n    \"\"\"\n    >>> f()\n    1\n    \"\"\"\n    return 1\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/guide.txt"), "Example:\n\n>>> 1 + 1\n2\n").unwrap();
    fs::create_dir_all(root.join("tests")).unwrap();
    fs::write(
        root.join("tests/test_ok.py"),
        "def test_ok():\n    assert True\n",
    )
    .unwrap();

    let listed = runner.list_test_files(root, "").unwrap();
    assert_eq!(
        listed,
        TestFiles::Listed(BTreeSet::from([
            "docs/guide.txt".to_string(),
            "m.py".to_string(),
            "tests/test_ok.py".to_string(),
        ]))
    );

    let units = vec![
        make_unit("", "docs/guide.txt"),
        make_unit("", "m.py"),
        make_unit("", "tests/test_ok.py"),
    ];
    let project = make_project("", units.clone());
    let unit_refs: Vec<&TestUnit> = units.iter().collect();
    let results = runner
        .run(root, &project, &unit_refs, Echo::Silent)
        .unwrap();
    assert_eq!(results.len(), 3);
    assert!(results.iter().all(|r| r.passed), "{results:?}");

    // 2. Collection error -> TestFiles::Failed with exit code 2 and error details.
    fs::write(root.join("tests/test_broken.py"), "def broken(:\n").unwrap();
    match runner.list_test_files(root, "").unwrap() {
        TestFiles::Failed(reason) => {
            assert!(reason.contains("exit code 2"), "{reason}");
            assert!(
                reason.contains("test_broken.py") || reason.contains("SyntaxError"),
                "{reason}"
            );
        }
        other => panic!("expected collection error failure, got {other:?}"),
    }

    // 3. Empty project (exit code 5) -> empty list.
    let empty_tmp = TempDir::new().unwrap();
    fs::write(
        empty_tmp.path().join("pyproject.toml"),
        "[project]\nname = 'empty'\n",
    )
    .unwrap();
    assert_eq!(
        runner.list_test_files(empty_tmp.path(), "").unwrap(),
        TestFiles::Listed(BTreeSet::new())
    );
}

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
    let [(name, value)] = command.env.as_slice() else {
        panic!("expected one variable: {:?}", command.env);
    };
    assert_eq!(name, "PYTHONPATH");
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
