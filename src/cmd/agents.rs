//! Stub for `phase agents`. Fills in `phase agents install|check` (T-026).

use crate::cli::AgentsArgs;
use crate::cmd::{Ctx, Report, not_implemented};
use crate::error::PhaseError;

/// Runs `phase agents`.
pub fn run(_args: &AgentsArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    Err(not_implemented("agents"))
}
