//! Implementation of `phase baseline` and `phase baseline accept` (T-172, T-173, GitHub #5).
//!
//! `phase baseline` checks out the cycle's `start_sha` in a detached temporary
//! worktree under `<phase_dir>/baseline-worktree`, runs the accepted `test_cmd`
//! there, parses its `PHASE-STEP` lines, removes the temporary worktree (also
//! on error), and records the failing steps in `CycleState::baseline` as a
//! proposed baseline (`accepted_at: None`).
//!
//! `phase baseline accept` sets `accepted_at` on the proposed baseline only
//! with a recorded reason or at a terminal ([`owner::authorize`]).

use std::fs;

use chrono::Utc;
use serde_json::json;

use crate::accepted;
use crate::cli::{BaselineAction, BaselineArgs};
use crate::cmd::run::{RunUsage, take_turn_with};
use crate::cmd::{Ctx, Report};
use crate::error::PhaseError;
use crate::git::Repo;
use crate::owner;
use crate::queue::Target;
use crate::runner::{self, RunOptions};
use crate::state::{Baseline, CycleState, JournalEntry, PhaseKind, StateStore};
use crate::steps::{self, StepList};
use crate::worktree_ops;

/// Name of the temporary detached worktree directory inside `<phase_dir>`.
pub const BASELINE_WORKTREE_NAME: &str = "baseline-worktree";

/// Owner command that accepts a proposed baseline (printed as the fix of the refusal).
pub const OWNER_ACCEPT_COMMAND: &str = "phase baseline accept";

/// Runs `phase baseline` or `phase baseline accept`.
pub fn run(args: &BaselineArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    match &args.action {
        None => record(ctx, args.no_wait, args.priority),
        Some(BaselineAction::Accept(args)) => accept(args.reason.as_deref(), ctx),
    }
}

fn accept(reason: Option<&str>, ctx: &Ctx) -> Result<Report, PhaseError> {
    let permit = owner::authorize("baseline accept", OWNER_ACCEPT_COMMAND, &ctx.dir, reason)?;
    let repo = Repo::discover(&ctx.dir)?;
    let store = StateStore::from_repo(&repo);

    let accepted_at = Utc::now().to_rfc3339();
    let entry = JournalEntry::new(
        permit.actor,
        "baseline_accept",
        json!({ "accepted_at": accepted_at, "reason": permit.reason }),
    );
    let baseline =
        store.mutate_locked_with_journal(entry, |cycle| accept_proposed(cycle, &accepted_at))?;

    let short = short_sha(&baseline.sha);
    let human = if baseline.failed_steps.is_empty() {
        format!(
            "Accepted the empty baseline at {short} (0 of {} steps failed).",
            baseline.step_count
        )
    } else {
        format!(
            "Accepted the baseline at {short}: {} of {} steps already failed before the cycle: {}.",
            baseline.failed_steps.len(),
            baseline.step_count,
            baseline.failed_steps.join(", ")
        )
    };

    let human = permit.with_reason_line(human);
    let data = json!({ "baseline": baseline });
    Ok(Report::new("baseline accept", data, human).with_next(vec!["phase status".to_owned()]))
}

/// Marks the proposed baseline of `cycle` as accepted at `accepted_at`.
///
/// Refuses when no baseline was recorded or when it is already accepted. An
/// error leaves the state and the journal unchanged, because the caller runs
/// this inside [`StateStore::mutate_locked_with_journal`].
fn accept_proposed(cycle: &mut CycleState, accepted_at: &str) -> Result<Baseline, PhaseError> {
    let Some(baseline) = cycle.baseline.as_mut() else {
        return Err(
            PhaseError::gate_refused("there is no proposed baseline to accept")
                .with_hint("record the cycle's start commit with `phase baseline` first")
                .with_fix("phase baseline"),
        );
    };
    if let Some(when) = &baseline.accepted_at {
        return Err(PhaseError::gate_refused(format!(
            "the baseline at {} was already accepted at {when}",
            short_sha(&baseline.sha)
        ))
        .with_hint(
            "`phase baseline` records a new proposal, accept it again with `phase baseline accept --reason \"<why>\"`",
        )
        .with_fix("phase status"));
    }
    baseline.accepted_at = Some(accepted_at.to_owned());
    Ok(baseline.clone())
}

/// The start commit to test and the `test_cmd` to test it with, or the refusal
/// of `phase baseline`.
fn start_sha_and_command(repo: &Repo, store: &StateStore) -> Result<(String, String), PhaseError> {
    let config = accepted::load_accepted(repo)?.ok_or_else(|| {
        PhaseError::gate_refused("no accepted phase.toml found for the current cycle")
            .with_hint("start a cycle first to freeze phase.toml")
            .with_fix("phase start")
    })?;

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
                .with_fix(crate::accepted::ACCEPT_COMMAND)
        })?;

    Ok((start_sha.to_owned(), cmd.to_owned()))
}

fn record(ctx: &Ctx, no_wait: bool, priority: Option<u8>) -> Result<Report, PhaseError> {
    let repo = Repo::discover(&ctx.dir)?;
    let store = StateStore::from_repo(&repo);
    // A refused run never waits; after the wait everything is read again,
    // because it may have changed meanwhile.
    start_sha_and_command(&repo, &store)?;
    // A baseline records accepted pre-cycle failures, so it must not share
    // the PC with another compute run (DEC-074).
    let turn = take_turn_with(
        ctx,
        &repo,
        &store,
        Target::Baseline,
        no_wait,
        true,
        priority,
    )?;
    let (start_sha, cmd) = start_sha_and_command(&repo, &store)?;

    fs::create_dir_all(store.phase_dir())?;
    let worktree_path = store.phase_dir().join(BASELINE_WORKTREE_NAME);
    worktree_ops::add_detached(repo.root(), &worktree_path, &start_sha)?;

    let echo = ctx.echo();
    let options = RunOptions::new().cwd(&worktree_path).echo(echo);
    let run_result = runner::run_shell(&cmd, &options);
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
        .with_fix(crate::accepted::ACCEPT_COMMAND));
    }

    let failed_steps = parsed.failed_names();
    let baseline = Baseline {
        sha: start_sha,
        at: Utc::now().to_rfc3339(),
        failed_steps,
        step_count: parsed.len(),
        duration_ms: outcome.duration_ms,
        accepted_at: None,
    };

    let usage = turn.usage(RunUsage::of(&outcome));
    let mut details = json!({
        "sha": baseline.sha,
        "failed_steps": baseline.failed_steps,
        "step_count": baseline.step_count,
        "duration_ms": baseline.duration_ms,
        "waited_ms": turn.waited_ms,
    });
    usage.add_to(&mut details);
    turn.add_priority(&mut details);
    let entry = JournalEntry::new("orchestrator", "baseline_record", details);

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
        let mut next = vec!["phase baseline accept --reason \"<why>\"".to_owned()];
        for step in &baseline.failed_steps {
            next.push(format!("todo add \"Fix pre-cycle test failure: {step}\""));
        }
        (
            format!(
                "Recorded proposed baseline at {short} ({} of {} steps failed) in {} ms: {}.\nAccept it with `phase baseline accept --reason \"<why>\"`, and file each failure with `todo add`.",
                baseline.failed_steps.len(),
                baseline.step_count,
                baseline.duration_ms,
                baseline.failed_steps.join(", ")
            ),
            next,
        )
    };

    let mut data = json!({
        "baseline": baseline,
        "exit_code": outcome.exit_code,
        "waited_ms": turn.waited_ms,
    });
    usage.add_to(&mut data);

    Ok(Report::new("baseline", data, human).with_next(next))
}

fn short_sha(sha: &str) -> &str {
    sha.get(..8).unwrap_or(sha)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cycle_with_proposed_baseline() -> CycleState {
        CycleState {
            baseline: Some(Baseline {
                sha: "0123456789abcdef".to_owned(),
                at: "2026-12-16T10:00:00Z".to_owned(),
                failed_steps: vec!["api".to_owned()],
                step_count: 2,
                duration_ms: 120,
                accepted_at: None,
            }),
            ..CycleState::default()
        }
    }

    #[test]
    fn accept_sets_accepted_at_on_the_proposed_baseline() {
        let mut cycle = cycle_with_proposed_baseline();
        let accepted = accept_proposed(&mut cycle, "2026-12-16T11:00:00Z").expect("accept");
        assert_eq!(
            accepted.accepted_at.as_deref(),
            Some("2026-12-16T11:00:00Z")
        );
        assert_eq!(accepted.failed_steps, vec!["api"]);
        assert_eq!(cycle.baseline, Some(accepted));
    }

    #[test]
    fn accept_refuses_when_no_baseline_is_recorded() {
        let mut cycle = CycleState::default();
        let err = accept_proposed(&mut cycle, "2026-12-16T11:00:00Z").expect_err("no baseline");
        assert_eq!(err.code(), "gate_refused");
        assert_eq!(
            err.hint(),
            Some("record the cycle's start commit with `phase baseline` first")
        );
        assert_eq!(err.fixes(), ["phase baseline"]);
        assert!(cycle.baseline.is_none());
    }

    #[test]
    fn accept_refuses_a_baseline_that_is_already_accepted() {
        let mut cycle = cycle_with_proposed_baseline();
        accept_proposed(&mut cycle, "2026-12-16T11:00:00Z").expect("first accept");
        let before = cycle.baseline.clone();
        let err = accept_proposed(&mut cycle, "2026-12-16T12:00:00Z").expect_err("second accept");
        assert_eq!(err.code(), "gate_refused");
        assert!(err.to_string().contains("already accepted"), "{err}");
        assert_eq!(cycle.baseline, before);
    }
}
