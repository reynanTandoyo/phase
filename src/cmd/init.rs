//! Stub for `phase init`. Fills in `phase init` (T-009).

use crate::cli::InitArgs;
use crate::cmd::{Ctx, Report, not_implemented};
use crate::error::PhaseError;

/// Runs `phase init`.
pub fn run(_args: &InitArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    Err(not_implemented("init"))
}
