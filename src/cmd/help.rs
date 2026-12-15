//! Stub for `phase help`. Fills in `phase help [topic]`.

use crate::cli::HelpArgs;
use crate::cmd::{Ctx, Report, not_implemented};
use crate::error::PhaseError;

/// Runs `phase help`.
pub fn run(_args: &HelpArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    Err(not_implemented("help"))
}
