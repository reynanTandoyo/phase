//! Stub for `phase repair`. Fills in `phase repair`.

use crate::cli::RepairArgs;
use crate::cmd::{Ctx, Report, not_implemented};
use crate::error::PhaseError;

/// Runs `phase repair`.
pub fn run(_args: &RepairArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    Err(not_implemented("repair"))
}
