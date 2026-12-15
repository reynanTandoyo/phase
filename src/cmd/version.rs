//! `phase version`: prints the crate version.

use serde_json::json;

use crate::cli::VersionArgs;
use crate::cmd::{Ctx, Report};
use crate::error::PhaseError;

/// The version of this build, taken from Cargo.toml.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Runs `phase version`.
pub fn run(_args: &VersionArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    Ok(Report::new(
        "version",
        json!({ "name": "phase", "version": VERSION }),
        format!("phase {VERSION}"),
    ))
}
