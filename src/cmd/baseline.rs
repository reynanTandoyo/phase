//! Implementation of `phase baseline` and `phase baseline accept` (T-172, GitHub #5).
//!
//! `phase baseline` checks out the cycle's `start_sha` in a detached temporary
//! worktree under `<phase_dir>/baseline-worktree`, runs the accepted `test_cmd`
//! there, parses its `PHASE-STEP` lines, removes the temporary worktree (also
//! on error), and records the failing steps in `CycleState::baseline` as a
//! proposed baseline (`accepted_at: None`).

use std::fs;

use chrono::Utc;
use serde_json::json;

use crate::accepted;
use crate::cli::{BaselineAction, BaselineArgs};
use crate::cmd::{Ctx, Report, not_implemented};
use crate::error::PhaseError;
use crate::git::Repo;
use crate::runner::{self, Echo, RunOptions};
use crate::state::{Baseline, JournalEntry, PhaseKind, StateStore};
use crate::steps::{self, StepList};
use crate::worktree_ops;

/// Name of the temporary detached worktree directory inside `<phase_dir>`.
pub const BASELINE_WORKTREE_NAME: &str = "baseline-worktree";

/// Runs `phase baseline` or `phase baseline accept`.
pub fn run(args: &BaselineArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    match args.action {
        None => record(ctx),
        Some(BaselineAction::Accept(_)) => Err(not_implemented("baseline accept")),
    }
}

fn record(ctx: &Ctx) -> Result<Report, PhaseError> {
    let repo = Repo::discover(&ctx.dir)?;
    let config = accepted::load_accepted(&repo)?.ok_or_else(|| {
        PhaseError::gate_refused("no accepted phase.toml found for the current cycle")
            .with_hint("start a cycle first to freeze phase.toml")
            .with_fix("phase start")
    })?;

    let store = StateStore::from_repo(&repo);
    let state = store.read_unlocked()?;

    if !matches!(state.phase, PhaseKind::Code | PhaseKind::Test) {
        let fix = if matches!(state.phase, PhaseKind::Off | PhaseKind::Done) {
            "phase start"
        } else {
            "phase status"
        };
        return Err(PhaseError::gate_refused(format!(
            "cannot run `phase baseline` in phase {}; expected CODE or TEST",
            state.phase
        ))
        .with_hint(
            "`phase baseline` tests the cycle's start commit and is only allowed in CODE or TEST",
        )
        .with_fix(fix));
    }

    let start_sha = state
        .start_sha
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            PhaseError::gate_refused("the current cycle has no recorded start commit")
                .with_hint("start a new cycle with `phase start` so phase records start_sha")
                .with_fix("phase status")
        })?;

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

    fs::create_dir_all(store.phase_dir())?;
    let worktree_path = store.phase_dir().join(BASELINE_WORKTREE_NAME);
    worktree_ops::add_detached(repo.root(), &worktree_path, start_sha)?;

    let echo = if ctx.json { Echo::Stderr } else { Echo::Split };
    let options = RunOptions::new().cwd(&worktree_path).echo(echo);
    let run_result = runner::run_shell(cmd, &options);
    // Always remove the temporary worktree, even when `test_cmd` fails to start.
    let remove_result = worktree_ops::remove_temporary(repo.root(), &worktree_path);
    let outcome = run_result?;
    remove_result?;

    let parsed = steps::parse_steps(&outcome.stdout, &outcome.stderr);
    if parsed.is_empty() {
        return Err(PhaseError::config_error(
            "test_cmd reports no steps, so a baseline cannot name the failures; print PHASE-STEP lines (README)",
        )
        .with_hint("update test_cmd to print `PHASE-STEP <name> <ok|failed|skipped> <seconds>` lines")
        .with_fix("phase config accept"));
    }

    let failed_steps = parsed.failed_names();
    let baseline = Baseline {
        sha: start_sha.to_owned(),
        at: Utc::now().to_rfc3339(),
        failed_steps,
        step_count: parsed.len(),
        duration_ms: outcome.duration_ms,
        accepted_at: None,
    };

    let entry = JournalEntry::new(
        "orchestrator",
        "baseline_record",
        json!({
            "sha": baseline.sha,
            "failed_steps": baseline.failed_steps,
            "step_count": baseline.step_count,
            "duration_ms": baseline.duration_ms,
        }),
    );

    store.mutate_locked_with_journal(entry, |cycle| {
        cycle.baseline = Some(baseline.clone());
        Ok(())
    })?;

    let short = short_sha(&baseline.sha);
    let (human, next) = if baseline.failed_steps.is_empty() {
        (
            format!(
                "Recorded empty baseline at {short} ({} steps, 0 failed) in {} ms.",
                baseline.step_count, baseline.duration_ms
            ),
            vec!["phase status".to_owned()],
        )
    } else {
        let mut next = vec!["phase baseline accept".to_owned()];
        for step in &baseline.failed_steps {
            next.push(format!("todo add \"Fix pre-cycle test failure: {step}\""));
        }
        (
            format!(
                "Recorded proposed baseline at {short} ({} of {} steps failed) in {} ms: {}.\nAsk the owner to accept it with `phase baseline accept`, and file each failure with `todo add`.",
                baseline.failed_steps.len(),
                baseline.step_count,
                baseline.duration_ms,
                baseline.failed_steps.join(", ")
            ),
            next,
        )
    };

    let data = json!({
        "baseline": baseline,
        "exit_code": outcome.exit_code,
    });

    Ok(Report::new("baseline", data, human).with_next(next))
}

fn short_sha(sha: &str) -> &str {
    sha.get(..8).unwrap_or(sha)
}
