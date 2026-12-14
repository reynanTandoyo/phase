//! Library core of `phase`, the CODE -> TEST -> BUILD -> LIVE_TEST -> DONE
//! delivery cycle enforcer.

pub mod error;

use crate::error::PhaseError;

/// Runs the phase command. `Ok` means exit code 0; an `Err` carries the
/// typed error whose exit code the binary reports.
pub fn run() -> Result<(), PhaseError> {
    Ok(())
}
