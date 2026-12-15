//! Stub for `phase hooks`. Fills in `phase hooks install|uninstall|status` (T-024).

use crate::cli::HooksArgs;
use crate::cmd::{Ctx, Report, not_implemented};
use crate::error::PhaseError;

/// Runs `phase hooks`.
pub fn run(_args: &HooksArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    Err(not_implemented("hooks"))
}
