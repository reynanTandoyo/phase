//! `phase queue`: shows who has the screen and what runs and what waits in the
//! machine-wide queue (DEC-074).
//!
//! Without a subcommand it is read-only: it creates, removes and locks nothing.
//! `phase queue free-screen` needs a reason or a terminal and removes the screen claim. Both
//! work in any folder, also outside a git repository and without `todo` or
//! `dossier`.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::json;

use crate::cli::{QueueAction, QueueArgs};
use crate::cmd::{Ctx, Report};
use crate::error::PhaseError;
use crate::git::Repo;
use crate::owner;
use crate::queue::{Entry, LaneSnapshot, Queue, Snapshot, Target, WaitReason, spoken_duration};
use crate::state::{JournalEntry, StateStore};

/// The command the owner runs to free the screen.
pub const FREE_SCREEN_COMMAND: &str = "phase queue free-screen";

/// One running or waiting command in the machine-wide queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QueueEntry {
    /// The recorded entry from the queue folder.
    #[serde(flatten)]
    pub entry: Entry,
    /// Milliseconds elapsed since `since` when the snapshot was taken.
    pub elapsed_ms: u64,
}

impl QueueEntry {
    fn from_entry(entry: &Entry, now: DateTime<Utc>) -> Self {
        Self {
            entry: entry.clone(),
            elapsed_ms: entry.elapsed_ms(now),
        }
    }
}

/// Snapshot of one lane (Compute or Live).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LaneView {
    /// True while a run holds the lane, even if its metadata cannot be read.
    pub busy: bool,
    /// The first of `holders`.
    pub holder: Option<QueueEntry>,
    /// The running commands, when known, in the order of their seats.
    pub holders: Vec<QueueEntry>,
    /// The project that has the screen. Only the Live lane has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claim: Option<QueueEntry>,
    /// Waiters in order of arrival.
    pub waiting: Vec<QueueEntry>,
    /// Why the first waiter has not started yet.
    pub reason: Option<WaitReason>,
}

impl LaneView {
    fn from_snapshot(lane: &LaneSnapshot, now: DateTime<Utc>) -> Self {
        Self {
            busy: lane.busy,
            holder: lane
                .holder
                .as_ref()
                .map(|entry| QueueEntry::from_entry(entry, now)),
            holders: lane
                .holders
                .iter()
                .map(|entry| QueueEntry::from_entry(entry, now))
                .collect(),
            claim: lane
                .claim
                .as_ref()
                .map(|entry| QueueEntry::from_entry(entry, now)),
            waiting: lane
                .waiting
                .iter()
                .map(|entry| QueueEntry::from_entry(entry, now))
                .collect(),
            reason: lane.reason,
        }
    }
}

/// Both lanes of the machine-wide queue.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct QueueData {
    pub compute: LaneView,
    pub live: LaneView,
}

impl QueueData {
    /// Builds a [`QueueData`] view from a raw [`Snapshot`] at `now`.
    pub fn from_snapshot(snapshot: &Snapshot, now: DateTime<Utc>) -> Self {
        Self {
            compute: LaneView::from_snapshot(&snapshot.compute, now),
            live: LaneView::from_snapshot(&snapshot.live, now),
        }
    }
}

/// Runs `phase queue` against the queue of this PC.
pub fn run(args: &QueueArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    match &args.action {
        None => run_for(&Queue::from_env()),
        Some(QueueAction::FreeScreen(args)) => {
            let permit = owner::authorize(
                "queue free-screen",
                FREE_SCREEN_COMMAND,
                &ctx.dir,
                args.reason.as_deref(),
            )?;
            let mut report = free_screen(&Queue::from_env())?;
            if let Ok(repo) = Repo::discover(&ctx.dir) {
                let store = StateStore::from_repo(&repo);
                if store.state_path().exists() {
                    let entry = JournalEntry::new(
                        permit.actor,
                        "free_screen",
                        json!({ "reason": permit.reason, "freed": report.data["freed"] }),
                    );
                    store.mutate_locked_with_journal(entry, |_| Ok(()))?;
                }
            }
            report.human = permit.with_reason_line(report.human);
            Ok(report)
        }
    }
}

/// Removes the screen claim of `queue`. The gate is in [`run`].
pub fn free_screen(queue: &Queue) -> Result<Report, PhaseError> {
    let freed = queue.remove_screen_claim()?;
    let now = Utc::now();
    let freed = freed.map(|entry| QueueEntry::from_entry(&entry, now));
    let human = freed.as_ref().map_or_else(
        || "The screen is free; nothing changed.".to_owned(),
        |claim| {
            let project = &claim.entry.project;
            format!(
                "Freed the screen that {project} had for {}. {project} stays in LIVE_TEST and gets the screen back with its next phase run live-check.",
                spoken_duration(claim.elapsed_ms)
            )
        },
    );
    Ok(Report::new(
        "queue free-screen",
        json!({ "freed": freed }),
        human,
    ))
}

/// Runs `phase queue` against `queue`.
pub fn run_for(queue: &Queue) -> Result<Report, PhaseError> {
    run_with_snapshot(&queue.snapshot(), Utc::now())
}

/// Builds the `phase queue` report from a snapshot taken at `now`.
pub fn run_with_snapshot(snapshot: &Snapshot, now: DateTime<Utc>) -> Result<Report, PhaseError> {
    let data = QueueData::from_snapshot(snapshot, now);
    let human = render_human(&data);
    let value = serde_json::to_value(&data)
        .map_err(|err| PhaseError::command_failed(format!("cannot encode the report: {err}")))?;
    Ok(Report::new("queue", value, human))
}

/// Renders both lanes for human output.
pub fn render_human(data: &QueueData) -> String {
    let mut lines = Vec::new();
    lines.extend(render_lane("Compute", &data.compute));
    lines.extend(render_lane("Live", &data.live));
    lines.join("\n")
}

/// Formats `<project> (<target>, running <elapsed>[, usually <usual>])`.
pub fn format_holder(holder: &QueueEntry) -> String {
    let running = spoken_duration(holder.elapsed_ms);
    let usually = holder.entry.expected_ms.map_or_else(String::new, |ms| {
        format!(", usually {}", spoken_duration(ms))
    });
    format!(
        "{} ({}, running {running}{usually})",
        holder.entry.project,
        holder.entry.target.as_str()
    )
}

/// Formats `<project> (live-test, running <elapsed>[; live-check running <elapsed>])`.
fn format_claim(claim: &QueueEntry, holder: Option<&QueueEntry>) -> String {
    let check = holder
        .filter(|holder| holder.entry.target == Target::LiveCheck)
        .map_or_else(String::new, |holder| {
            format!(
                "; live-check running {}",
                spoken_duration(holder.elapsed_ms)
            )
        });
    format!(
        "{} ({}, running {}{check})",
        claim.entry.project,
        claim.entry.target.as_str(),
        spoken_duration(claim.elapsed_ms)
    )
}

fn render_lane(label: &str, lane: &LaneView) -> Vec<String> {
    let mut lines: Vec<String> = match &lane.claim {
        Some(claim) => vec![format!(
            "{label}: {}",
            format_claim(claim, lane.holder.as_ref())
        )],
        None => lane
            .holders
            .iter()
            .map(|holder| format!("{label}: {}", format_holder(holder)))
            .collect(),
    };
    if lines.is_empty() {
        let state = if lane.busy {
            "busy (another phase run)"
        } else {
            "free"
        };
        lines.push(format!("{label}: {state}"));
    }
    for (index, waiter) in lane.waiting.iter().enumerate() {
        let waited = spoken_duration(waiter.elapsed_ms);
        let why = lane
            .reason
            .filter(|_| index == 0)
            .map_or_else(String::new, |reason| {
                format!("; waits because {}", reason.as_str())
            });
        lines.push(format!(
            "  {}. {} ({}, waiting {waited}{why})",
            index + 1,
            waiter.entry.project,
            waiter.entry.target.as_str()
        ));
    }
    // The waiters are waiting for the claim, which has no time limit.
    if lane.claim.is_some() && !lane.waiting.is_empty() {
        lines.push(format!(
            "  The owner can free the screen with: {FREE_SCREEN_COMMAND}"
        ));
    }
    lines
}
