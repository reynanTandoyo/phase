//! Shared helpers of the `cli_parse_*` tests.

#![allow(dead_code)]

use clap::Parser;
use phase::cli::{Cli, Command};
use std::error::Error;
use std::process::{Command as Process, Output};

pub type TestResult = Result<(), Box<dyn Error>>;

/// Every subcommand path with the arguments that make it valid, and the name
/// `Command::name` reports for it.
pub const VALID: &[(&[&str], &str)] = &[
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

pub fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
    Cli::try_parse_from(std::iter::once("phase").chain(args.iter().copied()))
}

pub fn command(args: &[&str]) -> Result<Command, Box<dyn Error>> {
    Ok(parse(args)?.command)
}

pub fn phase(args: &[&str]) -> Result<Output, Box<dyn Error>> {
    Ok(Process::new(env!("CARGO_BIN_EXE_phase"))
        .args(args)
        .output()?)
}
