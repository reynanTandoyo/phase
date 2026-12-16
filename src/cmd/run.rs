//! Implementation of `phase run test|build|live-check|clean` (DEC-018, DEC-019,
//! DEC-024, DEC-029, DEC-030).
//!
//! Executes the configured command from the frozen accepted `phase.toml`,
//! streams output to the terminal while capturing it, retries the tasks a failed
//! check gave back and runs deferred task checks via `todo verify --wave` before
//! `test_cmd` (DEC-030), stamps `HEAD` on completion, and bounces failed builds
//! back to `CODE`.

use std::collections::HashSet;
use std::io::{self, Write};

use chrono::Utc;
use serde_json::{Value, json};

use crate::accepted;
use crate::cli::{RunArgs, RunTarget};
use crate::cmd::lifecycle::cycle_check_ids;
use crate::cmd::{Ctx, Report};
use crate::config::{CompiledConfig, DeferredChecks};
use crate::error::PhaseError;
use crate::gates::TodoInspector;
use crate::git::{Repo, is_clean_ignored};
use crate::runner::{self, Echo, RunOptions};
use crate::state::{
    CycleState, JournalEntry, PhaseKind, RunRecord, Stamp, StampOutcome, StateStore,
};
use crate::steps::{self, StepList};
use crate::todo_cli::{TodoCli, VerifyFailure, VerifyWaveOutcome};

/// Runs the task checks that `phase run test` makes before `test_cmd` runs:
/// the retry of tasks a failed check gave back, then the deferred checks
/// (DEC-029, DEC-030). `only` limits each step to the listed tasks (todo 1.6.0,
/// DEC-038); `None` means every task.
///
/// Implemented for [`TodoCli`] in production; tests can supply a fake.
pub trait WaveVerifier {
    /// Runs the deferred task checks as `agent`: of the tasks in `only`, or of
    /// every unverified done task when `only` is `None`.
    fn verify_wave(
        &self,
        agent: &str,
        only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError>;

    /// Finishes again the tasks that a failed check gave back, whose check now
    /// passes (`todo verify --retry-given-back`, todo 1.5.0), limited by `only`
    /// as in [`Self::verify_wave`].
    fn retry_given_back(
        &self,
        agent: &str,
        only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError>;

    /// The todo reader that finds the tasks created during the cycle with a
    /// pending check (T-161). `None` (the default) limits the cycle's tasks to
    /// the ones open at start and dispatched.
    fn inspector(&self) -> Option<&dyn TodoInspector> {
        None
    }
}

impl WaveVerifier for TodoCli {
    fn inspector(&self) -> Option<&dyn TodoInspector> {
        Some(self)
    }

    fn verify_wave(
        &self,
        agent: &str,
        only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        match only {
            Some(ids) => TodoCli::verify_wave_only(self, agent, ids),
            None => TodoCli::verify_wave(self, agent),
        }
    }

    fn retry_given_back(
        &self,
        agent: &str,
        only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        match only {
            Some(ids) => TodoCli::retry_given_back_only(self, agent, ids),
            None => TodoCli::retry_given_back(self, agent),
        }
    }
}

/// Hint for a refused `phase run test` whose task checks failed (DEC-030).
const DEFERRED_FAILURE_HINT: &str = "fix each failed check or its code (a wrong verify line: todo set <id> --verify \"<command>\"), then run `phase run test` again; it retries the tasks a failed check gave back";

/// Runs `phase run`.
pub fn run(args: &RunArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let repo = Repo::discover(&ctx.dir)?;
    let verifier = TodoCli::default().with_cwd(repo.root());
    run_in_repo(&repo, args, ctx, &verifier)
}

/// Runs `phase run` using a caller-supplied [`WaveVerifier`] for deferred task
/// checks in `phase run test`.
pub fn run_with_verifier<W>(args: &RunArgs, ctx: &Ctx, verifier: &W) -> Result<Report, PhaseError>
where
    W: WaveVerifier + ?Sized,
{
    let repo = Repo::discover(&ctx.dir)?;
    run_in_repo(&repo, args, ctx, verifier)
}

fn run_in_repo<W>(
    repo: &Repo,
    args: &RunArgs,
    ctx: &Ctx,
    verifier: &W,
) -> Result<Report, PhaseError>
where
    W: WaveVerifier + ?Sized,
{
    let config = accepted::load_accepted(repo)?.ok_or_else(|| {
        PhaseError::gate_refused("no accepted phase.toml found for the current cycle")
            .with_hint("start a cycle first to freeze phase.toml")
            .with_fix("phase start")
    })?;
    let store = StateStore::from_repo(repo);
    let state = store.read_unlocked()?;

    match args.target {
        RunTarget::Test => run_test(repo, &config, &store, &state, ctx, verifier),
        RunTarget::Build => run_build(repo, &config, &store, &state, ctx),
        RunTarget::LiveCheck => run_live_check(repo, &config, &store, &state, ctx),
        RunTarget::Clean => run_clean(repo, &config, &store, &state, ctx),
    }
}

fn echo_line(ctx: &Ctx, line: &str) {
    let _ = if ctx.json {
        let mut err = io::stderr().lock();
        writeln!(err, "{line}").and_then(|()| err.flush())
    } else {
        let mut out = io::stdout().lock();
        writeln!(out, "{line}").and_then(|()| out.flush())
    };
}

fn run_options(repo: &Repo, ctx: &Ctx) -> RunOptions {
    let echo = if ctx.json { Echo::Stderr } else { Echo::Split };
    RunOptions::new().cwd(repo.root()).echo(echo)
}

fn wrong_phase_error(target: &str, expected: PhaseKind, actual: PhaseKind) -> PhaseError {
    let fix = match actual {
        PhaseKind::Off | PhaseKind::Done => "phase start",
        PhaseKind::Code => "phase advance",
        PhaseKind::Test if expected == PhaseKind::Build => "phase advance",
        PhaseKind::Build if expected == PhaseKind::LiveTest => "phase advance",
        _ => "phase status",
    };
    PhaseError::gate_refused(format!(
        "cannot run `phase run {target}` in phase {actual}; expected {expected}"
    ))
    .with_hint(format!(
        "`phase run {target}` is only allowed in phase {expected}"
    ))
    .with_fix(fix)
}

fn require_fresh_passing_stamp(
    repo: &Repo,
    stamp: Option<&Stamp>,
    label: &str,
    target: &str,
    clean_ignore: &[String],
) -> Result<(), PhaseError> {
    let Some(stamp) = stamp else {
        return Err(PhaseError::gate_refused(format!(
            "cannot run `phase run {target}`: missing {label}"
        ))
        .with_hint(format!(
            "a fresh passing {label} is required before running `phase run {target}`"
        ))
        .with_fix(format!("phase back --reason \"missing {label}\"")));
    };

    if stamp.outcome != StampOutcome::Pass {
        return Err(PhaseError::gate_refused(format!(
            "cannot run `phase run {target}`: {label} did not pass"
        ))
        .with_hint(format!(
            "a fresh passing {label} is required before running `phase run {target}`"
        ))
        .with_fix(format!("phase back --reason \"{label} failed\"")));
    }

    if !repo.is_fresh(&stamp.sha, clean_ignore) {
        return Err(PhaseError::gate_refused(format!(
            "cannot run `phase run {target}`: {label} at {} is stale",
            short_sha(&stamp.sha)
        ))
        .with_hint("code changed since the stamp was recorded")
        .with_fix(format!("phase back --reason \"{label} is stale\"")));
    }

    Ok(())
}

fn short_sha(sha: &str) -> &str {
    sha.get(..8).unwrap_or(sha)
}

/// The paths that a run command changed or created (DEC-033): the paths that
/// are dirty after it and were not dirty before it, minus the `clean_ignore`
/// paths. Sorted and unique.
fn changed_by_command(before: &[String], after: &[String], clean_ignore: &[String]) -> Vec<String> {
    let before: HashSet<&str> = before.iter().map(String::as_str).collect();
    let mut changed: Vec<String> = after
        .iter()
        .filter(|path| !before.contains(path.as_str()) && !is_clean_ignored(path, clean_ignore))
        .cloned()
        .collect();
    changed.sort();
    changed.dedup();
    changed
}

/// Adds the files a run command changed to its report (DEC-033): the
/// `changed_by_command` data field, a line of human text, and `git restore`
/// as the first next step. The stamp is still recorded by the caller. Does
/// nothing when the command changed no file.
fn report_changed_files(
    changed: &[String],
    data: &mut Value,
    human: &mut String,
    next: &mut Vec<String>,
) {
    if changed.is_empty() {
        return;
    }
    data["changed_by_command"] = json!(changed);
    let line = format!(
        "The command changed or created files: {}. The stamp is stale until they are restored or committed.",
        changed.join(", ")
    );
    human.push('\n');
    human.push_str(&line);
    next.insert(0, format!("git restore {}", changed.join(" ")));
}

fn format_verify_failure(failure: &VerifyFailure) -> String {
    let detail = failure.last_line.trim();
    if !detail.is_empty() {
        format!("{} ({detail})", failure.task)
    } else if failure.timed_out {
        format!("{} (timed out)", failure.task)
    } else if let Some(code) = failure.exit_code {
        format!("{} (exit {code})", failure.task)
    } else {
        failure.task.clone()
    }
}

/// Refusal for task checks that failed, in the retry of given-back tasks or in
/// the deferred wave. `label` names the step; the hint and fixes are the same
/// for both, and TEST stays open.
fn deferred_checks_refusal(label: &str, failed: &[VerifyFailure]) -> PhaseError {
    let summary = failed
        .iter()
        .map(format_verify_failure)
        .collect::<Vec<_>>()
        .join(", ");
    let ids = failed
        .iter()
        .map(|item| item.task.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    PhaseError::command_failed(format!("{label}: {summary}; TEST remains open"))
        .with_hint(DEFERRED_FAILURE_HINT)
        .with_fix(format!("todo show {ids}"))
        .with_fix("phase run test")
}

/// Names the tasks a check step covers, for the progress lines of `phase run test`.
fn scope_phrase(only: Option<&[String]>) -> String {
    match only {
        Some(ids) => format!("the cycle's tasks ({})", ids.len()),
        None => "every task".to_owned(),
    }
}

/// Runs the retry of given-back tasks, then the deferred wave, both limited to
/// `only` (`None` means every task), in that order (DEC-029, DEC-030, DEC-038).
/// Returns the `deferred_checks` report value and its human line. A failed step
/// refuses before `test_cmd` runs.
fn run_deferred_checks<W>(
    ctx: &Ctx,
    verifier: &W,
    only: Option<&[String]>,
) -> Result<(Value, String), PhaseError>
where
    W: WaveVerifier + ?Sized,
{
    let scope = scope_phrase(only);

    echo_line(
        ctx,
        &format!(
            "Retrying tasks given back by a failed check for {scope} with `todo verify --retry-given-back`..."
        ),
    );
    let retried = match verifier.retry_given_back("phase", only)? {
        VerifyWaveOutcome::Ran { passed, failed, .. } => {
            if !failed.is_empty() {
                return Err(deferred_checks_refusal(
                    "given-back tasks still fail",
                    &failed,
                ));
            }
            passed
        }
        VerifyWaveOutcome::Off => Vec::new(),
    };
    let retried_line = (!retried.is_empty()).then(|| {
        let noun = if retried.len() == 1 { "task" } else { "tasks" };
        format!(
            "Retried {} given-back {noun}: {}",
            retried.len(),
            retried.join(", ")
        )
    });

    echo_line(
        ctx,
        &format!("Running deferred task checks for {scope} with `todo verify --wave`..."),
    );
    let wave = verifier.verify_wave("phase", only)?;

    let (deferred_checks, deferred_human) = match wave {
        VerifyWaveOutcome::Ran {
            checked,
            passed,
            failed,
            ..
        } => {
            if !failed.is_empty() {
                return Err(deferred_checks_refusal(
                    "deferred task checks failed",
                    &failed,
                ));
            }
            let noun = if checked == 1 { "check" } else { "checks" };
            (
                json!({
                    "checked": checked,
                    "passed": passed,
                    "retried": retried,
                }),
                format!("{checked} deferred task {noun} passed"),
            )
        }
        VerifyWaveOutcome::Off => (
            json!("off"),
            "deferred task checks are off in todo.toml".to_owned(),
        ),
    };
    let deferred_human = match retried_line {
        Some(line) => format!("{line}\n{deferred_human}"),
        None => deferred_human,
    };
    Ok((deferred_checks, deferred_human))
}

fn run_test<W>(
    repo: &Repo,
    config: &CompiledConfig,
    store: &StateStore,
    state: &CycleState,
    ctx: &Ctx,
    verifier: &W,
) -> Result<Report, PhaseError>
where
    W: WaveVerifier + ?Sized,
{
    if state.phase != PhaseKind::Test {
        return Err(wrong_phase_error("test", PhaseKind::Test, state.phase));
    }

    let cmd = config
        .raw
        .test_cmd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            PhaseError::config_error("test_cmd is not configured in phase.toml")
                .with_hint("set test_cmd in phase.toml and accept it")
                .with_fix("phase config accept")
        })?;

    // DEC-038: `phase run test` checks only the cycle's tasks unless
    // deferred_checks = "all", which checks every task (`None`).
    let scope = match config.deferred_checks() {
        DeferredChecks::Cycle => Some(match verifier.inspector() {
            Some(todo) => cycle_check_ids(state, todo),
            None => state.cycle_task_ids(),
        }),
        DeferredChecks::All => None,
    };
    let (deferred_checks, deferred_human) = if matches!(scope.as_deref(), Some([])) {
        // No task of this cycle to check: neither todo step runs, test_cmd still does.
        echo_line(ctx, "No cycle tasks to check.");
        (
            json!({ "checked": 0, "passed": [], "retried": [] }),
            "No cycle tasks to check.".to_owned(),
        )
    } else {
        run_deferred_checks(ctx, verifier, scope.as_deref())?
    };

    let mut options = run_options(repo, ctx);
    let rerun_steps = state
        .runs
        .test
        .as_ref()
        .map(|last| last.steps.failed_names().join(","))
        .unwrap_or_default();
    if let Some(last) = &state.runs.test {
        options = options.env("PHASE_CHANGED_SINCE", &last.sha);
    }
    options = options.env("PHASE_RERUN_STEPS", rerun_steps);

    let before = repo.dirty_paths().unwrap_or_default();
    let outcome = runner::run_shell(cmd, &options)?;
    let after = repo.dirty_paths().unwrap_or_default();
    let changed = changed_by_command(&before, &after, config.clean_ignore());
    let steps = steps::parse_steps(&outcome.stdout, &outcome.stderr);

    let sha = repo.head_sha()?;
    let at = Utc::now().to_rfc3339();
    let stamp_outcome = if outcome.success() {
        StampOutcome::Pass
    } else {
        StampOutcome::Fail
    };
    let record = RunRecord {
        sha: sha.clone(),
        at: at.clone(),
        duration_ms: outcome.duration_ms,
        exit_code: outcome.exit_code,
        outcome: stamp_outcome,
        steps: steps.clone(),
    };

    if !outcome.success() {
        let entry = JournalEntry::new(
            "orchestrator",
            "run_test",
            json!({
                "sha": sha,
                "command": cmd,
                "exit_code": outcome.exit_code,
                "outcome": StampOutcome::Fail,
                "duration_ms": outcome.duration_ms,
                "deferred_checks": deferred_checks,
                "steps": steps,
            }),
        );
        store.mutate_locked_with_journal(entry, |cycle| {
            cycle.runs.record_test(record);
            Ok(())
        })?;

        return Err(PhaseError::command_failed(format!(
            "test command failed with exit code {}; TEST remains open",
            outcome.exit_code
        ))
        .with_hint("fix the failing tests and re-run `phase run test`")
        .with_fix("phase run test"));
    }

    let stamp = Stamp {
        sha: sha.clone(),
        at,
        command: cmd.to_owned(),
        exit_code: outcome.exit_code,
        outcome: StampOutcome::Pass,
    };

    let entry = JournalEntry::new(
        "orchestrator",
        "run_test",
        json!({
            "sha": sha,
            "command": cmd,
            "exit_code": outcome.exit_code,
            "outcome": StampOutcome::Pass,
            "duration_ms": outcome.duration_ms,
            "deferred_checks": deferred_checks,
            "steps": steps,
        }),
    );

    store.mutate_locked_with_journal(entry, |cycle| {
        cycle.test_stamp = Some(stamp.clone());
        cycle.runs.record_test(record);
        Ok(())
    })?;

    let mut human = format!(
        "{deferred_human}\nTests passed (exit 0) in {} ms. Stamped HEAD {}.",
        outcome.duration_ms,
        short_sha(&stamp.sha)
    );
    if !steps.is_empty() {
        human.push_str(&format!(
            "\nSteps: {} ok, {} failed, {} skipped",
            steps.ok_count(),
            steps.failed_count(),
            steps.skipped_count(),
        ));
    }
    let mut data = json!({
        "target": "test",
        "command": cmd,
        "exit_code": outcome.exit_code,
        "outcome": StampOutcome::Pass,
        "duration_ms": outcome.duration_ms,
        "stamp": stamp,
        "deferred_checks": deferred_checks,
        "steps": steps,
    });
    let mut next = vec!["phase advance".to_string()];
    report_changed_files(&changed, &mut data, &mut human, &mut next);

    Ok(Report::new("run test", data, human).with_next(next))
}

fn run_build(
    repo: &Repo,
    config: &CompiledConfig,
    store: &StateStore,
    state: &CycleState,
    ctx: &Ctx,
) -> Result<Report, PhaseError> {
    if state.phase != PhaseKind::Build {
        return Err(wrong_phase_error("build", PhaseKind::Build, state.phase));
    }

    require_fresh_passing_stamp(
        repo,
        state.test_stamp.as_ref(),
        "test stamp",
        "build",
        &config.raw.clean_ignore,
    )?;

    let cmd = config
        .raw
        .build_cmd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            PhaseError::config_error("build_cmd is not configured in phase.toml")
                .with_hint("set build_cmd in phase.toml and accept it")
                .with_fix("phase config accept")
        })?;

    let before = repo.dirty_paths().unwrap_or_default();
    let outcome = runner::run_shell(cmd, &run_options(repo, ctx))?;
    let after = repo.dirty_paths().unwrap_or_default();
    let changed = changed_by_command(&before, &after, config.clean_ignore());

    let sha = repo.head_sha()?;
    let at = Utc::now().to_rfc3339();

    if !outcome.success() {
        let record = RunRecord {
            sha: sha.clone(),
            at,
            duration_ms: outcome.duration_ms,
            exit_code: outcome.exit_code,
            outcome: StampOutcome::Fail,
            steps: Vec::new(),
        };
        let entry = JournalEntry::new(
            "orchestrator",
            "build_bounce",
            json!({
                "from": PhaseKind::Build,
                "to": PhaseKind::Code,
                "sha": sha,
                "command": cmd,
                "exit_code": outcome.exit_code,
                "duration_ms": outcome.duration_ms,
            }),
        );

        store.mutate_locked_with_journal(entry, |cycle| {
            cycle.runs.record_build(record);
            cycle.phase = PhaseKind::Code;
            cycle.test_stamp = None;
            cycle.build_stamp = None;
            cycle.live_stamp = None;
            Ok(())
        })?;

        return Err(PhaseError::command_failed(format!(
            "build command failed with exit code {}; bounced back to CODE and cleared stamps",
            outcome.exit_code
        ))
        .with_hint("fix the build failure in CODE, then advance to TEST and re-run tests")
        .with_fix("phase status"));
    }

    let stamp = Stamp {
        sha: sha.clone(),
        at: at.clone(),
        command: cmd.to_owned(),
        exit_code: outcome.exit_code,
        outcome: StampOutcome::Pass,
    };
    let record = RunRecord {
        sha: sha.clone(),
        at,
        duration_ms: outcome.duration_ms,
        exit_code: outcome.exit_code,
        outcome: StampOutcome::Pass,
        steps: Vec::new(),
    };

    let entry = JournalEntry::new(
        "orchestrator",
        "run_build",
        json!({
            "sha": sha,
            "command": cmd,
            "exit_code": outcome.exit_code,
            "outcome": StampOutcome::Pass,
            "duration_ms": outcome.duration_ms,
        }),
    );

    store.mutate_locked_with_journal(entry, |cycle| {
        cycle.build_stamp = Some(stamp.clone());
        cycle.runs.record_build(record);
        Ok(())
    })?;

    let mut human = format!(
        "Build passed (exit 0) in {} ms. Stamped HEAD {}.",
        outcome.duration_ms,
        short_sha(&stamp.sha)
    );
    let mut data = json!({
        "target": "build",
        "command": cmd,
        "exit_code": outcome.exit_code,
        "outcome": StampOutcome::Pass,
        "duration_ms": outcome.duration_ms,
        "stamp": stamp,
    });
    let mut next = vec!["phase advance".to_string()];
    report_changed_files(&changed, &mut data, &mut human, &mut next);

    Ok(Report::new("run build", data, human).with_next(next))
}

/// Exit code that most commands use for a usage error rather than a failed check.
const USAGE_ERROR_EXIT: i32 = 2;

fn run_live_check(
    repo: &Repo,
    config: &CompiledConfig,
    store: &StateStore,
    state: &CycleState,
    ctx: &Ctx,
) -> Result<Report, PhaseError> {
    if state.phase != PhaseKind::LiveTest {
        return Err(wrong_phase_error(
            "live-check",
            PhaseKind::LiveTest,
            state.phase,
        ));
    }

    require_fresh_passing_stamp(
        repo,
        state.build_stamp.as_ref(),
        "build stamp",
        "live-check",
        &config.raw.clean_ignore,
    )?;

    let cmd = config.raw.live_check_cmd.trim();
    let before = repo.dirty_paths().unwrap_or_default();
    let outcome = runner::run_shell(cmd, &run_options(repo, ctx))?;
    // A command that cannot be found is a misconfiguration, not a failed live
    // run: refuse before any stamp or journal entry (DEC-034).
    if outcome.command_not_found() {
        return Err(PhaseError::config_error(format!(
            "live_check_cmd (`{cmd}`) could not be started: the program was not found (exit {}); no live-check stamp was recorded",
            outcome.exit_code
        ))
        .with_hint("correct live_check_cmd in phase.toml and ask the owner to run `phase config accept`")
        .with_fix("phase status"));
    }
    let after = repo.dirty_paths().unwrap_or_default();
    let changed = changed_by_command(&before, &after, config.clean_ignore());
    let stamp_outcome = if outcome.success() {
        StampOutcome::Pass
    } else {
        StampOutcome::Fail
    };

    let sha = repo.head_sha()?;
    let at = Utc::now().to_rfc3339();
    let stamp = Stamp {
        sha: sha.clone(),
        at: at.clone(),
        command: cmd.to_owned(),
        exit_code: outcome.exit_code,
        outcome: stamp_outcome,
    };
    let record = RunRecord {
        sha: sha.clone(),
        at,
        duration_ms: outcome.duration_ms,
        exit_code: outcome.exit_code,
        outcome: stamp_outcome,
        steps: Vec::new(),
    };

    let entry = JournalEntry::new(
        "orchestrator",
        "run_live_check",
        json!({
            "sha": sha,
            "command": cmd,
            "exit_code": outcome.exit_code,
            "outcome": stamp_outcome,
            "duration_ms": outcome.duration_ms,
        }),
    );

    store.mutate_locked_with_journal(entry, |cycle| {
        cycle.live_stamp = Some(stamp.clone());
        cycle.runs.record_live_check(record);
        Ok(())
    })?;

    let (mut human, mut next) = match stamp_outcome {
        StampOutcome::Pass => (
            format!(
                "Live check passed (exit 0) in {} ms. Stamped HEAD {}.",
                outcome.duration_ms,
                short_sha(&stamp.sha)
            ),
            vec!["phase advance".to_string()],
        ),
        StampOutcome::Fail => {
            let mut human = format!(
                "Live check failed (exit {}) in {} ms. Recorded Fail stamp on HEAD {}. File each failure as a todo task before advancing.",
                outcome.exit_code,
                outcome.duration_ms,
                short_sha(&stamp.sha)
            );
            let mut next = Vec::new();
            if outcome.exit_code == USAGE_ERROR_EXIT {
                human.push('\n');
                human.push_str(&format!(
                    "Exit 2 is usually a usage error, not a failed check: run `{cmd}` on its own and check live_check_cmd before filing tasks."
                ));
                next.push(cmd.to_owned());
            }
            next.push("todo add \"<describe live-check failure>\"".to_string());
            next.push("phase advance".to_string());
            (human, next)
        }
    };

    let mut data = json!({
        "target": "live-check",
        "command": cmd,
        "exit_code": outcome.exit_code,
        "outcome": stamp_outcome,
        "duration_ms": outcome.duration_ms,
        "stamp": stamp,
    });
    report_changed_files(&changed, &mut data, &mut human, &mut next);

    Ok(Report::new("run live-check", data, human).with_next(next))
}

/// Runs the effective clean command (DEC-024). Only DONE and OFF allow it: in any
/// other phase the LIVE_TEST binary must survive. No stamp is written; the
/// journal records the run.
fn run_clean(
    repo: &Repo,
    config: &CompiledConfig,
    store: &StateStore,
    state: &CycleState,
    ctx: &Ctx,
) -> Result<Report, PhaseError> {
    if !matches!(state.phase, PhaseKind::Done | PhaseKind::Off) {
        return Err(PhaseError::gate_refused(format!(
            "cannot run `phase run clean` in phase {}; expected DONE or OFF",
            state.phase
        ))
        .with_hint(
            "cleaning build output before DONE could delete the LIVE_TEST binary, which must survive until the cycle is done",
        )
        .with_fix("phase status"));
    }

    let Some(cmd) = config.effective_clean_cmd_in(repo.root()) else {
        let human = "No clean command is configured: clean_cmd is not set and no preset has a default. Nothing was run."
            .to_string();
        let data = json!({
            "target": "clean",
            "command": null,
            "ran": false,
        });
        return Ok(Report::new("run clean", data, human).with_next(vec![
            "set clean_cmd in phase.toml, then run `phase run clean` again".to_string(),
        ]));
    };

    let outcome = runner::run_shell(&cmd, &run_options(repo, ctx))?;

    let entry = JournalEntry::new(
        "orchestrator",
        "run_clean",
        json!({
            "command": cmd,
            "exit_code": outcome.exit_code,
            "duration_ms": outcome.duration_ms,
        }),
    );
    store.mutate_locked_with_journal(entry, |_| Ok(()))?;

    if !outcome.success() {
        return Err(PhaseError::command_failed(format!(
            "clean command failed with exit code {}",
            outcome.exit_code
        ))
        .with_hint("fix the clean command (clean_cmd in phase.toml or the preset default) and run it again")
        .with_fix("phase run clean"));
    }

    let human = format!("Clean passed (exit 0) in {} ms.", outcome.duration_ms);
    let data = json!({
        "target": "clean",
        "command": cmd,
        "ran": true,
        "exit_code": outcome.exit_code,
        "duration_ms": outcome.duration_ms,
    });
    Ok(Report::new("run clean", data, human).with_next(vec!["phase status".to_string()]))
}
