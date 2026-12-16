//! `phase land` and `phase leave` (DEC-037): the worker's own finish.
//!
//! `phase land <id>` rebases the task branch onto the target branch, runs
//! `land_check_cmd` in the worktree, fast-forwards the target branch in the
//! main checkout, pushes it when it has an upstream, and finishes the task with
//! `todo done`. `phase leave <id>` removes the task worktree and branch after
//! the worker has reported to its orchestrator.
//!
//! Both commands are stubs until their task fills them in.

use crate::cli::{LandArgs, LeaveArgs};
use crate::cmd::{Ctx, Report};
use crate::error::PhaseError;

/// Runs `phase land <id>` (DEC-037). Not implemented yet.
pub fn run_land(_args: &LandArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    Err(PhaseError::command_failed(
        "phase land is not implemented yet",
    ))
}

/// Runs `phase leave <id>` (DEC-037). Not implemented yet.
pub fn run_leave(_args: &LeaveArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    Err(PhaseError::command_failed(
        "phase leave is not implemented yet",
    ))
}
