//! Stub for `phase status`. Fills in `phase status`.

use crate::cli::StatusArgs;
use crate::cmd::{Ctx, Report, not_implemented};
use crate::error::PhaseError;

/// Runs `phase status`.
pub fn run(_args: &StatusArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    Err(not_implemented("status"))
}
