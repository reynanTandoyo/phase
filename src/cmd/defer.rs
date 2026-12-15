//! Stub for `phase defer`. Fills in `phase defer`.

use crate::cli::DeferArgs;
use crate::cmd::{Ctx, Report, not_implemented};
use crate::error::PhaseError;

/// Runs `phase defer`.
pub fn run(_args: &DeferArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    Err(not_implemented("defer"))
}
