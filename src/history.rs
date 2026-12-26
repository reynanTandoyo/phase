//! The full record of every delivery cycle, computed from the journal (DEC-072).
//!
//! [`history`] turns the journal entries into one [`CycleRecord`] per cycle and
//! [`totals`] sums up any selection of them. Nothing is stored: the record is
//! computed on every call, so it cannot disagree with the journal.
//!
//! The times come from [`timing::cycle_times`], and a cycle begins and ends at
//! the same entries as there. Older versions of phase wrote fewer fields; what
//! an entry does not say is `None` (`null` in JSON), never 0 or an empty list.
//!
//! The functions here are pure and never fail. An entry that cannot be read is
//! skipped and counted in [`History::skipped_entries`].

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, TimeDelta, Utc};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::queue::Lane;
use crate::select::mark::{StackCounts, TestSelection};
use crate::state::{JournalEntry, PhaseKind, ProbeOutcome, StampOutcome};
use crate::timing::{self, CycleTimes};

/// Every cycle of the journal, with the totals over all of them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct History {
    /// The cycles, oldest first.
    pub cycles: Vec<CycleRecord>,
    /// The totals over `cycles`.
    pub totals: Totals,
    /// Number of entries that could not be read and were left out.
    pub skipped_entries: usize,
}

/// How a cycle ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// DONE with a passed live check.
    Clean,
    /// DONE with a failed live check whose bugs were filed.
    BugsFiled,
    /// The owner switched enforcement off before DONE.
    SwitchedOff,
    /// A new `start` came before the cycle ended.
    Replaced,
    /// The cycle still runs.
    Running,
}

/// Everything the journal says about one cycle.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CycleRecord {
    /// The cycle ID from the `start` entry.
    pub id: Option<String>,
    /// When the cycle started.
    pub started_at: String,
    /// When the cycle ended; `None` while it runs.
    pub ended_at: Option<String>,
    /// How the cycle ended; `None` when it reached DONE without a recorded
    /// outcome (a forced DONE with no live check).
    pub outcome: Option<Outcome>,
    /// The phase a running cycle is in; `None` once it ended.
    pub current: Option<PhaseKind>,
    /// Seconds spent in each phase, without the waiting time.
    pub times: PhaseSeconds,
    /// Seconds spent waiting in the machine-wide queue.
    pub waited: WaitedSeconds,
    /// What the cycle was started for.
    pub scope: Scope,
    /// The dispatched or landed tasks, in the order they first appear.
    pub tasks: Vec<TaskRecord>,
    /// Tasks finished without a worker (`phase adopt`).
    pub adopted: Vec<TaskNote>,
    /// Tasks taken out of the cycle (`phase defer`).
    pub deferred: Vec<TaskNote>,
    /// Every test, build and live check, oldest first.
    pub runs: Vec<Run>,
    /// What `phase test-changed` picked across the test runs of this cycle
    /// (DEC-079). `None` for cycles from before this version or when no test
    /// run recorded a selection; left out of JSON then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test_selection: Option<CycleSelection>,
    /// Every `phase run probe` measurement, oldest first (DEC-076).
    pub probes: Vec<Probe>,
    /// Every return to CODE, oldest first.
    pub returns_to_code: Vec<ReturnToCode>,
    /// Every phase change the owner forced with `phase set`, oldest first.
    pub forced_changes: Vec<ForcedChange>,
    /// Plain runs made after the cycle closed, while no cycle ran, oldest
    /// first. They count in no time and no total of the cycle.
    pub later_runs: Vec<Run>,
}

/// Seconds per phase, as [`CycleTimes`] reports them.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct PhaseSeconds {
    pub code: f64,
    pub test: f64,
    pub build: f64,
    pub live_test: f64,
    pub total: f64,
}

impl From<&CycleTimes> for PhaseSeconds {
    fn from(times: &CycleTimes) -> Self {
        Self {
            code: times.code_seconds,
            test: times.test_seconds,
            build: times.build_seconds,
            live_test: times.live_test_seconds,
            total: times.total_seconds,
        }
    }
}

/// Waiting time per lane of the queue (DEC-074). A lane is `None` when no entry
/// says how long it waited.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct WaitedSeconds {
    /// Waiting for the compute lane: tests, builds and baselines.
    pub compute: Option<f64>,
    /// Waiting for the live lane: live checks and `phase advance`.
    pub live: Option<f64>,
    /// Both lanes together.
    pub total: Option<f64>,
}

impl WaitedSeconds {
    fn record(&mut self, lane: Lane, details: &Value) {
        let waited = millis(details, "waited_ms");
        let slot = match lane {
            Lane::Compute => &mut self.compute,
            Lane::Live => &mut self.live,
        };
        add_known(slot, waited);
        add_known(&mut self.total, waited);
    }
}

/// What `phase start` froze as the cycle's scope.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Scope {
    /// Only these tasks or milestones; empty means all tasks.
    pub only: Option<Vec<String>>,
    /// These tasks or milestones are left out.
    pub exclude: Option<Vec<String>>,
    /// The in-scope tasks that were open at the start.
    pub open_at_start: Option<Vec<String>>,
}

/// One task of a cycle with all its attempts.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TaskRecord {
    pub id: String,
    /// Level, runner, model and effort are those of the last dispatch.
    pub level: Option<u8>,
    pub runner: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// How often the task was dispatched in this cycle.
    pub dispatches: usize,
    /// When the task was first dispatched.
    pub dispatched_at: Option<String>,
    /// When the task last landed; `None` when it did not land.
    pub landed_at: Option<String>,
    /// Seconds from the first dispatch to the last land.
    pub seconds: Option<f64>,
    /// The commit of the last land.
    pub commit: Option<String>,
    /// What the land check did at the last land.
    pub land_check: Option<LandCheck>,
    /// Every dispatch with the lands that followed it, oldest first.
    pub attempts: Vec<Attempt>,
}

/// One dispatch of a task and the lands up to the next dispatch. The dispatch
/// fields are `None` for a land without a dispatch in this cycle.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Attempt {
    pub level: Option<u8>,
    pub runner: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub dispatched_at: Option<String>,
    /// Seconds from this dispatch to its last land.
    pub seconds: Option<f64>,
    pub lands: Vec<Land>,
}

/// One landed commit of a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Land {
    pub at: String,
    pub commit: Option<String>,
    pub land_check: Option<LandCheck>,
}

/// What `phase land` did with the land check (DEC-070).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LandCheck {
    /// `none`, `skipped`, `passed`, `reused` or `repeated`.
    pub status: Option<String>,
    /// How often the check command ran.
    pub runs: Option<u64>,
    /// Why the check was skipped, reused or repeated.
    pub reason: Option<String>,
}

/// An adopted or deferred task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskNote {
    pub id: String,
    pub title: Option<String>,
    pub phase: Option<PhaseKind>,
    pub reason: Option<String>,
    pub at: String,
}

/// What a run checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunTarget {
    Test,
    Build,
    LiveCheck,
}

/// One test, build or live check.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Run {
    pub target: RunTarget,
    /// The build failed and put the cycle back in CODE.
    pub returned_to_code: bool,
    /// When the commands started, after any waiting. `None` when the entry does
    /// not say how long all parts of the run took.
    pub started_at: Option<String>,
    /// When the run was recorded.
    pub ended_at: String,
    /// Seconds the configured command took; for a run that a test stage
    /// stopped, the seconds of the stages.
    pub seconds: Option<f64>,
    /// Seconds spent waiting in the queue before the run.
    pub waited_seconds: Option<f64>,
    pub result: Option<StampOutcome>,
    pub exit_code: Option<i64>,
    pub command: Option<String>,
    /// The commit that was checked.
    pub commit: Option<String>,
    /// Seconds the task checks took (test runs only).
    pub checks_seconds: Option<f64>,
    /// The tasks whose failed check gave them back (test runs only).
    pub checks_given_back: Option<Vec<String>>,
    /// The failed task checks, when the entry names any (test runs only).
    pub failed_checks: Option<Vec<FailedCheck>>,
    /// The test stages that ran (test runs only).
    pub stages: Option<Vec<Stage>>,
    /// The stage that stopped the run.
    pub failed_stage: Option<String>,
    /// The failed steps; `None` when the command reported no steps at all.
    pub failed_steps: Option<Vec<String>>,
    /// Steps that failed in the first run and passed only when alone (DEC-075).
    /// `None` for older entries and non-test runs.
    pub passed_only_alone: Option<Vec<String>>,
    /// Seconds the second run of failed steps took, alone (DEC-075). `None`
    /// when there was no second run.
    pub retry_alone_seconds: Option<f64>,
    pub warnings: Option<Vec<String>>,
    /// The end of the output of a failed run. It can hold private data and must
    /// not be copied out of the git common dir.
    pub output_tail: Option<String>,
    /// Average logical cores used (`cpu_ms` divided by total wall-clock
    /// duration). `None` for older entries or when duration is 0.
    pub average_cores: Option<f64>,
    /// Peak committed memory of the process tree in bytes. `None` for older
    /// entries or when unavailable.
    pub peak_memory_bytes: Option<u64>,
    /// Other projects' runs that were active beside this one (DEC-074). `None`
    /// for older entries; `Some([])` when the run was alone.
    pub shared_with: Option<Vec<SharedWith>>,
    /// What `phase test-changed` picked in this test run (DEC-079). `None` for
    /// older entries, non-test runs and runs where `phase test-changed` did not
    /// run; left out of JSON then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<RunSelection>,
}

/// What `phase test-changed` picked in one test run, with totals over all
/// stacks (DEC-079).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunSelection {
    /// Total test units found across all stacks.
    pub units: usize,
    /// Total test units picked across all stacks.
    pub picked: usize,
    /// Total test units skipped across all stacks.
    pub skipped: usize,
    /// Share of units picked (`picked / units`), `None` when `units == 0`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub share: Option<f64>,
    /// True when a call ran with `--all` (or the run was requested with `--all`).
    pub all: bool,
    /// True when a call ran with `--audit`.
    pub audit: bool,
    /// True when every call ran its units under the tracer.
    pub traced: bool,
    /// Stack name -> its counts, for every stack found.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub stacks: BTreeMap<String, StackCounts>,
    /// Stacks that only calls with `--all` or `--audit` ran.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub whole: BTreeSet<String>,
}

impl RunSelection {
    /// Builds a [`RunSelection`] from a recorded [`TestSelection`].
    pub fn from_selection(selection: TestSelection) -> Self {
        let total = selection.total();
        Self {
            units: total.units,
            picked: total.picked,
            skipped: total.skipped,
            share: picked_share(total.picked, total.units),
            all: selection.all,
            audit: selection.audit,
            traced: selection.traced,
            stacks: selection.stacks,
            whole: selection.whole,
        }
    }

    /// True when every stack of this run ran all tests (via `--all` or `--audit`).
    pub fn ran_all_tests(&self) -> bool {
        if self.stacks.is_empty() || self.whole.is_empty() {
            self.all || self.audit
        } else {
            self.stacks.keys().all(|name| self.whole.contains(name))
        }
    }
}

/// Test selection summed over all test runs of one cycle that recorded a
/// selection (DEC-079).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CycleSelection {
    /// Number of test runs in this cycle that recorded a selection.
    pub runs: usize,
    /// Number of those runs that ran all tests (`--all` or `--audit`).
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub all_runs: usize,
    /// Sum of `units` across those runs.
    pub units: usize,
    /// Sum of `picked` across those runs.
    pub picked: usize,
    /// Sum of `skipped` across those runs.
    pub skipped: usize,
    /// Share of units picked (`picked / units`), `None` when `units == 0`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub share: Option<f64>,
    /// Per-stack counts summed across those runs.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub stacks: BTreeMap<String, StackCounts>,
}

fn is_zero_usize(value: &usize) -> bool {
    *value == 0
}

fn picked_share(picked: usize, units: usize) -> Option<f64> {
    (units > 0).then(|| picked as f64 / units as f64)
}

/// Another project's run that was active beside this one (DEC-074).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SharedWith {
    pub project: Option<String>,
    pub target: Option<String>,
}

/// One short measurement run with `phase run probe` (DEC-076).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Probe {
    /// When the probe was recorded.
    pub at: String,
    /// Actor that ran the probe (`"orchestrator"` or worker agent name).
    pub agent: String,
    /// Task ID from the worktree's dispatch record, if run in a task worktree.
    pub task: Option<String>,
    /// Phase the cycle was in (`CODE` or `TEST`).
    pub phase: Option<PhaseKind>,
    /// The command that ran.
    pub command: Option<String>,
    /// Why the measurement was run (`--reason`).
    pub reason: Option<String>,
    /// Pass, fail, or timed out.
    pub outcome: Option<ProbeOutcome>,
    /// Process exit code (124 when timed out).
    pub exit_code: Option<i64>,
    /// Wall-clock seconds the command ran (excluding queue wait).
    pub seconds: Option<f64>,
    /// Seconds spent waiting in the compute queue before starting.
    pub waited_seconds: Option<f64>,
    /// CPU time (user plus kernel) of the command's process tree in seconds.
    pub cpu_seconds: Option<f64>,
    /// Average logical cores used (`cpu_ms` divided by `duration_ms`).
    pub average_cores: Option<f64>,
    /// Peak committed memory of the process tree in bytes.
    pub peak_memory_bytes: Option<u64>,
    /// Tail of output when the probe failed or timed out.
    pub output_tail: Option<String>,
}

/// A task check that failed in a test run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FailedCheck {
    pub task: Option<String>,
    pub exit_code: Option<i64>,
    pub last_line: Option<String>,
}

/// One test stage of a run (DEC-064).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Stage {
    pub name: Option<String>,
    pub passed: Option<bool>,
    pub seconds: Option<f64>,
}

/// Why a cycle returned to CODE.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReturnCause {
    /// `phase back`.
    Back,
    /// A failed build.
    BuildFailed,
    /// The owner forced CODE with `phase set`.
    Forced,
}

/// One return to CODE.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReturnToCode {
    pub at: String,
    pub from: Option<PhaseKind>,
    pub cause: ReturnCause,
    /// The reason given with the command, if any.
    pub reason: Option<String>,
}

/// One phase change forced by the owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForcedChange {
    pub at: String,
    pub from: Option<PhaseKind>,
    pub to: PhaseKind,
    pub reason: Option<String>,
}

/// Sums over a selection of cycles.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Totals {
    /// Number of cycles.
    pub cycles: usize,
    pub outcomes: OutcomeCounts,
    /// Median and longest time per phase and in total, over the ended cycles.
    pub times: PhaseStats,
    /// The known waiting time of all cycles.
    pub waited: WaitedSeconds,
    /// Cycles with a test run whose result is known.
    pub tested_cycles: usize,
    /// Those of them whose first test run passed.
    pub first_try_test_passes: usize,
    pub failed_runs: FailedRuns,
    /// Runs that shared the PC with another project, and test failure counts
    /// for shared vs unshared runs.
    pub shared_runs: SharedRuns,
    /// Steps that passed only when alone across the selected cycles, most
    /// frequent first (DEC-075).
    pub passed_only_alone: Vec<StepCount>,
    /// Dispatched tasks per runner and model, in the order they first appear.
    pub models: Vec<ModelStats>,
}

/// How often one test step passed only when alone (DEC-075).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StepCount {
    pub step: String,
    pub count: usize,
}

/// Number of cycles per outcome.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct OutcomeCounts {
    pub clean: usize,
    pub bugs_filed: usize,
    pub switched_off: usize,
    pub replaced: usize,
    pub running: usize,
    /// DONE without a recorded outcome.
    pub unknown: usize,
}

/// Time statistics per phase. A phase counts only the cycles that spent time in
/// it, so a cycle switched off in CODE does not pull the TEST median to 0.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct PhaseStats {
    pub code: TimeStats,
    pub test: TimeStats,
    pub build: TimeStats,
    pub live_test: TimeStats,
    pub total: TimeStats,
}

/// Median and longest of a set of times; `None` when the set is empty.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct TimeStats {
    /// Number of times counted.
    pub count: usize,
    pub median_seconds: Option<f64>,
    pub longest_seconds: Option<f64>,
}

/// Number of failed runs per target.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct FailedRuns {
    pub test: usize,
    pub build: usize,
    pub live_check: usize,
}

/// Shared-run counts across the selected cycles (DEC-074). Older entries
/// without `shared_with` are unknown and counted in neither shared nor
/// unshared.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct SharedRuns {
    /// Runs (of any target) that ran beside another project.
    pub shared: usize,
    /// Shared test runs with a known outcome.
    pub shared_tests: usize,
    /// Shared test runs that failed.
    pub shared_test_failures: usize,
    /// Unshared test runs (known `shared_with: []`) with a known outcome.
    pub unshared_tests: usize,
    /// Unshared test runs that failed.
    pub unshared_test_failures: usize,
}

/// What one model did.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelStats {
    pub runner: Option<String>,
    pub model: Option<String>,
    /// Tasks this model was dispatched for, counted once per cycle.
    pub tasks: usize,
    /// Median seconds from dispatch to land, over its attempts that landed.
    pub median_seconds: Option<f64>,
    /// Its dispatches of a task that had already been dispatched in the cycle.
    pub repeated_dispatches: usize,
}

/// Reads journal text line by line. Returns the entries and the number of lines
/// that are not a journal entry, so a damaged journal can still be shown.
pub fn parse_journal(raw: &str) -> (Vec<JournalEntry>, usize) {
    let mut entries = Vec::new();
    let mut skipped = 0;
    for line in raw.lines().filter(|line| !line.trim().is_empty()) {
        match serde_json::from_str(line) {
            Ok(entry) => entries.push(entry),
            Err(_) => skipped += 1,
        }
    }
    (entries, skipped)
}

/// Builds the record of every cycle in `entries`. A running cycle is counted up
/// to `now`.
pub fn history(entries: &[JournalEntry], now: DateTime<Utc>) -> History {
    let mut builder = Builder::default();
    for entry in entries {
        if builder.add(entry).is_none() {
            builder.skipped += 1;
        }
    }
    builder.close(Some(Outcome::Running));

    // Both walks open and close a cycle at the same entries, so the lists match.
    let cycles: Vec<CycleRecord> = timing::cycle_times(entries, now)
        .iter()
        .zip(builder.done)
        .map(|(times, parts)| parts.into_record(times))
        .collect();
    History {
        totals: totals(&cycles),
        cycles,
        skipped_entries: builder.skipped,
    }
}

/// What is collected for one cycle, without its times.
#[derive(Default)]
struct Parts {
    outcome: Option<Outcome>,
    waited: WaitedSeconds,
    scope: Scope,
    tasks: Vec<TaskParts>,
    adopted: Vec<TaskNote>,
    deferred: Vec<TaskNote>,
    runs: Vec<Run>,
    probes: Vec<Probe>,
    returns_to_code: Vec<ReturnToCode>,
    forced_changes: Vec<ForcedChange>,
    later_runs: Vec<Run>,
}

struct TaskParts {
    id: String,
    attempts: Vec<Attempt>,
}

impl Parts {
    fn into_record(self, times: &CycleTimes) -> CycleRecord {
        let test_selection = cycle_selection(&self.runs);
        CycleRecord {
            id: times.cycle_id.clone(),
            started_at: times.started_at.clone(),
            ended_at: times.ended_at.clone(),
            outcome: self.outcome,
            current: times.current,
            times: PhaseSeconds::from(times),
            waited: self.waited,
            scope: self.scope,
            tasks: self.tasks.into_iter().map(TaskParts::finish).collect(),
            adopted: self.adopted,
            deferred: self.deferred,
            runs: self.runs,
            test_selection,
            probes: self.probes,
            returns_to_code: self.returns_to_code,
            forced_changes: self.forced_changes,
            later_runs: self.later_runs,
        }
    }

    fn attempts_of(&mut self, id: &str) -> &mut Vec<Attempt> {
        let index = self
            .tasks
            .iter()
            .position(|task| task.id.eq_ignore_ascii_case(id))
            .unwrap_or(self.tasks.len());
        if index == self.tasks.len() {
            self.tasks.push(TaskParts {
                id: id.to_owned(),
                attempts: Vec::new(),
            });
        }
        &mut self.tasks[index].attempts
    }
}

impl TaskParts {
    fn finish(self) -> TaskRecord {
        let mut attempts = self.attempts;
        for attempt in &mut attempts {
            attempt.seconds = seconds_between(
                attempt.dispatched_at.as_deref(),
                attempt.lands.last().map(|land| land.at.as_str()),
            );
        }
        let dispatched = || attempts.iter().filter(|a| a.dispatched_at.is_some());
        let last = dispatched().next_back();
        let land = attempts.iter().rev().find_map(|a| a.lands.last());
        let dispatched_at = dispatched().next().and_then(|a| a.dispatched_at.clone());
        let landed_at = land.map(|land| land.at.clone());
        TaskRecord {
            id: self.id,
            level: last.and_then(|a| a.level),
            runner: last.and_then(|a| a.runner.clone()),
            model: last.and_then(|a| a.model.clone()),
            effort: last.and_then(|a| a.effort.clone()),
            dispatches: dispatched().count(),
            seconds: seconds_between(dispatched_at.as_deref(), landed_at.as_deref()),
            dispatched_at,
            landed_at,
            commit: land.and_then(|land| land.commit.clone()),
            land_check: land.and_then(|land| land.land_check.clone()),
            attempts,
        }
    }
}

/// Walks the journal and groups its entries by cycle.
#[derive(Default)]
struct Builder {
    done: Vec<Parts>,
    open: Option<Parts>,
    skipped: usize,
}

impl Builder {
    fn close(&mut self, outcome: Option<Outcome>) {
        if let Some(mut parts) = self.open.take() {
            parts.outcome = outcome;
            self.done.push(parts);
        }
    }

    /// Adds one entry to the open cycle; `None` when the entry cannot be read.
    /// An entry outside any cycle, or of an action the record does not use, is
    /// readable and changes nothing.
    fn add(&mut self, entry: &JournalEntry) -> Option<()> {
        let at = parse_time(&entry.at)?;
        let details = &entry.details;
        let time = at.to_rfc3339();
        match entry.action.as_str() {
            "start" => {
                self.close(Some(Outcome::Replaced));
                let scope = details.get("scope").unwrap_or(&Value::Null);
                self.open = Some(Parts {
                    scope: Scope {
                        only: read(scope, "only"),
                        exclude: read(scope, "exclude"),
                        open_at_start: read(details, "open_at_start"),
                    },
                    ..Parts::default()
                });
            }
            action @ ("advance" | "back" | "set" | "off") => {
                let to: PhaseKind = read(details, "to")?;
                if let Some(parts) = self.open.as_mut() {
                    parts.phase_change(action, to, time, details);
                }
                match to {
                    PhaseKind::Off => self.close(Some(Outcome::SwitchedOff)),
                    PhaseKind::Done => self.close(read_outcome(details)),
                    _ => {}
                }
            }
            "dispatch" => {
                let record = details.get("record")?;
                let id: String = read(record, "task_id")?;
                if let Some(parts) = self.open.as_mut() {
                    parts.attempts_of(&id).push(Attempt {
                        level: read(record, "level"),
                        runner: read(record, "runner"),
                        model: read(record, "model"),
                        effort: read(record, "effort"),
                        dispatched_at: Some(time),
                        seconds: None,
                        lands: Vec::new(),
                    });
                }
            }
            "land" => {
                let id: String = read(details, "task")?;
                if let Some(parts) = self.open.as_mut() {
                    let land = Land {
                        at: time,
                        commit: read(details, "sha"),
                        land_check: read_land_check(details),
                    };
                    let attempts = parts.attempts_of(&id);
                    match attempts.last_mut() {
                        Some(attempt) => attempt.lands.push(land),
                        None => attempts.push(Attempt {
                            lands: vec![land],
                            ..Attempt::default()
                        }),
                    }
                }
            }
            action @ ("adopt" | "defer") => {
                let note = TaskNote {
                    id: read(details, "task_id")?,
                    title: read(details, "title"),
                    phase: read(details, "phase"),
                    reason: read(details, "reason"),
                    at: time,
                };
                if let Some(parts) = self.open.as_mut() {
                    if action == "adopt" {
                        parts.adopted.push(note);
                    } else {
                        parts.deferred.push(note);
                    }
                }
            }
            action @ ("run_test" | "run_build" | "build_bounce" | "run_live_check") => {
                if let Some(parts) = self.open.as_mut() {
                    parts.add_run(action, at, details);
                }
            }
            "plain_run" => {
                let target = match details.get("target")?.as_str()? {
                    "test" => RunTarget::Test,
                    "build" => RunTarget::Build,
                    "live-check" => RunTarget::LiveCheck,
                    _ => return None,
                };
                // It belongs to the cycle that closed last; before the first
                // cycle there is none, and the entry is left out.
                if let Some(parts) = self.done.last_mut() {
                    parts.later_runs.push(read_run(target, false, at, details));
                }
            }
            "baseline_record" => {
                if let Some(parts) = self.open.as_mut() {
                    parts.waited.record(Lane::Compute, details);
                }
            }
            "probe" => {
                if let Some(parts) = self.open.as_mut() {
                    parts.probes.push(read_probe(entry, at, details));
                }
            }
            _ => {}
        }
        Some(())
    }
}

impl Parts {
    fn phase_change(&mut self, action: &str, to: PhaseKind, at: String, details: &Value) {
        let from = read(details, "from");
        let reason: Option<String> = read(details, "reason");
        if action == "advance" {
            self.waited.record(Lane::Live, details);
        }
        let cause = match action {
            "back" => Some(ReturnCause::Back),
            "set" => Some(ReturnCause::Forced),
            _ => None,
        };
        if let Some(cause) = cause
            && to == PhaseKind::Code
        {
            self.returns_to_code.push(ReturnToCode {
                at: at.clone(),
                from,
                cause,
                reason: reason.clone(),
            });
        }
        if action == "set" {
            self.forced_changes.push(ForcedChange {
                at,
                from,
                to,
                reason,
            });
        }
    }

    fn add_run(&mut self, action: &str, at: DateTime<Utc>, details: &Value) {
        let target = match action {
            "run_test" => RunTarget::Test,
            "run_live_check" => RunTarget::LiveCheck,
            _ => RunTarget::Build,
        };
        let lane = match target {
            RunTarget::Test | RunTarget::Build => Lane::Compute,
            RunTarget::LiveCheck => Lane::Live,
        };
        self.waited.record(lane, details);
        let bounced = action == "build_bounce";
        if bounced {
            self.returns_to_code.push(ReturnToCode {
                at: at.to_rfc3339(),
                from: read(details, "from"),
                cause: ReturnCause::BuildFailed,
                reason: None,
            });
        }
        self.runs.push(read_run(target, bounced, at, details));
    }
}

/// The run that a run entry describes.
fn read_run(target: RunTarget, bounced: bool, at: DateTime<Utc>, details: &Value) -> Run {
    let checks = details.get("deferred_checks");
    // A failed stage stops the run before the checks, so none is given back.
    let checks_not_run = checks.and_then(Value::as_str) == Some("not run");
    Run {
        target,
        returned_to_code: bounced,
        started_at: run_start(target, at, details).map(|start| start.to_rfc3339()),
        ended_at: at.to_rfc3339(),
        seconds: millis(details, "duration_ms"),
        waited_seconds: millis(details, "waited_ms"),
        // A bounce is always a failure and carries no outcome of its own.
        result: read(details, "outcome").or(bounced.then_some(StampOutcome::Fail)),
        exit_code: read(details, "exit_code"),
        command: read(details, "command"),
        commit: read(details, "sha"),
        checks_seconds: millis(details, "checks_ms"),
        checks_given_back: if checks_not_run {
            Some(Vec::new())
        } else {
            checks.and_then(|checks| read(checks, "given_back"))
        },
        failed_checks: checks
            .and_then(|checks| checks.get("failed"))
            .and_then(Value::as_array)
            .map(|failed| failed.iter().map(read_failed_check).collect()),
        stages: details
            .get("stages")
            .and_then(Value::as_array)
            .map(|stages| stages.iter().map(read_stage).collect()),
        failed_stage: read(details, "failed_stage"),
        failed_steps: read_failed_steps(details),
        passed_only_alone: read(details, "passed_only_alone"),
        retry_alone_seconds: details
            .get("retry_alone")
            .and_then(|retry| millis(retry, "duration_ms")),
        warnings: read(details, "warnings"),
        output_tail: read(details, "output_tail"),
        average_cores: average_cores(target, details),
        peak_memory_bytes: read::<u64>(details, "peak_memory_bytes").filter(|&b| b > 0),
        shared_with: read_shared_with(details),
        selection: read_selection(target, details),
    }
}

fn read_selection(target: RunTarget, details: &Value) -> Option<RunSelection> {
    if target != RunTarget::Test {
        return None;
    }
    let mut selection: TestSelection = read(details, "selection")?;
    if read::<bool>(details, "all") == Some(true) {
        selection.all = true;
    }
    Some(RunSelection::from_selection(selection))
}

fn cycle_selection(runs: &[Run]) -> Option<CycleSelection> {
    let mut count = 0usize;
    let mut all_runs = 0usize;
    let mut units = 0usize;
    let mut picked = 0usize;
    let mut skipped = 0usize;
    let mut stacks: BTreeMap<String, StackCounts> = BTreeMap::new();

    for run in runs {
        if run.target != RunTarget::Test {
            continue;
        }
        let Some(selection) = &run.selection else {
            continue;
        };
        count += 1;
        if selection.ran_all_tests() {
            all_runs += 1;
        }
        units = units.saturating_add(selection.units);
        picked = picked.saturating_add(selection.picked);
        skipped = skipped.saturating_add(selection.skipped);
        for (name, counts) in &selection.stacks {
            let entry = stacks.entry(name.clone()).or_default();
            entry.units = entry.units.saturating_add(counts.units);
            entry.picked = entry.picked.saturating_add(counts.picked);
            entry.skipped = entry.skipped.saturating_add(counts.skipped);
        }
    }

    (count > 0).then(|| CycleSelection {
        runs: count,
        all_runs,
        units,
        picked,
        skipped,
        share: picked_share(picked, units),
        stacks,
    })
}

/// Wall-clock seconds of all parts of a run: `duration_ms`, plus the stages,
/// second run alone (DEC-075) and task checks for a test run that was not
/// stopped by a stage. With `include_retry_wait` true (for `started_at`),
/// `retry_alone.waited_ms` is included; with it false (for `average_cores`),
/// queue waiting between the two runs is left out while `retry_alone.duration_ms`
/// is still counted.
fn run_seconds(target: RunTarget, details: &Value, include_retry_wait: bool) -> Option<f64> {
    let mut seconds = millis(details, "duration_ms")?;
    // For a run stopped by a stage, duration_ms already is the time of the stages.
    if target == RunTarget::Test && details.get("failed_stage").is_none() {
        // Entries without these keys come from versions without stages or checks.
        if let Some(stages) = details.get("stages").and_then(Value::as_array) {
            for stage in stages {
                seconds += read_stage(stage).seconds?;
            }
        }
        if let Some(retry) = details.get("retry_alone").filter(|value| !value.is_null()) {
            if !retry.is_object() {
                return None;
            }
            if retry.get("duration_ms").is_some() {
                seconds += millis(retry, "duration_ms")?;
            }
            if include_retry_wait && retry.get("waited_ms").is_some() {
                seconds += millis(retry, "waited_ms")?;
            }
        }
        if details.get("deferred_checks").is_some() {
            seconds += checks_time(details)?;
        }
    }
    Some(seconds)
}

/// When the commands of a run started: its end minus every part that ran. The
/// entry is written at the end of the run.
fn run_start(target: RunTarget, end: DateTime<Utc>, details: &Value) -> Option<DateTime<Utc>> {
    let seconds = run_seconds(target, details, true)?;
    let elapsed = TimeDelta::try_milliseconds((seconds * 1000.0).round() as i64)?;
    end.checked_sub_signed(elapsed)
}

/// Average logical cores used during the run (`cpu_ms` divided by active
/// wall-clock duration, excluding `retry_alone.waited_ms`). `None` when either
/// is unknown or duration is 0.
fn average_cores(target: RunTarget, details: &Value) -> Option<f64> {
    let cpu_seconds = millis(details, "cpu_ms")?;
    let active_seconds = run_seconds(target, details, false)?;
    if active_seconds <= 0.0 {
        return None;
    }
    let cores = cpu_seconds / active_seconds;
    cores.is_finite().then_some(cores)
}

/// The probe record that a `"probe"` journal entry describes (DEC-076).
fn read_probe(entry: &JournalEntry, at: DateTime<Utc>, details: &Value) -> Probe {
    let seconds = millis(details, "duration_ms");
    let cpu_seconds = millis(details, "cpu_ms");
    let average_cores = match (cpu_seconds, seconds) {
        (Some(cpu), Some(secs)) if secs > 0.0 => {
            let cores = cpu / secs;
            cores.is_finite().then_some(cores)
        }
        _ => None,
    };
    Probe {
        at: at.to_rfc3339(),
        agent: entry.agent.clone(),
        task: read(details, "task"),
        phase: read(details, "phase"),
        command: read(details, "command"),
        reason: read(details, "reason"),
        outcome: read(details, "outcome"),
        exit_code: read(details, "exit_code"),
        seconds,
        waited_seconds: millis(details, "waited_ms"),
        cpu_seconds,
        average_cores,
        peak_memory_bytes: read::<u64>(details, "peak_memory_bytes").filter(|&b| b > 0),
        output_tail: read(details, "output_tail"),
    }
}

fn read_shared_with(details: &Value) -> Option<Vec<SharedWith>> {
    let items = details.get("shared_with")?.as_array()?;
    if !items.iter().all(Value::is_object) {
        return None;
    }
    Some(
        items
            .iter()
            .map(|item| SharedWith {
                project: read(item, "project"),
                target: read(item, "target"),
            })
            .collect(),
    )
}

/// Seconds of the task checks: as recorded, 0 when no check ran, else unknown.
fn checks_time(details: &Value) -> Option<f64> {
    millis(details, "checks_ms").or_else(|| {
        let checks = details.get("deferred_checks")?;
        let checked: u64 = read(checks, "checked")?;
        let retried: Vec<String> = read(checks, "retried")?;
        (checked == 0 && retried.is_empty()).then_some(0.0)
    })
}

fn read_outcome(details: &Value) -> Option<Outcome> {
    match details.get("outcome")?.as_str()? {
        "clean" => Some(Outcome::Clean),
        "bugs_filed" => Some(Outcome::BugsFiled),
        _ => None,
    }
}

fn read_land_check(details: &Value) -> Option<LandCheck> {
    let check = details
        .get("land_check")
        .filter(|check| check.is_object())?;
    Some(LandCheck {
        status: read(check, "status"),
        runs: read(check, "runs"),
        reason: read(check, "reason"),
    })
}

fn read_failed_check(check: &Value) -> FailedCheck {
    FailedCheck {
        task: read(check, "task"),
        exit_code: read(check, "exit_code"),
        last_line: read(check, "last_line"),
    }
}

fn read_stage(stage: &Value) -> Stage {
    Stage {
        name: read(stage, "name"),
        passed: read(stage, "passed"),
        seconds: read(stage, "seconds").filter(|seconds: &f64| *seconds >= 0.0),
    }
}

/// The names of the failed steps. An empty `steps` list means that the command
/// reports no steps, so which one failed is unknown.
fn read_failed_steps(details: &Value) -> Option<Vec<String>> {
    let steps = details.get("steps")?.as_array()?;
    if steps.is_empty() {
        return None;
    }
    Some(
        steps
            .iter()
            .filter(|step| step.get("status").and_then(Value::as_str) == Some("failed"))
            .filter_map(|step| read(step, "name"))
            .collect(),
    )
}

/// The value of `key`, or `None` when it is missing or has another type.
fn read<T: DeserializeOwned>(details: &Value, key: &str) -> Option<T> {
    serde_json::from_value(details.get(key)?.clone()).ok()
}

/// A time in milliseconds under `key`, in seconds.
fn millis(details: &Value, key: &str) -> Option<f64> {
    details
        .get(key)
        .and_then(Value::as_f64)
        .filter(|ms| ms.is_finite() && *ms >= 0.0)
        .map(|ms| ms / 1000.0)
}

fn parse_time(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

/// Seconds between two times; a negative interval (clock change) counts as 0,
/// as in [`timing::cycle_times`].
fn seconds_between(from: Option<&str>, to: Option<&str>) -> Option<f64> {
    let elapsed = parse_time(to?)? - parse_time(from?)?;
    Some(elapsed.num_milliseconds().max(0) as f64 / 1000.0)
}

/// Adds `value` to `sum` when it is known; `sum` stays `None` until one is.
fn add_known(sum: &mut Option<f64>, value: Option<f64>) {
    if let Some(value) = value {
        *sum = Some(sum.unwrap_or(0.0) + value);
    }
}

/// Sums up `cycles`, which may be any selection of the cycles of a [`History`].
pub fn totals(cycles: &[CycleRecord]) -> Totals {
    let mut outcomes = OutcomeCounts::default();
    let mut waited = WaitedSeconds::default();
    let mut failed_runs = FailedRuns::default();
    let mut shared_runs = SharedRuns::default();
    let mut tested_cycles = 0;
    let mut first_try_test_passes = 0;

    for cycle in cycles {
        let count = match cycle.outcome {
            Some(Outcome::Clean) => &mut outcomes.clean,
            Some(Outcome::BugsFiled) => &mut outcomes.bugs_filed,
            Some(Outcome::SwitchedOff) => &mut outcomes.switched_off,
            Some(Outcome::Replaced) => &mut outcomes.replaced,
            Some(Outcome::Running) => &mut outcomes.running,
            None => &mut outcomes.unknown,
        };
        *count += 1;

        add_known(&mut waited.compute, cycle.waited.compute);
        add_known(&mut waited.live, cycle.waited.live);
        add_known(&mut waited.total, cycle.waited.total);

        let first_test = cycle.runs.iter().find(|run| run.target == RunTarget::Test);
        if let Some(result) = first_test.and_then(|run| run.result) {
            tested_cycles += 1;
            if result == StampOutcome::Pass {
                first_try_test_passes += 1;
            }
        }
        for run in &cycle.runs {
            if run.result == Some(StampOutcome::Fail) {
                match run.target {
                    RunTarget::Test => failed_runs.test += 1,
                    RunTarget::Build => failed_runs.build += 1,
                    RunTarget::LiveCheck => failed_runs.live_check += 1,
                }
            }
            if let Some(shared_with) = &run.shared_with {
                let is_shared = !shared_with.is_empty();
                if is_shared {
                    shared_runs.shared += 1;
                }
                if run.target == RunTarget::Test
                    && let Some(result) = run.result
                {
                    if is_shared {
                        shared_runs.shared_tests += 1;
                        if result == StampOutcome::Fail {
                            shared_runs.shared_test_failures += 1;
                        }
                    } else {
                        shared_runs.unshared_tests += 1;
                        if result == StampOutcome::Fail {
                            shared_runs.unshared_test_failures += 1;
                        }
                    }
                }
            }
        }
    }

    Totals {
        cycles: cycles.len(),
        outcomes,
        times: PhaseStats {
            code: phase_stats(cycles, |times| times.code),
            test: phase_stats(cycles, |times| times.test),
            build: phase_stats(cycles, |times| times.build),
            live_test: phase_stats(cycles, |times| times.live_test),
            total: phase_stats(cycles, |times| times.total),
        },
        waited,
        tested_cycles,
        first_try_test_passes,
        failed_runs,
        shared_runs,
        passed_only_alone: passed_only_alone_counts(cycles),
        models: model_stats(cycles),
    }
}

fn passed_only_alone_counts(cycles: &[CycleRecord]) -> Vec<StepCount> {
    let mut counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for run in cycles.iter().flat_map(|cycle| &cycle.runs) {
        if run.target != RunTarget::Test {
            continue;
        }
        for step in run.passed_only_alone.iter().flatten() {
            *counts.entry(step.clone()).or_insert(0) += 1;
        }
    }
    let mut result: Vec<StepCount> = counts
        .into_iter()
        .map(|(step, count)| StepCount { step, count })
        .collect();
    result.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.step.cmp(&b.step)));
    result
}

fn phase_stats(cycles: &[CycleRecord], pick: fn(&PhaseSeconds) -> f64) -> TimeStats {
    let times: Vec<f64> = cycles
        .iter()
        .filter(|cycle| cycle.ended_at.is_some())
        .map(|cycle| pick(&cycle.times))
        .filter(|seconds| *seconds > 0.0)
        .collect();
    TimeStats {
        count: times.len(),
        longest_seconds: times.iter().copied().max_by(f64::total_cmp),
        median_seconds: median(times),
    }
}

fn model_stats(cycles: &[CycleRecord]) -> Vec<ModelStats> {
    let mut models: Vec<(ModelStats, Vec<f64>)> = Vec::new();
    for task in cycles.iter().flat_map(|cycle| &cycle.tasks) {
        // The models already counted for this task.
        let mut counted: Vec<usize> = Vec::new();
        let dispatched = task.attempts.iter().filter(|a| a.dispatched_at.is_some());
        for (nth, attempt) in dispatched.enumerate() {
            let index = models
                .iter()
                .position(|(m, _)| m.runner == attempt.runner && m.model == attempt.model)
                .unwrap_or(models.len());
            if index == models.len() {
                models.push((
                    ModelStats {
                        runner: attempt.runner.clone(),
                        model: attempt.model.clone(),
                        tasks: 0,
                        median_seconds: None,
                        repeated_dispatches: 0,
                    },
                    Vec::new(),
                ));
            }
            let (stats, times) = &mut models[index];
            if !counted.contains(&index) {
                counted.push(index);
                stats.tasks += 1;
            }
            if nth > 0 {
                stats.repeated_dispatches += 1;
            }
            times.extend(attempt.seconds);
        }
    }
    models
        .into_iter()
        .map(|(stats, times)| ModelStats {
            median_seconds: median(times),
            ..stats
        })
        .collect()
}

/// The middle value; the mean of the two middle ones for an even number.
fn median(mut values: Vec<f64>) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let upper = *values.get(values.len() / 2)?;
    if values.len() % 2 == 1 {
        return Some(upper);
    }
    let lower = *values.get((values.len() / 2).checked_sub(1)?)?;
    Some(f64::midpoint(lower, upper))
}
