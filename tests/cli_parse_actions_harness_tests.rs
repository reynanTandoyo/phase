//! Tests for the clap command tree: every subcommand parses, arguments land in

#[path = "support/cli_parse.rs"]
mod support;

use clap::error::ErrorKind;
use clap_complete::aot::Shell;
use phase::cli::{AgentsAction, Command, Harness, HooksAction, SkillAction};
use support::*;

#[test]
fn hooks_actions_take_a_harness_that_defaults_to_all() -> TestResult {
    let Command::Hooks(install) = command(&["hooks", "install"])? else {
        return Err("not hooks".into());
    };
    assert!(matches!(&install.action, HooksAction::Install(h) if h.harness == Harness::All));

    let Command::Hooks(uninstall) = command(&["hooks", "uninstall", "--harness", "claude"])? else {
        return Err("not hooks".into());
    };
    assert!(matches!(&uninstall.action, HooksAction::Uninstall(h) if h.harness == Harness::Claude));

    let Command::Hooks(status) = command(&["hooks", "status", "--harness", "antigravity"])? else {
        return Err("not hooks".into());
    };
    assert!(matches!(&status.action, HooksAction::Status(h) if h.harness == Harness::Antigravity));
    Ok(())
}

#[test]
fn skill_actions_take_a_harness() -> TestResult {
    let Command::Skill(install) = command(&["skill", "install", "--harness", "all"])? else {
        return Err("not skill".into());
    };
    assert!(matches!(&install.action, SkillAction::Install(h) if h.harness == Harness::All));

    let Command::Skill(uninstall) = command(&["skill", "uninstall", "--harness", "claude"])? else {
        return Err("not skill".into());
    };
    assert!(matches!(&uninstall.action, SkillAction::Uninstall(h) if h.harness == Harness::Claude));
    Ok(())
}

#[test]
fn agents_has_install_and_check() -> TestResult {
    assert!(
        matches!(command(&["agents", "install"])?, Command::Agents(a) if matches!(a.action, AgentsAction::Install(_)))
    );
    assert!(
        matches!(command(&["agents", "check"])?, Command::Agents(a) if matches!(a.action, AgentsAction::Check(_)))
    );
    Ok(())
}

#[test]
fn log_limit_defaults_to_twenty() -> TestResult {
    assert!(matches!(command(&["log"])?, Command::Log(a) if a.limit == 20));
    assert!(matches!(command(&["log", "--limit", "5"])?, Command::Log(a) if a.limit == 5));
    Ok(())
}

#[test]
fn help_topic_is_optional() -> TestResult {
    assert!(matches!(command(&["help"])?, Command::Help(a) if a.topic.is_empty()));
    assert!(
        matches!(command(&["help", "orchestrator"])?, Command::Help(a) if a.topic == ["orchestrator"])
    );
    assert!(
        matches!(command(&["help", "run", "test"])?, Command::Help(a) if a.topic == ["run", "test"])
    );
    Ok(())
}

#[test]
fn completions_takes_a_shell() -> TestResult {
    let shells = [
        ("bash", Shell::Bash),
        ("zsh", Shell::Zsh),
        ("fish", Shell::Fish),
        ("powershell", Shell::PowerShell),
        ("elvish", Shell::Elvish),
    ];
    for (text, expected) in shells {
        assert!(
            matches!(command(&["completions", text])?, Command::Completions(a) if a.shell == expected),
            "shell {text}"
        );
    }
    Ok(())
}

// ---------------------------------------------------------- invalid input

#[test]
fn invalid_arguments_are_rejected_by_the_parser() {
    let invalid: &[&[&str]] = &[
        &[],
        &["bogus"],
        &["status", "--bogus"],
        &["run"],
        &["run", "deploy"],
        &["run", "build", "--alone"],
        &["run", "live-check", "--alone"],
        &["run", "clean", "--alone"],
        &["defer"],
        &["defer", "T-001"],
        &["defer", "--reason", "x"],
        &["land", "T-001", "--already-landed"],
        &["land", "T-001", "--already-landed", "abc1234", "--check"],
        &["dispatch"],
        &["dispatch", "T-001", "--runner", "gemini"],
        &["dispatch", "T-001", "--runner"],
        &["model"],
        &["set"],
        &["set", "finished"],
        &["config"],
        &["config", "merge"],
        &["hooks"],
        &["hooks", "install", "--harness", "vim"],
        &["skill"],
        &["skill", "status"],
        &["agents"],
        &["agents", "remove"],
        &["log", "--limit", "many"],
        &["log", "--limit", "-1"],
        &["completions"],
        &["completions", "tcsh"],
        &["start", "--only"],
        &["status", "extra"],
        &["--dir"],
    ];
    for args in invalid {
        let error = parse(args).err();
        assert!(error.is_some(), "arguments {args:?} should not parse");
    }
}

#[test]
fn clap_help_subcommand_form_is_not_built_in() {
    // With the built-in help subcommand disabled, `help run` is our help with a
    // topic, so it parses instead of printing clap's help for `run`.
    assert!(matches!(
        command(&["help", "run"]),
        Ok(Command::Help(args)) if args.topic == ["run"]
    ));
}

#[test]
fn help_and_version_flags_are_display_requests() {
    for flag in ["--help", "-h", "--version", "-V"] {
        let error = parse(&[flag]).err();
        assert!(
            matches!(
                error.as_ref().map(clap::Error::kind),
                Some(ErrorKind::DisplayHelp | ErrorKind::DisplayVersion)
            ),
            "flag {flag}"
        );
    }
}
