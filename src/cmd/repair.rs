//! Implementation of `phase repair` (DEC-017).

use serde_json::json;

use crate::cli::RepairArgs;
use crate::cmd::{Ctx, Report};
use crate::error::PhaseError;
use crate::git::Repo;
use crate::integrity;
use crate::state::StateStore;

/// Runs `phase repair`: asks for a reason or a terminal, reports every
/// integrity mismatch found, rebuilds the hash chain from the current state
/// and journal, and appends a `"repair"` journal entry.
pub fn run(args: &RepairArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let repo = Repo::discover(&ctx.dir)?;
    let store = StateStore::from_repo(&repo);
    let (report, permit) = integrity::repair(&store, &ctx.dir, args.reason.as_deref())?;

    let mut human = String::new();
    if report.mismatches.is_empty() {
        human.push_str("No integrity mismatches found; chain re-verified and repair recorded.");
    } else {
        human.push_str("Integrity mismatches detected and repaired:\n");
        for mismatch in &report.mismatches {
            human.push_str("  - ");
            human.push_str(mismatch);
            human.push('\n');
        }
        human.push_str(&format!(
            "Rebuilt {} journal entries; new journal_head: {}",
            report.entries_rebuilt, report.new_head
        ));
    }

    let human = permit.with_reason_line(human);

    let data = json!({
        "mismatches": report.mismatches,
        "entries_rebuilt": report.entries_rebuilt,
        "journal_head": report.new_head,
    });

    Ok(Report::new("repair", data, human).with_next(vec!["phase status".to_string()]))
}
