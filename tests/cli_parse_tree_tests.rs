//! Tests for the clap command tree: every subcommand parses, arguments land in

#[path = "support/cli_parse.rs"]
mod support;

use clap::CommandFactory;
use phase::cli::Cli;
use std::path::PathBuf;
use support::*;

// ---------------------------------------------------------------- the tree

#[test]
fn clap_accepts_the_command_definition() {
    Cli::command().debug_assert();
}

#[test]
fn every_subcommand_parses_to_its_own_variant() -> TestResult {
    for (args, name) in VALID {
        let parsed = command(args)?;
        assert_eq!(parsed.name(), *name, "arguments {args:?}");
    }
    Ok(())
}

#[test]
fn every_top_level_subcommand_is_covered() {
    let expected = [
        "init",
        "status",
        "start",
        "run",
        "test-changed",
        "baseline",
        "advance",
        "back",
        "finish",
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
    ];
    let cli = Cli::command();
    let mut actual: Vec<&str> = cli.get_subcommands().map(clap::Command::get_name).collect();
    actual.sort_unstable();
    let mut expected = expected.to_vec();
    expected.sort_unstable();
    assert_eq!(actual, expected);
}

#[test]
fn help_subcommand_is_ours_not_clap_built_in() -> TestResult {
    let cli = Cli::command();
    let help = cli
        .find_subcommand("help")
        .ok_or("no help subcommand defined")?;
    let about = help
        .get_about()
        .map(ToString::to_string)
        .unwrap_or_default();
    assert!(about.contains("playbook"), "about was {about:?}");
    assert!(help.get_arguments().any(|arg| arg.get_id() == "topic"));
    Ok(())
}

// ------------------------------------------------------------ global flags

#[test]
fn global_flags_default_to_text_output_in_the_current_directory() -> TestResult {
    let cli = parse(&["status"])?;
    assert!(!cli.json);
    assert_eq!(cli.dir, PathBuf::from("."));
    Ok(())
}

#[test]
fn global_flags_work_before_and_after_the_subcommand() -> TestResult {
    let before = parse(&["--json", "--dir", "repo", "status"])?;
    assert!(before.json);
    assert_eq!(before.dir, PathBuf::from("repo"));

    let after = parse(&["status", "--json", "--dir", "repo"])?;
    assert!(after.json);
    assert_eq!(after.dir, PathBuf::from("repo"));

    let nested = parse(&["hooks", "status", "--json", "--dir", "repo"])?;
    assert!(nested.json);
    assert_eq!(nested.dir, PathBuf::from("repo"));
    Ok(())
}
