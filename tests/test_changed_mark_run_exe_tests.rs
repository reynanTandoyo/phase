//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cmd::run::TEST_ALL_VAR;
use phase::select::mark::{Mark, SELECTION_PATH_VAR, root_key};

use phase::state::{JournalEntry, PhaseKind, StateStore};
use serde_json::json;
use std::fs;
use std::path::Path;
use std::process::Command;
use support1::*;
use support2::*;
use support3::*;
use tempfile::TempDir;

// ------------------------------- the mark for phase run test (DEC-079)

/// The real binary in an untraced Python project of two test files. Its runner
/// is a fake tool that writes no report, so every unit fails; a failed run
/// leaves its mark too.
struct MarkProject {
    project: PyProject,
    tools: TempDir,
}

impl MarkProject {
    fn new() -> Self {
        let tools = TempDir::new().expect("tools dir");
        install_fake_prereqs(tools.path());
        let toml = "live_check_cmd = \"exit 0\"\n\n[test_select]\ntracer = \"off\"\npython_runner = \"todo\"\n";
        Self {
            project: PyProject::new(&[], Some(toml)),
            tools,
        }
    }

    fn phase(&self, args: &[&str], selection_path: Option<&Path>) -> std::process::Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_phase"));
        cmd.arg("--dir")
            .arg(self.project.root())
            .args(args)
            .env("PATH", path_with_prefix(self.tools.path()))
            .env("PHASE_QUEUE_DIR", self.tools.path().join("queue"))
            .env_remove("PHASE_QUEUE_TOKEN")
            .env_remove(SELECTION_PATH_VAR)
            .stdin(std::process::Stdio::null());
        if let Some(path) = selection_path {
            cmd.env(SELECTION_PATH_VAR, path);
        }
        cmd.output().expect("run phase")
    }
}

/// Compiles a fake pytest executable into `tools_dir` that reads each `.py`
/// test file passed to it and writes a passing JUnit XML report.
fn install_passing_pytest(tools_dir: &Path) {
    let src = tools_dir.join("passing_pytest.rs");
    fs::write(
        &src,
        r#"use std::env;
use std::fs;
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("passing_pytest 1.0.0");
        return;
    }
    if let Some(report) = args.iter().find_map(|a| a.strip_prefix("--junitxml=")) {
        let mut cases = String::new();
        for arg in args.iter().filter(|a| a.ends_with(".py")) {
            let _ = fs::read_to_string(arg);
            let cls = arg.trim_end_matches(".py").replace(['/', '\\'], ".");
            cases.push_str(&format!(
                "<testcase classname=\"{cls}\" name=\"test_ok\" file=\"{arg}\" line=\"1\" time=\"0.01\"/>"
            ));
        }
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><testsuites><testsuite name=\"pytest\">{cases}</testsuite></testsuites>"
        );
        fs::write(report, xml).expect("write junit");
    }
}
"#,
    )
    .expect("write passing_pytest.rs");
    let suffix = std::env::consts::EXE_SUFFIX;
    let bin = tools_dir.join(format!("passing_pytest{suffix}"));
    let built = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg("--edition=2021")
        .arg("-o")
        .arg(&bin)
        .arg(&src)
        .output()
        .expect("compile passing_pytest");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
}

#[test]
fn a_run_with_the_variable_appends_one_line_and_a_dry_run_none() {
    let env = MarkProject::new();
    let file = env.tools.path().join("marks.jsonl");
    let marks = || -> Vec<Mark> {
        fs::read_to_string(&file)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).expect("a mark"))
            .collect()
    };

    env.phase(&["test-changed", "--dry-run"], Some(&file));
    env.phase(&["test-changed", "--explain", "src/a.py"], Some(&file));
    assert!(marks().is_empty());

    env.phase(&["test-changed"], Some(&file));
    env.phase(&["test-changed", "--all"], Some(&file));
    env.phase(&["test-changed", "--audit"], Some(&file));
    let marks = marks();
    let flags: Vec<(bool, bool)> = marks.iter().map(|mark| (mark.all, mark.audit)).collect();
    assert_eq!(flags, [(false, false), (true, false), (false, true)]);
    for mark in &marks {
        assert_eq!(mark.root, root_key(env.project.root()));
        assert!(!mark.traced);
        let python = &mark.stacks["python"];
        assert_eq!(mark.stacks.len(), 1);
        assert_eq!(
            (
                python.counts.units,
                python.counts.picked,
                python.counts.skipped
            ),
            (2, 2, 0)
        );
        assert_eq!(
            python.picked_ids,
            [PY_A, PY_B].map(ToString::to_string).into()
        );
    }
}

#[test]
fn a_selection_file_that_cannot_be_written_is_only_a_warning() {
    let env = MarkProject::new();
    let file = env.tools.path().join("no-such-folder").join("marks.jsonl");

    let plain = env.phase(&["test-changed"], None);
    let output = env.phase(&["test-changed"], Some(&file));

    let warning = "`phase run test` will not know what this run picked";
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(warning), "{stderr}");
    assert!(!String::from_utf8_lossy(&plain.stderr).contains(warning));
    assert_eq!(output.status.code(), plain.status.code());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Ran 2 of 2 test units"), "{stdout}");
}

#[test]
fn phase_run_test_sees_a_direct_call_and_a_call_inside_a_script() {
    let env = MarkProject::new();
    let root = env.project.root();
    let call = format!("\"{}\" test-changed", env!("CARGO_BIN_EXE_phase"));
    let script = if cfg!(windows) {
        write(root, "check.cmd", &format!("@echo off\r\n{call}\r\n"));
        ".\\check.cmd"
    } else {
        write(root, "check.sh", &format!("{call}\n"));
        "sh ./check.sh"
    };
    let config = fs::read_to_string(root.join("phase.toml")).expect("phase.toml");
    for cmd in [call.as_str(), script] {
        let toml = format!("test_cmd = {cmd:?}\n{config}");
        phase::accepted::write_accepted_bytes(&env.project.repo, toml.as_bytes())
            .expect("accept the config");

        let output = env.phase(&["run", "test"], None);

        let state = StateStore::from_repo(&env.project.repo)
            .read_unlocked()
            .expect("state");
        let selection = state
            .after_cycle
            .test
            .and_then(|run| run.selection)
            .unwrap_or_else(|| panic!("no selection for {cmd}: {output:?}"));
        assert_eq!(selection.line(), "tests: 2 of 2 picked, 0 skipped");
        assert!(!selection.all && !selection.traced);
    }
}

#[test]
fn phase_run_test_all_passes_env_var_directly_and_through_a_script_and_runs_every_unit() {
    let tools = TempDir::new().expect("tools dir");
    install_fake_prereqs(tools.path());
    install_passing_pytest(tools.path());

    let tracer_works = phase::select::trace::tracer().check().is_ok();
    let tracer_line = if tracer_works {
        ""
    } else {
        "tracer = \"off\"\n"
    };
    let base_toml = format!(
        "live_check_cmd = \"exit 0\"\n\n[test_select]\n{tracer_line}python_runner = \"passing_pytest\"\n"
    );
    let project = PyProject::new(&[], Some(&base_toml));
    let root = project.root();

    let run_phase = |args: &[&str], extra_env: Option<(&str, &str)>| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_phase"));
        cmd.arg("--dir")
            .arg(root)
            .args(args)
            .env("PATH", path_with_prefix(tools.path()))
            .env("PHASE_QUEUE_DIR", tools.path().join("queue"))
            .env_remove("PHASE_QUEUE_TOKEN")
            .env_remove(SELECTION_PATH_VAR)
            .env_remove(TEST_ALL_VAR)
            .stdin(std::process::Stdio::null());
        if let Some((key, value)) = extra_env {
            cmd.env(key, value);
        }
        cmd.output().expect("run phase")
    };

    // Put the repo in DONE so `phase run test --all` is allowed without a terminal.
    let store = StateStore::from_repo(&project.repo);
    store
        .mutate_locked_with_journal(JournalEntry::new("test", "setup", json!({})), |state| {
            state.phase = PhaseKind::Done;
            Ok(())
        })
        .expect("set DONE");

    // 1. Direct `PHASE_TEST_ALL=1` on `phase test-changed --dry-run` selects
    // every unit with the reason of `--all`, while `"0"` or unset does not.
    let dry_all = run_phase(
        &["--json", "test-changed", "--dry-run"],
        Some((TEST_ALL_VAR, "1")),
    );
    assert!(
        dry_all.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&dry_all.stdout),
        String::from_utf8_lossy(&dry_all.stderr)
    );
    let dry_json: serde_json::Value =
        serde_json::from_slice(&dry_all.stdout).expect("dry-run json");
    assert_eq!(dry_json["data"]["all"], true);
    let reasons: Vec<&str> = dry_json["data"]["selected"]
        .as_array()
        .expect("selected")
        .iter()
        .map(|item| item["reason"].as_str().expect("reason"))
        .collect();
    assert_eq!(reasons, ["all tests requested", "all tests requested"]);

    let dry_zero = run_phase(
        &["--json", "test-changed", "--dry-run"],
        Some((TEST_ALL_VAR, "0")),
    );
    assert!(dry_zero.status.success());
    let zero_json: serde_json::Value =
        serde_json::from_slice(&dry_zero.stdout).expect("dry-run zero json");
    assert_eq!(zero_json["data"]["all"], false);

    // 2. End-to-end `phase run test --all` directly and via a wrapper script.
    let call = format!("\"{}\" test-changed", env!("CARGO_BIN_EXE_phase"));
    let script = if cfg!(windows) {
        write(root, "check.cmd", &format!("@echo off\r\n{call}\r\n"));
        ".\\check.cmd"
    } else {
        write(root, "check.sh", &format!("{call}\n"));
        "sh ./check.sh"
    };
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add check script"]);

    for cmd in [call.as_str(), script] {
        let toml = format!("test_cmd = {cmd:?}\n{base_toml}");
        write(root, "phase.toml", &toml);
        git(root, &["add", "phase.toml"]);
        git(root, &["commit", "-m", "configure test_cmd"]);
        phase::accepted::write_accepted_bytes(&project.repo, toml.as_bytes())
            .expect("accept config");

        // Warm the pass store so unchanged units would be skipped on a normal run.
        let first = run_phase(&["--json", "run", "test"], None);
        assert!(
            first.status.success(),
            "first run for {cmd}: {}\n{}",
            String::from_utf8_lossy(&first.stdout),
            String::from_utf8_lossy(&first.stderr)
        );

        // Normal `phase run test`: on hosts with a tracer, unchanged units are skipped.
        let normal = run_phase(&["--json", "run", "test"], None);
        assert!(normal.status.success());
        let normal_json: serde_json::Value =
            serde_json::from_slice(&normal.stdout).expect("normal json");
        assert!(normal_json["data"].get("all").is_none(), "{normal_json}");
        assert_eq!(normal_json["data"]["selection"]["all"], false);
        if tracer_works {
            assert_eq!(
                normal_json["data"]["selection"]["stacks"]["python"]["picked"], 0,
                "normal run should skip unchanged units: {normal_json}"
            );
            assert_eq!(
                normal_json["data"]["selection"]["stacks"]["python"]["skipped"], 2,
                "{normal_json}"
            );
        }

        // `phase run test --all`: selects and runs every unit even though nothing changed,
        // both when `test_cmd` calls `phase test-changed` directly and through a script.
        let all_out = run_phase(&["--json", "run", "test", "--all"], None);
        assert!(
            all_out.status.success(),
            "--all run for {cmd}: {}\n{}",
            String::from_utf8_lossy(&all_out.stdout),
            String::from_utf8_lossy(&all_out.stderr)
        );
        let all_json: serde_json::Value =
            serde_json::from_slice(&all_out.stdout).expect("all json");
        assert_eq!(all_json["data"]["all"], true, "{all_json}");
        assert_eq!(all_json["data"]["selection"]["all"], true, "{all_json}");
        assert_eq!(
            all_json["data"]["selection"]["stacks"]["python"],
            json!({ "units": 2, "picked": 2, "skipped": 0 }),
            "{all_json}"
        );
        assert_eq!(all_json["data"]["warnings"], json!([]), "{all_json}");

        let entry = store.read_journal().expect("journal").pop().expect("entry");
        assert_eq!(entry.action, "plain_run");
        assert_eq!(entry.details["all"], true);
        assert_eq!(entry.details["selection"]["all"], true);

        let state = store.read_unlocked().expect("state");
        let selection = state
            .after_cycle
            .test
            .and_then(|run| run.selection)
            .expect("recorded selection");
        assert!(selection.all);
        assert_eq!(selection.line(), "tests: 2 of 2 picked, 0 skipped");
    }
}
