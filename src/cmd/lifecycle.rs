//! Stub for the lifecycle commands `start`, `advance`, `back`, `set`, `off`
//! and `log`. Filled in by the lifecycle task (T-016).

use crate::cli::{AdvanceArgs, BackArgs, LogArgs, OffArgs, SetArgs, StartArgs};
use crate::cmd::{Ctx, Report, not_implemented};
use crate::error::PhaseError;

/// One lifecycle command with its parsed arguments.
#[derive(Debug, Clone, Copy)]
pub enum Lifecycle<'a> {
    /// `phase start`.
    Start(&'a StartArgs),
    /// `phase advance`.
    Advance(&'a AdvanceArgs),
    /// `phase back`.
    Back(&'a BackArgs),
    /// `phase set`.
    Set(&'a SetArgs),
    /// `phase off`.
    Off(&'a OffArgs),
    /// `phase log`.
    Log(&'a LogArgs),
}

/// Runs one lifecycle command.
pub fn run(command: &Lifecycle<'_>, _ctx: &Ctx) -> Result<Report, PhaseError> {
    let name = match command {
        Lifecycle::Start(_) => "start",
        Lifecycle::Advance(_) => "advance",
        Lifecycle::Back(_) => "back",
        Lifecycle::Set(_) => "set",
        Lifecycle::Off(_) => "off",
        Lifecycle::Log(_) => "log",
    };
    Err(not_implemented(name))
}
