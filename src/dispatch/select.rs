//! Worker selection per todo level (DEC-016): which allowed workers a task may
//! run on, and the order in which `phase dispatch` tries them.
//!
//! [`select`] is a pure function. The caller passes the task's level, the
//! allowed workers of that level from [`crate::config::CompiledConfig::agents_for_level`],
//! this cycle's usage counts and the optional `--runner` choice. Every refusal
//! is `PhaseError::GateRefused` (exit 1).

use std::collections::BTreeMap;

use crate::config::{AgentSpec, Runner};
use crate::error::PhaseError;

/// One allowed worker for a task: the `[agents]` entry from `phase.toml`
/// (runner, exact model id and effort), not a new type.
pub type Candidate = AgentSpec;

/// The todo level that is never dispatched; such a task must be split first.
const SPLIT_LEVEL: u8 = 5;

/// Returns the candidates of `task_id` in the order to try.
///
/// * `level` is the task's todo difficulty; `None` when the task has none.
/// * `candidates` are the allowed workers of that level, in `phase.toml` order.
/// * `usage` counts how often each runner was dispatched in the current cycle.
/// * `requested` is the `--runner` choice, if the caller made one.
///
/// A requested runner's candidates come first. The rest are ordered by usage,
/// least used first; ties keep `phase.toml` order. The remaining candidates
/// follow as fallbacks, so the result always holds every candidate.
pub fn select(
    task_id: &str,
    level: Option<u8>,
    candidates: &[Candidate],
    usage: &BTreeMap<Runner, u32>,
    requested: Option<Runner>,
) -> Result<Vec<Candidate>, PhaseError> {
    let Some(level) = level else {
        return Err(PhaseError::gate_refused(format!(
            "{task_id} has no todo difficulty level, so no worker can be chosen for it"
        ))
        .with_hint(format!("todo set {task_id} --difficulty <1 to 4>")));
    };
    if level == SPLIT_LEVEL {
        return Err(PhaseError::gate_refused(format!(
            "{task_id} is level {SPLIT_LEVEL} and must be split before it is dispatched"
        ))
        .with_hint(format!("todo split {task_id}")));
    }
    if candidates.is_empty() {
        return Err(PhaseError::gate_refused(format!(
            "no workers are allowed for {task_id} at level {level}"
        ))
        .with_hint(format!(
            "add a level {level} entry under [agents] levels in phase.toml"
        )));
    }
    let outside = requested.filter(|runner| !candidates.iter().any(|spec| spec.runner == *runner));
    if let Some(runner) = outside {
        return Err(PhaseError::gate_refused(format!(
            "runner {runner} is not allowed for {task_id} at level {level}"
        ))
        .with_hint(format!(
            "allowed runners for level {level}: {}",
            allowed_runners(candidates)
        )));
    }

    // `sort_by_key` is stable, so equal keys keep the phase.toml order.
    let mut order: Vec<&Candidate> = candidates.iter().collect();
    order.sort_by_key(|spec| {
        let not_requested = requested != Some(spec.runner);
        let used = usage.get(&spec.runner).copied().unwrap_or(0);
        (not_requested, used)
    });
    Ok(order.into_iter().cloned().collect())
}

/// The distinct runners of `candidates`, in phase.toml order, joined for a hint.
fn allowed_runners(candidates: &[Candidate]) -> String {
    let mut names: Vec<&str> = Vec::new();
    for spec in candidates {
        let name = spec.runner.as_str();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.join(", ")
}
