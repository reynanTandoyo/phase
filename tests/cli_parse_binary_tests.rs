//! Tests for the clap command tree: every subcommand parses, arguments land in

#[path = "support/cli_parse.rs"]
mod support;

use phase::cli::Command;
use serde_json::Value;
use std::error::Error;
use std::process::{Command as Process, Output};
use support::*;

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// A directory that does not exist, so any command that touches the
/// repository fails the same way on every machine. Nothing is created in it.
fn missing_dir(root: &tempfile::TempDir) -> String {
    root.path()
        .join("no-such-repo")
        .to_string_lossy()
        .into_owned()
}

/// Runs the binary with no stdin, as an agent shell tool would.
fn phase_without_stdin(args: &[&str]) -> Result<Output, Box<dyn Error>> {
    Ok(Process::new(env!("CARGO_BIN_EXE_phase"))
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()?)
}

// ------------------------------------------------------------- the binary

#[test]
fn every_subcommand_answers_help_with_exit_zero() -> TestResult {
    for (args, name) in VALID {
        // `--help` follows the subcommand path only (no positional values).
        let path: Vec<&str> = args
            .iter()
            .copied()
            .take_while(|arg| !arg.starts_with('-') && !arg.starts_with("T-"))
            .collect();
        let mut full = path.clone();
        full.push("--help");
        let output = phase(&full)?;
        assert_eq!(output.status.code(), Some(0), "{name}: {}", stderr(&output));
        assert!(stdout(&output).contains("Usage:"), "{name}");
    }
    Ok(())
}

#[test]
fn top_level_help_lists_every_subcommand() -> TestResult {
    let output = phase(&["--help"])?;
    assert_eq!(output.status.code(), Some(0));
    let text = stdout(&output);
    for name in [
        "init",
        "status",
        "start",
        "run",
        "baseline",
        "advance",
        "back",
        "defer",
        "adopt",
        "dispatch",
        "land",
        "leave",
        "model",
        "set",
        "off",
        "repair",
        "config",
        "guard",
        "hooks",
        "skill",
        "agents",
        "log",
        "history",
        "queue",
        "help",
        "completions",
        "version",
    ] {
        assert!(
            text.lines().any(|line| line.trim_start().starts_with(name)),
            "help does not list {name}:\n{text}"
        );
    }
    assert!(text.contains("--json"));
    assert!(text.contains("--dir"));
    Ok(())
}

#[test]
fn invalid_arguments_exit_with_code_two() -> TestResult {
    let cases: &[&[&str]] = &[
        &[],
        &["bogus"],
        &["status", "--bogus"],
        &["run", "deploy"],
        &["run", "build", "--alone"],
        &["run", "live-check", "--alone"],
        &["run", "clean", "--alone"],
        &["defer", "T-001"],
        &["dispatch", "T-001", "--runner", "gemini"],
        &["set", "finished"],
        &["hooks", "install", "--harness", "vim"],
        &["log", "--limit", "many"],
        &["history", "--limit", "many"],
        &["history", "--limit", "5", "--all"],
        &["history", "last", "--all"],
        &["completions", "tcsh"],
    ];
    for args in cases {
        let output = phase(args)?;
        assert_eq!(output.status.code(), Some(2), "arguments {args:?}");
        assert!(stdout(&output).is_empty(), "arguments {args:?}");
        let err = stderr(&output);
        assert!(err.starts_with("error[invalid_args]:"), "{args:?}: {err}");
    }
    Ok(())
}

#[test]
fn invalid_arguments_with_json_print_one_error_envelope_on_stdout() -> TestResult {
    let output = phase(&["--json", "bogus"])?;
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).is_empty(), "{}", stderr(&output));
    let text = stdout(&output);
    assert_eq!(text.lines().count(), 1, "{text}");
    let value: Value = serde_json::from_str(&text)?;
    assert_eq!(value["ok"], false);
    assert_eq!(value["data"], Value::Null);
    assert_eq!(value["error"]["code"], "invalid_args");
    assert!(
        value["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("bogus"))
    );
    Ok(())
}

#[test]
fn version_prints_the_crate_version() -> TestResult {
    let output = phase(&["version"])?;
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        stdout(&output).trim(),
        format!("phase {}", env!("CARGO_PKG_VERSION"))
    );
    assert!(stderr(&output).is_empty());
    Ok(())
}

#[test]
fn version_with_json_prints_one_success_envelope() -> TestResult {
    let output = phase(&["version", "--json"])?;
    assert_eq!(output.status.code(), Some(0));
    let text = stdout(&output);
    assert_eq!(text.lines().count(), 1, "{text}");
    let value: Value = serde_json::from_str(&text)?;
    assert_eq!(value["ok"], true);
    assert_eq!(value["command"], "version");
    assert_eq!(value["data"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(value["error"], Value::Null);
    assert!(stderr(&output).is_empty());
    Ok(())
}

#[test]
fn version_flag_prints_and_exits_zero() -> TestResult {
    let output = phase(&["--version"])?;
    assert_eq!(output.status.code(), Some(0));
    assert!(stdout(&output).contains(env!("CARGO_PKG_VERSION")));
    Ok(())
}

#[test]
fn a_failing_command_prints_one_human_error_on_stderr() -> TestResult {
    let root = tempfile::tempdir()?;
    let dir = missing_dir(&root);
    let output = phase_without_stdin(&["status", "--dir", &dir])?;
    let code = output.status.code();
    assert!(matches!(code, Some(1..=3)), "exit code {code:?}");
    assert!(stdout(&output).is_empty(), "{}", stdout(&output));
    let err = stderr(&output);
    assert!(err.starts_with("error["), "{err}");
    assert_eq!(err.matches("error[").count(), 1, "{err}");
    Ok(())
}

#[test]
fn a_failing_command_with_json_prints_one_error_envelope_on_stdout() -> TestResult {
    let root = tempfile::tempdir()?;
    let dir = missing_dir(&root);
    let output = phase_without_stdin(&["run", "test", "--json", "--dir", &dir])?;
    let code = output.status.code();
    assert!(matches!(code, Some(1..=3)), "exit code {code:?}");
    assert!(stderr(&output).is_empty(), "{}", stderr(&output));
    let text = stdout(&output);
    assert_eq!(text.lines().count(), 1, "{text}");
    let value: Value = serde_json::from_str(&text)?;
    assert_eq!(value["ok"], false);
    assert_eq!(value["command"], "run test");
    assert_eq!(value["data"], Value::Null);
    assert!(value["next"].is_array());
    let error = &value["error"];
    let error_code = error["code"].as_str().ok_or("error.code is not a string")?;
    assert!(
        !error_code.is_empty()
            && error_code
                .chars()
                .all(|c| c.is_ascii_lowercase() || c == '_'),
        "{error_code}"
    );
    assert!(error["message"].as_str().is_some_and(|m| !m.is_empty()));
    assert!(error["hint"].is_null() || error["hint"].is_string());
    assert!(error["fixes"].is_array());
    Ok(())
}

#[test]
fn every_command_answers_json_with_one_consistent_envelope() -> TestResult {
    for (args, name) in VALID {
        // `guard` is a hook entry point: it reads stdin and prints nothing when it allows.
        if *name == "guard" {
            continue;
        }
        let root = tempfile::tempdir()?;
        let dir = root.path().to_string_lossy().into_owned();
        let mut full: Vec<&str> = args.to_vec();
        // What follows `--` belongs to the command that phase runs.
        let end = full
            .iter()
            .position(|arg| *arg == "--")
            .unwrap_or(full.len());
        full.splice(end..end, ["--json", "--dir", &dir]);
        let output = phase_without_stdin(&full)?;
        let text = stdout(&output);
        assert_eq!(text.lines().count(), 1, "{name}: {text}");
        assert!(stderr(&output).is_empty(), "{name}: {}", stderr(&output));
        let value: Value = serde_json::from_str(&text)?;
        assert_eq!(value["command"], *name, "{name}");
        assert!(value["next"].is_array(), "{name}");
        let ok = value["ok"].as_bool().ok_or("ok is not a bool")?;
        let code = output.status.code();
        if ok {
            assert_eq!(code, Some(0), "{name}");
            assert!(value["error"].is_null(), "{name}");
        } else {
            assert!(matches!(code, Some(1..=3)), "{name}: exit code {code:?}");
            assert!(value["data"].is_null(), "{name}");
            assert!(value["error"]["code"].is_string(), "{name}");
            assert!(value["error"]["message"].is_string(), "{name}");
        }
    }
    Ok(())
}

#[test]
fn history_takes_which_limit_and_all() -> TestResult {
    assert!(matches!(
        command(&["history"])?,
        Command::History(a) if a.which.is_none() && a.limit.is_none() && !a.all
    ));
    assert!(matches!(
        command(&["history", "T-001"])?,
        Command::History(a) if a.which.as_deref() == Some("T-001")
    ));
    assert!(matches!(
        command(&["history", "--limit", "3"])?,
        Command::History(a) if a.limit == Some(3)
    ));
    assert!(matches!(
        command(&["history", "--all"])?,
        Command::History(a) if a.all
    ));
    Ok(())
}

#[test]
fn finish_and_run_clean_help_describe_cache_limit_and_defaults() -> TestResult {
    let finish = phase(&["finish", "--help"])?;
    assert_eq!(finish.status.code(), Some(0));
    let finish_help = stdout(&finish);
    assert!(
        finish_help.contains("max_build_cache_gb")
            && finish_help.contains("clean_cmd")
            && finish_help.contains("kept"),
        "unexpected finish --help:\n{finish_help}"
    );

    let clean = phase(&["run", "clean", "--help"])?;
    assert_eq!(clean.status.code(), Some(0));
    let clean_help = stdout(&clean);
    assert!(
        clean_help.contains("clean_cmd")
            && clean_help.contains("cargo clean --profile dev")
            && clean_help.contains("flutter clean")
            && clean_help.contains("whatever the build-cache size is"),
        "unexpected run clean --help:\n{clean_help}"
    );
    Ok(())
}
