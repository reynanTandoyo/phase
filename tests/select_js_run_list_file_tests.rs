#[path = "support/select_js_run.rs"]
mod support;

use phase::runner::{Echo, RunOutcome};
use phase::select::js_run::{
    JsRunner, JsRunnerKind, build_list_command, evaluate_units, parse_file_list, parse_js_report,
};
use phase::select::{StackRunner, TestFiles, UnitCommand};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use support::*;
use tempfile::TempDir;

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
