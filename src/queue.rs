//! Machine-wide queue for the heavy commands of all repositories (DEC-083).
//!
//! There are two independent lanes, [`Lane::Compute`] and [`Lane::Live`].
//! Compute has four seats and Live has one. A seat is one OS file lock held for
//! the whole run, so a killed run frees it at once. Every waiter keeps a locked
//! ticket file whose name sorts by arrival.
//!
//! The line is sorted by priority level, 0 first, and by arrival within a
//! level. A running command is never stopped for a more urgent one. An older
//! phase writes no level and knows only the arrival. While such a ticket, or
//! one that cannot be read, is in line, only the arrival counts for everybody:
//! with both orders at once two runs could wait for each other for ever.
//!
//! Only the first in line may start. A more urgent run can arrive while another
//! one starts, so a start also needs the start lock, and under it the run looks
//! again whether it is still the first. So no two runs start at the same
//! moment. Beside running commands a Compute seat is given only when the PC has
//! room for all of them, see [`WaitReason`].
//!
//! An older phase knows only the first two Compute seats. It would not see a
//! run in the third or fourth and start where this version refuses. But it
//! waits for every earlier ticket, so a run in one of these seats keeps its
//! ticket until it ends. Once all its data is written, it marks the ticket as
//! running, and from then on this version ignores the ticket: for the order,
//! for the number of runs ahead and in the list of waiters.
//!
//! Files in the queue folder, per lane:
//! - `<lane>.lock`: held by the running command, with its data in `<lane>.json`
//!   and optional live progress in `<lane>.progress.json`. The other Compute
//!   seats have the same files under the names `compute.2` to `compute.4`.
//! - `<lane>.gate`: held only while a ticket is created. A ticket is therefore
//!   always locked before a later one exists, so a waiter that finds an earlier
//!   ticket unlocked knows that its process is gone. A later one may just be
//!   being created.
//! - `<lane>.start`: held only while a run takes a seat and writes its data.
//! - `<lane>/<arrival>-<pid>.ticket`: one waiter, with its data in `.json`. Its
//!   expected time there becomes better when the waiter estimates itself, see
//!   [`Queue::acquire_with_estimate`].
//!
//! The Live lane also has `live.hold.json`, the screen claim: the project that
//! keeps the lane between its commands, for its whole LIVE_TEST. It counts only
//! while that project's own state says LIVE_TEST in the same cycle, so nobody
//! has to release it. Its owner skips the line: the others wait for the claim,
//! and it would otherwise wait for them.
//!
//! [`LandLine`] uses the same tickets for `phase land` (DEC-070), with the files
//! named `land` in the phase folder of one repository, and [`LandCheckLine`]
//! uses them under `land-check` for shared Rust land checks (T-304). Both go by
//! arrival only and share nothing with the two machine-wide lanes.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::atomic::write_atomic;
use crate::error::PhaseError;
use crate::git::Repo;
use crate::load::{self, DEFAULT_WINDOW, LoadMeter};
use crate::lock::{self, FileLock, is_locked};
use crate::state::{PhaseKind, StateStore};
use crate::timing::format_duration;

/// Overrides the queue folder.
pub const QUEUE_DIR_ENV: &str = "PHASE_QUEUE_DIR";

/// Only for the tests of phase, and only in debug builds: while the file it
/// names exists, the PC counts as free. Without it a test with two runs waits
/// until the CPU use of the whole PC was low for 15 seconds, so until all other
/// tests are done.
#[cfg(debug_assertions)]
const TEST_FREE_PC_ENV: &str = "PHASE_QUEUE_TEST_FREE_PC";
/// Carries the tokens of the surrounding runs to child processes.
pub const QUEUE_TOKEN_ENV: &str = "PHASE_QUEUE_TOKEN";

/// The priority level of a run that asks for none: the last one. Level 0 goes
/// first.
pub const DEFAULT_PRIORITY: u8 = 5;

const POLL_INTERVAL: Duration = Duration::from_millis(200);
const REMINDER_INTERVAL: Duration = Duration::from_secs(5 * 60);
const TICKET_SUFFIX: &str = ".ticket";
const TOKEN_SEPARATOR: char = ',';

const GIB: u64 = 1 << 30;
/// Highest average CPU use, from 0 to 1, at which a further run may start.
const MAX_CPU_USE: f64 = 0.5;
/// Memory that must stay free on top of what all the runs may still take.
const SPARE_MEMORY_BYTES: u64 = 2 * GIB;
/// Counts as the usual peak of a run whose usual peak is not known.
const UNKNOWN_PEAK_BYTES: u64 = 4 * GIB;
/// The seats of a lane that an older phase looks at. A run in a later seat
/// keeps its ticket, see the module documentation.
const SEATS_OF_AN_OLDER_PHASE: usize = 2;

/// One of the two independent queues.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lane {
    Compute,
    Live,
}

impl Lane {
    /// The lane's name in file names and messages.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Compute => "compute",
            Self::Live => "live",
        }
    }

    /// The names of the seats' lock and data files, first seat first.
    fn seat_names(self) -> &'static [&'static str] {
        match self {
            Self::Compute => &["compute", "compute.2", "compute.3", "compute.4"],
            Self::Live => &["live"],
        }
    }
}

/// A heavy command; it decides the lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Target {
    Test,
    Build,
    Baseline,
    TestChanged,
    Probe,
    LiveCheck,
    /// The whole LIVE_TEST phase, which `phase advance` waits for.
    LiveTest,
}

impl Target {
    /// The lane this command waits in.
    pub fn lane(self) -> Lane {
        match self {
            Self::Test | Self::Build | Self::Baseline | Self::TestChanged | Self::Probe => {
                Lane::Compute
            }
            Self::LiveCheck | Self::LiveTest => Lane::Live,
        }
    }

    /// The command's name as the user types it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Test => "test",
            Self::Build => "build",
            Self::Baseline => "baseline",
            Self::TestChanged => "test-changed",
            Self::Probe => "probe",
            Self::LiveCheck => "live-check",
            Self::LiveTest => "live-test",
        }
    }
}

/// Who asks for a lane, and for what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub target: Target,
    /// Root folder of the repository the command runs in.
    pub repo_root: PathBuf,
    /// Duration of the last recorded run of this target, when there is one.
    pub expected_ms: Option<u64>,
    /// Asks for the Compute lane without a neighbour.
    pub alone: bool,
    /// Usual peak memory of this target, when it is known.
    pub expected_peak_bytes: Option<u64>,
}

/// A running or waiting command, as other processes see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub pid: u32,
    pub repo_root: PathBuf,
    /// Folder name of the repository.
    pub project: String,
    pub target: Target,
    /// Start of the run for a holder, arrival for a waiter (RFC 3339).
    pub since: String,
    pub expected_ms: Option<u64>,
    /// True when no other run may be beside it. An older phase does not write
    /// this field and the next one.
    #[serde(default)]
    pub alone: bool,
    #[serde(default)]
    pub expected_peak_bytes: Option<u64>,
    /// The priority level, 0 first. `None` means that an older phase wrote it.
    #[serde(default)]
    pub priority: Option<u8>,
}

impl Entry {
    fn new(request: &Request, priority: u8) -> Self {
        let root = &request.repo_root;
        let project = root.file_name().map_or_else(
            || root.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        Self {
            pid: std::process::id(),
            repo_root: root.clone(),
            project,
            target: request.target,
            since: Utc::now().to_rfc3339(),
            expected_ms: request.expected_ms,
            alone: request.alone,
            expected_peak_bytes: request.expected_peak_bytes,
            priority: Some(priority),
        }
    }

    /// Milliseconds since `since`, or 0 when it cannot be read.
    pub fn elapsed_ms(&self, now: DateTime<Utc>) -> u64 {
        ms_since(&self.since, now)
    }

    /// `since` differs between two attempts to start the same run.
    fn is_same_run(&self, other: &Self) -> bool {
        self.pid == other.pid && self.repo_root == other.repo_root
    }
}

/// A test that has been running far longer than usual.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlowTest {
    pub name: String,
    /// Start of the test (RFC 3339, UTC).
    pub since: String,
    /// Usual duration of this test in seconds, when known.
    #[serde(default)]
    pub usual_seconds: Option<f64>,
}

/// Progress reported by a running command for its queue seat.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    /// Estimated end of the run (RFC 3339, UTC).
    #[serde(default)]
    pub expected_end: Option<String>,
    /// Tests that have been running far longer than usual.
    #[serde(default)]
    pub slow: Vec<SlowTest>,
}

/// The stored form of a [`Progress`]. The token stays out of `Progress` so
/// that no report prints it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ProgressRecord {
    #[serde(flatten)]
    progress: Progress,
    token: String,
}

/// The stored form of an [`Entry`]. The token stays out of `Entry` so that no
/// report prints it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    #[serde(flatten)]
    entry: Entry,
    token: String,
    /// For a running command: every run that was beside it so far. A run that
    /// starts beside this one adds itself here.
    #[serde(default)]
    shared_with: Vec<Entry>,
    /// For a running command: the free memory of the PC when it started, in
    /// bytes. `None` when it was not known; an older phase does not write it.
    #[serde(default)]
    free_memory_at_start: Option<u64>,
    /// For a waiter: why it waits although it is the first in line of the
    /// Compute lane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<WaitReason>,
    /// For a ticket: true once its run has a seat and all data is written. Only
    /// a run in a seat that an older phase does not know keeps such a ticket.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    is_running: bool,
}

/// The stored screen claim.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Claim {
    #[serde(flatten)]
    entry: Entry,
    /// Git common directory whose phase state decides whether the claim counts.
    common_dir: PathBuf,
    cycle_id: String,
}

impl Claim {
    /// True while the project is in LIVE_TEST of the claimed cycle. A missing
    /// state means no; a state that cannot be read right now means yes.
    fn is_valid(&self) -> bool {
        StateStore::open(&self.common_dir)
            .read_unlocked()
            .map_or(true, |state| {
                state.phase == PhaseKind::LiveTest
                    && state.cycle_id.as_deref() == Some(self.cycle_id.as_str())
            })
    }
}

/// Who has the screen.
#[derive(Debug)]
enum Screen {
    Free,
    Claimed(Claim),
    /// The claim file cannot be read right now.
    Unknown,
}

impl Screen {
    fn claim(&self) -> Option<&Claim> {
        match self {
            Self::Claimed(claim) => Some(claim),
            Self::Free | Self::Unknown => None,
        }
    }
}

/// The repository that asks for a lane, compared with the owner of a claim and
/// with a running command. A linked worktree has another root but the same
/// common directory.
struct Asker<'a> {
    repo_root: &'a Path,
    /// Common directory per root folder. Each is asked from git at most once,
    /// and only when the roots do not decide.
    common_dirs: RefCell<HashMap<PathBuf, Option<PathBuf>>>,
}

impl<'a> Asker<'a> {
    fn new(repo_root: &'a Path) -> Self {
        Self {
            repo_root,
            common_dirs: RefCell::default(),
        }
    }

    fn common_dir(&self, root: &Path) -> Option<PathBuf> {
        self.common_dirs
            .borrow_mut()
            .entry(root.to_path_buf())
            .or_insert_with(|| {
                let repo = Repo::discover(root).ok()?;
                Some(repo.common_dir().to_path_buf())
            })
            .clone()
    }

    fn owns(&self, claim: &Claim) -> bool {
        claim.entry.repo_root == self.repo_root
            || self.common_dir(self.repo_root).as_ref() == Some(&claim.common_dir)
    }

    /// Whether `other` runs in the same repository, or `None` when git cannot
    /// tell.
    fn shares_repo_with(&self, other: &Entry) -> Option<bool> {
        if other.repo_root == self.repo_root {
            return Some(true);
        }
        Some(self.common_dir(self.repo_root)? == self.common_dir(&other.repo_root)?)
    }
}

/// How the screen claim affects one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    /// No claim: wait in line.
    InLine,
    /// The own project has the screen: skip the line.
    Owner,
    /// Another project has the screen: wait.
    Blocked,
}

/// The load of the whole PC. `None` means that it is not known.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Load {
    /// Average CPU use of the last [`DEFAULT_WINDOW`], from 0 to 1.
    pub cpu_use: Option<f64>,
    /// Free memory in bytes.
    pub free_memory: Option<u64>,
}

/// Measures the PC for a [`Queue`]. Tests use their own.
pub trait Meter: fmt::Debug + Send + Sync {
    /// Starts measuring for one wait. The wait calls the returned function at
    /// least once per round.
    fn start(&self) -> Box<dyn FnMut() -> Load>;
}

/// The real [`Meter`].
#[derive(Debug)]
struct PcMeter;

impl Meter for PcMeter {
    fn start(&self) -> Box<dyn FnMut() -> Load> {
        let mut cpu = LoadMeter::new();
        Box::new(move || Load {
            cpu_use: cpu.sample(),
            free_memory: load::available_memory(),
        })
    }
}

/// Why the first in line of the Compute lane may not start yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WaitReason {
    /// All seats are taken.
    NoFreeSeat,
    /// One of the running commands or the waiting one must run alone.
    Alone,
    /// One of the running commands is of the same repository.
    SameRepository,
    /// Too little memory is free for all of them together.
    LowMemory,
    /// The CPU use of the last 15 seconds is not known yet, or one of the
    /// running commands started within them, so that they do not show its load.
    Measuring,
    BusyCpu,
    /// A running command, its repository or the free memory cannot be read.
    Unknown,
}

impl WaitReason {
    /// The reason in words, to follow "waits because".
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoFreeSeat => "four runs are already active",
            Self::Alone => "one of the runs must run alone",
            Self::SameRepository => "an active run is of the same repository",
            Self::LowMemory => "too little memory is free",
            Self::Measuring => "the CPU use is still being measured",
            Self::BusyCpu => "the CPU is busy",
            Self::Unknown => "it is not known whether the PC has room",
        }
    }
}

/// The state of a wait, given with every wait event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitStatus {
    pub lane: Lane,
    /// Runs that go first, the running ones included. Always at least 1.
    pub ahead: usize,
    /// The project that has the screen, with [`Target::LiveTest`], or else the
    /// first running command that is known.
    pub holder: Option<Entry>,
    /// Why this run waits although it is the first in line of the Compute lane.
    /// `None` for all other waits.
    pub reason: Option<WaitReason>,
    pub waited_ms: u64,
    /// Estimated milliseconds until this run starts, when known.
    pub starts_in_ms: Option<u64>,
}

impl WaitStatus {
    /// The line a waiting command prints, such as `Waiting for Zephium (test,
    /// running 6 min, usually 12 min); 1 ahead of you.`
    pub fn line(&self, now: DateTime<Utc>) -> String {
        let who = self.holder.as_ref().map_or_else(
            || "another phase run".to_owned(),
            |holder| {
                let usually = holder.expected_ms.map_or_else(String::new, |ms| {
                    format!(", usually {}", rough_duration(ms))
                });
                format!(
                    "{} ({}, running {}{usually})",
                    holder.project,
                    holder.target.as_str(),
                    rough_duration(holder.elapsed_ms(now))
                )
            },
        );
        let starts = self.starts_in_ms.map_or_else(String::new, |ms| {
            format!("; you start in about {}", rough_duration(ms))
        });
        format!("Waiting for {who}; {} ahead of you{starts}.", self.ahead)
    }
}

/// `45 s`, `6 min 10 s` or `1 h 5 min`; a zero second part is left out.
pub fn spoken_duration(ms: u64) -> String {
    let seconds = ms / 1000;
    let (big, big_unit, small, small_unit) = match seconds {
        0..60 => return format!("{seconds} s"),
        60..3600 => (seconds / 60, "min", seconds % 60, "s"),
        _ => (seconds / 3600, "h", seconds % 3600 / 60, "min"),
    };
    if small == 0 {
        format!("{big} {big_unit}")
    } else {
        format!("{big} {big_unit} {small} {small_unit}")
    }
}

/// [`spoken_duration`] in whole minutes from one minute on.
pub fn rough_duration(ms: u64) -> String {
    const MINUTE_MS: u64 = 60_000;
    if ms < MINUTE_MS {
        spoken_duration(ms)
    } else {
        spoken_duration(ms - ms % MINUTE_MS)
    }
}

/// Remaining time of a running command at `now`, when its end is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndEstimate {
    /// Still before (or at) the expected end; milliseconds remaining.
    Remaining(u64),
    /// The expected end has passed.
    Overdue,
}

/// Expected end of a running command: `expected_end` of its progress, else for
/// `build`, `baseline` and `live-check` its start (`since`) plus `expected_ms`;
/// for `test` and `test-changed` without progress it is unknown.
pub fn expected_end(entry: &Entry, progress: Option<&Progress>) -> Option<DateTime<Utc>> {
    if let Some(end) = progress
        .and_then(|p| p.expected_end.as_deref())
        .and_then(parse_rfc3339)
    {
        return Some(end);
    }
    if matches!(
        entry.target,
        Target::Build | Target::Baseline | Target::LiveCheck
    ) {
        let expected_ms = i64::try_from(entry.expected_ms?).ok()?;
        let start = parse_rfc3339(&entry.since)?;
        return start.checked_add_signed(chrono::TimeDelta::milliseconds(expected_ms));
    }
    None
}

/// How long a running command has left at `now`, when its end is known.
pub fn end_estimate(
    entry: &Entry,
    progress: Option<&Progress>,
    now: DateTime<Utc>,
) -> Option<EndEstimate> {
    let end = expected_end(entry, progress)?;
    let diff = end.signed_duration_since(now).num_milliseconds();
    match u64::try_from(diff) {
        Ok(remaining) => Some(EndEstimate::Remaining(remaining)),
        Err(_) => Some(EndEstimate::Overdue),
    }
}

/// True when a `build`, `baseline` or `live-check` has run more than 3 times
/// its usual time and at least 2 minutes.
pub fn is_hanging_command(entry: &Entry, elapsed_ms: u64) -> bool {
    const MIN_HANG_MS: u64 = 2 * 60 * 1000;
    const HANG_FACTOR: u64 = 3;
    matches!(
        entry.target,
        Target::Build | Target::Baseline | Target::LiveCheck
    ) && elapsed_ms >= MIN_HANG_MS
        && entry
            .expected_ms
            .is_some_and(|usual| elapsed_ms > usual.saturating_mul(HANG_FACTOR))
}

/// Milliseconds from `since` (RFC 3339) to `now`, or 0 when it cannot be read.
pub fn elapsed_ms_since(since: &str, now: DateTime<Utc>) -> u64 {
    ms_since(since, now)
}

/// Estimates `(starts_in_ms, ends_in_ms)` for each waiter in `lane` at `now`.
///
/// The first waiter starts when the last running command ends, and each further
/// waiter starts when the one before it ends (using its `expected_ms`). After
/// the first unknown time everything behind it is unknown. All of them are
/// unknown in these cases:
/// - a screen claim, because LIVE_TEST has no time limit;
/// - a running command without a known end, or past its expected end;
/// - no running command: the first waiter then waits for memory or CPU.
pub fn forecast(lane: &LaneSnapshot, now: DateTime<Utc>) -> Vec<(Option<u64>, Option<u64>)> {
    if lane.waiting.is_empty() {
        return Vec::new();
    }
    let unknown = vec![(None, None); lane.waiting.len()];
    if lane.claim.is_some() || lane.holders.is_empty() {
        return unknown;
    }
    let mut cursor: u64 = 0;
    for (index, holder) in lane.holders.iter().enumerate() {
        let progress = lane.progress.get(index).and_then(Option::as_ref);
        let Some(EndEstimate::Remaining(remaining)) = end_estimate(holder, progress, now) else {
            return unknown;
        };
        cursor = cursor.max(remaining);
    }
    let mut cursor = Some(cursor);
    let mut result = Vec::with_capacity(lane.waiting.len());
    for waiter in &lane.waiting {
        let starts = cursor;
        let ends = starts.and_then(|start| waiter.expected_ms.map(|dur| start.saturating_add(dur)));
        result.push((starts, ends));
        cursor = ends;
    }
    result
}

/// What [`Queue::acquire`] reports while it works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueEvent {
    /// The run cannot start yet; the wait starts.
    Started(WaitStatus),
    /// Fewer runs are ahead than before.
    Moved(WaitStatus),
    /// Nothing was reported for five minutes.
    StillWaiting(WaitStatus),
    /// The queue cannot be used; the command runs without it.
    Unavailable(String),
}

/// Holders and waiters of one lane.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct LaneSnapshot {
    /// True while a run holds a seat, even if its data cannot be read, and
    /// while a project has the screen.
    pub busy: bool,
    /// The first of `holders`.
    pub holder: Option<Entry>,
    /// The running commands in the order of their seats. Only the Compute lane
    /// can have more than one.
    pub holders: Vec<Entry>,
    /// Progress reported for each entry of `holders`, in the same order.
    pub progress: Vec<Option<Progress>>,
    /// The project that has the screen, since the start of its claim. Only the
    /// Live lane has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claim: Option<Entry>,
    /// The waiters, next one first.
    pub waiting: Vec<Entry>,
    /// Why the first waiter has not started, as it wrote it itself.
    pub reason: Option<WaitReason>,
}

/// Both lanes at one moment.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Snapshot {
    pub compute: LaneSnapshot,
    pub live: LaneSnapshot,
}

/// Permission to run. Dropping it frees the seat.
#[derive(Debug)]
pub struct QueueGuard {
    /// Time spent waiting; 0 when the lane was free.
    pub waited_ms: u64,
    held: Option<HeldLane>,
    /// Valid tokens of the surrounding runs.
    inherited: Vec<String>,
}

impl QueueGuard {
    fn without_lane(waited_ms: u64, inherited: Vec<String>) -> Self {
        Self {
            waited_ms,
            held: None,
            inherited,
        }
    }

    /// True when this guard itself holds a lane; false inside a surrounding
    /// run and when the queue is unavailable.
    pub fn holds_lane(&self) -> bool {
        self.held.is_some()
    }

    /// Every run that has been beside this one so far, in the order in which
    /// they met, also those that started later or have ended. Read it at the
    /// end of the run, before the guard is dropped. Without an own seat it is
    /// empty.
    pub fn shared_with(&self) -> Vec<Entry> {
        self.held.as_ref().map_or_else(Vec::new, |held| {
            read_record::<Record>(&held.record_path)
                .map_or_else(|| held.neighbours.clone(), |record| record.shared_with)
        })
    }

    /// This run's own random token.
    pub fn token(&self) -> Option<&str> {
        self.held.as_ref().map(|held| held.token.as_str())
    }

    /// The [`QUEUE_TOKEN_ENV`] value for child processes: the tokens of the
    /// surrounding runs and this run's own. With `None`, unset the variable.
    pub fn child_token(&self) -> Option<String> {
        let tokens: Vec<&str> = self
            .inherited
            .iter()
            .map(String::as_str)
            .chain(self.token())
            .collect();
        (!tokens.is_empty()).then(|| tokens.join(&TOKEN_SEPARATOR.to_string()))
    }

    /// Keeps the Live lane for this project after the guard is gone, for as
    /// long as the state in `common_dir` (absolute) says LIVE_TEST with
    /// `cycle_id`. A valid claim of the same cycle stays as it is.
    ///
    /// Returns false, and writes nothing, when this guard does not hold the
    /// Live lane.
    pub fn claim_screen(&self, common_dir: &Path, cycle_id: &str) -> Result<bool, PhaseError> {
        let Some(held) = self.live_lane() else {
            return Ok(false);
        };
        if let Screen::Claimed(claim) = read_screen(&held.dir)
            && claim.common_dir == common_dir
            && claim.cycle_id == cycle_id
        {
            return Ok(true);
        }
        let claim = Claim {
            entry: Entry {
                target: Target::LiveTest,
                since: Utc::now().to_rfc3339(),
                expected_ms: None,
                expected_peak_bytes: None,
                ..held.entry.clone()
            },
            common_dir: common_dir.to_path_buf(),
            cycle_id: cycle_id.to_owned(),
        };
        let bytes = serde_json::to_vec(&claim).map_err(io::Error::other)?;
        write_atomic(claim_path(&held.dir), &bytes)?;
        Ok(true)
    }

    /// Takes back [`Self::claim_screen`], also before the claim counts, for
    /// when the change to LIVE_TEST was refused. Without the Live lane it does
    /// nothing.
    pub fn unclaim_screen(&self) -> Result<(), PhaseError> {
        match self.live_lane() {
            Some(held) => remove_claim(&held.dir),
            None => Ok(()),
        }
    }

    /// Reports the progress of this run for its own seat. Writes
    /// `<seat>.progress.json` atomically and returns quietly when this guard
    /// holds no seat or the write fails.
    pub fn report_progress(&self, progress: &Progress) {
        let Some(held) = &self.held else {
            return;
        };
        let stored = ProgressRecord {
            progress: progress.clone(),
            token: held.token.clone(),
        };
        let _ = write_record(&held.progress_path, &stored);
    }

    fn live_lane(&self) -> Option<&HeldLane> {
        self.held
            .as_ref()
            .filter(|held| held.entry.target.lane() == Lane::Live)
    }
}

#[derive(Debug)]
struct HeldLane {
    /// The queue folder.
    dir: PathBuf,
    entry: Entry,
    /// The runs that were active when this one started.
    neighbours: Vec<Entry>,
    record_path: PathBuf,
    progress_path: PathBuf,
    token: String,
    /// Released after [`Drop::drop`] removed the record.
    _lock: FileLock,
    /// The marked ticket of a run in a seat that an older phase does not know.
    /// Dropped last: an older phase may go on only when the seat is free.
    _ticket: Option<Ticket>,
}

impl Drop for HeldLane {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.progress_path);
        let _ = fs::remove_file(&self.record_path);
    }
}

/// This process's place in a lane.
#[derive(Debug)]
struct Ticket {
    name: String,
    path: PathBuf,
    /// Released after [`Drop::drop`] removed the files.
    _lock: FileLock,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let _ = fs::remove_file(sibling(&self.path, ".json"));
        let _ = fs::remove_file(&self.path);
    }
}

/// Estimates how many milliseconds a waiting run will take, see
/// [`Queue::acquire_with_estimate`].
pub type RunEstimate = Box<dyn FnOnce() -> Option<u64> + Send>;

/// Access to the queue folder.
#[derive(Debug, Clone)]
pub struct Queue {
    dir: Option<PathBuf>,
    tokens: Vec<String>,
    reminder: Duration,
    meter: Arc<dyn Meter>,
    priority: u8,
}

impl Queue {
    /// The queue of this PC, seen from the current process.
    pub fn from_env() -> Self {
        let non_empty = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        let dir = non_empty(QUEUE_DIR_ENV).map(PathBuf::from).or_else(|| {
            non_empty("LOCALAPPDATA").map(|base| PathBuf::from(base).join("phase").join("queue"))
        });
        let queue = Self {
            dir,
            tokens: Vec::new(),
            reminder: REMINDER_INTERVAL,
            meter: Arc::new(PcMeter),
            priority: DEFAULT_PRIORITY,
        };
        queue.with_token(&std::env::var(QUEUE_TOKEN_ENV).unwrap_or_default())
    }

    /// A queue in `dir`, outside any surrounding run.
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: Some(dir.into()),
            tokens: Vec::new(),
            reminder: REMINDER_INTERVAL,
            meter: Arc::new(PcMeter),
            priority: DEFAULT_PRIORITY,
        }
    }

    /// Sets the inherited tokens, in the form of [`QUEUE_TOKEN_ENV`].
    pub fn with_token(mut self, value: &str) -> Self {
        self.tokens = value
            .split(TOKEN_SEPARATOR)
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .map(str::to_owned)
            .collect();
        self
    }

    /// Changes how long a wait stays silent before [`QueueEvent::StillWaiting`].
    pub fn with_reminder(mut self, reminder: Duration) -> Self {
        self.reminder = reminder;
        self
    }

    /// Replaces the measurement of the PC.
    pub fn with_meter(mut self, meter: Arc<dyn Meter>) -> Self {
        self.meter = meter;
        self
    }

    /// Sets the priority level of the runs that ask through this queue, from 0
    /// (first) to [`DEFAULT_PRIORITY`] (last).
    pub fn with_priority(mut self, level: u8) -> Self {
        self.priority = level;
        self
    }

    /// Takes the lane of `request.target`, waiting for its turn.
    ///
    /// With `wait == false` a run that has to wait gets
    /// [`PhaseError::LockBusy`], the only error this returns. That is always so
    /// next to a running command, because the CPU use is not known at once.
    /// When the queue folder cannot be used, it reports
    /// [`QueueEvent::Unavailable`] and returns a guard without a lane.
    pub fn acquire(
        &self,
        request: &Request,
        wait: bool,
        on_event: impl FnMut(QueueEvent),
    ) -> Result<QueueGuard, PhaseError> {
        self.acquire_with_estimate(request, wait, on_event, None)
    }

    /// Like [`Queue::acquire`], for a run that can estimate its own time better
    /// than `request.expected_ms` does.
    ///
    /// A run that has to wait calls `estimate` once on a thread of its own, after
    /// it reported [`QueueEvent::Started`], and writes the answer into its
    /// ticket. `None` leaves the ticket as it is. When the turn comes first,
    /// nobody waits for the thread, and its answer is dropped.
    pub fn acquire_with_estimate(
        &self,
        request: &Request,
        wait: bool,
        mut on_event: impl FnMut(QueueEvent),
        estimate: Option<RunEstimate>,
    ) -> Result<QueueGuard, PhaseError> {
        let start = Instant::now();
        let result = match &self.dir {
            Some(dir) => {
                let files = LaneFiles {
                    dir,
                    lane: request.target.lane(),
                };
                self.acquire_in(&files, request, wait, start, &mut on_event, estimate)
            }
            None => Err(PhaseError::config_error(format!(
                "neither {QUEUE_DIR_ENV} nor LOCALAPPDATA is set"
            ))),
        };
        match result {
            Err(err) if !matches!(err, PhaseError::LockBusy { .. }) => {
                on_event(QueueEvent::Unavailable(format!(
                    "the machine-wide queue cannot be used, running without it: {err}"
                )));
                Ok(QueueGuard::without_lane(0, Vec::new()))
            }
            other => other,
        }
    }

    fn acquire_in(
        &self,
        files: &LaneFiles<'_>,
        request: &Request,
        wait: bool,
        start: Instant,
        on_event: &mut dyn FnMut(QueueEvent),
        mut estimate: Option<RunEstimate>,
    ) -> Result<QueueGuard, PhaseError> {
        let record = Record {
            entry: Entry::new(request, self.priority),
            token: new_token(),
            shared_with: Vec::new(),
            free_memory_at_start: None,
            reason: None,
            is_running: false,
        };
        let asker = Asker::new(&request.repo_root);
        let mut measure = self.meter.start();
        let mut ticket: Option<Ticket> = None;
        let mut reported: Option<(usize, Instant)> = None;
        // The reason and the expected time that the ticket's data holds now.
        let mut written: (Option<WaitReason>, Option<u64>) = (None, request.expected_ms);
        let mut expected_ms = request.expected_ms;
        let mut estimated: Option<mpsc::Receiver<u64>> = None;

        loop {
            let waited_ms = if reported.is_some() {
                elapsed_ms(start)
            } else {
                0
            };
            // Checked on every round: a run that waits for its own parent
            // would never end.
            let (inherited, is_nested) = self.surrounding(files);
            if is_nested {
                return Ok(QueueGuard::without_lane(waited_ms, inherited));
            }

            let own_name = match &ticket {
                Some(ticket) => ticket.name.clone(),
                None => match files.line().create_ticket(&record) {
                    Ok(created) => ticket.insert(created).name.clone(),
                    // Only the short-lived gate was busy.
                    Err(PhaseError::LockBusy { .. }) if wait => continue,
                    Err(err) => return Err(err),
                },
            };
            // Measured on every round, so that the average is known by the
            // time this run is the first in line.
            let load = measure();
            let mut ahead_in_line = files.waiters_before(&own_name, self.priority)?;
            let mut screen = files.screen();
            let is_next =
                |ahead: &[Option<Record>], screen: &Screen| match files.access(screen, &asker) {
                    Access::InLine => ahead.is_empty(),
                    Access::Owner => true,
                    Access::Blocked => false,
                };
            let mut reason = None;
            if is_next(&ahead_in_line, &screen) {
                let still_next = || {
                    files
                        .waiters_before(&own_name, self.priority)
                        .is_ok_and(|ahead| is_next(&ahead, &files.screen()))
                };
                // Only a run that seems to have room takes the start lock.
                let started = match files.find_seat(None, &record.entry, &asker, load) {
                    Err(why) => Err(why.into()),
                    Ok(_) => match files.lock_start(wait) {
                        Ok(_start_lock) if still_next() => files.try_start(
                            &record,
                            &mut ticket,
                            &asker,
                            load,
                            &mut *measure,
                            still_next,
                        ),
                        Ok(_) => Err(NotStarted::Wait(None)),
                        // Another run is just starting. The last reason stays
                        // until the next round finds a new one.
                        Err(PhaseError::LockBusy { .. }) => Err(NotStarted::Wait(written.0)),
                        Err(err) => Err(err.into()),
                    },
                };
                match started {
                    Ok(held) => {
                        return Ok(QueueGuard {
                            waited_ms,
                            held: Some(held),
                            inherited,
                        });
                    }
                    Err(NotStarted::Failed(err)) => return Err(err),
                    Err(NotStarted::Wait(why)) => {
                        reason = why.filter(|_| files.lane == Lane::Compute);
                        ahead_in_line = files.waiters_before(&own_name, self.priority)?;
                        screen = files.screen();
                    }
                }
            }

            let access = files.access(&screen, &asker);
            if access == Access::Owner {
                // The owner of the screen waits for nobody in line.
                ahead_in_line.clear();
            }
            let blocked_by = (access == Access::Blocked).then_some(&screen);
            let status = files.wait_status(
                &record.entry,
                &ahead_in_line,
                blocked_by,
                reason,
                elapsed_ms(start),
            );
            if !wait {
                return Err(busy_error(&status, ahead_in_line.first()));
            }
            if let Some(own_ms) = estimated.as_ref().and_then(|answer| answer.try_recv().ok()) {
                expected_ms = Some(own_ms);
            }
            if (reason, expected_ms) != written
                && let Some(ticket) = &ticket
            {
                let mut waiter = Record {
                    reason,
                    ..record.clone()
                };
                waiter.entry.expected_ms = expected_ms;
                // Only reports read it. A failed write is tried again.
                if write_record(&sibling(&ticket.path, ".json"), &waiter).is_ok() {
                    written = (reason, expected_ms);
                }
            }
            let ahead = status.ahead;
            let event = match reported {
                None => Some(QueueEvent::Started(status)),
                // A run that is just taking the lane may count twice for a
                // moment, so a higher number is never news.
                Some((last, _)) if ahead < last => Some(QueueEvent::Moved(status)),
                Some((_, at)) if at.elapsed() >= self.reminder => {
                    Some(QueueEvent::StillWaiting(status))
                }
                Some(_) => None,
            };
            if let Some(event) = event {
                on_event(event);
                let lowest = reported.map_or(ahead, |(last, _)| last.min(ahead));
                reported = Some((lowest, Instant::now()));
            }
            if let Some(estimate) = estimate.take() {
                estimated = start_estimate(estimate);
            }
            thread::sleep(POLL_INTERVAL);
        }
    }

    /// The inherited tokens that belong to a current holder, and whether they
    /// let this process run without waiting for the lane of `files`.
    ///
    /// A compute run, in any seat, covers both lanes and a live run only its
    /// own. This cannot deadlock, because a compute run never waits for the
    /// live lane, nor for another compute run.
    fn surrounding(&self, files: &LaneFiles<'_>) -> (Vec<String>, bool) {
        if self.tokens.is_empty() {
            return (Vec::new(), false);
        }
        let holder_tokens = |lane| -> Vec<String> {
            LaneFiles {
                dir: files.dir,
                lane,
            }
            .seats()
            .into_iter()
            .filter_map(|seat| Some(seat.record?.token))
            .collect()
        };
        let compute = holder_tokens(Lane::Compute);
        let live = holder_tokens(Lane::Live);
        let is_inside =
            |holders: &[String]| holders.iter().any(|token| self.tokens.contains(token));
        let nested = is_inside(&compute) || (files.lane == Lane::Live && is_inside(&live));
        let valid = self
            .tokens
            .iter()
            .filter(|token| compute.contains(token) || live.contains(token))
            .cloned()
            .collect();
        (valid, nested)
    }

    /// Frees the screen, whatever project has it, and returns the claim it
    /// removed. That project stays in LIVE_TEST. A claim that does not count is
    /// left alone: it may belong to an advance that is just taking the screen.
    pub fn remove_screen_claim(&self) -> Result<Option<Entry>, PhaseError> {
        let Some(dir) = &self.dir else {
            return Ok(None);
        };
        match read_screen(dir) {
            Screen::Free => Ok(None),
            Screen::Claimed(claim) => {
                remove_claim(dir)?;
                Ok(Some(claim.entry))
            }
            Screen::Unknown => Err(PhaseError::lock_busy(format!(
                "the screen claim {} cannot be read right now",
                claim_path(dir).display()
            ))
            .with_hint("run the command again")),
        }
    }

    /// Reports the progress of the surrounding Compute run whose token is in
    /// [`QUEUE_TOKEN_ENV`]. Writes `<seat>.progress.json` atomically and
    /// returns quietly when there is no matching seat or the write fails.
    pub fn report_progress(&self, progress: &Progress) {
        let Some(dir) = &self.dir else {
            return;
        };
        if self.tokens.is_empty() {
            return;
        }
        let files = LaneFiles {
            dir,
            lane: Lane::Compute,
        };
        for (seat_files, seat) in files.seat_files().into_iter().zip(files.seats()) {
            if let Some(record) = seat.record
                && self.tokens.contains(&record.token)
            {
                let stored = ProgressRecord {
                    progress: progress.clone(),
                    token: record.token,
                };
                let _ = write_record(&seat_files.progress_path(), &stored);
                return;
            }
        }
    }

    /// Reads both lanes. It creates, removes and locks nothing.
    pub fn snapshot(&self) -> Snapshot {
        let Some(dir) = &self.dir else {
            return Snapshot::default();
        };
        let read = |lane| LaneFiles { dir, lane }.snapshot();
        Snapshot {
            compute: read(Lane::Compute),
            live: read(Lane::Live),
        }
    }
}

/// Runs `estimate` on a thread of its own and gives the channel for its answer.
/// `None` when the thread cannot start.
fn start_estimate(estimate: RunEstimate) -> Option<mpsc::Receiver<u64>> {
    let (sender, answer) = mpsc::channel();
    thread::Builder::new()
        .name("queue-estimate".to_owned())
        .spawn(move || {
            if let Some(ms) = estimate() {
                // Nobody listens any more when the turn came first.
                let _ = sender.send(ms);
            }
        })
        .ok()?;
    Some(answer)
}

/// [`Queue::acquire`] on the queue of this PC.
pub fn acquire(
    request: &Request,
    wait: bool,
    on_event: impl FnMut(QueueEvent),
) -> Result<QueueGuard, PhaseError> {
    Queue::from_env().acquire(request, wait, on_event)
}

/// [`Queue::snapshot`] of the queue of this PC.
pub fn snapshot() -> Snapshot {
    Queue::from_env().snapshot()
}

/// [`Queue::report_progress`] on the queue of this PC.
pub fn report_progress(progress: &Progress) {
    Queue::from_env().report_progress(progress);
}

/// [`Queue::remove_screen_claim`] on the queue of this PC.
pub fn remove_screen_claim() -> Result<Option<Entry>, PhaseError> {
    Queue::from_env().remove_screen_claim()
}

/// The files of one line of waiters: a lane, or the lands of a repository. The
/// further seats of a lane have only the lock and the data of their holder.
struct Line<'a> {
    dir: &'a Path,
    name: &'a str,
}

impl Line<'_> {
    fn file(&self, extension: &str) -> PathBuf {
        self.dir.join(format!("{}.{extension}", self.name))
    }

    fn lock_path(&self) -> PathBuf {
        self.file("lock")
    }

    fn record_path(&self) -> PathBuf {
        self.file("json")
    }

    fn progress_path(&self) -> PathBuf {
        self.file("progress.json")
    }

    fn ticket_dir(&self) -> PathBuf {
        self.dir.join(self.name)
    }

    /// Gives the lock file the byte that `is_locked` needs to read. Returns
    /// false when it cannot, because an older phase holds the empty file.
    fn prepare_lock_file(&self) -> io::Result<bool> {
        let path = self.lock_path();
        if fs::metadata(&path).is_ok_and(|meta| meta.len() > 0) {
            return Ok(true);
        }
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;
        match file.write_all(b"1") {
            Ok(()) => Ok(true),
            Err(err) if is_lock_violation(&err) => Ok(false),
            Err(err) => Err(err),
        }
    }

    /// Joins the end of the line.
    fn create_ticket<T: Serialize>(&self, record: &T) -> Result<Ticket, PhaseError> {
        let _gate = FileLock::acquire(self.file("gate"))?;
        let dir = self.ticket_dir();
        fs::create_dir_all(&dir)?;
        self.prepare_lock_file()?;

        // Later than every ticket in line, even if the clock was set back.
        let last = self
            .ticket_names()?
            .last()
            .and_then(|name| name.split('-').next()?.parse::<u64>().ok())
            .unwrap_or(0);
        let now = u64::try_from(Utc::now().timestamp_micros()).unwrap_or(0);
        let arrival = now.max(last.saturating_add(1));
        let name = format!("{arrival:020}-{:010}{TICKET_SUFFIX}", std::process::id());
        let path = dir.join(&name);
        fs::write(&path, b"1")?;
        let ticket = match FileLock::try_acquire(&path) {
            Ok(lock) => Ticket {
                name,
                path,
                _lock: lock,
            },
            Err(err) => {
                let _ = fs::remove_file(&path);
                return Err(err);
            }
        };
        write_record(&sibling(&ticket.path, ".json"), record)?;
        Ok(ticket)
    }

    /// Ticket names in order of arrival.
    fn ticket_names(&self) -> io::Result<Vec<String>> {
        let entries = match fs::read_dir(self.ticket_dir()) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err),
        };
        let mut names = Vec::new();
        for entry in entries {
            if let Ok(name) = entry?.file_name().into_string()
                && name.ends_with(TICKET_SUFFIX)
            {
                names.push(name);
            }
        }
        names.sort_unstable();
        Ok(names)
    }

    /// The live tickets before `own_name`. Tickets of dead processes among
    /// them are removed.
    fn earlier_tickets<T: DeserializeOwned>(&self, own_name: &str) -> io::Result<Vec<Option<T>>> {
        let live = self.remove_dead_tickets_before(own_name)?;
        let data = live.iter().map(|path| read_record(&sibling(path, ".json")));
        Ok(data.collect())
    }

    /// Removes the tickets of dead processes before `own_name` and returns the
    /// paths of the live ones.
    fn remove_dead_tickets_before(&self, own_name: &str) -> io::Result<Vec<PathBuf>> {
        let dir = self.ticket_dir();
        let mut live = Vec::new();
        for name in self.ticket_names()? {
            if name.as_str() >= own_name {
                break;
            }
            let path = dir.join(&name);
            if seems_locked(&path) {
                live.push(path);
            } else {
                for suffix in [".json", ".holder", ""] {
                    let _ = fs::remove_file(sibling(&path, suffix));
                }
            }
        }
        Ok(live)
    }

    /// The names and the data of all live tickets in order of arrival. It
    /// changes nothing.
    fn live_tickets<T: DeserializeOwned>(&self) -> io::Result<Vec<(String, Option<T>)>> {
        let dir = self.ticket_dir();
        let mut live = Vec::new();
        for name in self.ticket_names()? {
            if let Some(data) = read_live_ticket(&dir.join(&name)) {
                live.push((name, data));
            }
        }
        Ok(live)
    }

    /// The data of all live tickets in order of arrival. It changes nothing.
    fn waiting<T: DeserializeOwned>(&self) -> Vec<T> {
        let tickets = self.live_tickets().unwrap_or_default();
        tickets.into_iter().filter_map(|(_, data)| data).collect()
    }
}

/// One seat of a lane at one moment.
struct Seat {
    is_taken: bool,
    /// The run that holds the seat, when that can be read.
    record: Option<Record>,
}

/// Why [`LaneFiles::try_start`] took no seat.
enum NotStarted {
    /// The run has to wait. Without a reason, it is no longer the next one.
    Wait(Option<WaitReason>),
    Failed(PhaseError),
}

impl From<WaitReason> for NotStarted {
    fn from(reason: WaitReason) -> Self {
        Self::Wait(Some(reason))
    }
}

impl From<PhaseError> for NotStarted {
    fn from(err: PhaseError) -> Self {
        Self::Failed(err)
    }
}

/// The files of one lane.
struct LaneFiles<'a> {
    dir: &'a Path,
    lane: Lane,
}

impl<'a> LaneFiles<'a> {
    fn line(&self) -> Line<'a> {
        Line {
            dir: self.dir,
            name: self.lane.as_str(),
        }
    }

    /// The files of all seats, first seat first.
    fn seat_files(&self) -> Vec<Line<'a>> {
        let dir = self.dir;
        let names = self.lane.seat_names();
        names.iter().map(|name| Line { dir, name }).collect()
    }

    /// The state of all seats, first seat first.
    fn seats(&self) -> Vec<Seat> {
        self.seat_files()
            .iter()
            .map(|files| {
                let is_taken = seems_locked(&files.lock_path());
                let record = is_taken.then(|| read_record(&files.record_path()));
                Seat {
                    is_taken,
                    record: record.flatten(),
                }
            })
            .collect()
    }

    /// Takes the lock that only one starting run of the lane has. A waiter looks
    /// again in its next round when it is busy. A run that does not `wait` has
    /// no next round, so it gives the other start a moment to end.
    fn lock_start(&self, wait: bool) -> Result<FileLock, PhaseError> {
        let path = self.line().file("start");
        if wait {
            FileLock::try_acquire(path)
        } else {
            FileLock::acquire(path)
        }
    }

    /// The waiters that go before the ticket `own_name` with the level
    /// `own_priority`, next one first. Runs that have a seat are no waiters; the
    /// seats are looked at separately. Dead tickets that came earlier are
    /// removed.
    fn waiters_before(&self, own_name: &str, own_priority: u8) -> io::Result<Vec<Option<Record>>> {
        // A later ticket that is not locked may just be being created, so only
        // the earlier ones are cleaned up.
        self.line().remove_dead_tickets_before(own_name)?;
        let mut others = self.line().live_tickets::<Record>()?;
        others.retain(|(name, _)| name != own_name);
        let seats = self.seats();
        let by_priority = sort_waiters(&mut others, &seats);
        others.retain(|(name, record)| {
            let level = record.as_ref().and_then(|record| record.entry.priority);
            match level {
                Some(level) if by_priority => (level, name.as_str()) < (own_priority, own_name),
                _ => name.as_str() < own_name,
            }
        });
        Ok(others.into_iter().map(|(_, record)| record).collect())
    }

    /// Takes a seat for the first in line, which `waiter` describes, and writes
    /// its data. The caller has the start lock. A run in a seat that an older
    /// phase does not know also takes over `ticket`.
    ///
    /// `still_next` tells whether the run is still the next one, which ends when
    /// another project claims the screen or a more urgent run arrives.
    fn try_start(
        &self,
        waiter: &Record,
        ticket: &mut Option<Ticket>,
        asker: &Asker<'_>,
        load: Load,
        measure: &mut dyn FnMut() -> Load,
        still_next: impl Fn() -> bool,
    ) -> Result<HeldLane, NotStarted> {
        let files = self.seat_files();
        for seat in &files {
            seat.prepare_lock_file().map_err(PhaseError::from)?;
        }
        let (own, _) = self.find_seat(None, &waiter.entry, asker, load)?;
        let lock = match FileLock::try_acquire(files[own].lock_path()) {
            Err(PhaseError::LockBusy { .. }) => return Err(WaitReason::NoFreeSeat.into()),
            other => other?,
        };
        // After the first look the last holder may have claimed the screen,
        // which it does only under this lock, and the PC may have lost its
        // room. Returning gives the seat back.
        if !still_next() {
            return Err(NotStarted::Wait(None));
        }
        let load = measure();
        let (_, running) = self.find_seat(Some(own), &waiter.entry, asker, load)?;

        // A copy, so that the waiter keeps its arrival when the start fails.
        let mut record = waiter.clone();
        record.entry.since = Utc::now().to_rfc3339();
        record.free_memory_at_start = load.free_memory;
        record.shared_with = running
            .iter()
            .map(|(_, other)| other.entry.clone())
            .collect();
        let mut held = HeldLane {
            dir: self.dir.to_path_buf(),
            entry: record.entry.clone(),
            neighbours: record.shared_with.clone(),
            record_path: files[own].record_path(),
            progress_path: files[own].progress_path(),
            token: record.token.clone(),
            _lock: lock,
            _ticket: None,
        };
        // Without the record, nested runs would wait forever, so a failure here
        // gives the lane back.
        write_record(&held.record_path, &record)?;
        for (seat, other) in &running {
            if !tell_neighbour(&files[*seat], &other.token, &record.entry) {
                return Err(WaitReason::Unknown.into());
            }
        }
        if own >= SEATS_OF_AN_OLDER_PHASE
            && let Some(kept) = ticket.as_ref()
        {
            // Last, because the next one in line may start from here on.
            // Without the mark it would wait until this run ends, so a failed
            // write gives the seat back and is tried again.
            let marked = Record {
                is_running: true,
                ..waiter.clone()
            };
            if write_record(&sibling(&kept.path, ".json"), &marked).is_err() {
                return Err(WaitReason::Unknown.into());
            }
            held._ticket = ticket.take();
        }
        Ok(held)
    }

    /// The seat that `entry` may take now, and the runs in the other seats with
    /// the numbers of their seats. `own` is the seat it has locked already.
    fn find_seat(
        &self,
        own: Option<usize>,
        entry: &Entry,
        asker: &Asker<'_>,
        load: Load,
    ) -> Result<(usize, Vec<(usize, Record)>), WaitReason> {
        let seats = self.seats();
        let own = own
            .or_else(|| seats.iter().position(|seat| !seat.is_taken))
            .ok_or(WaitReason::NoFreeSeat)?;
        let mut running = Vec::new();
        let mut all_readable = true;
        for (index, seat) in seats.into_iter().enumerate() {
            if index == own || !seat.is_taken {
                continue;
            }
            match seat.record {
                Some(record) => running.push((index, record)),
                None => all_readable = false,
            }
        }
        if !(running.is_empty() && all_readable) {
            let records: Vec<&Record> = running.iter().map(|(_, record)| record).collect();
            check_room(entry, &records, all_readable, asker, load)?;
        }
        Ok((own, running))
    }

    /// The screen, which only the Live lane has.
    fn screen(&self) -> Screen {
        match self.lane {
            Lane::Compute => Screen::Free,
            Lane::Live => read_screen(self.dir),
        }
    }

    fn access(&self, screen: &Screen, asker: &Asker<'_>) -> Access {
        match screen {
            Screen::Free => Access::InLine,
            Screen::Claimed(claim) if asker.owns(claim) => Access::Owner,
            Screen::Claimed(_) | Screen::Unknown => Access::Blocked,
        }
    }

    /// `blocked_by` is the screen when another project has it. That project
    /// and its running live check count as one.
    fn wait_status(
        &self,
        own: &Entry,
        earlier: &[Option<Record>],
        blocked_by: Option<&Screen>,
        reason: Option<WaitReason>,
        waited_ms: u64,
    ) -> WaitStatus {
        let seat_files = self.seat_files();
        let seats = self.seats();
        let running = seats.iter().filter(|seat| seat.is_taken).count();
        let waiting = earlier
            .iter()
            .filter(|ticket| !has_seat(ticket.as_ref(), &seats))
            .count();
        let unreadable_seat = seats
            .iter()
            .any(|seat| seat.is_taken && seat.record.is_none());
        let starts_in_ms = if blocked_by.is_some() || unreadable_seat {
            None
        } else {
            let mut line_before = Vec::with_capacity(waiting + 1);
            let mut all_known = true;
            for ticket in earlier {
                if has_seat(ticket.as_ref(), &seats) {
                    continue;
                }
                match ticket {
                    Some(record) => line_before.push(record.entry.clone()),
                    None => {
                        all_known = false;
                        break;
                    }
                }
            }
            if all_known {
                line_before.push(own.clone());
                let (running_holders, progress) = holders_with_progress(&seat_files, &seats);
                let snap = LaneSnapshot {
                    busy: running > 0,
                    holder: running_holders.first().cloned(),
                    holders: running_holders,
                    progress,
                    claim: None,
                    waiting: line_before,
                    reason,
                };
                forecast(&snap, Utc::now())
                    .last()
                    .and_then(|&(starts, _)| starts)
            } else {
                None
            }
        };
        WaitStatus {
            lane: self.lane,
            ahead: (waiting + running.max(usize::from(blocked_by.is_some()))).max(1),
            holder: blocked_by
                .and_then(Screen::claim)
                .map(|claim| claim.entry.clone())
                .or_else(|| holders(seats).next()),
            reason,
            waited_ms,
            starts_in_ms,
        }
    }

    fn snapshot(&self) -> LaneSnapshot {
        let seat_files = self.seat_files();
        let seats = self.seats();
        let mut waiters = self.line().live_tickets::<Record>().unwrap_or_default();
        sort_waiters(&mut waiters, &seats);
        let waiters: Vec<Record> = waiters.into_iter().filter_map(|(_, data)| data).collect();
        let reason = waiters.first().and_then(|record| record.reason);
        let waiting = waiters.into_iter().map(|record| record.entry).collect();
        let screen = self.screen();
        let is_taken = seats.iter().any(|seat| seat.is_taken);
        let (holders, progress) = holders_with_progress(&seat_files, &seats);
        LaneSnapshot {
            busy: is_taken || !matches!(screen, Screen::Free),
            holder: holders.first().cloned(),
            holders,
            progress,
            claim: screen.claim().map(|claim| claim.entry.clone()),
            waiting,
            reason,
        }
    }
}

/// Decides whether `entry` may start beside all `running` commands. What lasts
/// as long as one of them runs is checked first, so that the reason is the one
/// that really keeps the run waiting. `all_readable` is false when there are
/// more running commands, whose data cannot be read.
///
/// The free memory must cover the usual peak of `entry`, what the `running`
/// ones still need (see [`memory_still_needed`]) and [`SPARE_MEMORY_BYTES`].
fn check_room(
    entry: &Entry,
    running: &[&Record],
    all_readable: bool,
    asker: &Asker<'_>,
    load: Load,
) -> Result<(), WaitReason> {
    if entry.alone || running.iter().any(|run| run.entry.alone) {
        return Err(WaitReason::Alone);
    }
    let same_repo: Vec<Option<bool>> = running
        .iter()
        .map(|run| asker.shares_repo_with(&run.entry))
        .collect();
    if same_repo.contains(&Some(true)) {
        return Err(WaitReason::SameRepository);
    }
    if !all_readable || same_repo.contains(&None) {
        return Err(WaitReason::Unknown);
    }
    #[cfg(debug_assertions)]
    if std::env::var_os(TEST_FREE_PC_ENV).is_some_and(|file| Path::new(&file).exists()) {
        return Ok(());
    }
    let now = Utc::now();
    let free = load.free_memory.ok_or(WaitReason::Unknown)?;
    let needed = usual_peak(entry)
        .saturating_add(memory_still_needed(running, free, now))
        .saturating_add(SPARE_MEMORY_BYTES);
    if free < needed {
        return Err(WaitReason::LowMemory);
    }
    // The average must describe all of them, not what ran before the last one
    // started. So two waiters never start on the same reading either.
    let is_new = |run: &&Record| Duration::from_millis(run.entry.elapsed_ms(now)) < DEFAULT_WINDOW;
    if running.iter().any(is_new) {
        return Err(WaitReason::Measuring);
    }
    if load.cpu_use.ok_or(WaitReason::Measuring)? <= MAX_CPU_USE {
        Ok(())
    } else {
        Err(WaitReason::BusyCpu)
    }
}

fn usual_peak(entry: &Entry) -> u64 {
    entry.expected_peak_bytes.unwrap_or(UNKNOWN_PEAK_BYTES)
}

/// What the `running` commands together may still take when `free` bytes are
/// free now: the sum of their usual peaks minus the free memory that is gone
/// since the earliest of them started. That is never more than the sum, and the
/// whole sum when the start of one of them is not known.
///
/// Counted for each command by itself it would be too little: memory that a
/// later one took would count for the earlier ones as well.
fn memory_still_needed(running: &[&Record], free: u64, now: DateTime<Utc>) -> u64 {
    let peaks = running
        .iter()
        .map(|run| usual_peak(&run.entry))
        .fold(0, u64::saturating_add);
    let is_known = running.iter().all(|run| run.free_memory_at_start.is_some());
    let gone = running
        .iter()
        .max_by_key(|run| run.entry.elapsed_ms(now))
        .filter(|_| is_known)
        .and_then(|earliest| earliest.free_memory_at_start)
        .map_or(0, |at_start| at_start.saturating_sub(free));
    peaks.saturating_sub(gone)
}

/// Adds `entry` to the runs that were beside the holder of `seat`, which has
/// `token`. An entry from an earlier attempt to start is replaced. Returns
/// false when that fails although the holder still runs.
///
/// Nobody else writes that record: the holder wrote it once, and only the run
/// with the start lock, which `entry` is, gets here.
fn tell_neighbour(seat: &Line<'_>, token: &str, entry: &Entry) -> bool {
    let path = seat.record_path();
    let is_told = read_record::<Record>(&path)
        .filter(|holder| holder.token == token)
        .is_some_and(|mut holder| {
            let known = &mut holder.shared_with;
            match known.iter_mut().find(|run| run.is_same_run(entry)) {
                Some(attempt) => attempt.clone_from(entry),
                None => known.push(entry.clone()),
            }
            write_record(&path, &holder).is_ok()
        });
    is_told || !seems_locked(&seat.lock_path())
}

/// A task that lands or waits to land, as other processes see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LandEntry {
    pub pid: u32,
    pub task: String,
    /// Start of the land for the holder, arrival for a waiter (RFC 3339).
    pub since: String,
    /// Optional reason why the holder is paused, shown on the `Land:` line of
    /// `phase status` (T-307).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl LandEntry {
    /// Milliseconds since `since`, or 0 when it cannot be read.
    pub fn elapsed_ms(&self, now: DateTime<Utc>) -> u64 {
        ms_since(&self.since, now)
    }

    /// `since` differs between the ticket and the holder data of one land.
    fn is_same_land(&self, other: &Self) -> bool {
        self.pid == other.pid && self.task == other.task
    }
}

/// Who lands in a repository and who waits.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LandSnapshot {
    /// True while the land lock is held, even if the holder is not known.
    pub busy: bool,
    pub holder: Option<LandEntry>,
    /// The waiters, next one first.
    pub waiting: Vec<LandEntry>,
}

/// The state of a waiting land or land check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandWait {
    /// Entries that go first, the running one included. Always at least 1.
    pub ahead: usize,
    /// Who holds the lock, in words.
    pub holder: String,
    subject: &'static str,
}

impl LandWait {
    /// The line a waiting `phase land` prints.
    pub fn line(&self) -> String {
        format!(
            "waiting for {}, held by {}; {} ahead of you",
            self.subject, self.holder, self.ahead
        )
    }
}

/// Permission to land or run a shared land check. Dropping it lets the next one
/// proceed.
#[derive(Debug)]
pub struct LandGuard {
    record_path: PathBuf,
    entry: LandEntry,
    /// Released after [`Drop::drop`] removed the record.
    _lock: FileLock,
}

impl LandGuard {
    /// Updates the optional reason on this holder's record, as `phase status`
    /// reads it (T-307). Passing `None` clears the reason.
    pub fn set_reason(&mut self, reason: Option<String>) {
        if self.entry.reason == reason {
            return;
        }
        self.entry.reason = reason;
        // Only reports read it, so a failure stops no land.
        let _ = write_record(&self.record_path, &self.entry);
    }
}

impl Drop for LandGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.record_path);
    }
}

/// Which repository-local line [`TaskLine`] serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskLineKind {
    Land,
    LandCheck,
}

impl TaskLineKind {
    fn name(self) -> &'static str {
        match self {
            Self::Land => "land",
            Self::LandCheck => "land-check",
        }
    }

    fn subject(self) -> &'static str {
        match self {
            Self::Land => "the land lock",
            Self::LandCheck => "the land check",
        }
    }

    fn verb(self) -> &'static str {
        match self {
            Self::Land => "landing",
            Self::LandCheck => "checking",
        }
    }
}

/// Single-seat arrival-ordered line in a repository's phase folder, shared by
/// [`LandLine`] (`land`) and [`LandCheckLine`] (`land-check`).
#[derive(Debug, Clone)]
struct TaskLine {
    dir: PathBuf,
    kind: TaskLineKind,
    reminder: Duration,
}

impl TaskLine {
    fn new(phase_dir: PathBuf, kind: TaskLineKind) -> Self {
        Self {
            dir: phase_dir,
            kind,
            reminder: REMINDER_INTERVAL,
        }
    }

    fn line(&self) -> Line<'_> {
        Line {
            dir: &self.dir,
            name: self.kind.name(),
        }
    }

    fn acquire(
        &self,
        task: &str,
        mut on_wait: impl FnMut(&LandWait),
    ) -> Result<LandGuard, PhaseError> {
        loop {
            if let Some(guard) = self.acquire_unless(task, &mut on_wait, || false)? {
                return Ok(guard);
            }
        }
    }

    fn acquire_unless(
        &self,
        task: &str,
        mut on_wait: impl FnMut(&LandWait),
        mut is_done: impl FnMut() -> bool,
    ) -> Result<Option<LandGuard>, PhaseError> {
        if is_done() {
            return Ok(None);
        }
        let line = self.line();
        let mut entry = LandEntry {
            pid: std::process::id(),
            task: task.to_owned(),
            since: Utc::now().to_rfc3339(),
            reason: None,
        };
        let ticket = loop {
            match line.create_ticket(&entry) {
                Ok(ticket) => break ticket,
                // Only the short-lived gate was busy.
                Err(PhaseError::LockBusy { .. }) => {
                    if is_done() {
                        return Ok(None);
                    }
                }
                Err(err) => return Err(err),
            }
        };
        let mut reported: Option<(usize, Instant)> = None;
        loop {
            let earlier = line.earlier_tickets::<LandEntry>(&ticket.name)?;
            if earlier.is_empty() && line.prepare_lock_file()? {
                match FileLock::try_acquire(line.lock_path()) {
                    Ok(lock) => {
                        if is_done() {
                            drop(ticket);
                            drop(lock);
                            return Ok(None);
                        }
                        entry.since = Utc::now().to_rfc3339();
                        let record_path = line.record_path();
                        // Only reports read it, so a failure stops no waiter.
                        let _ = write_record(&record_path, &entry);
                        return Ok(Some(LandGuard {
                            record_path,
                            entry,
                            _lock: lock,
                        }));
                    }
                    Err(PhaseError::LockBusy { .. }) => {}
                    Err(err) => return Err(err),
                }
            }
            if is_done() {
                return Ok(None);
            }

            let (busy, holder) = self.holder();
            let waiting = earlier
                .iter()
                .filter(|ticket| match (ticket, &holder) {
                    (Some(ticket), Some(holder)) => !ticket.is_same_land(holder),
                    _ => true,
                })
                .count();
            let ahead = (waiting + usize::from(busy)).max(1);
            // A waiter that is just taking the lock may count twice for a moment,
            // so a higher number is never news.
            let is_news =
                reported.is_none_or(|(lowest, at)| ahead < lowest || at.elapsed() >= self.reminder);
            if is_news {
                on_wait(&LandWait {
                    ahead,
                    holder: self.describe_holder(holder.as_ref()),
                    subject: self.kind.subject(),
                });
                let lowest = reported.map_or(ahead, |(lowest, _)| lowest.min(ahead));
                reported = Some((lowest, Instant::now()));
            }
            thread::sleep(POLL_INTERVAL);
        }
    }

    fn snapshot(&self) -> LandSnapshot {
        let (busy, holder) = self.holder();
        let mut waiting = self.line().waiting::<LandEntry>();
        if let Some(holder) = &holder {
            waiting.retain(|ticket| !ticket.is_same_land(holder));
        }
        LandSnapshot {
            busy,
            holder,
            waiting,
        }
    }

    /// Whether the lock is held, and by whom when that is known. An older
    /// phase leaves no record, and a record left by a killed process does not count.
    fn holder(&self) -> (bool, Option<LandEntry>) {
        let line = self.line();
        let lock_path = line.lock_path();
        if !seems_locked(&lock_path) {
            return (false, None);
        }
        let entry = read_record::<LandEntry>(&line.record_path()).filter(|entry| {
            lock::holder(&lock_path).is_some_and(|process| process.pid == entry.pid)
        });
        (true, entry)
    }

    fn describe_holder(&self, holder: Option<&LandEntry>) -> String {
        let now = Utc::now();
        match holder {
            Some(entry) => {
                let reason = entry
                    .reason
                    .as_deref()
                    .filter(|reason| !reason.is_empty())
                    .map_or_else(String::new, |reason| format!(", {reason}"));
                format!(
                    "{} (pid {}, {} for {}{reason})",
                    entry.task,
                    entry.pid,
                    self.kind.verb(),
                    spoken_duration(entry.elapsed_ms(now))
                )
            }
            None => lock::holder(self.line().lock_path()).map_or_else(
                || "another phase process".to_owned(),
                |process| process.describe(now),
            ),
        }
    }
}

/// The line of `phase land` calls of one repository (DEC-070). The holder has
/// `land.lock`, the same file an older phase locks, so both exclude each other.
#[derive(Debug, Clone)]
pub struct LandLine(TaskLine);

impl LandLine {
    /// The line in `phase_dir`, the phase folder of the git common directory.
    pub fn at(phase_dir: impl Into<PathBuf>) -> Self {
        Self(TaskLine::new(phase_dir.into(), TaskLineKind::Land))
    }

    /// Changes how long a wait stays silent when the place does not change.
    pub fn with_reminder(mut self, reminder: Duration) -> Self {
        self.0.reminder = reminder;
        self
    }

    /// Takes the land lock for `task` when everyone who came earlier is done or
    /// gone. There is no time limit. `on_wait` is called when the wait starts,
    /// when the place changes and when nothing was reported for five minutes.
    pub fn acquire(
        &self,
        task: &str,
        on_wait: impl FnMut(&LandWait),
    ) -> Result<LandGuard, PhaseError> {
        self.0.acquire(task, on_wait)
    }

    /// Reads who lands and who waits. It creates, removes and locks nothing.
    pub fn snapshot(&self) -> LandSnapshot {
        self.0.snapshot()
    }
}

/// The line of shared Rust land checks of one repository (T-304). Built with
/// the same [`Line`] as [`LandLine`] under the name `land-check`, so fresh
/// worktrees sharing `<main checkout>/target/phase-land-check` run their
/// pre-lock checks one after the other in order of arrival.
#[derive(Debug, Clone)]
pub struct LandCheckLine(TaskLine);

impl LandCheckLine {
    /// The line in `phase_dir`, the phase folder of the git common directory.
    pub fn at(phase_dir: impl Into<PathBuf>) -> Self {
        Self(TaskLine::new(phase_dir.into(), TaskLineKind::LandCheck))
    }

    /// Changes how long a wait stays silent when the place does not change.
    pub fn with_reminder(mut self, reminder: Duration) -> Self {
        self.0.reminder = reminder;
        self
    }

    /// Takes the land-check lock for `task` when everyone who came earlier is
    /// done or gone. There is no time limit. `on_wait` is called when the wait
    /// starts, when the place changes and when nothing was reported for five
    /// minutes.
    pub fn acquire(
        &self,
        task: &str,
        on_wait: impl FnMut(&LandWait),
    ) -> Result<LandGuard, PhaseError> {
        self.0.acquire(task, on_wait)
    }

    /// Like [`Self::acquire`], but asks `is_done` on each round of the wait and
    /// once more right after taking the lock. When `is_done` returns true, the
    /// process gives up its place (and the lock, if taken) and returns
    /// `Ok(None)` (DEC-099).
    pub fn acquire_unless(
        &self,
        task: &str,
        on_wait: impl FnMut(&LandWait),
        is_done: impl FnMut() -> bool,
    ) -> Result<Option<LandGuard>, PhaseError> {
        self.0.acquire_unless(task, on_wait, is_done)
    }

    /// Reads who checks and who waits. It creates, removes and locks nothing.
    pub fn snapshot(&self) -> LandSnapshot {
        self.0.snapshot()
    }
}

fn claim_path(dir: &Path) -> PathBuf {
    dir.join("live.hold.json")
}

/// Reads the claim and judges it by the state of its project. Atomic writes
/// leave no half-written claim, so one that cannot be parsed is not a claim.
fn read_screen(dir: &Path) -> Screen {
    match fs::read(claim_path(dir)) {
        Ok(bytes) => match serde_json::from_slice::<Claim>(&bytes) {
            Ok(claim) if claim.is_valid() => Screen::Claimed(claim),
            _ => Screen::Free,
        },
        Err(err) if err.kind() == io::ErrorKind::NotFound => Screen::Free,
        Err(_) => Screen::Unknown,
    }
}

fn remove_claim(dir: &Path) -> Result<(), PhaseError> {
    match fs::remove_file(claim_path(dir)) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err.into()),
        _ => Ok(()),
    }
}

/// The running commands that can be read, in the order of their seats.
fn holders(seats: Vec<Seat>) -> impl Iterator<Item = Entry> {
    seats
        .into_iter()
        .filter_map(|seat| Some(seat.record?.entry))
}

/// The running commands and their optional progress records, in seat order.
fn holders_with_progress(
    seat_files: &[Line<'_>],
    seats: &[Seat],
) -> (Vec<Entry>, Vec<Option<Progress>>) {
    let mut holders = Vec::new();
    let mut progress = Vec::new();
    for (files, seat) in seat_files.iter().zip(seats) {
        if let Some(record) = &seat.record {
            let seat_progress = read_record::<ProgressRecord>(&files.progress_path())
                .filter(|stored| stored.token == record.token)
                .map(|stored| stored.progress);
            holders.push(record.entry.clone());
            progress.push(seat_progress);
        }
    }
    (holders, progress)
}

/// True for the ticket of a run that has just taken one of `seats`.
fn has_seat(ticket: Option<&Record>, seats: &[Seat]) -> bool {
    ticket.is_some_and(|ticket| {
        let mut records = seats.iter().filter_map(|seat| seat.record.as_ref());
        records.any(|holder| holder.token == ticket.token)
    })
}

/// Removes the tickets of runs that have a seat and puts the others in the order
/// in which they start: by level and then by arrival, or only by arrival when
/// one of them has no level that can be read. Returns whether the levels count.
fn sort_waiters(tickets: &mut Vec<(String, Option<Record>)>, seats: &[Seat]) -> bool {
    tickets.retain(|(_, record)| {
        !record.as_ref().is_some_and(|record| record.is_running)
            && !has_seat(record.as_ref(), seats)
    });
    let level = |record: &Option<Record>| record.as_ref()?.entry.priority;
    let by_priority = tickets.iter().all(|(_, record)| level(record).is_some());
    tickets.sort_by(|(name, record), (other_name, other)| {
        let by_level = if by_priority {
            level(record).cmp(&level(other))
        } else {
            Ordering::Equal
        };
        by_level.then_with(|| name.cmp(other_name))
    });
    by_priority
}

/// The data of the ticket at `path`, or `None` when nobody holds the ticket.
///
/// The data comes just after the ticket and goes just before it. So missing data
/// is looked for again, and `Some(None)` means that it stays unreadable.
fn read_live_ticket<T: DeserializeOwned>(path: &Path) -> Option<Option<T>> {
    const ATTEMPTS: u32 = 5;
    for attempt in 1..=ATTEMPTS {
        if !seems_locked(path) {
            return None;
        }
        let data = read_record(&sibling(path, ".json"));
        if data.is_some() {
            return Some(data);
        }
        if attempt < ATTEMPTS {
            thread::sleep(Duration::from_millis(5));
        }
    }
    Some(None)
}

/// An unreadable file counts as locked: waiting a little longer is safe,
/// overtaking a live run is not.
fn seems_locked(path: &Path) -> bool {
    is_locked(path).unwrap_or(true)
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    PathBuf::from(name)
}

/// Reads a record, or gives `None`. Windows can refuse the read for a moment
/// while another process replaces the file, so that is tried again.
fn read_record<T: DeserializeOwned>(path: &Path) -> Option<T> {
    const ATTEMPTS: u32 = 5;
    for attempt in 1..=ATTEMPTS {
        match fs::read(path) {
            Ok(bytes) => return serde_json::from_slice(&bytes).ok(),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
            Err(_) if attempt < ATTEMPTS => thread::sleep(Duration::from_millis(5)),
            Err(_) => {}
        }
    }
    None
}

fn write_record<T: Serialize>(path: &Path, record: &T) -> Result<(), PhaseError> {
    let bytes = serde_json::to_vec(record).map_err(io::Error::other)?;
    write_atomic(path, &bytes)
}

#[cfg(windows)]
fn is_lock_violation(err: &io::Error) -> bool {
    use windows_sys::Win32::Foundation::ERROR_LOCK_VIOLATION;
    err.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32)
}

/// Other systems do not refuse writes to a locked file.
#[cfg(not(windows))]
fn is_lock_violation(_err: &io::Error) -> bool {
    false
}

/// Parses an RFC 3339 timestamp as UTC.
fn parse_rfc3339(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

/// Milliseconds from `since` (RFC 3339) to `now`, or 0 when it cannot be read.
fn ms_since(since: &str, now: DateTime<Utc>) -> u64 {
    parse_rfc3339(since)
        .and_then(|since| {
            let elapsed = now.signed_duration_since(since);
            u64::try_from(elapsed.num_milliseconds()).ok()
        })
        .unwrap_or(0)
}

fn elapsed_ms(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// 128 random bits in hex. The standard library seeds every process's
/// `RandomState` from the operating system.
fn new_token() -> String {
    let part = |salt: u8| {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u8(salt);
        hasher.write_u32(std::process::id());
        hasher.write_i64(Utc::now().timestamp_micros());
        hasher.finish()
    };
    format!("{:016x}{:016x}", part(0), part(1))
}

fn busy_error(status: &WaitStatus, next: Option<&Option<Record>>) -> PhaseError {
    let describe = |entry: &Entry, verb: &str| {
        let seconds = entry.elapsed_ms(Utc::now()) as f64 / 1000.0;
        format!(
            "{} ({}, pid {}, {verb} {})",
            entry.project,
            entry.target.as_str(),
            entry.pid,
            format_duration(seconds)
        )
    };
    let by = match (&status.holder, next) {
        (Some(holder), _) => describe(holder, "running"),
        (None, Some(Some(first))) => describe(&first.entry, "waiting"),
        _ => "another phase run".to_owned(),
    };
    PhaseError::lock_busy(format!(
        "the {} lane of this PC is taken by {by}",
        status.lane.as_str()
    ))
    .with_hint("run the command without --no-wait to wait for its turn")
}

/// Sets this process to below-normal priority. Windows passes that class on to
/// every child started afterwards. A class that is already lower stays.
/// Returns a warning when it fails.
#[cfg(windows)]
#[must_use = "a failure is reported as a warning"]
pub fn lower_priority() -> Option<String> {
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetPriorityClass, IDLE_PRIORITY_CLASS,
        SetPriorityClass,
    };

    // SAFETY: `GetCurrentProcess` returns a pseudo handle that is always valid
    // and needs no closing.
    let process = unsafe { GetCurrentProcess() };
    // SAFETY: `process` is the valid pseudo handle from above.
    let class = unsafe { GetPriorityClass(process) };
    if class == IDLE_PRIORITY_CLASS || class == BELOW_NORMAL_PRIORITY_CLASS {
        return None;
    }
    // SAFETY: `process` is the valid pseudo handle from above.
    if unsafe { SetPriorityClass(process, BELOW_NORMAL_PRIORITY_CLASS) } != 0 {
        return None;
    }
    Some(format!(
        "cannot lower the process priority: {}",
        io::Error::last_os_error()
    ))
}

/// Priority classes exist only on Windows.
#[cfg(not(windows))]
#[must_use = "a failure is reported as a warning"]
pub fn lower_priority() -> Option<String> {
    None
}
