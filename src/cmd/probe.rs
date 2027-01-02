//! Implementation of `phase run probe` (DEC-076, GitHub #34).
//!
//! Runs one short measurement command in `CODE` or `TEST` with a hard
//! wall-clock time limit (`probe_minutes`, 10 by default, 0 switches it off)
//! and a per-cycle count (`probes_per_cycle`, 5 by default). Works from the
//! main checkout or a task worktree and runs in the folder it was started in.
//!
//! Test runners (from the active presets' lists in [`crate::presets`], matched
//! at command starts from [`crate::guard::shell`]), `test_cmd`, `build_cmd`,
//! `live_check_cmd` and commands that cannot be split are refused before
//! waiting or counting.
//!
//! A probe waits in the Compute lane like a test (waiting time does not count
//! against `probe_minutes`), reserves its slot in `CycleState.probes_used`
//! under the state lock before starting so concurrent workers cannot both take
//! the last slot, writes a `probe` journal entry, and never writes a stamp or a
//! run record.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;

use crate::accepted;
use crate::cli::RunProbeArgs;
use crate::cmd::finish::same_path;
use crate::cmd::run::{RunUsage, output_tail, take_turn_with};
use crate::cmd::{Ctx, Report};
use crate::config::{self, CompiledConfig};
use crate::error::PhaseError;
use crate::git::{Repo, normalize_path};
use crate::guard::{shell, whole_suite};
use crate::presets;
use crate::queue::Target;
use crate::runner::{self, RunOptions};
use crate::state::{CycleState, JournalEntry, PhaseKind, ProbeOutcome, StateStore};

/// Journal action written when a probe reserves its slot under the lock.
pub const PROBE_START_ACTION: &str = "probe_start";

/// Journal action written when a probe finishes (pass, fail or timed out).
pub const PROBE_ACTION: &str = "probe";

/// Runs `phase run probe --reason <text> -- <command>` in `repo`.
pub fn run(
    repo: &Repo,
    args: &RunProbeArgs,
    no_wait: bool,
    priority: Option<u8>,
    ctx: &Ctx,
) -> Result<Report, PhaseError> {
    let reason = check_reason(&args.reason)?;
    let command = build_command(&args.command)?;
    let start_dir = resolve_start_dir(&ctx.dir)?;

    let store = StateStore::from_repo(repo);
    let state = store.read_unlocked()?;
    check_phase(state.phase)?;

    let config = load_accepted_config(repo)?;
    check_limits(&config, state.probes_used)?;
    check_command(&command, &config)?;

    // Use the main checkout for the queue project name while still running the
    // probe in `start_dir` (which may be a task worktree or subdirectory).
    let main_repo = main_checkout(repo);
    let turn_repo = main_repo.as_ref().unwrap_or(repo);
    let turn = take_turn_with(
        ctx,
        turn_repo,
        &store,
        Target::Probe,
        no_wait,
        false,
        priority,
    )?;

    // Config and state may have changed while waiting in the queue: re-read
    // config and validate again before reserving the probe slot under the lock.
    let config = load_accepted_config(repo)?;
    check_command(&command, &config)?;

    let snapshot = store.read_unlocked()?;
    let (agent, task) = resolve_actor(repo, &snapshot);
    let mut start_details = json!({
        "command": command,
        "reason": reason,
        "phase": snapshot.phase,
    });
    if let Some(task_id) = &task {
        start_details["task"] = json!(task_id);
    }
    let start_entry = JournalEntry::new(agent.clone(), PROBE_START_ACTION, start_details);
    let (probe_number, max_probes, time_limit, run_phase) =
        store.mutate_locked_with_journal(start_entry, |current| {
            check_phase(current.phase)?;
            let limit = check_limits(&config, current.probes_used)?;
            current.probes_used = current.probes_used.saturating_add(1);
            Ok((
                current.probes_used,
                config.probes_per_cycle(),
                limit,
                current.phase,
            ))
        })?;

    // Time spent waiting in the queue does not count toward `probe_minutes`:
    // the timer starts only now.
    let options = RunOptions::new()
        .cwd(&start_dir)
        .echo(ctx.echo())
        .time_limit(time_limit);
    let outcome = runner::run_shell(&command, &options)?;

    let waited_ms = turn.waited_ms;
    let usage = turn.usage(RunUsage::of(&outcome));
    let shared_with = turn.shared_with();
    let probe_outcome = if outcome.timed_out {
        ProbeOutcome::TimedOut
    } else if outcome.success() {
        ProbeOutcome::Pass
    } else {
        ProbeOutcome::Fail
    };
    let tail = (!outcome.success())
        .then(|| output_tail(&outcome.stdout, &outcome.stderr))
        .flatten();

    let mut details = json!({
        "command": command,
        "reason": reason,
        "phase": run_phase,
        "number": probe_number,
        "limit": max_probes,
        "exit_code": outcome.exit_code,
        "outcome": probe_outcome,
        "timed_out": outcome.timed_out,
        "duration_ms": outcome.duration_ms,
        "waited_ms": waited_ms,
        "shared_with": shared_with,
    });
    if let Some(task_id) = &task {
        details["task"] = json!(task_id);
    }
    usage.add_to(&mut details);
    turn.add_priority(&mut details);
    let mut data = details.clone();
    data["target"] = json!("probe");
    data["agent"] = json!(agent);
    if let Some(tail) = &tail {
        details["output_tail"] = json!(tail);
        data["output_tail"] = json!(tail);
    }

    let entry = JournalEntry::new(agent, PROBE_ACTION, details);
    // Keep the Compute turn held until the journal entry is written, and never
    // touch stamps or run records.
    store.mutate_locked_with_journal(entry, |_| Ok(()))?;
    drop(turn);

    if outcome.timed_out {
        return Err(PhaseError::command_failed(format!(
            "probe {probe_number} of {max_probes} timed out after {} min (exit {}); no stamp was recorded",
            config.probe_minutes(),
            outcome.exit_code
        ))
        .with_hint(
            "shorten the measurement command or raise probe_minutes in phase.toml (`phase config accept --reason \"<why>\"`)",
        )
        .with_fix("phase status"));
    }

    if !outcome.success() {
        return Err(PhaseError::command_failed(format!(
            "probe {probe_number} of {max_probes} failed with exit code {} in {} ms; no stamp was recorded",
            outcome.exit_code, outcome.duration_ms
        ))
        .with_hint("check the command output; probes never write a stamp or change the phase")
        .with_fix("phase status"));
    }

    let human = format!(
        "Probe {probe_number} of {max_probes} passed (exit 0) in {} ms. No stamp was recorded.",
        outcome.duration_ms
    );
    Ok(Report::new("run probe", data, human).with_next(vec!["phase status".to_owned()]))
}

/// Validates and trims the `--reason` argument.
pub fn check_reason(reason: &str) -> Result<&str, PhaseError> {
    let trimmed = reason.trim();
    if trimmed.is_empty() {
        return Err(
            PhaseError::invalid_args("probe requires a non-empty --reason").with_hint(
                "explain what is measured, e.g. `phase run probe --reason \"measure startup\" -- <command>`",
            ),
        );
    }
    Ok(trimmed)
}

/// Joins the command tokens passed after `--` into one shell command line.
///
/// A single token is kept verbatim so callers can pass a quoted shell command
/// line (such as `"cargo build --bin tool && target/debug/tool"`). Multiple
/// tokens are quoted individually when needed so arguments with spaces survive
/// the platform shell intact.
pub fn build_command(parts: &[String]) -> Result<String, PhaseError> {
    if parts.is_empty() || parts.iter().all(|part| part.trim().is_empty()) {
        return Err(PhaseError::invalid_args("probe command is empty")
            .with_hint("pass the command to measure after `--`"));
    }
    if parts.len() == 1 {
        return Ok(parts[0].trim().to_owned());
    }
    Ok(parts
        .iter()
        .map(|part| shell_quote(part))
        .collect::<Vec<_>>()
        .join(" "))
}

/// Refuses `command` when it cannot be split by [`shell::command_starts`],
/// spans multiple lines on Windows, starts a test runner from the active
/// presets (or `phase test-changed`, `phase baseline`, `todo verify` or a nested `phase run`), or
/// contains `test_cmd`, `build_cmd` or `live_check_cmd` (DEC-076). A `cargo build`
/// of only an example or a bench is allowed although it may contain `build_cmd`
/// (see [`is_measurement_build`]).
pub fn check_command(command: &str, config: &CompiledConfig) -> Result<(), PhaseError> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err(PhaseError::invalid_args("probe command is empty")
            .with_hint("pass the command to measure after `--`"));
    }
    if cfg!(windows) && trimmed.contains(['\r', '\n']) {
        return Err(PhaseError::gate_refused(
            "probe command spans several lines; cmd /C runs only the first",
        )
        .with_hint("join the steps on one line with && or move them into a script"));
    }

    let Some(starts) = shell::command_starts(trimmed) else {
        return Err(PhaseError::gate_refused(
            "probe command could not be split into shell commands and is refused",
        )
        .with_hint(
            "balance all quotes and parentheses, and do not use encoded or opaque shell scripts",
        ));
    };
    if starts.is_empty() {
        return Err(PhaseError::invalid_args("probe command is empty")
            .with_hint("pass the command to measure after `--`"));
    }

    for (key, configured) in [
        ("test_cmd", config.raw.test_cmd.as_deref()),
        ("build_cmd", config.raw.build_cmd.as_deref()),
        ("live_check_cmd", Some(config.raw.live_check_cmd.as_str())),
    ] {
        let found = if key == "build_cmd" && starts.iter().any(|start| is_measurement_build(start))
        {
            // The rest of the command is still judged, and so is the whole text
            // when build_cmd itself is more than one command.
            let others: Vec<String> = starts
                .iter()
                .filter(|start| !is_measurement_build(start))
                .cloned()
                .collect();
            let whole = configured.filter(|cmd| cmd.contains(['&', '|', ';']));
            matches_configured_command("", &others, configured)?
                || matches_configured_command(trimmed, &[], whole)?
        } else {
            matches_configured_command(trimmed, &starts, configured)?
        };
        if found {
            return Err(PhaseError::gate_refused(format!(
                "probe refuses commands that contain `{key}`"
            ))
            .with_hint(format!(
                "probes are for short measurements, not `{key}`; run it through `phase run` in its own phase"
            ))
            .with_fix("phase status"));
        }
    }

    for start in &starts {
        if let Some(pattern) = config.test_runner_match(start) {
            return Err(PhaseError::gate_refused(format!(
                "probe refuses test runner command `{}` (matches `{pattern}`)",
                start.trim()
            ))
            .with_hint(
                "probes are for short measurements, not running tests; run tests in TEST with `phase run test`",
            )
            .with_fix("phase status"));
        }
        if let Some(tc_args) = whole_suite::test_changed_args(start)
            && whole_suite::test_changed_runs(&tc_args)
        {
            return Err(PhaseError::gate_refused(format!(
                "probe refuses test runner command `{}`",
                start.trim()
            ))
            .with_hint(
                "probes are for short measurements, not running tests; run tests in TEST with `phase run test`",
            )
            .with_fix("phase status"));
        }
        if is_todo_verify(start) {
            return Err(PhaseError::gate_refused(format!(
                "probe refuses task check command `{}`",
                start.trim()
            ))
            .with_hint(
                "probes are for short measurements, not running task checks; deferred checks run in TEST via `phase run test`",
            )
            .with_fix("phase status"));
        }
        if is_phase_run(start) {
            return Err(PhaseError::gate_refused(format!(
                "probe refuses nested `{}` command",
                start.trim()
            ))
            .with_hint(
                "pass the measurement command directly after `--` instead of another phase command that runs one",
            )
            .with_fix("phase status"));
        }
    }

    Ok(())
}

/// Checks that `phase` allows `phase run probe` (`CODE` or `TEST` only).
fn check_phase(phase: PhaseKind) -> Result<(), PhaseError> {
    match phase {
        PhaseKind::Code | PhaseKind::Test => Ok(()),
        PhaseKind::Off | PhaseKind::Done => Err(PhaseError::gate_refused(format!(
            "cannot run `phase run probe` in phase {phase}; probes are only allowed in CODE or TEST"
        ))
        .with_hint(
            "no cycle is active, so commands are not blocked by phase and can be run directly",
        )
        .with_fix("phase status")),
        PhaseKind::Build => Err(PhaseError::gate_refused(
            "cannot run `phase run probe` in phase BUILD; probes are only allowed in CODE or TEST",
        )
        .with_hint(
            "finish the build with `phase run build`, or return to CODE with `phase back`",
        )
        .with_fix("phase status")),
        PhaseKind::LiveTest => Err(PhaseError::gate_refused(
            "cannot run `phase run probe` in phase LIVE_TEST; probes are only allowed in CODE or TEST",
        )
        .with_hint(
            "do not run ad-hoc probes during LIVE_TEST; finish with `phase run live-check` or file a task with `todo add`",
        )
        .with_fix("phase status")),
    }
}

/// Checks `probe_minutes` and `probes_per_cycle` against `probes_used`.
fn check_limits(config: &CompiledConfig, probes_used: u32) -> Result<Duration, PhaseError> {
    let Some(limit) = config.probe_time_limit() else {
        return Err(PhaseError::gate_refused(
            "probes are switched off in phase.toml (probe_minutes = 0)",
        )
        .with_hint(
            "set probe_minutes to a positive value in phase.toml and run `phase config accept --reason \"<why>\"`",
        )
        .with_fix("phase status"));
    };
    let max = config.probes_per_cycle();
    if max == 0 {
        return Err(PhaseError::gate_refused(
            "probes are switched off in phase.toml (probes_per_cycle = 0)",
        )
        .with_hint(
            "set probes_per_cycle to a positive value in phase.toml and run `phase config accept --reason \"<why>\"`",
        )
        .with_fix("phase status"));
    }
    if probes_used >= max {
        return Err(PhaseError::gate_refused(format!(
            "probe limit reached for this cycle ({probes_used} of {max} used)"
        ))
        .with_hint(
            "no probes remain in this cycle; raise probes_per_cycle in phase.toml for the next cycle (`phase config accept --reason \"<why>\"`)",
        )
        .with_fix("phase status"));
    }
    Ok(limit)
}

fn load_accepted_config(repo: &Repo) -> Result<CompiledConfig, PhaseError> {
    accepted::load_accepted(repo)?.ok_or_else(|| {
        PhaseError::gate_refused("no accepted phase.toml found for the current cycle")
            .with_hint("start a cycle first to freeze phase.toml")
            .with_fix("phase start")
    })
}

fn resolve_start_dir(dir: &Path) -> Result<PathBuf, PhaseError> {
    let resolved = if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        std::env::current_dir()?.join(dir)
    };
    if !resolved.is_dir() {
        return Err(PhaseError::command_failed(format!(
            "working directory {} does not exist",
            resolved.display()
        )));
    }
    Ok(resolved)
}

fn main_checkout(repo: &Repo) -> Option<Repo> {
    let main = repo.worktrees().ok()?.into_iter().next()?;
    if same_path(repo.root(), &main.path) {
        return None;
    }
    Repo::discover(&main.path).ok()
}

/// Identifies `(agent, task)` from the worktree's dispatch record, or
/// `("orchestrator", None)` in the main checkout or an unrecorded worktree.
fn resolve_actor(repo: &Repo, state: &CycleState) -> (String, Option<String>) {
    let is_main = repo
        .worktrees()
        .ok()
        .and_then(|list| list.into_iter().next())
        .is_some_and(|main| same_path(repo.root(), &main.path));
    if is_main {
        return ("orchestrator".to_owned(), None);
    }

    if let Some(record) = state.dispatches.iter().rev().find(|record| {
        record
            .worktree_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .is_some_and(|path| same_path(&normalize_path(Path::new(path)), repo.root()))
    }) {
        return (record.agent_name.clone(), Some(record.task_id.clone()));
    }

    if let Ok(Some(branch)) = repo.current_branch()
        && let Some(record) = state.dispatches.iter().rev().find(|record| {
            record
                .branch
                .as_deref()
                .is_some_and(|recorded| recorded == branch)
        })
    {
        return (record.agent_name.clone(), Some(record.task_id.clone()));
    }

    ("orchestrator".to_owned(), None)
}

/// True when `command` or any of its `starts` contains `configured`.
fn matches_configured_command(
    command: &str,
    starts: &[String],
    configured: Option<&str>,
) -> Result<bool, PhaseError> {
    let Some(pattern) = config::command_pattern(configured) else {
        return Ok(false);
    };
    let regex = presets::block_regex(&pattern).map_err(|err| {
        PhaseError::config_error(format!(
            "configured command pattern `{pattern}` does not compile: {err}"
        ))
    })?;
    Ok(regex.is_match(command) || starts.iter().any(|start| regex.is_match(start)))
}

/// The subcommand `start` gives to `program`, or `None` when it runs another
/// program, only asks for help or names no subcommand. `valued` lists the
/// global options that take the next word as their value.
fn subcommand<'a>(start: &'a str, program: &str, valued: &[&str]) -> Option<&'a str> {
    let mut words = start
        .split_whitespace()
        .map(|word| word.trim_matches(['"', '\'']))
        .filter(|word| !word.is_empty());
    if !shell::program_name(words.next()?).eq_ignore_ascii_case(program) {
        return None;
    }
    let args: Vec<&str> = words.collect();
    if args.iter().any(|word| matches!(*word, "-h" | "--help")) {
        return None;
    }
    let mut args = args.into_iter();
    while let Some(word) = args.next() {
        if valued.contains(&word) {
            args.next();
        } else if !word.starts_with('-') {
            return Some(word);
        }
    }
    None
}

/// True when `start` is a `cargo build` that builds only examples or benches,
/// such as `cargo build --release --example probe`: a small program for a
/// measurement, not the app, even when `build_cmd` is `cargo build --release`.
fn is_measurement_build(start: &str) -> bool {
    let valued = ["--color", "--config", "-Z", "-C"];
    if !matches!(subcommand(start, "cargo", &valued), Some("build" | "b")) {
        return false;
    }
    let names = |flags: &[&str]| {
        start
            .split_whitespace()
            .map(|word| word.trim_matches(['"', '\'']))
            .map(|word| word.split_once('=').map_or(word, |(flag, _)| flag))
            .any(|word| flags.contains(&word))
    };
    names(&["--example", "--bench"])
        && !names(&[
            "--bin",
            "--bins",
            "--lib",
            "--all-targets",
            "--workspace",
            "--all",
        ])
}

/// True when `start` runs `todo verify`.
fn is_todo_verify(start: &str) -> bool {
    subcommand(start, "todo", &["--file", "--agent", "--session"]) == Some("verify")
}

/// True when `start` runs `phase run ...` or `phase baseline`, which runs the
/// tests.
fn is_phase_run(start: &str) -> bool {
    matches!(
        subcommand(start, "phase", &["--dir"]),
        Some("run" | "baseline")
    )
}

/// Quotes one command argument for the platform shell (`cmd /D /S /C` on
/// Windows, `/bin/sh -c` on Unix).
fn shell_quote(arg: &str) -> String {
    let safe = !arg.is_empty()
        && arg.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'.' | b'_' | b'-' | b'/' | b':' | b'=' | b'+' | b'@')
                || (cfg!(windows) && b == b'\\')
                || (!cfg!(windows) && b == b',')
        });
    if safe {
        return arg.to_owned();
    }
    if cfg!(windows) {
        quote_windows(arg)
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

/// Quotes `arg` the way Windows programs split their command line: a quote is
/// escaped with a backslash, and backslashes before a quote are doubled.
fn quote_windows(arg: &str) -> String {
    let mut quoted = String::from("\"");
    let mut backslashes = 0_usize;
    for c in arg.chars() {
        if c == '\\' {
            backslashes += 1;
            continue;
        }
        let count = if c == '"' {
            backslashes * 2 + 1
        } else {
            backslashes
        };
        quoted.extend(std::iter::repeat_n('\\', count));
        backslashes = 0;
        quoted.push(c);
    }
    quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
    quoted.push('"');
    quoted
}
