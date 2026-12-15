//! Stub for `phase completions`. Fills in `phase completions <shell>` (T-026).

use crate::cli::CompletionsArgs;
use crate::cmd::{Ctx, Report, not_implemented};
use crate::error::PhaseError;

/// Runs `phase completions`.
pub fn run(_args: &CompletionsArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    Err(not_implemented("completions"))
}
