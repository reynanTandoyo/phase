//! `phase queue`: shows what runs and what waits in the machine-wide queue
//! (DEC-068).
//!
//! Read-only: it creates, removes and locks nothing, and works in any folder,
//! also outside a git repository and without `todo` or `dossier`.

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::cli::QueueArgs;
use crate::cmd::{Ctx, Report};
use crate::error::PhaseError;
use crate::queue::{Entry, LaneSnapshot, Queue, Snapshot, spoken_duration};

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
    /// The running command, when known.
    pub holder: Option<QueueEntry>,
    /// Waiters in order of arrival.
    pub waiting: Vec<QueueEntry>,
}

impl LaneView {
    fn from_snapshot(lane: &LaneSnapshot, now: DateTime<Utc>) -> Self {
        Self {
            busy: lane.busy,
            holder: lane
                .holder
                .as_ref()
                .map(|entry| QueueEntry::from_entry(entry, now)),
            waiting: lane
                .waiting
                .iter()
                .map(|entry| QueueEntry::from_entry(entry, now))
                .collect(),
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
pub fn run(_args: &QueueArgs, _ctx: &Ctx) -> Result<Report, PhaseError> {
    run_for(&Queue::from_env())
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

fn render_lane(label: &str, lane: &LaneView) -> Vec<String> {
    let head = match &lane.holder {
        Some(holder) => format!("{label}: {}", format_holder(holder)),
        None if lane.busy => format!("{label}: busy (another phase run)"),
        None => format!("{label}: free"),
    };
    let mut lines = vec![head];
    for (index, waiter) in lane.waiting.iter().enumerate() {
        let waited = spoken_duration(waiter.elapsed_ms);
        lines.push(format!(
            "  {}. {} ({}, waiting {waited})",
            index + 1,
            waiter.entry.project,
            waiter.entry.target.as_str()
        ));
    }
    lines
}
