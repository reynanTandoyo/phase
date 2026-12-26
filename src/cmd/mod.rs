//! Command dispatch: parses the command line, runs the selected command and
//! prints its answer through [`crate::output`].
//!
//! Every command lives in its own file and exposes
//! `pub fn run(args, ctx) -> Result<Report, PhaseError>`, where `args` is the
//! parsed [`crate::cli`] struct and [`Ctx`] carries the global flags. A command
//! never prints its own success or failure: it returns a [`Report`] or a
//! [`PhaseError`], and this module prints it exactly once. [`run`] therefore
//! returns the error only so the binary can pick the exit code; the report is
//! already on screen.

pub mod adopt;
pub mod agents;
pub mod baseline;
pub mod completions;
pub mod config;
pub mod defer;
pub mod dispatch;
pub mod finish;
pub mod guard;
pub mod help;
pub mod history;
pub mod hooks;
pub mod init;
pub mod land;
pub mod lifecycle;
pub mod plain_run;
pub mod probe;
pub mod queue;
pub mod repair;
pub mod retry_alone;
pub mod run;
pub mod skill;
pub mod status;
pub mod test_changed;
pub mod version;

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;

use clap::Error as ClapError;
use clap::Parser;
use serde_json::Value;

use crate::cli::{Cli, Command, StatusArgs};
use crate::error::PhaseError;
use crate::next;
use crate::output;
use crate::prereq;
use crate::runner::Echo;

/// The global flags every command receives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ctx {
    /// Whether to print the JSON envelope instead of the human report.
    pub json: bool,
    /// The repository directory to operate on (`--dir`, default `.`).
    pub dir: PathBuf,
    /// Run commands silently, for in-process callers such as tests: the
    /// output of the commands phase runs is captured and parsed as usual, but
    /// not echoed to the process stdout or stderr.
    pub quiet: bool,
}

impl Ctx {
    /// Where a command echoes the output of the commands it runs.
    pub fn echo(&self) -> Echo {
        if self.quiet {
            Echo::Silent
        } else if self.json {
            Echo::Stderr
        } else {
            Echo::Split
        }
    }
}

/// What a successful command prints.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// The command name for the JSON envelope, such as `status`.
    pub command: String,
    /// The machine-readable result for `--json`.
    pub data: Value,
    /// The human text printed without `--json`.
    pub human: String,
    /// Exact commands to run next, in order.
    pub next: Vec<String>,
    /// When set, nothing is printed in either mode (the command wrote its own output).
    pub silent: bool,
    /// When set, the report is printed and the command still fails with exit
    /// code 1 and this message, for a command whose report carries the
    /// failure (`test-changed` with failing tests).
    pub failed: Option<String>,
}

impl Report {
    /// A report with no next steps.
    pub fn new(command: &str, data: Value, human: impl Into<String>) -> Self {
        Self {
            command: command.to_owned(),
            data,
            human: human.into(),
            next: Vec::new(),
            silent: false,
            failed: None,
        }
    }

    /// Marks the report as a failed command: it is printed, then the command
    /// exits with code 1 and `message`.
    #[must_use]
    pub fn with_failure(mut self, message: impl Into<String>) -> Self {
        self.failed = Some(message.into());
        self
    }

    /// Sets the commands to run next.
    #[must_use]
    pub fn with_next(mut self, next: Vec<String>) -> Self {
        self.next = next;
        self
    }

    /// A report that prints nothing, for commands that write their own output.
    pub fn silent() -> Self {
        Self {
            command: String::new(),
            data: Value::Null,
            human: String::new(),
            next: Vec::new(),
            silent: true,
            failed: None,
        }
    }
}

/// The error every command stub returns until its task fills it in.
pub fn not_implemented(command: &str) -> PhaseError {
    PhaseError::command_failed(format!("{command} is not implemented yet"))
}

/// Parses the process arguments, runs the command and prints the answer.
pub fn run() -> Result<(), PhaseError> {
    run_with(std::env::args_os())
}

/// Like [`run`], for an explicit argument list whose first item is the program name.
pub fn run_with<I>(args: I) -> Result<(), PhaseError>
where
    I: IntoIterator<Item = OsString>,
{
    let args: Vec<OsString> = args.into_iter().collect();
    match Cli::try_parse_from(&args) {
        Ok(cli) => execute(&cli),
        Err(error) => parse_failure(error, asks_for_json(&args)),
    }
}

/// Runs the parsed command and prints its report or its error once.
fn execute(cli: &Cli) -> Result<(), PhaseError> {
    let ctx = Ctx {
        json: cli.json,
        dir: cli.dir.clone(),
        quiet: false,
    };
    let routed =
        check_prerequisites_for(&cli.command, &ctx).and_then(|()| route(&cli.command, &ctx));
    let report = match routed {
        Ok(report) => report,
        Err(error) => {
            report_error(ctx.json, cli.command.name(), &error);
            return Err(error);
        }
    };
    // A failed report is printed like any other; only the exit code carries
    // the failure, so the error is not printed a second time.
    let failure = report.failed.clone();
    if let Err(error) = emit(report, ctx.json) {
        let error = PhaseError::from(error);
        report_error(ctx.json, cli.command.name(), &error);
        return Err(error);
    }
    match failure {
        Some(message) => Err(PhaseError::command_failed(message)),
        None => Ok(()),
    }
}

/// Refuses the command unless `todo` and `dossier` are ready in the repository
/// (DEC-012). Version, help, completions, guard, queue and history skip the
/// check: guard must stay fast, history must work when `todo` fails, and the
/// others answer without touching the repository.
fn check_prerequisites_for(command: &Command, ctx: &Ctx) -> Result<(), PhaseError> {
    match command {
        Command::Version(_)
        | Command::Help(_)
        | Command::Completions(_)
        | Command::Guard(_)
        | Command::History(_)
        | Command::Queue(_) => Ok(()),
        _ => prereq::check_prerequisites(&ctx.dir),
    }
}

/// Sends the parsed command to its module. The state-changing commands fill an
/// empty `next` from `phase status` (see [`with_status_next`]).
fn route(command: &Command, ctx: &Ctx) -> Result<Report, PhaseError> {
    match command {
        Command::Init(args) => init::run(args, ctx),
        Command::Status(args) => status::run(args, ctx),
        Command::Start(args) => {
            with_status_next(lifecycle::run(&lifecycle::Lifecycle::Start(args), ctx), ctx)
        }
        Command::Run(args) => with_status_next(run::run(args, ctx), ctx),
        Command::TestChanged(args) => test_changed::run(args, ctx),
        Command::Baseline(args) => baseline::run(args, ctx),
        Command::Advance(args) => with_status_next(
            lifecycle::run(&lifecycle::Lifecycle::Advance(args), ctx),
            ctx,
        ),
        Command::Back(args) => {
            with_status_next(lifecycle::run(&lifecycle::Lifecycle::Back(args), ctx), ctx)
        }
        Command::Defer(args) => with_status_next(defer::run(args, ctx), ctx),
        Command::Adopt(args) => with_status_next(adopt::run(args, ctx), ctx),
        Command::Finish(args) => finish::run(args, ctx),
        Command::Land(args) => land::run_land(args, ctx),
        Command::Leave(args) => land::run_leave(args, ctx),
        Command::Dispatch(args) => {
            with_status_next(dispatch::run(&dispatch::Dispatch::Dispatch(args), ctx), ctx)
        }
        Command::Model(args) => dispatch::run(&dispatch::Dispatch::Model(args), ctx),
        Command::Set(args) => {
            with_status_next(lifecycle::run(&lifecycle::Lifecycle::Set(args), ctx), ctx)
        }
        Command::Off(args) => {
            with_status_next(lifecycle::run(&lifecycle::Lifecycle::Off(args), ctx), ctx)
        }
        Command::Repair(args) => repair::run(args, ctx),
        Command::Config(args) => config::run(args, ctx),
        Command::Guard(args) => guard::run(args, ctx),
        Command::Hooks(args) => hooks::run(args, ctx),
        Command::Skill(args) => skill::run(args, ctx),
        Command::Agents(args) => agents::run(args, ctx),
        Command::Log(args) => lifecycle::run(&lifecycle::Lifecycle::Log(args), ctx),
        Command::History(args) => history::run(args, ctx),
        Command::Queue(args) => queue::run(args, ctx),
        Command::Help(args) => help::run(args, ctx),
        Command::Completions(args) => completions::run(args, ctx),
        Command::Version(args) => version::run(args, ctx),
    }
}

/// Fills an empty `next` from the next steps `phase status` gives, so a
/// successful state change still answers with the commands to run next
/// (DEC-015). A failed status call leaves the report unchanged, and a silent
/// report prints nothing, so it is left alone.
fn with_status_next(report: Result<Report, PhaseError>, ctx: &Ctx) -> Result<Report, PhaseError> {
    let mut report = report?;
    if report.next.is_empty()
        && !report.silent
        && let Ok(status) = status::run(&StatusArgs::default(), ctx)
    {
        report.next = status.next;
    }
    Ok(report)
}

/// Prints a successful report to stdout; a silent report prints nothing.
fn emit(report: Report, json: bool) -> io::Result<()> {
    if report.silent {
        return Ok(());
    }
    output::print_ok(
        json,
        &report.command,
        report.data,
        &report.human,
        &report.next,
    )
}

/// Prints a failure through the shared output.
fn report_error(json: bool, command: &str, error: &PhaseError) {
    // A failed write (for example a closed pipe) leaves nowhere to report it,
    // and the exit code still tells the caller what happened.
    let next = next::next_from_error(error);
    let _ = output::print_err(json, command, error, &next);
}

/// Handles a command line clap rejected. Help and version requests print to
/// stdout and succeed; everything else is an invalid-arguments error (exit 2).
fn parse_failure(error: ClapError, json: bool) -> Result<(), PhaseError> {
    if !error.use_stderr() {
        error.print()?;
        return Ok(());
    }
    let error = invalid_args(&error);
    report_error(json, "phase", &error);
    Err(error)
}

/// The `PhaseError` for a clap parse error: its first paragraph as the message.
fn invalid_args(error: &ClapError) -> PhaseError {
    let rendered = error.render().to_string();
    let text = rendered
        .trim_start()
        .trim_start_matches("error:")
        .trim_start();
    let message = text.split("\n\n").next().unwrap_or(text).trim();
    PhaseError::invalid_args(message)
        .with_hint("run `phase --help` or `phase <command> --help` for usage")
}

/// Whether the raw arguments ask for `--json`, so a parse failure can still
/// answer in JSON. Arguments after `--` are values, not flags.
fn asks_for_json(args: &[OsString]) -> bool {
    args.iter()
        .skip(1)
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "--json")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(items: &[&str]) -> Vec<OsString> {
        items.iter().map(|item| OsString::from(*item)).collect()
    }

    #[test]
    fn asks_for_json_sees_the_flag_anywhere_before_double_dash() {
        assert!(asks_for_json(&os(&["phase", "--json", "bogus"])));
        assert!(asks_for_json(&os(&["phase", "status", "--json"])));
        assert!(!asks_for_json(&os(&["phase", "status"])));
        assert!(!asks_for_json(&os(&["phase", "--", "--json"])));
        assert!(!asks_for_json(&os(&["--json"])));
    }

    #[test]
    fn not_implemented_is_a_command_failed_error() {
        let error = not_implemented("status");
        assert_eq!(error.code(), "command_failed");
        assert_eq!(error.to_string(), "status is not implemented yet");
    }

    #[test]
    fn invalid_args_keeps_the_first_paragraph_only() {
        let error = Cli::try_parse_from(["phase", "bogus"])
            .err()
            .map(|error| invalid_args(&error));
        let message = error.as_ref().map(ToString::to_string).unwrap_or_default();
        assert!(message.contains("bogus"), "{message}");
        assert!(!message.contains("Usage:"), "{message}");
        assert_eq!(error.map(|error| error.exit_code()), Some(2));
    }

    #[test]
    fn silent_report_is_marked_silent() {
        assert!(Report::silent().silent);
        assert!(!Report::new("x", Value::Null, "").silent);
    }
}
