//! Library core of `phase`, the CODE -> TEST -> BUILD -> LIVE_TEST -> DONE
//! delivery cycle enforcer.

pub mod accepted;
pub mod atomic;
pub mod build_cache;
pub mod cli;
pub mod cmd;
pub mod config;
pub mod dispatch;
pub mod dossier_cli;
pub mod error;
pub mod gates;
pub mod git;
mod git_files;
pub mod guard;
pub mod history;
pub mod hookcheck;
pub mod integrity;
pub mod land_batch;
pub mod land_tree;
pub mod levels;
pub mod load;
pub mod lock;
pub mod next;
pub mod output;
pub mod owner;
pub mod prereq;
pub mod presets;
pub mod queue;
pub mod runner;
pub mod select;
pub mod state;
pub mod steps;
pub mod timing;
pub mod todo_cli;
pub mod worktree_ops;

use crate::error::PhaseError;

/// Runs the phase command. `Ok` means exit code 0; an `Err` carries the
/// typed error whose exit code the binary reports.
pub fn run() -> Result<(), PhaseError> {
    cmd::run()
}
