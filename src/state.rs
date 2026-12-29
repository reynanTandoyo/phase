//! Shared cycle state persistence and append-only audit journal in
//! `<git-common-dir>/phase/` (DEC-003, DEC-015, DEC-016, DEC-018).
//!
//! All linked git worktrees and hooks share one source of truth:
//! - `state.json`: atomically written current [`CycleState`]
//! - `state.lock`: OS-level exclusive lock serializing state mutations and journal appends
//! - `journal.jsonl`: append-only JSONL audit log of [`JournalEntry`] records

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::atomic::write_atomic_str;
use crate::config::AgentSpec;
use crate::error::PhaseError;
use crate::git::Repo;
use crate::lock::FileLock;
use crate::select::Stack;
use crate::select::mark::TestSelection;
use crate::steps;

/// Schema version written into `state.json`.
pub const STATE_VERSION: u32 = 1;

/// Subdirectory under `<git-common-dir>` holding runtime phase files.
pub const PHASE_DIR_NAME: &str = "phase";

/// File name for the serialized [`CycleState`].
pub const STATE_FILE_NAME: &str = "state.json";

/// File name for the OS-level exclusive lock.
pub const LOCK_FILE_NAME: &str = "state.lock";

/// File name for the append-only JSONL audit journal.
pub const JOURNAL_FILE_NAME: &str = "journal.jsonl";

/// The active phase of the delivery cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PhaseKind {
    /// Enforcement is off; no cycle is active.
    #[default]
    Off,
    /// Writing code and tests; test/build execution is blocked.
    Code,
    /// Running the configured test suite; edits are allowed to fix failures, release builds are blocked.
    Test,
    /// Building the configured artifact; edits are allowed to fix build failures.
    Build,
    /// Running the live verification check; source edits are blocked (only allowlisted files may be edited).
    LiveTest,
    /// Cycle completed; ready for a new cycle or off.
    Done,
}

impl PhaseKind {
    /// Returns the canonical uppercase identifier for this phase.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Code => "CODE",
            Self::Test => "TEST",
            Self::Build => "BUILD",
            Self::LiveTest => "LIVE_TEST",
            Self::Done => "DONE",
        }
    }
}

impl fmt::Display for PhaseKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PhaseKind {
    type Err = PhaseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_uppercase().replace('-', "_").as_str() {
            "OFF" => Ok(Self::Off),
            "CODE" => Ok(Self::Code),
            "TEST" => Ok(Self::Test),
            "BUILD" => Ok(Self::Build),
            "LIVE_TEST" | "LIVETEST" => Ok(Self::LiveTest),
            "DONE" => Ok(Self::Done),
            other => Err(PhaseError::invalid_args(format!(
                "unknown phase '{other}'; expected one of OFF, CODE, TEST, BUILD, LIVE_TEST, DONE"
            ))),
        }
    }
}

/// Outcome of a recorded verification command (`test`, `build`, or `live-check`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StampOutcome {
    /// The command exited with status 0.
    Pass,
    /// The command exited with a non-zero status.
    Fail,
}

impl fmt::Display for StampOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pass => f.write_str("pass"),
            Self::Fail => f.write_str("fail"),
        }
    }
}

/// Outcome of one `phase run probe` measurement (DEC-076).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeOutcome {
    /// The probe exited with code 0 before its time limit.
    Pass,
    /// The probe exited with a non-zero code.
    Fail,
    /// The probe reached `probe_minutes` and was terminated.
    TimedOut,
}

impl fmt::Display for ProbeOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pass => f.write_str("pass"),
            Self::Fail => f.write_str("fail"),
            Self::TimedOut => f.write_str("timed_out"),
        }
    }
}

/// A verification stamp bound to a specific git HEAD SHA.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    /// Full git HEAD SHA when the command ran.
    pub sha: String,
    /// RFC 3339 UTC timestamp when the stamp was recorded.
    pub at: String,
    /// Exact command string executed.
    pub command: String,
    /// Process exit code.
    pub exit_code: i32,
    /// Whether the command passed or failed.
    pub outcome: StampOutcome,
}

/// A task deferred out of the active cycle while blocked in `todo` (DEC-015).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deferral {
    /// Task identifier (e.g. `"T-013"`).
    pub task_id: String,
    /// Human-readable reason for deferring the task.
    pub reason: String,
    /// RFC 3339 UTC timestamp when the deferral was recorded.
    pub at: String,
    /// Agent or owner that deferred the task, if recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// A hand-closed task adopted into the active cycle so it passes the
/// dispatch-record gate with a recorded reason (DEC-062).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Adoption {
    /// Task identifier (e.g. `"T-013"`).
    pub task_id: String,
    /// Task title in `todo` when adopted.
    pub title: String,
    /// Phase the task was adopted in (`CODE` or `TEST`).
    pub phase: PhaseKind,
    /// Human-readable reason why no worker was needed.
    pub reason: String,
    /// RFC 3339 UTC timestamp when the adoption was recorded.
    pub at: String,
}

/// Record of a worker dispatched through `phase dispatch` (DEC-016).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchRecord {
    /// Task identifier (e.g. `"T-013"`).
    pub task_id: String,
    /// Task difficulty level from `todo`.
    pub level: u8,
    /// Selected runner harness (e.g. `"claude"` or `"antigravity"`).
    pub runner: String,
    /// Exact model ID passed to the runner.
    pub model: String,
    /// Effort level passed to the runner.
    pub effort: String,
    /// Assigned `todo` agent name (e.g. `"phase-T-013-antigravity"`).
    pub agent_name: String,
    /// RFC 3339 UTC timestamp when the worker was dispatched.
    pub at: String,
    /// Reason if the primary runner failed and a fallback runner was used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
    /// Absolute path of the linked worktree the worker was started in, when
    /// the launch receipt named it or `git worktree list` found it (DEC-024).
    /// `phase finish` only ever removes worktrees recorded here. Skipped when
    /// empty so state written before this field existed hashes the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    /// The branch checked out in [`Self::worktree_path`], without `refs/heads/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The launch of this worker had not returned yet when the record was
    /// written. Skipped when false so an older state keeps its hash.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unconfirmed: bool,
}

/// Record of a task landed by `phase land` (DEC-037).
///
/// `phase land` fast-forwards the target branch to the worker's rebased commit
/// and appends one record here; `phase leave` later sets [`Self::left_at`] when
/// it has removed the worker's worktree and branch. A task can have several
/// records, for example after a land conflict was resolved and landed again, so
/// lookups use the last one (see [`CycleState::land_for`]). Skipped when empty
/// so state written before this field existed hashes the same.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LandRecord {
    /// Task identifier (e.g. `"T-112"`).
    pub task_id: String,
    /// Full SHA of the commit that `phase land` fast-forwarded the target branch to.
    pub sha: String,
    /// RFC 3339 UTC timestamp when the target branch was fast-forwarded.
    pub at: String,
    /// RFC 3339 UTC timestamp when `phase leave` removed the worker's worktree
    /// and branch. `None` until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_at: Option<String>,
}

/// One run of a verification target (`test`, `build` or `live-check`) (T-165).
///
/// Unlike [`Stamp`], which only says whether the last run passed at a SHA, a run
/// also keeps how long it took and the step results its command reported
/// (T-162), so `phase status` can show them (T-169).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    /// Full git HEAD SHA when the command ran.
    pub sha: String,
    /// RFC 3339 UTC timestamp when the run finished.
    pub at: String,
    /// How long the command ran, in milliseconds.
    pub duration_ms: u64,
    /// Process exit code.
    pub exit_code: i32,
    /// Whether the command passed or failed.
    pub outcome: StampOutcome,
    /// Step results the command reported with `PHASE-STEP` lines. Skipped when
    /// empty so a run without steps serializes as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<steps::StepResult>,
    /// What `phase test-changed` picked in this test run (DEC-079); `None` when
    /// it did not run. Skipped then, so an older state keeps its hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<TestSelection>,
}

/// The second run of the failed steps of one test run, alone (DEC-075).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryRecord {
    /// The steps that failed in the first run and passed in this one.
    pub passed_only_alone: Vec<String>,
    /// How long this run took, in milliseconds.
    pub duration_ms: u64,
}

/// The last run of each verification target (T-165).
///
/// `test` is the most recent `phase run test` and `previous_test` the one it
/// replaced, so a rerun can be compared with the run before it.
/// [`Self::record_test`] keeps that shift. Skipped as a whole when every field
/// is empty, so the state hash of an older state does not change.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RunRecords {
    /// The most recent test run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<RunRecord>,
    /// The second run of the failed steps of [`Self::test`], when there was one.
    /// `test` keeps the results of the first run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_retry: Option<RetryRecord>,
    /// The test run before [`Self::test`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_test: Option<RunRecord>,
    /// The most recent build run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<RunRecord>,
    /// The most recent live-check run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_check: Option<RunRecord>,
}

impl RunRecords {
    /// True when no target has a recorded run.
    pub fn is_empty(&self) -> bool {
        self.test.is_none()
            && self.test_retry.is_none()
            && self.previous_test.is_none()
            && self.build.is_none()
            && self.live_check.is_none()
    }

    /// Records a test run: the current test run moves to `previous_test` and
    /// `record` becomes the current one, without a second run.
    pub fn record_test(&mut self, record: RunRecord) {
        self.previous_test = self.test.replace(record);
        self.test_retry = None;
    }

    /// Records a build run, replacing the previous build run.
    pub fn record_build(&mut self, record: RunRecord) {
        self.build = Some(record);
    }

    /// Records a live-check run, replacing the previous live-check run.
    pub fn record_live_check(&mut self, record: RunRecord) {
        self.live_check = Some(record);
    }
}

/// Failures already present on the cycle's start commit (T-172, GitHub #5).
///
/// Recorded by `phase baseline` as proposed (`accepted_at` is `None`), then
/// accepted with `phase baseline accept` (T-173).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Baseline {
    /// Full git SHA of the cycle's start commit that was tested.
    pub sha: String,
    /// RFC 3339 UTC timestamp when the baseline was recorded.
    pub at: String,
    /// Names of the `PHASE-STEP` steps that failed on `sha`.
    pub failed_steps: Vec<String>,
    /// Total number of `PHASE-STEP` steps reported by `test_cmd`.
    pub step_count: usize,
    /// How long `test_cmd` ran, in milliseconds.
    pub duration_ms: u64,
    /// RFC 3339 UTC timestamp when the owner accepted this baseline, or `None` while proposed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_at: Option<String>,
}

/// The rule that the tests of a cycle run through `phase test-changed`
/// (DEC-079), as `phase start` found it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestRule {
    /// The stacks whose `[[test_select.exception]]` held when the cycle started.
    /// It holds for the whole cycle, also when its end passes meanwhile.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exceptions: Vec<Stack>,
}

/// Final outcome recorded when a cycle reaches `DONE` (DEC-018).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CycleOutcome {
    /// Live verification passed with no bugs filed.
    Clean,
    /// Live verification failed and follow-up bug tasks were filed in `todo`.
    BugsFiled,
}

impl fmt::Display for CycleOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Clean => f.write_str("clean"),
            Self::BugsFiled => f.write_str("bugs_filed"),
        }
    }
}

/// Persistent state of the current delivery cycle stored in `<git-common-dir>/phase/state.json`.
// `Eq` is not derived: `RunRecord` holds `f64` step durations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CycleState {
    /// Schema version (currently [`STATE_VERSION`]).
    pub version: u32,
    /// Current phase of the cycle.
    pub phase: PhaseKind,
    /// Unique identifier for the active cycle, if started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycle_id: Option<String>,
    /// RFC 3339 UTC timestamp when the cycle started, if started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    /// Frozen `--only` task/milestone scope for this cycle.
    #[serde(default)]
    pub scope_only: Vec<String>,
    /// Frozen `--exclude` task/milestone scope for this cycle.
    #[serde(default)]
    pub scope_exclude: Vec<String>,
    /// IDs of every in-scope task `todo` reported open, claimed or blocked when
    /// the cycle started. The dispatch gate looks each of them up, so a task
    /// finished during the cycle without a phase dispatch is refused even when
    /// the scope is all tasks (DEC-016). Skipped when empty so the state hash of
    /// a state written before this field existed does not change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_at_start: Vec<String>,
    /// Highest numeric `todo` task ID observed when the cycle started. A task
    /// with a higher number was created during the cycle
    /// ([`Self::is_created_in_cycle`]). `None` when todo could not tell, or for
    /// a state written before this field existed; skipped then so the state
    /// hash of an older state does not change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_max_task_id: Option<u32>,
    /// HEAD when `phase start` ran (T-165). The changed files of the cycle are
    /// measured from this commit. Skipped when unset so the state hash of a state
    /// written before this field existed does not change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_sha: Option<String>,
    /// The workers per level in force when `phase start` ran (DEC-067), so a phase
    /// update cannot change the models of a running cycle. Skipped when empty so
    /// the state hash of a state written before this field existed does not change.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub agent_levels: BTreeMap<u8, Vec<AgentSpec>>,
    /// Set when the cycle runs under the rule of DEC-079. `None` with
    /// `enforce = false` and for a cycle that an older phase started, which keeps
    /// its old rules; skipped then so the state hash of an older state does not
    /// change. Read it through [`Self::active_test_rule`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_rule: Option<TestRule>,
    /// Tasks deferred out of this cycle while blocked.
    #[serde(default)]
    pub deferred: Vec<Deferral>,
    /// Hand-closed tasks adopted into this cycle with a recorded reason
    /// (DEC-062). Skipped when empty so the state hash of a state written
    /// before this field existed does not change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adopted: Vec<Adoption>,
    /// Workers dispatched during this cycle.
    #[serde(default)]
    pub dispatches: Vec<DispatchRecord>,
    /// Tasks landed by `phase land` during this cycle, in the order they landed
    /// (DEC-037). Skipped when empty so the state hash of a state written before
    /// this field existed does not change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lands: Vec<LandRecord>,
    /// Most recent `phase run test` stamp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_stamp: Option<Stamp>,
    /// Most recent `phase run build` stamp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_stamp: Option<Stamp>,
    /// Most recent `phase run live-check` stamp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_stamp: Option<Stamp>,
    /// The last run of each verification target, with its duration and steps
    /// (T-165). Skipped when no target has run so older state hashes the same.
    #[serde(default, skip_serializing_if = "RunRecords::is_empty")]
    pub runs: RunRecords,
    /// Pre-cycle test failures recorded at `start_sha` (T-172). Skipped when
    /// `None` so older state hashes the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<Baseline>,
    /// Highest numeric `todo` task ID observed when `LIVE_TEST` began (DEC-018).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_start_max_task_id: Option<u32>,
    /// Final outcome when the cycle reaches `DONE`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<CycleOutcome>,
    /// The last plain run of each target: `phase run test`, `build` or
    /// `live-check` in `DONE` or `OFF`. No gate reads it, and `phase start`
    /// clears it. Skipped when empty so the state hash of a state written before
    /// this field existed does not change.
    #[serde(default, skip_serializing_if = "RunRecords::is_empty")]
    pub after_cycle: RunRecords,
    /// Number of `phase run probe` runs started in this cycle (DEC-076). Reset
    /// to 0 by `phase start`. Skipped when 0 so the state hash of a state
    /// written before this field existed does not change.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub probes_used: u32,
    /// Hash of the latest journal entry (populated by T-036 integrity chaining).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_head: Option<String>,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

impl Default for CycleState {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            phase: PhaseKind::Off,
            cycle_id: None,
            started_at: None,
            scope_only: Vec::new(),
            scope_exclude: Vec::new(),
            open_at_start: Vec::new(),
            start_max_task_id: None,
            start_sha: None,
            agent_levels: BTreeMap::new(),
            test_rule: None,
            deferred: Vec::new(),
            adopted: Vec::new(),
            dispatches: Vec::new(),
            lands: Vec::new(),
            test_stamp: None,
            build_stamp: None,
            live_stamp: None,
            runs: RunRecords::default(),
            baseline: None,
            live_start_max_task_id: None,
            outcome: None,
            after_cycle: RunRecords::default(),
            probes_used: 0,
            journal_head: None,
        }
    }
}

impl CycleState {
    /// The rule of DEC-079 that the running cycle is under. `None` when it is
    /// under none, and in `DONE` and `OFF`, where the state still holds the rule
    /// of the last cycle.
    pub fn active_test_rule(&self) -> Option<&TestRule> {
        self.test_rule
            .as_ref()
            .filter(|_| !matches!(self.phase, PhaseKind::Off | PhaseKind::Done))
    }

    /// Returns the last [`LandRecord`] for `task_id` (DEC-037), comparing IDs
    /// ignoring case, or `None` when the task has not landed in this cycle.
    pub fn land_for(&self, task_id: &str) -> Option<&LandRecord> {
        self.lands
            .iter()
            .rev()
            .find(|land| land.task_id.eq_ignore_ascii_case(task_id))
    }

    /// Mutable form of [`Self::land_for`]: returns the last [`LandRecord`] for
    /// `task_id`, comparing IDs ignoring case, so `phase leave` can set `left_at`.
    pub fn land_for_mut(&mut self, task_id: &str) -> Option<&mut LandRecord> {
        self.lands
            .iter_mut()
            .rev()
            .find(|land| land.task_id.eq_ignore_ascii_case(task_id))
    }

    /// The tasks of this cycle (DEC-038): the tasks open when the cycle started,
    /// then the tasks dispatched during it. IDs are de-duplicated ignoring case,
    /// keeping the first spelling seen, in first-seen order.
    pub fn cycle_task_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = Vec::new();
        let seen = self.open_at_start.iter().map(String::as_str).chain(
            self.dispatches
                .iter()
                .map(|dispatch| dispatch.task_id.as_str()),
        );
        for id in seen {
            if !ids.iter().any(|known| known.eq_ignore_ascii_case(id)) {
                ids.push(id.to_owned());
            }
        }
        ids
    }

    /// True when `id` (`T-<number>`) names a task created after `phase start`:
    /// its number is greater than [`Self::start_max_task_id`]. False when that
    /// is `None` or the ID has no number.
    pub fn is_created_in_cycle(&self, id: &str) -> bool {
        let Some(max) = self.start_max_task_id else {
            return false;
        };
        let trimmed = id.trim();
        let Some(digits) = trimmed
            .strip_prefix("T-")
            .or_else(|| trimmed.strip_prefix("t-"))
        else {
            return false;
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        digits.parse::<u32>().is_ok_and(|number| number > max)
    }
}

/// One append-only record in `<git-common-dir>/phase/journal.jsonl`.
///
/// The hash chain fields (`prev_hash`, `state_hash`, `hash`) default to `None`
/// and are populated by the integrity layer (T-036).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalEntry {
    /// RFC 3339 UTC timestamp when the event occurred.
    pub at: String,
    /// Actor that performed the action (e.g. `"orchestrator"`, `"owner"`, or worker name).
    pub agent: String,
    /// Short machine-readable action name (e.g. `"start"`, `"advance"`, `"dispatch"`).
    pub action: String,
    /// Structured action-specific payload.
    #[serde(default)]
    pub details: Value,
    /// Hash of the previous journal entry, if chained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev_hash: Option<String>,
    /// Hash of the serialized `CycleState` after this action, if chained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_hash: Option<String>,
    /// Hash of this journal entry, if chained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
}

impl JournalEntry {
    /// Creates a new unchained [`JournalEntry`] stamped with the current UTC time.
    pub fn new(agent: impl Into<String>, action: impl Into<String>, details: Value) -> Self {
        Self {
            at: Utc::now().to_rfc3339(),
            agent: agent.into(),
            action: action.into(),
            details,
            prev_hash: None,
            state_hash: None,
            hash: None,
        }
    }
}

/// Concurrency-safe store for [`CycleState`] and the append-only audit journal
/// located inside `<git-common-dir>/phase/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateStore {
    phase_dir: PathBuf,
    state_path: PathBuf,
    lock_path: PathBuf,
    journal_path: PathBuf,
}

impl StateStore {
    /// Opens a [`StateStore`] rooted at `<common_dir>/phase/`.
    ///
    /// Does not perform filesystem I/O so the fast-path guard can construct it
    /// and immediately call [`Self::read_unlocked`].
    pub fn open(common_dir: impl AsRef<Path>) -> Self {
        let phase_dir = common_dir.as_ref().join(PHASE_DIR_NAME);
        let state_path = phase_dir.join(STATE_FILE_NAME);
        let lock_path = phase_dir.join(LOCK_FILE_NAME);
        let journal_path = phase_dir.join(JOURNAL_FILE_NAME);
        Self {
            phase_dir,
            state_path,
            lock_path,
            journal_path,
        }
    }

    /// Convenience constructor opening the store for a discovered [`Repo`].
    pub fn from_repo(repo: &Repo) -> Self {
        Self::open(repo.common_dir())
    }

    /// Path to `<git-common-dir>/phase/`.
    pub fn phase_dir(&self) -> &Path {
        &self.phase_dir
    }

    /// Path to `<git-common-dir>/phase/state.json`.
    pub fn state_path(&self) -> &Path {
        &self.state_path
    }

    /// Path to `<git-common-dir>/phase/state.lock`.
    pub fn lock_path(&self) -> &Path {
        &self.lock_path
    }

    /// Path to `<git-common-dir>/phase/journal.jsonl`.
    pub fn journal_path(&self) -> &Path {
        &self.journal_path
    }

    /// Reads the current [`CycleState`] without acquiring the OS lock.
    ///
    /// Safe for concurrent readers because writers replace `state.json`
    /// atomically. Returns [`CycleState::default`] (`PhaseKind::Off`) when
    /// `state.json` does not exist yet.
    pub fn read_unlocked(&self) -> Result<CycleState, PhaseError> {
        let raw = match fs::read_to_string(&self.state_path) {
            Ok(content) => content,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(CycleState::default()),
            Err(err) => return Err(err.into()),
        };

        serde_json::from_str::<CycleState>(&raw).map_err(|err| {
            PhaseError::integrity_error(format!(
                "corrupt phase state file '{}': {err}",
                self.state_path.display()
            ))
            .with_hint("run `phase repair --reason \"<why>\"` to recover state")
        })
    }

    /// Acquires the exclusive OS lock, loads the current [`CycleState`], runs
    /// `mutate`, computes the hash-chained [`JournalEntry`] (`prev_hash`,
    /// `state_hash`, `hash`), updates `state.journal_head`, appends the entry
    /// to `journal.jsonl`, and atomically writes `state.json` — all under the
    /// same lock (DEC-017).
    ///
    /// If `mutate` returns `Err`, neither `journal.jsonl` nor `state.json` is
    /// modified.
    pub fn mutate_locked_with_journal<F, R>(
        &self,
        mut entry: JournalEntry,
        mutate: F,
    ) -> Result<R, PhaseError>
    where
        F: FnOnce(&mut CycleState) -> Result<R, PhaseError>,
    {
        let _lock = FileLock::acquire(&self.lock_path)?;
        let mut state = self.read_unlocked()?;
        let prev_hash = state.journal_head.clone();
        let result = mutate(&mut state)?;

        let state_hash = crate::integrity::hash_state(&state)?;
        let entry_hash = crate::integrity::hash_entry(prev_hash.as_deref(), &entry)?;
        entry.prev_hash = prev_hash;
        entry.state_hash = Some(state_hash);
        entry.hash = Some(entry_hash.clone());
        state.journal_head = Some(entry_hash);

        fs::create_dir_all(&self.phase_dir)?;
        let mut line = serde_json::to_string(&entry).map_err(|err| {
            PhaseError::integrity_error(format!("failed to serialize journal entry: {err}"))
        })?;
        line.push('\n');

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.journal_path)?;
        file.write_all(line.as_bytes())?;
        file.sync_all()?;

        let mut serialized = serde_json::to_string_pretty(&state).map_err(|err| {
            PhaseError::integrity_error(format!("failed to serialize phase state: {err}"))
        })?;
        serialized.push('\n');
        write_atomic_str(&self.state_path, &serialized)?;
        Ok(result)
    }

    /// Appends a single [`JournalEntry`] as one JSONL line to
    /// `<git-common-dir>/phase/journal.jsonl` under the exclusive OS lock.
    pub fn append_journal(&self, entry: &JournalEntry) -> Result<(), PhaseError> {
        let _lock = FileLock::acquire(&self.lock_path)?;
        fs::create_dir_all(&self.phase_dir)?;

        let mut line = serde_json::to_string(entry).map_err(|err| {
            PhaseError::integrity_error(format!("failed to serialize journal entry: {err}"))
        })?;
        line.push('\n');

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.journal_path)?;
        file.write_all(line.as_bytes())?;
        file.sync_all()?;
        Ok(())
    }

    /// Reads all entries from `<git-common-dir>/phase/journal.jsonl`.
    ///
    /// Returns an empty vector when the journal file does not exist yet.
    pub fn read_journal(&self) -> Result<Vec<JournalEntry>, PhaseError> {
        let raw = match fs::read_to_string(&self.journal_path) {
            Ok(content) => content,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err.into()),
        };

        let mut entries = Vec::new();
        for (idx, line) in raw.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let entry = serde_json::from_str::<JournalEntry>(line).map_err(|err| {
                PhaseError::integrity_error(format!(
                    "corrupt journal entry at {}: line {}: {err}",
                    self.journal_path.display(),
                    idx + 1
                ))
            })?;
            entries.push(entry);
        }
        Ok(entries)
    }
}
