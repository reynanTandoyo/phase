//! Next-step hints and refusal fix extraction for agent-first CLI answers (DEC-015).
//!
//! Every `phase` response names the exact commands to run next (`next` in the
//! JSON envelope) and every refusal lists the exact command that resolves each
//! unmet gate condition (`error.fixes` and `next`).

use std::collections::BTreeSet;

use crate::config::CompiledConfig;
use crate::error::PhaseError;
use crate::gates::{GateBlocker, is_deferred, is_in_scope};
use crate::state::{CycleState, PhaseKind, StampOutcome};
use crate::todo_cli::TaskInfo;

/// Computes the exact ordered commands an orchestrator should run next for the
/// current cycle state, gate blockers, and ready `todo` tasks (DEC-015).
///
/// Rules by phase:
/// - `OFF`: `phase start`.
/// - `CODE`: `phase dispatch <id>` for each ready in-scope, non-deferred task
///   that waits for no unfinished todo dependency;
///   when none remain, any gate blocker fixes followed by `phase advance`.
/// - `TEST`: gate blocker fixes (if any), `phase run test` (unless a passing
///   test stamp is already recorded with no blockers), then `phase advance`.
/// - `BUILD`: gate blocker fixes (if any), `phase run build` (unless a passing
///   build stamp is already recorded with no blockers), then `phase advance`.
/// - `LIVE_TEST`: when no live stamp is recorded yet, `phase run live-check`,
///   `todo add` and `dossier found --task <id>` for each failure (DEC-027), and
///   `phase advance`; when a live stamp exists, any gate blocker fixes (plus
///   `todo add` and `dossier found --task <id>` after a failed live-check with
///   blockers) followed by `phase advance`.
/// - `DONE`: `phase start`.
pub fn next_steps(
    state: &CycleState,
    _config: &CompiledConfig,
    gate_blockers: &[GateBlocker],
    ready_tasks: &[TaskInfo],
) -> Vec<String> {
    let mut commands = Vec::new();
    let mut seen = BTreeSet::new();

    match state.phase {
        PhaseKind::Off | PhaseKind::Done => {
            push_unique(&mut commands, &mut seen, "phase start");
        }
        PhaseKind::Code => {
            let mut dispatched_any = false;
            let mut has_in_flight_dispatched = false;
            for task in ready_tasks {
                if is_in_scope(task, state) && !is_deferred(&task.id, state) {
                    if !task.waiting_on.is_empty() {
                        // Its dependencies are not done, so a worker could not
                        // claim it yet; the gate blocker names the dependency.
                        continue;
                    }
                    if is_dispatched(&task.id, state) {
                        has_in_flight_dispatched = true;
                    } else {
                        push_unique(
                            &mut commands,
                            &mut seen,
                            format!("phase dispatch {}", task.id),
                        );
                        dispatched_any = true;
                    }
                }
            }
            if !dispatched_any {
                if has_in_flight_dispatched {
                    push_unique(&mut commands, &mut seen, "phase status");
                } else {
                    for fix in blocker_fixes(gate_blockers) {
                        push_unique(&mut commands, &mut seen, fix);
                    }
                    push_unique(&mut commands, &mut seen, "phase advance");
                }
            }
        }
        PhaseKind::Test => {
            let test_passed = state
                .test_stamp
                .as_ref()
                .is_some_and(|stamp| stamp.outcome == StampOutcome::Pass);
            for fix in blocker_fixes(gate_blockers) {
                push_unique(&mut commands, &mut seen, fix);
            }
            if !test_passed || !gate_blockers.is_empty() {
                push_unique(&mut commands, &mut seen, "phase run test");
            }
            push_unique(&mut commands, &mut seen, "phase advance");
        }
        PhaseKind::Build => {
            let build_passed = state
                .build_stamp
                .as_ref()
                .is_some_and(|stamp| stamp.outcome == StampOutcome::Pass);
            for fix in blocker_fixes(gate_blockers) {
                push_unique(&mut commands, &mut seen, fix);
            }
            if !build_passed || !gate_blockers.is_empty() {
                push_unique(&mut commands, &mut seen, "phase run build");
            }
            push_unique(&mut commands, &mut seen, "phase advance");
        }
        PhaseKind::LiveTest => {
            for fix in blocker_fixes(gate_blockers) {
                push_unique(&mut commands, &mut seen, fix);
            }
            match state.live_stamp.as_ref() {
                None => {
                    push_unique(&mut commands, &mut seen, "phase run live-check");
                    push_unique(&mut commands, &mut seen, "todo add");
                    push_unique(&mut commands, &mut seen, "dossier found --task <id>");
                    push_unique(&mut commands, &mut seen, "phase advance");
                }
                Some(stamp) if stamp.outcome == StampOutcome::Fail => {
                    if !gate_blockers.is_empty() {
                        push_unique(&mut commands, &mut seen, "todo add");
                        push_unique(&mut commands, &mut seen, "dossier found --task <id>");
                    }
                    push_unique(&mut commands, &mut seen, "phase advance");
                }
                Some(_) => {
                    push_unique(&mut commands, &mut seen, "phase advance");
                }
            }
        }
    }

    commands
}

/// Extracts the deduplicated, non-empty fix commands from a slice of
/// [`GateBlocker`]s, preserving their original order.
pub fn blocker_fixes(blockers: &[GateBlocker]) -> Vec<String> {
    let mut fixes = Vec::new();
    let mut seen = BTreeSet::new();
    for blocker in blockers {
        let fix = blocker.fix.trim();
        if !fix.is_empty() {
            push_unique(&mut fixes, &mut seen, fix);
        }
    }
    fixes
}

/// Extracts the ordered next-step fix commands carried by a [`PhaseError`]
/// (for example a [`PhaseError::GateRefused`] error).
pub fn next_from_error(error: &PhaseError) -> Vec<String> {
    let mut fixes = Vec::new();
    let mut seen = BTreeSet::new();
    for fix in error.fixes() {
        let trimmed = fix.trim();
        if !trimmed.is_empty() {
            push_unique(&mut fixes, &mut seen, trimmed);
        }
    }
    fixes
}

fn is_dispatched(task_id: &str, state: &CycleState) -> bool {
    state
        .dispatches
        .iter()
        .any(|record| record.task_id.eq_ignore_ascii_case(task_id))
}

fn push_unique(out: &mut Vec<String>, seen: &mut BTreeSet<String>, cmd: impl Into<String>) {
    let cmd = cmd.into();
    if seen.insert(cmd.clone()) {
        out.push(cmd);
    }
}
