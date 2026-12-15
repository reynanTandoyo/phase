//! Stub for `phase config`. Fills in `phase config accept|diff`.

use crate::cli::ConfigArgs;
use crate::cmd::{Ctx, Report, not_implemented};
use crate::error::PhaseError;

/// Runs `phase config`.
pub fn run(_args: &ConfigArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    Err(not_implemented("config"))
}
