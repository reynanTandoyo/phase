use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use phase::config::{CompiledConfig, PhaseConfig};
use phase::runner::{Echo, RunOutcome};
use phase::select::js_run::{
    JsRunner, JsRunnerKind, ResolvedJsRunner, build_js_command, build_list_command,
    detect_package_manager_exec, evaluate_units, has_vitest_dependency, parse_file_list,
    parse_js_report,
};
use phase::select::{
    Deps, Project, RunSpec, Stack, StackRunner, TestFiles, TestUnit, UnitCommand, registry,
};
use tempfile::TempDir;

fn make_unit(project_dir: &str, proj_rel: &str) -> TestUnit {
    let repo_rel = if project_dir.is_empty() {
        proj_rel.to_string()
    } else {
        format!("{project_dir}/{proj_rel}")
    };
    TestUnit {
        id: format!("js:{repo_rel}"),
        stack: Stack::Js,
        project_dir: project_dir.to_string(),
        run: RunSpec {
            kind: "file".to_string(),
            package: String::new(),
            target: proj_rel.to_string(),
            args: Vec::new(),
        },
        deps: Deps::Files(BTreeSet::from([repo_rel])),
    }
}

fn make_project(project_dir: &str, units: Vec<TestUnit>) -> Project {
    Project {
        dir: project_dir.to_string(),
        stack: Stack::Js,
        units,
        global_files: BTreeSet::new(),
        toolchain: "node v22.0.0".to_string(),
        left_out_targets: Vec::new(),
    }
}

#[test]
fn resolve_runner_detects_package_manager_and_vitest_vs_jest() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    // No package.json, no lockfile -> npx jest
    let runner = JsRunner::new(None);
    assert_eq!(
        runner.resolve_runner(root, root),
        ResolvedJsRunner {
            command: "npx jest".to_string(),
            kind: JsRunnerKind::Jest,
        }
    );

    // vitest in devDependencies + pnpm-lock.yaml -> pnpm exec vitest
    fs::write(
        root.join("package.json"),
        r#"{"devDependencies":{"vitest":"^2.0.0"}}"#,
    )
    .unwrap();
    fs::write(root.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n").unwrap();
    assert!(has_vitest_dependency(root, root));
    assert_eq!(detect_package_manager_exec(root, root), "pnpm exec");
    assert_eq!(
        runner.resolve_runner(root, root),
        ResolvedJsRunner {
            command: "pnpm exec vitest".to_string(),
            kind: JsRunnerKind::Vitest,
        }
    );

    // Nested workspace package inherits parent lockfile and vitest dep
    let pkg_dir = root.join("packages").join("web");
    fs::create_dir_all(&pkg_dir).unwrap();
    fs::write(pkg_dir.join("package.json"), r#"{"name":"web"}"#).unwrap();
    assert_eq!(
        runner.resolve_runner(root, &pkg_dir),
        ResolvedJsRunner {
            command: "pnpm exec vitest".to_string(),
            kind: JsRunnerKind::Vitest,
        }
    );

    // yarn.lock -> yarn
    fs::remove_file(root.join("pnpm-lock.yaml")).unwrap();
    fs::write(root.join("yarn.lock"), "# yarn\n").unwrap();
    assert_eq!(detect_package_manager_exec(root, root), "yarn");

    // bun.lock -> bunx
    fs::remove_file(root.join("yarn.lock")).unwrap();
    fs::write(root.join("bun.lock"), "{}\n").unwrap();
    assert_eq!(detect_package_manager_exec(root, root), "bunx");

    // Explicit [test_select] js_runner override wins
    let custom = JsRunner::new(Some("pnpm test:unit -- vitest".to_string()));
    assert_eq!(
        custom.resolve_runner(root, root),
        ResolvedJsRunner {
            command: "pnpm test:unit -- vitest".to_string(),
            kind: JsRunnerKind::Vitest,
        }
    );

    let custom_jest = JsRunner::new(Some("npx jest --runInBand".to_string()));
    assert_eq!(
        custom_jest.resolve_runner(root, root),
        ResolvedJsRunner {
            command: "npx jest --runInBand".to_string(),
            kind: JsRunnerKind::Jest,
        }
    );
}

#[test]
fn build_js_command_formats_vitest_and_jest() {
    let u1 = make_unit("web", "src/math.test.ts");
    let u2 = make_unit("web", "src/util.spec.ts");
    let units = [&u1, &u2];
    let report = Path::new("/repo/.git/phase/test-select/js.json");

    let vitest_cmd = build_js_command(
        "pnpm exec vitest",
        JsRunnerKind::Vitest,
        report,
        "web",
        &units,
    );
    assert!(vitest_cmd.starts_with("pnpm exec vitest run "));
    assert!(vitest_cmd.contains("src/math.test.ts"));
    assert!(vitest_cmd.contains("src/util.spec.ts"));
    assert!(vitest_cmd.contains("--reporter=json"));
    assert!(vitest_cmd.contains("--outputFile=/repo/.git/phase/test-select/js.json"));

    let jest_cmd = build_js_command("npx jest", JsRunnerKind::Jest, report, "web", &units);
    assert!(jest_cmd.starts_with("npx jest --runTestsByPath "));
    assert!(jest_cmd.contains("src/math.test.ts"));
    assert!(jest_cmd.contains("src/util.spec.ts"));
    assert!(jest_cmd.contains("--json"));
    assert!(jest_cmd.contains("--outputFile=/repo/.git/phase/test-select/js.json"));
}

#[test]
fn parse_and_evaluate_vitest_json_report_fixture() {
    let vitest_json = r#"{
  "numTotalTestSuites": 2,
  "numPassedTestSuites": 1,
  "numFailedTestSuites": 1,
  "numTotalTests": 3,
  "numPassedTests": 2,
  "numFailedTests": 1,
  "success": false,
  "testResults": [
    {
      "name": "/repo/web/src/math.test.ts",
      "status": "passed",
      "startTime": 1700000000000,
      "endTime": 1700000000150,
      "assertionResults": [
        { "fullName": "adds", "status": "passed", "duration": 5 }
      ]
    },
    {
      "name": "/repo/web/src/util.spec.ts",
      "status": "failed",
      "startTime": 1700000000200,
      "endTime": 1700000000450,
      "assertionResults": [
        { "fullName": "formats", "status": "failed", "duration": 12 }
      ]
    }
  ]
}"#;

    let suites = parse_js_report(vitest_json).expect("valid vitest JSON");
    assert_eq!(suites.len(), 2);
    assert!(suites[0].passed);
    assert!((suites[0].seconds - 0.15).abs() < 1e-6);
    assert!(!suites[1].passed);
    assert!((suites[1].seconds - 0.25).abs() < 1e-6);

    let u1 = make_unit("web", "src/math.test.ts");
    let u2 = make_unit("web", "src/util.spec.ts");
    let results = evaluate_units("web", Path::new("/repo/web"), &[&u1, &u2], &suites, 1);
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].id, "js:web/src/math.test.ts");
    assert!(results[0].passed);
    assert_eq!(results[1].id, "js:web/src/util.spec.ts");
    assert!(!results[1].passed);
}

#[test]
fn parse_and_evaluate_jest_json_report_fixture() {
    let jest_json = r#"{
  "numFailedTestSuites": 1,
  "numPassedTestSuites": 1,
  "numTotalTestSuites": 2,
  "success": false,
  "testResults": [
    {
      "name": "C:\\work\\app\\__tests__\\alpha.test.js",
      "status": "passed",
      "assertionResults": [
        { "title": "works", "status": "passed", "duration": 40 },
        { "title": "also works", "status": "passed", "duration": 60 }
      ]
    },
    {
      "name": "C:\\work\\app\\__tests__\\beta.test.js",
      "status": "failed",
      "startTime": 1000,
      "endTime": 1350,
      "assertionResults": [
        { "title": "breaks", "status": "failed", "duration": 10 }
      ]
    }
  ]
}"#;

    let suites = parse_js_report(jest_json).expect("valid jest JSON");
    assert_eq!(suites.len(), 2);
    assert!(suites[0].passed);
    assert!((suites[0].seconds - 0.1).abs() < 1e-6);
    assert!(!suites[1].passed);
    assert!((suites[1].seconds - 0.35).abs() < 1e-6);

    let u1 = make_unit("", "__tests__/alpha.test.js");
    let u2 = make_unit("", "__tests__/beta.test.js");
    let u3 = make_unit("", "__tests__/missing.test.js");
    let results = evaluate_units("", Path::new("C:/work/app"), &[&u1, &u2, &u3], &suites, 1);
    assert!(results[0].passed);
    assert!(!results[1].passed);
    // Selected unit absent from the report is treated as failed.
    assert!(!results[2].passed);
}

#[test]
fn missing_report_fails_every_selected_unit() {
    let tmp = TempDir::new().unwrap();
    let u1 = make_unit("", "a.test.js");
    let u2 = make_unit("", "b.test.js");
    let project = make_project("", vec![u1.clone(), u2.clone()]);

    // A command that exits 0 without writing the JSON report.
    let runner = JsRunner::new(Some("echo".to_string()));
    let results = runner
        .run(tmp.path(), &project, &[&u1, &u2], Echo::Silent)
        .expect("run succeeds with failed unit results");

    assert_eq!(results.len(), 2);
    assert!(!results[0].passed);
    assert!(!results[1].passed);
}

#[test]
fn registry_includes_js_stack() {
    let raw = PhaseConfig {
        live_check_cmd: "true".to_string(),
        ..PhaseConfig::default()
    };
    let compiled = CompiledConfig::compile(raw).expect("valid config");
    let entries = registry(&compiled);
    assert!(entries.iter().any(|entry| entry.stack == Stack::Js));
}

fn node_available() -> bool {
    Command::new("node")
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn end_to_end_node_runner_writes_and_parses_json_report() {
    if !node_available() {
        return;
    }

    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::write(
        root.join("package.json"),
        r#"{"name":"e2e-demo","devDependencies":{"vitest":"^2.0.0"}}"#,
    )
    .unwrap();

    // Small Node script standing in for vitest: reads --outputFile=... and
    // marks pass.test.js as passed and fail.test.js as failed.
    let script = r#"
const fs = require('fs');
const path = require('path');
const args = process.argv.slice(2);
const outArg = args.find((a) => a.startsWith('--outputFile='));
if (!outArg) process.exit(2);
const outFile = outArg.slice('--outputFile='.length);
const files = args.filter((a) => a.endsWith('.test.js'));
const testResults = files.map((f) => {
  const passed = !f.includes('fail');
  return {
    name: path.resolve(process.cwd(), f),
    status: passed ? 'passed' : 'failed',
    startTime: 1000,
    endTime: 1050,
    assertionResults: [{ fullName: f, status: passed ? 'passed' : 'failed', duration: 50 }]
  };
});
fs.writeFileSync(outFile, JSON.stringify({
  numTotalTestSuites: testResults.length,
  numPassedTestSuites: testResults.filter((r) => r.status === 'passed').length,
  numFailedTestSuites: testResults.filter((r) => r.status === 'failed').length,
  success: testResults.every((r) => r.status === 'passed'),
  testResults
}));
process.exit(testResults.every((r) => r.status === 'passed') ? 0 : 1);
"#;
    fs::write(root.join("fake_vitest.js"), script).unwrap();
    fs::write(root.join("pass.test.js"), "// pass\n").unwrap();
    fs::write(root.join("fail.test.js"), "// fail\n").unwrap();

    let u_pass = make_unit("", "pass.test.js");
    let u_fail = make_unit("", "fail.test.js");
    let project = make_project("", vec![u_pass.clone(), u_fail.clone()]);

    let runner = JsRunner::new(Some("node fake_vitest.js".to_string()));
    let results = runner
        .run(root, &project, &[&u_pass, &u_fail], Echo::Silent)
        .expect("e2e run");

    assert_eq!(results.len(), 2);
    assert_eq!(results[0].id, "js:pass.test.js");
    assert!(results[0].passed);
    assert!((results[0].seconds - 0.05).abs() < 1e-6);
    assert_eq!(results[1].id, "js:fail.test.js");
    assert!(!results[1].passed);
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

fn js_report(name: &str, status: &str) -> String {
    format!(
        r#"{{"testResults":[{{"name":"{name}","status":"{status}","startTime":1000,"endTime":1250,"assertionResults":[]}}]}}"#
    )
}

#[test]
fn unit_command_runs_one_test_file_with_its_own_json_report() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("web")).unwrap();
    let a = make_unit("web", "src/a.test.ts");
    let b = make_unit("web", "src/b.test.ts");
    let project = make_project("web", vec![a.clone(), b.clone()]);
    let report_dir = root.join("trace").join("1");
    let report = report_dir.join("js.json");

    let vitest = JsRunner::new(Some("pnpm exec vitest".to_string()));
    let command = vitest
        .unit_command(root, &project, &a, &report_dir)
        .unwrap()
        .expect("js runs one unit alone");
    assert_eq!(command.cwd, root.join("web"));
    assert_eq!(command.report.as_deref(), Some(report.as_path()));
    assert_eq!(
        command.command,
        build_js_command(
            "pnpm exec vitest",
            JsRunnerKind::Vitest,
            &report,
            "web",
            &[&a]
        )
    );
    assert!(
        command
            .command
            .starts_with("pnpm exec vitest run src/a.test.ts "),
        "{}",
        command.command
    );
    assert!(command.command.contains("--reporter=json"));
    assert!(!command.command.contains("b.test.ts"));

    let jest = JsRunner::new(Some("npx jest".to_string()));
    let other_dir = root.join("trace").join("2");
    let other = jest
        .unit_command(root, &project, &b, &other_dir)
        .unwrap()
        .expect("js runs one unit alone");
    assert!(
        other
            .command
            .starts_with("npx jest --runTestsByPath src/b.test.ts --json "),
        "{}",
        other.command
    );
    assert!(!other.command.contains("a.test.ts"));
    assert_eq!(other.report, Some(other_dir.join("js.json")));
}

#[test]
fn unit_result_reads_the_units_own_json_report() {
    let tmp = TempDir::new().unwrap();
    let cwd = tmp.path().join("web");
    fs::create_dir_all(&cwd).unwrap();
    let unit = make_unit("web", "src/a.test.ts");
    let report = tmp.path().join("js.json");
    let command = UnitCommand {
        command: "npx vitest".to_string(),
        cwd: cwd.clone(),
        report: Some(report.clone()),
        env: Vec::new(),
    };
    let runner = JsRunner::new(None);

    // No report: the unit fails.
    let missing = runner.unit_result(&unit, &command, &outcome(0), Echo::Silent);
    assert_eq!(missing.id, unit.id);
    assert!(!missing.passed);

    // Vitest names the suite by its absolute path.
    let absolute = cwd.join("src").join("a.test.ts");
    let name = absolute.to_string_lossy().replace('\\', "/");
    fs::write(&report, js_report(&name, "passed")).unwrap();
    let passed = runner.unit_result(&unit, &command, &outcome(0), Echo::Silent);
    assert!(passed.passed);
    assert!((passed.seconds - 0.25).abs() < 1e-9, "{}", passed.seconds);

    fs::write(&report, js_report("src/a.test.ts", "failed")).unwrap();
    let failed = runner.unit_result(&unit, &command, &outcome(1), Echo::Silent);
    assert!(!failed.passed);

    // A report without the unit's suite fails it.
    fs::write(&report, js_report("src/other.test.ts", "passed")).unwrap();
    let absent = runner.unit_result(&unit, &command, &outcome(0), Echo::Silent);
    assert!(!absent.passed);
}

// ---------------------------------------------- the list of test files (DEC-081)

#[test]
fn a_file_outside_the_project_folder_is_matched_to_its_suite() {
    let mut unit = make_unit("packages/app", "a.js");
    unit.run.target = "../shared/checks/a.js".to_string();
    let json = js_report("/repo/packages/shared/checks/a.js", "passed");
    let suites = parse_js_report(&json).unwrap();
    let results = evaluate_units(
        "packages/app",
        Path::new("/repo/packages/app"),
        &[&unit],
        &suites,
        0,
    );
    assert!(results[0].passed);
}

#[test]
fn list_commands_of_vitest_and_jest() {
    assert_eq!(
        build_list_command(" pnpm exec vitest ", JsRunnerKind::Vitest),
        "pnpm exec vitest list --filesOnly --json"
    );
    assert_eq!(
        build_list_command("npx jest", JsRunnerKind::Jest),
        "npx jest --listTests --json"
    );
}

#[test]
fn file_lists_are_found_between_other_lines() {
    let list = |text: &str| parse_file_list(text);
    let files = |paths: &[&str]| -> Option<Vec<String>> {
        Some(paths.iter().map(ToString::to_string).collect())
    };
    // Vitest, with the name of its project.
    assert_eq!(
        list(
            "[\n  {\n    \"file\": \"C:/p/checks/a.js\",\n    \"projectName\": \"unit\"\n  },\n  { \"file\": \"C:/p/b.test.js\" }\n]\n"
        ),
        files(&["C:/p/checks/a.js", "C:/p/b.test.js"])
    );
    // Jest.
    assert_eq!(
        list("[\"C:\\\\p\\\\a.test.js\"]"),
        files(&["C:\\p\\a.test.js"])
    );
    assert_eq!(list("[]\n"), files(&[]));
    // Lines of a package manager and of the config.
    assert_eq!(
        list(
            "yarn run v1.22.22\n$ jest --listTests --json\n[config] loaded\n[1, 2]\n[\"/p/a.js\"]\nDone in 0.52s.\n"
        ),
        files(&["/p/a.js"])
    );
    for text in [
        "",
        "\n",
        "No tests found\n",
        "[config] loaded\n",
        "[\"/p/a.js\"",
    ] {
        assert_eq!(list(text), None, "{text:?}");
    }
}

/// Lists the test files of the project in `web` with a runner that prints
/// `output` and ends with `exit_code`.
fn list_with(root: &Path, kind: &str, output: &str, exit_code: i32) -> TestFiles {
    let printed = root.join("printed.txt");
    fs::write(&printed, output).unwrap();
    let printed = printed.to_string_lossy();
    let (script, text, start) = if cfg!(windows) {
        let text = format!("@type \"{printed}\"\r\n@exit /b {exit_code}\r\n");
        (format!("{kind}.cmd"), text, "")
    } else {
        let text = format!("cat '{printed}'\nexit {exit_code}\n");
        (format!("{kind}.sh"), text, "sh ")
    };
    let script = root.join(script);
    fs::write(&script, text).unwrap();
    fs::create_dir_all(root.join("web")).unwrap();
    JsRunner::new(Some(format!("{start}\"{}\"", script.display())))
        .list_test_files(root, "web")
        .unwrap()
}

#[test]
fn listed_files_are_relative_to_the_repository() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let absolute = |rel: &str| root.join(rel).to_string_lossy().into_owned();
    let expected =
        |files: &[&str]| TestFiles::Listed(files.iter().map(ToString::to_string).collect());

    let slashed = absolute("web/checks/a.js").replace('\\', "/");
    let vitest = serde_json::json!([
        { "file": slashed },
        { "file": absolute("shared/b.js") },
        { "file": "checks/../c.js" },
    ]);
    assert_eq!(
        list_with(root, "vitest", &vitest.to_string(), 0),
        expected(&["shared/b.js", "web/c.js", "web/checks/a.js"])
    );

    let jest = serde_json::json!([absolute("web/test.js")]);
    assert_eq!(
        list_with(root, "jest", &jest.to_string(), 0),
        expected(&["web/test.js"])
    );
    assert_eq!(list_with(root, "jest", "[]", 0), expected(&[]));

    // A file outside the repository keeps its path.
    let outside = TempDir::new().unwrap();
    let outside = outside.path().join("x.js").to_string_lossy().into_owned();
    let TestFiles::Listed(files) =
        list_with(root, "vitest", &serde_json::json!([outside]).to_string(), 0)
    else {
        panic!("a list");
    };
    assert_eq!(files, BTreeSet::from([outside.replace('\\', "/")]));
}

#[test]
fn a_runner_that_cannot_list_says_why() {
    let tmp = TempDir::new().unwrap();
    let reason =
        |output: &str, exit_code: i32| match list_with(tmp.path(), "vitest", output, exit_code) {
            TestFiles::Failed(reason) => reason,
            other => panic!("a reason expected, not {other:?}"),
        };

    let failed = reason(
        "cac.js:403\n  throw new CACError(`Unknown option`)\nCACError: Unknown option `--filesOnly`\n    at Command.run\nNode.js v22\n",
        1,
    );
    assert!(
        failed.ends_with(
            "list --filesOnly --json` ended with exit code 1: CACError: Unknown option `--filesOnly`"
        ),
        "{failed}"
    );
    let last_line = reason("something\nCommand \"vitest\" not found\n", 3);
    assert!(
        last_line.ends_with("ended with exit code 3: Command \"vitest\" not found"),
        "{last_line}"
    );
    let silent = reason("", 2);
    assert!(silent.ends_with("ended with exit code 2"), "{silent}");
    // A list of a failed command is no answer, and neither is a run without one.
    assert!(reason("[]", 1).contains("exit code 1"));
    assert!(reason("Tests passed\n", 0).ends_with("printed no list of files"));
}
