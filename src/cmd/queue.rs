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
use crate::queue::{
    self, DEFAULT_PRIORITY, EndEstimate, Entry, LaneSnapshot, Progress, Queue, SlowTest, Snapshot,
    Target, WaitReason, rough_duration, spoken_duration,
};
use crate::state::{JournalEntry, StateStore};

/// The command that frees the screen.
pub const FREE_SCREEN_COMMAND: &str = "phase queue free-screen";

/// One screen claim in the machine-wide queue.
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

/// A slow test reported by a running test command.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SlowTestEntry {
    /// The recorded slow test from the seat's progress file.
    #[serde(flatten)]
    pub test: SlowTest,
    /// Milliseconds elapsed since the test started when the snapshot was taken.
    pub elapsed_ms: u64,
}

impl SlowTestEntry {
    fn from_slow(test: &SlowTest, now: DateTime<Utc>) -> Self {
        Self {
            test: test.clone(),
            elapsed_ms: queue::elapsed_ms_since(&test.since, now),
        }
    }
}

/// One running command in the machine-wide queue.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunningEntry {
    /// The recorded entry from the queue folder.
    #[serde(flatten)]
    pub entry: Entry,
    /// Milliseconds elapsed since `since` when the snapshot was taken.
    pub elapsed_ms: u64,
    /// Estimated seconds remaining until this command ends, or `None` when
    /// unknown. `Some(0)` when the expected end has passed.
    pub ends_in_seconds: Option<u64>,
    /// Tests reported as running far longer than usual.
    pub slow: Vec<SlowTestEntry>,
    /// Exact remaining/overdue estimate for human formatting.
    #[serde(skip)]
    pub end_estimate: Option<EndEstimate>,
}

impl RunningEntry {
    fn from_entry(entry: &Entry, progress: Option<&Progress>, now: DateTime<Utc>) -> Self {
        let end_estimate = queue::end_estimate(entry, progress, now);
        let ends_in_seconds = end_estimate.map(|est| match est {
            EndEstimate::Remaining(ms) => ms / 1000,
            EndEstimate::Overdue => 0,
        });
        let slow = progress.map_or_else(Vec::new, |p| {
            p.slow
                .iter()
                .map(|test| SlowTestEntry::from_slow(test, now))
                .collect()
        });
        Self {
            entry: entry.clone(),
            elapsed_ms: entry.elapsed_ms(now),
            ends_in_seconds,
            slow,
            end_estimate,
        }
    }
}

/// One waiting command in the machine-wide queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WaitingEntry {
    /// The recorded entry from the queue folder (includes `priority`).
    #[serde(flatten)]
    pub entry: Entry,
    /// Milliseconds elapsed since `since` when the snapshot was taken.
    pub elapsed_ms: u64,
    /// Estimated seconds until this waiter starts, or `None` when unknown.
    pub starts_in_seconds: Option<u64>,
    /// Estimated seconds until this waiter ends, or `None` when unknown.
    pub ends_in_seconds: Option<u64>,
    /// Estimated milliseconds until this waiter starts, for human formatting.
    #[serde(skip)]
    pub starts_in_ms: Option<u64>,
    /// Estimated milliseconds until this waiter ends, for human formatting.
    #[serde(skip)]
    pub ends_in_ms: Option<u64>,
}

impl WaitingEntry {
    fn from_entry(
        entry: &Entry,
        starts_in_ms: Option<u64>,
        ends_in_ms: Option<u64>,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            entry: entry.clone(),
            elapsed_ms: entry.elapsed_ms(now),
            starts_in_seconds: starts_in_ms.map(|ms| ms / 1000),
            ends_in_seconds: ends_in_ms.map(|ms| ms / 1000),
            starts_in_ms,
            ends_in_ms,
        }
    }
}

/// Snapshot of one lane (Compute or Live).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct LaneView {
    /// True while a run holds the lane, even if its metadata cannot be read.
    pub busy: bool,
    /// The first of `holders`.
    pub holder: Option<RunningEntry>,
    /// The running commands, when known, in the order of their seats.
    pub holders: Vec<RunningEntry>,
    /// The project that has the screen. Only the Live lane has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claim: Option<QueueEntry>,
    /// Waiters sorted by priority level, then by arrival.
    pub waiting: Vec<WaitingEntry>,
    /// Why the first waiter has not started yet.
    pub reason: Option<WaitReason>,
}

impl LaneView {
    fn from_snapshot(lane: &LaneSnapshot, now: DateTime<Utc>) -> Self {
        let holders: Vec<RunningEntry> = lane
            .holders
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let progress = lane.progress.get(index).and_then(Option::as_ref);
                RunningEntry::from_entry(entry, progress, now)
            })
            .collect();
        let holder = holders.first().cloned().or_else(|| {
            lane.holder
                .as_ref()
                .map(|entry| RunningEntry::from_entry(entry, None, now))
        });
        let forecasts = queue::forecast(lane, now);
        let waiting = lane
            .waiting
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let (starts_in_ms, ends_in_ms) =
                    forecasts.get(index).copied().unwrap_or((None, None));
                WaitingEntry::from_entry(entry, starts_in_ms, ends_in_ms, now)
            })
            .collect();
        Self {
            busy: lane.busy,
            holder,
            holders,
            claim: lane
                .claim
                .as_ref()
                .map(|entry| QueueEntry::from_entry(entry, now)),
            waiting,
            reason: lane.reason,
        }
    }
}

/// Both lanes of the machine-wide queue.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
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

/// Formats `<elapsed>[, about <left> left | , longer than expected | , usually <usual>][; far longer than usual, it may hang]`.
pub fn format_running_time(holder: &RunningEntry) -> String {
    let running = spoken_duration(holder.elapsed_ms);
    let estimate = match holder.end_estimate {
        Some(EndEstimate::Remaining(ms)) => format!(", about {} left", rough_duration(ms)),
        Some(EndEstimate::Overdue) => ", longer than expected".to_owned(),
        None => holder.entry.expected_ms.map_or_else(String::new, |ms| {
            format!(", usually {}", spoken_duration(ms))
        }),
    };
    let hang = if queue::is_hanging_command(&holder.entry, holder.elapsed_ms) {
        "; far longer than usual, it may hang"
    } else {
        ""
    };
    format!("{running}{estimate}{hang}")
}

/// Formats `<project> (<target>, running <time-and-estimate>)`.
pub fn format_holder(holder: &RunningEntry) -> String {
    format!(
        "{} ({}, running {})",
        holder.entry.project,
        holder.entry.target.as_str(),
        format_running_time(holder)
    )
}

/// Formats optional priority (when not 5), start estimate and end estimate for
/// a waiting entry, each preceded by `, `.
pub fn format_waiter_extras(waiter: &WaitingEntry) -> String {
    let mut extra = String::new();
    if let Some(level) = waiter.entry.priority
        && level != DEFAULT_PRIORITY
    {
        extra.push_str(&format!(", priority {level}"));
    }
    if let Some(ms) = waiter.starts_in_ms {
        extra.push_str(&format!(", starts in about {}", rough_duration(ms)));
    }
    if let Some(ms) = waiter.ends_in_ms {
        extra.push_str(&format!(", ends in about {}", rough_duration(ms)));
    }
    extra
}

/// Formats `slow: <name>, running <elapsed>[, usually <usual>]; it may hang`.
pub fn format_slow_test(slow: &SlowTestEntry) -> String {
    let running = spoken_duration(slow.elapsed_ms);
    let usually = slow
        .test
        .usual_seconds
        .filter(|secs| secs.is_finite() && *secs >= 0.0)
        .map_or_else(String::new, |secs| {
            format!(
                ", usually {}",
                spoken_duration((secs * 1000.0).round() as u64)
            )
        });
    format!(
        "slow: {}, running {running}{usually}; it may hang",
        slow.test.name
    )
}

/// Formats `<project> (live-test, running <elapsed>[; live-check running <time>])`.
fn format_claim(claim: &QueueEntry, holder: Option<&RunningEntry>) -> String {
    let check = holder
        .filter(|holder| holder.entry.target == Target::LiveCheck)
        .map_or_else(String::new, |holder| {
            format!("; live-check running {}", format_running_time(holder))
        });
    format!(
        "{} ({}, running {}{check})",
        claim.entry.project,
        claim.entry.target.as_str(),
        spoken_duration(claim.elapsed_ms)
    )
}

fn render_lane(label: &str, lane: &LaneView) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    match &lane.claim {
        Some(claim) => lines.push(format!(
            "{label}: {}",
            format_claim(claim, lane.holder.as_ref())
        )),
        None => {
            for holder in &lane.holders {
                lines.push(format!("{label}: {}", format_holder(holder)));
                for slow in &holder.slow {
                    lines.push(format!("  {}", format_slow_test(slow)));
                }
            }
        }
    }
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
        let extras = format_waiter_extras(waiter);
        let why = lane
            .reason
            .filter(|_| index == 0)
            .map_or_else(String::new, |reason| {
                format!("; waits because {}", reason.as_str())
            });
        lines.push(format!(
            "  {}. {} ({}, waiting {waited}{extras}{why})",
            index + 1,
            waiter.entry.project,
            waiter.entry.target.as_str()
        ));
    }
    // The waiters are waiting for the claim, which has no time limit.
    if lane.claim.is_some() && !lane.waiting.is_empty() {
        lines.push(format!(
            "  Free the screen with: {FREE_SCREEN_COMMAND} --reason \"<why>\""
        ));
    }
    lines
}
