//! Tests for test files that are written for Node's own test runner (T-387):
//! how they are found, how they run and what a missing Vitest or Jest gives.

#[path = "support/select_js.rs"]
mod support;

use phase::error::PhaseError;
use phase::runner::{Echo, RunOutcome};
use phase::select::js::{JsGraph, NODE_UNAVAILABLE, node_version};
use phase::select::js_run::{JsRunner, says_not_installed};
use phase::select::{Project, StackGraph, StackRunner, TestUnit};
use std::fs;
use std::path::Path;
use support::*;

const PASSING: &str =
    "const test = require('node:test');\ntest('adds', () => { if (1 + 1 !== 2) throw 1; });\n";
const FAILING: &str =
    "const test = require('node:test');\ntest('fails', () => { throw new Error('no'); });\n";
const VITEST: &str = "import { test } from 'vitest';\ntest('a', () => {});\n";
const PASSING_MJS: &str = "import { test } from 'node:test';\ntest('adds', () => {});\n";
const FAILING_MJS: &str =
    "import { test } from 'node:test';\ntest('fails', () => { throw new Error('no'); });\n";

/// The kind of the unit for the test file `test`.
fn kind<'a>(projects: &'a [Project], test: &str) -> &'a str {
    &unit(projects, test).run.kind
}

fn unit<'a>(projects: &'a [Project], test: &str) -> &'a TestUnit {
    let id = format!("js:{test}");
    projects
        .iter()
        .flat_map(|project| &project.units)
        .find(|unit| unit.id == id)
        .unwrap_or_else(|| panic!("no unit {id}"))
}

/// The projects whose runner is asked for its test files.
fn asked(files: &[(&str, &str)], js_runner: Option<&str>) -> Vec<String> {
    let (dir, universe) = repo(files);
    JsGraph::with_toolchain(NODE)
        .with_runner(js_runner.map(str::to_string))
        .list_requests(&universe, dir.path())
        .unwrap()
        .into_iter()
        .map(|request| request.dir)
        .collect()
}

fn has_node(root: &Path) -> bool {
    let found = node_version(root) != NODE_UNAVAILABLE;
    if !found {
        eprintln!("skipped: node is not installed");
    }
    found
}

/// The command that runs the Node test file `test` of `files`, with no js_runner.
fn node_command(files: &[(&str, &str)], test: &str) -> String {
    let (dir, _) = repo(files);
    let projects = discover(files);
    let unit = unit(&projects, test);
    let project = projects
        .iter()
        .find(|project| {
            project
                .units
                .iter()
                .any(|candidate| candidate.id == unit.id)
        })
        .unwrap();
    JsRunner::new(None)
        .unit_command(dir.path(), project, unit, dir.path())
        .unwrap()
        .unwrap()
        .command
}

fn outcome(exit_code: i32, stdout: &str, stderr: &str) -> RunOutcome {
    RunOutcome {
        exit_code,
        stdout: stdout.to_string(),
        stderr: stderr.to_string(),
        duration_ms: 1500,
        cpu_ms: None,
        peak_memory_bytes: None,
        timed_out: false,
    }
}

#[test]
fn only_a_file_that_imports_node_test_and_no_other_runner_is_a_node_test() {
    let projects = discover(&[
        ("package.json", "{}"),
        ("import.test.mjs", "import { test } from 'node:test';"),
        ("require.test.cjs", PASSING),
        ("vitest.test.js", VITEST),
        ("globals.test.js", "test('a', () => {});"),
        (
            "both.test.js",
            "import nodeTest from 'node:test'; import { test } from 'vitest';",
        ),
        (
            "jest.test.js",
            "import 'node:test'; import { test } from '@jest/globals';",
        ),
        ("comment.test.js", "// import 'node:test'\ntest('a');"),
    ]);
    assert_eq!(kind(&projects, "import.test.mjs"), "node");
    assert_eq!(kind(&projects, "require.test.cjs"), "node");
    for other in ["vitest", "globals", "both", "jest", "comment"] {
        assert_eq!(kind(&projects, &format!("{other}.test.js")), "file");
    }
}

#[test]
fn a_project_with_only_node_tests_is_asked_only_with_a_js_runner() {
    let files = [
        ("node/package.json", "{}"),
        ("node/a.test.js", PASSING),
        ("mixed/package.json", "{}"),
        ("mixed/a.test.js", PASSING),
        ("mixed/b.test.js", VITEST),
    ];
    assert_eq!(asked(&files, None), ["mixed"]);
    assert_eq!(asked(&files, Some("  ")), ["mixed"]);
    assert_eq!(asked(&files, Some("npm test")), ["mixed", "node"]);
}

#[test]
fn a_mixed_project_uses_the_runner_of_each_file() {
    let files = [
        ("web/package.json", PKG),
        ("web/src/a.test.js", PASSING),
        ("web/src/b.test.js", VITEST),
    ];
    let (dir, _) = repo(&files);
    let projects = discover(&files);
    let web = project(&projects, "web");
    let command = |runner: &JsRunner, test: &str| {
        runner
            .unit_command(dir.path(), web, unit(&projects, test), dir.path())
            .unwrap()
            .unwrap()
    };

    let found = JsRunner::new(None);
    let node = command(&found, "web/src/a.test.js");
    assert_eq!(node.command, "node --test src/a.test.js");
    assert_eq!(node.cwd, dir.path().join("web"));
    assert_eq!(node.report, None);

    // A configured runner gets every file.
    let configured = JsRunner::new(Some("my-vitest".to_string()));
    for test in ["web/src/a.test.js", "web/src/b.test.js"] {
        let command = command(&configured, test);
        assert!(
            command.command.starts_with("my-vitest run "),
            "{}",
            command.command
        );
        assert!(command.report.is_some());
    }
}

#[test]
fn the_exit_code_of_node_decides() {
    let files = [("package.json", "{}"), ("a.test.js", PASSING)];
    let (dir, _) = repo(&files);
    let projects = discover(&files);
    let unit = unit(&projects, "a.test.js");
    let runner = JsRunner::new(None);
    let command = runner
        .unit_command(dir.path(), &projects[0], unit, dir.path())
        .unwrap()
        .unwrap();
    for (exit_code, passed) in [(0, true), (1, false)] {
        let result = runner.unit_result(unit, &command, &outcome(exit_code, "", ""), Echo::Silent);
        assert_eq!(result.id, unit.id);
        assert_eq!(result.passed, passed);
        assert!((result.seconds - 1.5).abs() < 1e-9);
    }
}

#[test]
fn node_runs_a_passing_and_a_failing_file() {
    let files = [
        ("web/package.json", "{}"),
        ("web/bad.test.js", FAILING),
        ("web/my good.test.js", PASSING),
    ];
    let (dir, universe) = repo(&files);
    if !has_node(dir.path()) {
        return;
    }
    let projects = JsGraph::with_toolchain(NODE)
        .discover(&universe, dir.path())
        .unwrap();
    let web = project(&projects, "web");
    let units: Vec<&TestUnit> = web.units.iter().collect();
    let results = JsRunner::new(None)
        .run(dir.path(), web, &units, Echo::Silent)
        .unwrap();
    let passed: Vec<(&str, bool)> = results
        .iter()
        .map(|result| (result.id.as_str(), result.passed))
        .collect();
    assert_eq!(
        passed,
        [
            ("js:web/bad.test.js", false),
            ("js:web/my%20good.test.js", true)
        ]
    );
}

#[test]
fn a_missing_runner_is_one_error_that_names_it() {
    let files = [
        ("web/package.json", PKG),
        ("web/a.test.js", VITEST),
        ("web/b.test.js", VITEST),
        ("web/c.test.js", PASSING),
    ];
    let (dir, _) = repo(&files);
    // npx finds nothing in its cache and reaches no registry.
    let cache = dir
        .path()
        .join("cache")
        .to_string_lossy()
        .replace('\\', "/");
    let npmrc = format!("cache={cache}\nregistry=http://127.0.0.1:9/\nfetch-retries=0\n");
    fs::write(dir.path().join("web/.npmrc"), npmrc).unwrap();
    let projects = discover(&files);
    let web = project(&projects, "web");
    let units: Vec<&TestUnit> = web.units.iter().collect();
    let runner = JsRunner::new(None);

    let traced = runner
        .unit_command(dir.path(), web, units[0], dir.path())
        .unwrap_err();
    let untraced = runner
        .run(dir.path(), web, &units, Echo::Silent)
        .unwrap_err();
    for error in [traced, untraced] {
        let PhaseError::PrereqMissing { details } = error else {
            panic!("unexpected error {error:?}");
        };
        assert!(details.message.contains("Vitest"), "{}", details.message);
        assert!(details.message.contains("`web`"), "{}", details.message);
        assert!(details.hint.unwrap().contains("js_runner"));
    }
}

#[test]
fn package_managers_say_that_a_runner_is_not_installed() {
    for message in [
        "npm error npx canceled due to missing packages and no YES option: [\"jest@30.0.0\"]",
        "npm error code ENOTFOUND\nnpm error network request failed",
        "npm ERR! code ECONNREFUSED",
        " ERR_PNPM_RECURSIVE_EXEC_FIRST_FAIL  Command \"jest\" not found",
        "error Command \"jest\" not found.",
        "Usage Error: Couldn't find a script named \"jest\".",
        "error: Could not find an existing 'jest' binary to run. Stopping because --no-install was passed.",
    ] {
        assert!(
            says_not_installed("jest", &outcome(1, "", message)),
            "{message}"
        );
        assert!(
            says_not_installed("jest", &outcome(1, message, "")),
            "{message}"
        );
        assert!(!says_not_installed("jest", &outcome(0, message, "")));
    }
    let not_found = if cfg!(windows) { 9009 } else { 127 };
    assert!(says_not_installed("jest", &outcome(not_found, "", "")));
    // A runner that starts and fails is installed.
    for message in ["SyntaxError: Unexpected token", "npm error code EJSONPARSE"] {
        assert!(!says_not_installed("jest", &outcome(1, "", message)));
    }
}

#[test]
fn node_gets_no_test_flag_for_a_path_with_pattern_characters() {
    // `node --test` reads its file arguments as patterns: with brackets it runs nothing.
    let files = [
        ("package.json", "{}"),
        ("tests/[id].test.mjs", PASSING_MJS),
        ("app/[id]/page.test.mjs", PASSING_MJS),
        ("src/a.test.js", PASSING),
    ];
    for test in ["tests/[id].test.mjs", "app/[id]/page.test.mjs"] {
        let command = node_command(&files, test);
        assert!(command.starts_with("node "), "{command}");
        assert!(!command.contains("--test"), "{command}");
        assert!(command.contains(test), "{command}");
    }
    assert_eq!(
        node_command(&files, "src/a.test.js"),
        "node --test src/a.test.js"
    );
}

#[test]
fn a_failing_bracketed_node_file_fails_its_unit() {
    let files = [
        ("web/package.json", "{}"),
        ("web/[bad].test.mjs", FAILING_MJS),
    ];
    let (dir, universe) = repo(&files);
    if !has_node(dir.path()) {
        return;
    }
    let projects = JsGraph::with_toolchain(NODE)
        .discover(&universe, dir.path())
        .unwrap();
    let web = project(&projects, "web");
    let units: Vec<&TestUnit> = web.units.iter().collect();
    let results = JsRunner::new(None)
        .run(dir.path(), web, &units, Echo::Silent)
        .unwrap();
    let passed: Vec<(&str, bool)> = results
        .iter()
        .map(|result| (result.id.as_str(), result.passed))
        .collect();
    assert_eq!(passed, [("js:web/[bad].test.mjs", false)]);
}
