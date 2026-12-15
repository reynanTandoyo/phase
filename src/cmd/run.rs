//! Stub for `phase run`. Fills in `phase run test|build|live-check` (T-018).

use crate::cli::RunArgs;
use crate::cmd::{Ctx, Report, not_implemented};
use crate::error::PhaseError;

/// Runs `phase run`.
pub fn run(_args: &RunArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    Err(not_implemented("run"))
}
