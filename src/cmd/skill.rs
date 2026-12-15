//! Stub for `phase skill`. Fills in `phase skill install|uninstall` (T-025).

use crate::cli::SkillArgs;
use crate::cmd::{Ctx, Report, not_implemented};
use crate::error::PhaseError;

/// Runs `phase skill`.
pub fn run(_args: &SkillArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    Err(not_implemented("skill"))
}
