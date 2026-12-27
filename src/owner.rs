//! The gate for the commands that loosen rules or bypass enforcement
//! (DEC-015, ASM-004): `phase off`, `phase set --force`, `phase repair`,
//! `phase config accept`, `phase baseline accept`, `phase hooks uninstall`,
//! `phase queue free-screen` (DEC-074) and `phase run test --all` in a cycle.
//!
//! A `--reason` lets any caller through, and it is recorded and shown. Without
//! one the caller must be at an interactive terminal. A worktree that `phase
//! dispatch` made for a task is always refused.

use std::io::{self, IsTerminal};
use std::path::Path;

use crate::cmd::finish::same_path;
use crate::cmd::land::is_worktree_of_task;
use crate::error::PhaseError;
use crate::git::{Repo, normalize_path};
use crate::state::StateStore;

/// Who was let through, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Permit {
    /// `orchestrator` with a reason, `owner` at a terminal without one.
    pub actor: &'static str,
    /// The trimmed reason, when one was given.
    pub reason: Option<String>,
}

impl Permit {
    /// `human` followed by the line `Reason: <why>` when a reason was given.
    #[must_use]
    pub fn with_reason_line(&self, mut human: String) -> String {
        if let Some(reason) = &self.reason {
            if !human.ends_with('\n') {
                human.push('\n');
            }
            human.push_str("Reason: ");
            human.push_str(reason);
        }
        human
    }
}

/// Decides who may run `action`, typed as `command`, in the folder `dir`.
///
/// A reason that is not blank is enough; without one, stdin and stderr must
/// both be a terminal. In the worktree of a dispatched task the refusal is
/// `OwnerRequired`, with or without a reason.
pub fn authorize(
    action: &str,
    command: &str,
    dir: &Path,
    reason: Option<&str>,
) -> Result<Permit, PhaseError> {
    if let Some(task) = dispatched_task(dir) {
        return Err(PhaseError::owner_required(format!(
            "{action} is not for workers: this folder is the worktree of task {task}"
        ))
        .with_hint("report to the orchestrator; a worker never runs this command")
        .with_fix("phase status"));
    }
    if let Some(reason) = reason.map(str::trim).filter(|text| !text.is_empty()) {
        return Ok(Permit {
            actor: "orchestrator",
            reason: Some(reason.to_owned()),
        });
    }
    if io::stdin().is_terminal() && io::stderr().is_terminal() {
        return Ok(Permit {
            actor: "owner",
            reason: None,
        });
    }
    let fix = format!("{command} --reason \"<why>\"");
    Err(PhaseError::invalid_args(format!(
        "{action} needs --reason <why> when it does not run at an interactive terminal"
    ))
    .with_fix(fix))
}

/// The task whose dispatched worktree `dir` is in, if any. A folder outside a
/// repository, the main checkout and a repository without a cycle give `None`.
fn dispatched_task(dir: &Path) -> Option<String> {
    let repo = Repo::discover(dir).ok()?;
    let state = StateStore::from_repo(&repo).read_unlocked().ok()?;
    if state.dispatches.is_empty() {
        return None;
    }
    // git lists the main checkout first; it is never a task worktree.
    let root = normalize_path(repo.root());
    let worktree = repo
        .worktrees()
        .ok()?
        .into_iter()
        .skip(1)
        .find(|worktree| same_path(&normalize_path(&worktree.path), &root))?;
    state
        .dispatches
        .iter()
        .find(|record| {
            record
                .worktree_path
                .as_deref()
                .is_some_and(|path| same_path(&normalize_path(Path::new(path)), &root))
                || is_worktree_of_task(&worktree, &record.task_id.to_ascii_lowercase())
        })
        .map(|record| record.task_id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_line_is_added_only_with_a_reason() {
        let with = Permit {
            actor: "orchestrator",
            reason: Some("why".to_owned()),
        };
        assert_eq!(
            with.with_reason_line("Done.".to_owned()),
            "Done.\nReason: why"
        );
        let without = Permit {
            actor: "owner",
            reason: None,
        };
        assert_eq!(without.with_reason_line("Done.".to_owned()), "Done.");
    }
}
