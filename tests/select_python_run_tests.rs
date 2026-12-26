use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use phase::config::{CompiledConfig, PhaseConfig};
use phase::runner::{Echo, RunOutcome};
use phase::select::python_run::{
    PythonRunner, build_pytest_command, evaluate_units, parse_junit_xml,
};
use phase::select::{Deps, Project, RunSpec, Stack, StackRunner, TestUnit, UnitCommand, registry};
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
