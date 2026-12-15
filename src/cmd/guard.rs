//! Stub for `phase guard`. Fills in the `phase guard` hook entry point (T-022).

use crate::cli::GuardArgs;
use crate::cmd::{Ctx, Report, not_implemented};
use crate::error::PhaseError;

/// Runs `phase guard`.
pub fn run(_args: &GuardArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    Err(not_implemented("guard"))
}
