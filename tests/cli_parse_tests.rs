//! Tests for the clap command tree: every subcommand parses, arguments land in
//! the right fields, invalid input is rejected, and the binary maps parse
//! errors to exit code 2 and not-yet-implemented commands to exit code 1.

use std::error::Error;
use std::path::PathBuf;
use std::process::{Command as Process, Output};

use clap::error::ErrorKind;
use clap::{CommandFactory, Parser};
use clap_complete::aot::Shell;
use phase::cli::{
    AgentsAction, BaselineAction, Cli, Command, ConfigAction, Harness, HooksAction, PhaseName,
    RunProbeArgs, RunTarget, RunTestArgs, Runner, SkillAction,
};
use serde_json::Value;

type TestResult = Result<(), Box<dyn Error>>;

/// Every subcommand path with the arguments that make it valid, and the name
/// `Command::name` reports for it.
const VALID: &[(&[&str], &str)] = &[
    (&["init"], "init"),
    (&["status"], "status"),
    (&["start"], "start"),
    (&["run", "test"], "run test"),
    (&["run", "build"], "run build"),
    (&["run", "live-check"], "run live-check"),
    (
        &[
            "run",
            "probe",
            "--reason",
            "measure size",
            "--",
            "echo",
            "ok",
        ],
        "run probe",
    ),
    (&["test-changed"], "test-changed"),
    (&["baseline"], "baseline"),
    (&["baseline", "accept"], "baseline accept"),
    (&["advance"], "advance"),
    (&["back"], "back"),
    (&["finish"], "finish"),
    (&["defer", "T-001", "--reason", "blocked"], "defer"),
    (&["dispatch", "T-001"], "dispatch"),
    (&["land", "T-001"], "land"),
    (&["leave", "T-001"], "leave"),
    (&["model", "T-001"], "model"),
    (&["set", "code"], "set"),
    (&["off"], "off"),
    (&["repair"], "repair"),
    (&["config", "accept"], "config accept"),
    (&["config", "diff"], "config diff"),
    (&["guard"], "guard"),
    (&["hooks", "install"], "hooks install"),
    (&["hooks", "uninstall"], "hooks uninstall"),
    (&["hooks", "status"], "hooks status"),
    (&["skill", "install"], "skill install"),
    (&["skill", "uninstall"], "skill uninstall"),
    (&["agents", "install"], "agents install"),
    (&["agents", "check"], "agents check"),
    (&["log"], "log"),
    (&["history"], "history"),
    (&["queue"], "queue"),
    (&["queue", "free-screen"], "queue free-screen"),
    (&["help"], "help"),
    (&["completions", "bash"], "completions"),
    (&["version"], "version"),
];

fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
    Cli::try_parse_from(std::iter::once("phase").chain(args.iter().copied()))
}

fn command(args: &[&str]) -> Result<Command, Box<dyn Error>> {
    Ok(parse(args)?.command)
}

fn phase(args: &[&str]) -> Result<Output, Box<dyn Error>> {
    Ok(Process::new(env!("CARGO_BIN_EXE_phase"))
        .args(args)
        .output()?)
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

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

// ----------------------------------------------------------- command args

#[test]
fn init_force_flag() -> TestResult {
    assert!(matches!(command(&["init"])?, Command::Init(a) if !a.force));
    assert!(matches!(command(&["init", "--force"])?, Command::Init(a) if a.force));
    Ok(())
}

#[test]
fn status_deferred_flag() -> TestResult {
    assert!(matches!(command(&["status"])?, Command::Status(a) if !a.deferred));
    assert!(matches!(
        command(&["status", "--deferred"])?,
        Command::Status(a) if a.deferred && !a.gates && !a.refresh_cache && !a.full
    ));
    Ok(())
}

#[test]
fn status_full_flag() -> TestResult {
    assert!(matches!(command(&["status"])?, Command::Status(a) if !a.full));
    assert!(matches!(
        command(&["status", "--full"])?,
        Command::Status(a) if a.full && !a.deferred && !a.gates && !a.refresh_cache
    ));
    Ok(())
}

#[test]
fn status_refresh_cache_flag() -> TestResult {
    assert!(matches!(command(&["status"])?, Command::Status(a) if !a.refresh_cache));
    assert!(matches!(
        command(&["status", "--refresh-cache"])?,
        Command::Status(a) if a.refresh_cache
    ));
    Ok(())
}

#[test]
fn start_scope_flags_take_commas_and_repeats() -> TestResult {
    let Command::Start(none) = command(&["start"])? else {
        return Err("not start".into());
    };
    assert!(none.only.is_empty() && none.exclude.is_empty());

    let Command::Start(only) = command(&["start", "--only", "T-001,T-002", "--only", "T-003"])?
    else {
        return Err("not start".into());
    };
    assert_eq!(only.only, ["T-001", "T-002", "T-003"]);

    let Command::Start(exclude) = command(&["start", "--exclude", "T-009"])? else {
        return Err("not start".into());
    };
    assert_eq!(exclude.exclude, ["T-009"]);
    Ok(())
}

#[test]
fn run_takes_test_build_or_live_check() -> TestResult {
    assert!(matches!(
        command(&["run", "test"])?,
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: false, all: false })
    ));
    assert!(matches!(
        command(&["run", "test", "--alone"])?,
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: true, all: false })
    ));
    assert!(matches!(
        command(&["run", "test", "--all"])?,
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: false, all: true })
    ));
    assert!(matches!(
        command(&["run", "test", "--all", "--alone"])?,
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: true, all: true })
    ));
    assert!(matches!(
        command(&["run", "test", "--alone", "--all"])?,
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: true, all: true })
    ));
    assert!(matches!(
        command(&["run", "test", "--alone", "--no-wait"])?,
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: true, all: false }) && a.no_wait
    ));
    assert!(matches!(
        command(&["run", "test", "--all", "--no-wait"])?,
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: false, all: true }) && a.no_wait
    ));
    assert!(matches!(
        command(&["run", "--no-wait", "test", "--alone", "--all"])?,
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: true, all: true }) && a.no_wait
    ));
    assert!(matches!(
        command(&["run", "--no-wait", "test", "--alone"])?,
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: true, all: false }) && a.no_wait
    ));
    assert_eq!(
        parse(&["run", "build", "--all"]).unwrap_err().kind(),
        ErrorKind::UnknownArgument
    );
    assert!(matches!(command(&["run", "build"])?, Command::Run(a) if a.target == RunTarget::Build));
    assert!(
        matches!(command(&["run", "live-check"])?, Command::Run(a) if a.target == RunTarget::LiveCheck)
    );
    assert!(matches!(
        command(&[
            "run",
            "probe",
            "--reason",
            "measure binary",
            "--",
            "cargo",
            "build",
            "--release"
        ])?,
        Command::Run(a)
            if a.target
                == RunTarget::Probe(RunProbeArgs {
                    reason: "measure binary".to_owned(),
                    command: vec![
                        "cargo".to_owned(),
                        "build".to_owned(),
                        "--release".to_owned(),
                    ],
                })
                && !a.no_wait
    ));
    assert!(matches!(
        command(&[
            "run",
            "probe",
            "--no-wait",
            "--reason",
            "measure",
            "--",
            "echo",
            "--no-wait"
        ])?,
        Command::Run(a)
            if a.no_wait
                && a.target
                    == RunTarget::Probe(RunProbeArgs {
                        reason: "measure".to_owned(),
                        command: vec!["echo".to_owned(), "--no-wait".to_owned()],
                    })
    ));
    assert!(matches!(
        command(&[
            "run",
            "--no-wait",
            "probe",
            "--reason",
            "measure",
            "--",
            "cargo build --bin tool"
        ])?,
        Command::Run(a)
            if a.no_wait
                && a.target
                    == RunTarget::Probe(RunProbeArgs {
                        reason: "measure".to_owned(),
                        command: vec!["cargo build --bin tool".to_owned()],
                    })
    ));
    // Flags after `--` belong to the probe command, not to `phase`.
    let trailing = parse(&[
        "run",
        "probe",
        "--reason",
        "check flags",
        "--",
        "tool",
        "--json",
        "--no-wait",
    ])?;
    assert!(!trailing.json);
    assert!(matches!(
        trailing.command,
        Command::Run(a)
            if !a.no_wait
                && a.target
                    == RunTarget::Probe(RunProbeArgs {
                        reason: "check flags".to_owned(),
                        command: vec![
                            "tool".to_owned(),
                            "--json".to_owned(),
                            "--no-wait".to_owned(),
                        ],
                    })
    ));
    Ok(())
}

#[test]
fn alone_is_refused_for_build_live_check_and_clean() {
    for args in [
        &["run", "build", "--alone"][..],
        &["run", "live-check", "--alone"],
        &["run", "clean", "--alone"],
        &[
            "run", "probe", "--alone", "--reason", "x", "--", "echo", "ok",
        ],
        &["run", "--alone", "build"],
        &["run", "--alone", "live-check"],
    ] {
        assert!(parse(args).is_err(), "arguments {args:?} should not parse");
    }
}

#[test]
fn probe_requires_reason_and_command_after_double_dash() {
    for args in [
        &["run", "probe"][..],
        &["run", "probe", "--", "echo", "ok"],
        &["run", "probe", "--reason", "measure"],
        &["run", "probe", "--reason", "measure", "--"],
        &["run", "probe", "--reason", "measure", "echo", "ok"],
    ] {
        assert!(parse(args).is_err(), "arguments {args:?} should not parse");
    }
}

#[test]
fn heavy_commands_take_no_wait() -> TestResult {
    for target in ["test", "build", "live-check"] {
        let waits = |args: &[&str]| -> Result<bool, Box<dyn Error>> {
            Ok(matches!(command(args)?, Command::Run(a) if !a.no_wait))
        };
        assert!(waits(&["run", target])?);
        assert!(!waits(&["run", target, "--no-wait"])?);
        assert!(!waits(&["run", "--no-wait", target])?);
    }
    assert!(matches!(command(&["advance"])?, Command::Advance(a) if !a.no_wait));
    assert!(matches!(command(&["advance", "--no-wait"])?, Command::Advance(a) if a.no_wait));
    assert!(matches!(command(&["baseline"])?, Command::Baseline(a) if !a.no_wait));
    assert!(matches!(command(&["baseline", "--no-wait"])?, Command::Baseline(a) if a.no_wait));
    assert!(parse(&["baseline", "accept", "--no-wait"]).is_err());
    assert!(matches!(command(&["test-changed"])?, Command::TestChanged(a) if !a.no_wait));
    assert!(
        matches!(command(&["test-changed", "--no-wait"])?, Command::TestChanged(a) if a.no_wait)
    );
    Ok(())
}

#[test]
fn test_changed_takes_all_dry_run_and_explain_paths() -> TestResult {
    let Command::TestChanged(plain) = command(&["test-changed"])? else {
        return Err("not test-changed".into());
    };
    assert!(!plain.all && !plain.dry_run && plain.explain.is_empty());

    let Command::TestChanged(full) = command(&[
        "test-changed",
        "--all",
        "--dry-run",
        "--explain",
        "src/a.rs",
        "src/b.rs",
    ])?
    else {
        return Err("not test-changed".into());
    };
    assert!(full.all && full.dry_run);
    assert_eq!(full.explain, ["src/a.rs", "src/b.rs"]);

    let cli = parse(&["test-changed", "--explain", "a.rs", "--json"])?;
    assert!(cli.json);
    let Command::TestChanged(json) = cli.command else {
        return Err("not test-changed".into());
    };
    assert_eq!(json.explain, ["a.rs"]);
    assert!(parse(&["test-changed", "--explain"]).is_err());
    Ok(())
}

#[test]
fn land_takes_the_commit_that_was_already_landed() -> TestResult {
    let Command::Land(plain) = command(&["land", "T-001"])? else {
        return Err("not land".into());
    };
    assert_eq!(plain.already_landed, None);
    let Command::Land(taken_over) = command(&["land", "T-001", "--already-landed", "abc1234"])?
    else {
        return Err("not land".into());
    };
    assert_eq!(taken_over.already_landed.as_deref(), Some("abc1234"));
    assert!(!taken_over.check);
    Ok(())
}

#[test]
fn test_changed_audit_conflicts_with_dry_run_explain_and_all() -> TestResult {
    let Command::TestChanged(plain) = command(&["test-changed"])? else {
        return Err("not test-changed".into());
    };
    assert!(!plain.audit);
    let Command::TestChanged(audit) = command(&["test-changed", "--audit"])? else {
        return Err("not test-changed".into());
    };
    assert!(audit.audit && !audit.all && !audit.dry_run && audit.explain.is_empty());

    assert!(parse(&["test-changed", "--audit", "--dry-run"]).is_err());
    assert!(parse(&["test-changed", "--audit", "--all"]).is_err());
    assert!(parse(&["test-changed", "--audit", "--explain", "a.rs"]).is_err());
    Ok(())
}

#[test]
fn baseline_defaults_to_record_and_accepts_accept() -> TestResult {
    assert!(matches!(command(&["baseline"])?, Command::Baseline(a) if a.action.is_none()));
    assert!(matches!(
        command(&["baseline", "accept"])?,
        Command::Baseline(a) if matches!(a.action, Some(BaselineAction::Accept(_)))
    ));
    Ok(())
}

#[test]
fn back_reason_is_optional() -> TestResult {
    assert!(matches!(command(&["back"])?, Command::Back(a) if a.reason.is_none()));
    assert!(
        matches!(command(&["back", "--reason", "tests broke"])?, Command::Back(a) if a.reason.as_deref() == Some("tests broke"))
    );
    Ok(())
}

#[test]
fn defer_needs_an_id_and_a_reason() -> TestResult {
    let Command::Defer(args) = command(&["defer", "T-007", "--reason", "waits on T-006"])? else {
        return Err("not defer".into());
    };
    assert_eq!(args.id, "T-007");
    assert_eq!(args.reason, "waits on T-006");
    Ok(())
}

#[test]
fn dispatch_runner_is_optional_and_checked() -> TestResult {
    assert!(
        matches!(command(&["dispatch", "T-001"])?, Command::Dispatch(a) if a.id == "T-001" && a.runner.is_none())
    );
    assert!(
        matches!(command(&["dispatch", "T-001", "--runner", "claude"])?, Command::Dispatch(a) if a.runner == Some(Runner::Claude))
    );
    assert!(
        matches!(command(&["dispatch", "T-001", "--runner", "antigravity"])?, Command::Dispatch(a) if a.runner == Some(Runner::Antigravity))
    );
    Ok(())
}

#[test]
fn dispatch_again_is_a_flag_that_is_off_by_default() -> TestResult {
    assert!(matches!(command(&["dispatch", "T-001"])?, Command::Dispatch(a) if !a.again));
    assert!(
        matches!(command(&["dispatch", "T-001", "--again"])?, Command::Dispatch(a) if a.again && a.id == "T-001")
    );
    assert!(
        matches!(command(&["dispatch", "T-001", "--again", "--runner", "claude"])?, Command::Dispatch(a) if a.again && a.runner == Some(Runner::Claude))
    );
    Ok(())
}

#[test]
fn model_takes_a_task_id() -> TestResult {
    assert!(matches!(command(&["model", "T-042"])?, Command::Model(a) if a.id == "T-042"));
    Ok(())
}

#[test]
fn set_takes_a_phase_and_force_and_reason() -> TestResult {
    let phases = [
        ("code", PhaseName::Code),
        ("test", PhaseName::Test),
        ("build", PhaseName::Build),
        ("live-test", PhaseName::LiveTest),
        ("live_test", PhaseName::LiveTest),
        ("LIVE_TEST", PhaseName::LiveTest),
        ("done", PhaseName::Done),
    ];
    for (text, expected) in phases {
        let Command::Set(args) = command(&["set", text])? else {
            return Err("not set".into());
        };
        assert_eq!(args.phase, expected, "phase {text}");
        assert!(!args.force);
        assert!(args.reason.is_none());
    }

    let Command::Set(forced) = command(&["set", "build", "--force", "--reason", "skip tests"])?
    else {
        return Err("not set".into());
    };
    assert_eq!(forced.phase, PhaseName::Build);
    assert!(forced.force);
    assert_eq!(forced.reason.as_deref(), Some("skip tests"));
    Ok(())
}

#[test]
fn config_has_accept_and_diff() -> TestResult {
    assert!(
        matches!(command(&["config", "accept"])?, Command::Config(a) if matches!(a.action, ConfigAction::Accept(_)))
    );
    assert!(
        matches!(command(&["config", "diff"])?, Command::Config(a) if matches!(a.action, ConfigAction::Diff(_)))
    );
    Ok(())
}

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
