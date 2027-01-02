//! Tests for the clap command tree: every subcommand parses, arguments land in

#[path = "support/cli_parse.rs"]
mod support;

use clap::error::ErrorKind;
use phase::cli::{
    BaselineAction, Command, ConfigAction, PhaseName, RunProbeArgs, RunTarget, RunTestArgs, Runner,
};
use std::error::Error;
use support::*;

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
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: false, all: false, reason: None })
    ));
    assert!(matches!(
        command(&["run", "test", "--alone"])?,
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: true, all: false, reason: None })
    ));
    assert!(matches!(
        command(&["run", "test", "--all"])?,
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: false, all: true, reason: None })
    ));
    assert!(matches!(
        command(&["run", "test", "--all", "--alone"])?,
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: true, all: true, reason: None })
    ));
    assert!(matches!(
        command(&["run", "test", "--alone", "--all"])?,
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: true, all: true, reason: None })
    ));
    assert!(matches!(
        command(&["run", "test", "--alone", "--no-wait"])?,
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: true, all: false, reason: None }) && a.no_wait
    ));
    assert!(matches!(
        command(&["run", "test", "--all", "--no-wait"])?,
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: false, all: true, reason: None }) && a.no_wait
    ));
    assert!(matches!(
        command(&["run", "--no-wait", "test", "--alone", "--all"])?,
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: true, all: true, reason: None }) && a.no_wait
    ));
    assert!(matches!(
        command(&["run", "--no-wait", "test", "--alone"])?,
        Command::Run(a) if a.target == RunTarget::Test(RunTestArgs { alone: true, all: false, reason: None }) && a.no_wait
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
fn heavy_commands_take_priority() -> TestResult {
    for target in ["test", "build", "live-check"] {
        assert!(matches!(
            command(&["run", target])?,
            Command::Run(a) if a.priority.is_none()
        ));
        for (level, text) in [(0, "0"), (5, "5")] {
            let after = command(&["run", target, "--priority", text])?;
            let before = command(&["run", "--priority", text, target])?;
            assert_eq!(before, after);
            assert!(matches!(after, Command::Run(a) if a.priority == Some(level)));
        }
        assert!(parse(&["run", target, "--priority", "6"]).is_err());
        assert!(parse(&["run", target, "--priority", "-1"]).is_err());
    }

    let probe_after = command(&[
        "run",
        "probe",
        "--priority",
        "0",
        "--reason",
        "measure",
        "--",
        "echo",
        "--priority",
        "5",
    ])?;
    let probe_before = command(&[
        "run",
        "--priority",
        "0",
        "probe",
        "--reason",
        "measure",
        "--",
        "echo",
        "--priority",
        "5",
    ])?;
    assert_eq!(probe_before, probe_after);
    assert!(matches!(
        probe_after,
        Command::Run(a)
            if a.priority == Some(0)
                && a.target
                    == RunTarget::Probe(RunProbeArgs {
                        reason: "measure".to_owned(),
                        command: vec!["echo".to_owned(), "--priority".to_owned(), "5".to_owned()],
                    })
    ));

    assert!(matches!(command(&["test-changed"])?, Command::TestChanged(a) if a.priority.is_none()));
    assert!(matches!(
        command(&["test-changed", "--priority", "0"])?,
        Command::TestChanged(a) if a.priority == Some(0)
    ));
    assert!(matches!(
        command(&["test-changed", "--priority", "5"])?,
        Command::TestChanged(a) if a.priority == Some(5)
    ));
    assert!(parse(&["test-changed", "--priority", "6"]).is_err());
    assert!(parse(&["test-changed", "--priority", "-1"]).is_err());

    assert!(matches!(command(&["baseline"])?, Command::Baseline(a) if a.priority.is_none()));
    assert!(matches!(
        command(&["baseline", "--priority", "0"])?,
        Command::Baseline(a) if a.priority == Some(0)
    ));
    assert!(matches!(
        command(&["baseline", "--priority", "5"])?,
        Command::Baseline(a) if a.priority == Some(5)
    ));
    assert!(parse(&["baseline", "--priority", "6"]).is_err());
    assert!(parse(&["baseline", "--priority", "-1"]).is_err());
    assert!(parse(&["baseline", "accept", "--priority", "0"]).is_err());

    assert!(matches!(command(&["advance"])?, Command::Advance(a) if a.priority.is_none()));
    assert!(matches!(
        command(&["advance", "--priority", "0"])?,
        Command::Advance(a) if a.priority == Some(0)
    ));
    assert!(matches!(
        command(&["advance", "--priority", "5"])?,
        Command::Advance(a) if a.priority == Some(5)
    ));
    assert!(parse(&["advance", "--priority", "6"]).is_err());
    assert!(parse(&["advance", "--priority", "-1"]).is_err());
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
