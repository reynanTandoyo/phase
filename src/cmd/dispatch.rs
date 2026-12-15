//! Stub for `phase dispatch` and `phase model`. Filled in by the dispatch task.

use crate::cli::{DispatchArgs, ModelArgs};
use crate::cmd::{Ctx, Report, not_implemented};
use crate::error::PhaseError;

/// One dispatch command with its parsed arguments.
#[derive(Debug, Clone, Copy)]
pub enum Dispatch<'a> {
    /// `phase dispatch <id>`.
    Dispatch(&'a DispatchArgs),
    /// `phase model <id>`.
    Model(&'a ModelArgs),
}

/// Runs one dispatch command.
pub fn run(command: &Dispatch<'_>, _ctx: &Ctx) -> Result<Report, PhaseError> {
    let name = match command {
        Dispatch::Dispatch(_) => "dispatch",
        Dispatch::Model(_) => "model",
    };
    Err(not_implemented(name))
}
