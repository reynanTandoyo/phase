//! The worker models built into phase, per todo difficulty level (DEC-067).
//!
//! [`builtin`] is the one place that names the models `phase dispatch` starts,
//! so installing a new phase changes them in every repository at once. A level
//! listed under `[agents.levels]` in `phase.toml` overrides the built-in list
//! for that repository. Up to 0.10.0 `phase init` copied its defaults into
//! `phase.toml`; [`is_old_default`] recognises such a copy, and it counts as
//! "not set" so those repositories follow the built-in list too.

use std::collections::BTreeMap;

use crate::config::{AgentSpec, Effort, Runner};

/// The levels that can be dispatched. Level 5 needs the owner and a split.
pub const DISPATCH_LEVELS: [u8; 4] = [1, 2, 3, 4];

/// A runner, its exact model id and its effort (`None` omits `--effort`).
type Entry = (Runner, &'static str, Option<Effort>);

/// Orca refuses `gemini-4-neon` with `--effort xhigh`, but runs this model id
/// without an effort flag as `gemini-4-neon` at xhigh (DEC-023, DEC-067).
const NEON_XHIGH: Entry = (Runner::Antigravity, "gemini-4-neon-xhigh", None);

/// The built-in workers of `level`; empty outside 1 to 4.
///
/// To change a model, change it here, then the tables in `README.md` and
/// `src/assets/orchestrator.md` (a test compares them).
pub fn builtin(level: u8) -> Vec<AgentSpec> {
    let entries: &[Entry] = match level {
        1 => &[
            (Runner::Claude, "claude-haiku-5-5", Some(Effort::Xhigh)),
            (Runner::Antigravity, "gemini-4-neon", Some(Effort::Low)),
        ],
        2 => &[
            (Runner::Claude, "claude-sonnet-5-6", Some(Effort::Low)),
            (Runner::Antigravity, "gemini-4-neon", Some(Effort::Medium)),
        ],
        3 => &[
            (Runner::Claude, "claude-opus-5-6", Some(Effort::Low)),
            NEON_XHIGH,
        ],
        4 => &[(Runner::Claude, "claude-opus-5-6", Some(Effort::Xhigh))],
        _ => &[],
    };
    to_specs(entries)
}

/// True when `specs` is a list `phase init` wrote for `level` up to 0.10.0.
pub fn is_old_default(level: u8, specs: &[AgentSpec]) -> bool {
    const FABLE: Entry = (Runner::Claude, "claude-fable-5-2", Some(Effort::High));
    let written: &[&[Entry]] = match level {
        1 => &[&[(Runner::Claude, "claude-haiku-5-5", Some(Effort::Xhigh))]],
        2 => &[&[
            (Runner::Claude, "claude-sonnet-5-5", Some(Effort::High)),
            (Runner::Antigravity, "gemini-4-neon", Some(Effort::Low)),
        ]],
        3 => &[&[
            (Runner::Claude, "claude-opus-5-5", Some(Effort::High)),
            (Runner::Antigravity, "gemini-4-neon", Some(Effort::Medium)),
        ]],
        4 => &[
            &[FABLE, NEON_XHIGH],
            &[
                FABLE,
                (Runner::Antigravity, "gemini-4-neon", Some(Effort::Xhigh)),
            ],
            &[
                FABLE,
                (Runner::Antigravity, "gemini-4-neon", Some(Effort::High)),
            ],
        ],
        _ => &[],
    };
    written.iter().any(|entries| to_specs(entries) == specs)
}

/// The workers in force for every level: the list of `phase.toml` where it sets
/// its own, else the built-in one. An explicitly empty list allows no worker.
pub fn effective(configured: &BTreeMap<String, Vec<AgentSpec>>) -> BTreeMap<u8, Vec<AgentSpec>> {
    DISPATCH_LEVELS
        .into_iter()
        .map(|level| {
            let specs = configured
                .get(&level.to_string())
                .filter(|specs| !is_old_default(level, specs))
                .cloned()
                .unwrap_or_else(|| builtin(level));
            (level, specs)
        })
        .collect()
}

fn to_specs(entries: &[Entry]) -> Vec<AgentSpec> {
    entries
        .iter()
        .map(|&(runner, model, effort)| AgentSpec {
            runner,
            model: model.to_owned(),
            effort,
        })
        .collect()
}
