//! Implementation of `phase config accept` and `phase config diff` (DEC-017).

use serde_json::json;

use crate::accepted::{self, Change, OWNER_ACCEPT_COMMAND};
use crate::cli::{ConfigAction, ConfigArgs};
use crate::cmd::{Ctx, Report};
use crate::error::PhaseError;
use crate::git::Repo;
use crate::owner;
use crate::state::{JournalEntry, StateStore};

/// Runs `phase config`.
pub fn run(args: &ConfigArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    match &args.action {
        ConfigAction::Accept(args) => run_accept(args.reason.as_deref(), ctx),
        ConfigAction::Diff(_) => run_diff(ctx),
    }
}

fn run_accept(reason: Option<&str>, ctx: &Ctx) -> Result<Report, PhaseError> {
    let repo = Repo::discover(&ctx.dir)?;
    let (bytes, working) = accepted::load_working_bytes(&repo)?;
    let previous = accepted::load_accepted(&repo)?;

    let (first_accept, changes) = match previous {
        None => (true, accepted::weakened_test_rule(&working.raw)),
        Some(acc) => (false, accepted::classify(&acc.raw, &working.raw)),
    };

    let permit = owner::authorize("config accept", OWNER_ACCEPT_COMMAND, &ctx.dir, reason)?;
    let store = StateStore::from_repo(&repo);
    let has_state = store.state_path().exists();
    accepted::write_accepted_bytes(&repo, &bytes)?;
    if has_state {
        let entry = JournalEntry::new(
            permit.actor,
            "config_accept",
            json!({
                "reason": permit.reason,
                "first_accept": first_accept,
                "changes": changes,
            }),
        );
        store.mutate_locked_with_journal(entry, |_| Ok(()))?;
    }

    let mut human = String::new();
    if first_accept {
        human.push_str("Accepted initial phase.toml.");
        if !changes.is_empty() {
            human.push_str(" It weakens the test rule:\n");
            append_changes(&mut human, &changes);
        }
    } else if changes.is_empty() {
        human.push_str("Accepted phase.toml (no changes from previous accepted copy).");
    } else {
        human.push_str("Accepted phase.toml with the following changes:\n");
        append_changes(&mut human, &changes);
    }

    let human = permit.with_reason_line(human);
    let data = json!({
        "first_accept": first_accept,
        "changes": changes,
        "accepted_path": accepted::accepted_path(&repo),
    });

    Ok(Report::new("config accept", data, human).with_next(vec!["phase status".to_string()]))
}

fn run_diff(ctx: &Ctx) -> Result<Report, PhaseError> {
    let repo = Repo::discover(&ctx.dir)?;
    let report = accepted::diff_working(&repo)?;

    let mut human = String::new();
    if !report.has_accepted {
        if report.has_loosening {
            human.push_str(
                "No accepted phase.toml yet; the owner must accept the working phase.toml with `phase config accept`, because it weakens the test rule:\n",
            );
            append_changes(&mut human, &report.changes);
        } else if report.has_working {
            human.push_str(
                "No accepted phase.toml yet; the working phase.toml will be accepted at the next `phase start`.",
            );
        } else {
            human.push_str("Neither an accepted nor a working phase.toml exists.");
        }
    } else if !report.has_working {
        human.push_str("Working phase.toml is missing; the accepted copy remains in force.");
    } else if report.changes.is_empty() {
        human.push_str("No differences between working phase.toml and accepted copy.");
    } else {
        human.push_str("Changes from accepted phase.toml to working phase.toml:\n");
        append_changes(&mut human, &report.changes);
    }

    let data = json!({
        "has_accepted": report.has_accepted,
        "has_working": report.has_working,
        "has_loosening": report.has_loosening,
        "changes": report.changes,
    });

    let mut out = Report::new("config diff", data, human);
    if report.has_loosening {
        out = out.with_next(vec![OWNER_ACCEPT_COMMAND.to_string()]);
    }
    Ok(out)
}

fn append_changes(out: &mut String, changes: &[Change]) {
    for (idx, change) in changes.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(&format!(
            "  [{}] {}: {}",
            change.kind.as_str(),
            change.key,
            change.summary
        ));
    }
}
