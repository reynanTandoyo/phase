//! Machine-wide queue for the heavy commands of all repositories (DEC-068).
//!
//! Two independent lanes, [`Lane::Compute`] and [`Lane::Live`], each run one
//! holder at a time and are first come first served. A lane is one OS file
//! lock held for the whole run, so a killed run frees it at once. Every waiter
//! keeps a locked ticket file whose name sorts by arrival.
//!
//! Files in the queue folder, per lane:
//! - `<lane>.lock`: held by the running command, with its data in `<lane>.json`.
//! - `<lane>.gate`: held only while a ticket is created. A ticket is therefore
//!   always locked before a later one exists, so a waiter that finds an earlier
//!   ticket unlocked knows that its process is gone.
//! - `<lane>/<arrival>-<pid>.ticket`: one waiter, with its data in `.json`.

use std::collections::hash_map::RandomState;
use std::ffi::OsString;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::atomic::write_atomic;
use crate::error::PhaseError;
use crate::lock::{FileLock, is_locked};
use crate::timing::format_duration;

/// Overrides the queue folder.
pub const QUEUE_DIR_ENV: &str = "PHASE_QUEUE_DIR";
/// Carries the tokens of the surrounding runs to child processes.
pub const QUEUE_TOKEN_ENV: &str = "PHASE_QUEUE_TOKEN";

const POLL_INTERVAL: Duration = Duration::from_millis(200);
const REMINDER_INTERVAL: Duration = Duration::from_secs(5 * 60);
const TICKET_SUFFIX: &str = ".ticket";
const TOKEN_SEPARATOR: char = ',';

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
}

/// A heavy command; it decides the lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Target {
    Test,
    Build,
    Baseline,
    TestChanged,
    LiveCheck,
}

impl Target {
    /// The lane this command waits in.
    pub fn lane(self) -> Lane {
        match self {
            Self::Test | Self::Build | Self::Baseline | Self::TestChanged => Lane::Compute,
            Self::LiveCheck => Lane::Live,
        }
    }

    /// The command's name as the user types it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Test => "test",
            Self::Build => "build",
            Self::Baseline => "baseline",
            Self::TestChanged => "test-changed",
            Self::LiveCheck => "live-check",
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
}

impl Entry {
    fn new(request: &Request) -> Self {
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
        }
    }

    /// Milliseconds since `since`, or 0 when it cannot be read.
    pub fn elapsed_ms(&self, now: DateTime<Utc>) -> u64 {
        DateTime::parse_from_rfc3339(&self.since)
            .ok()
            .and_then(|since| {
                let elapsed = now.signed_duration_since(since.with_timezone(&Utc));
                u64::try_from(elapsed.num_milliseconds()).ok()
            })
            .unwrap_or(0)
    }
}

/// The stored form of an [`Entry`]. The token stays out of `Entry` so that no
/// report prints it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    #[serde(flatten)]
    entry: Entry,
    token: String,
}

/// The state of a wait, given with every wait event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitStatus {
    pub lane: Lane,
    /// Runs that go first, the running one included. Always at least 1.
    pub ahead: usize,
    /// The running command, when it is known.
    pub holder: Option<Entry>,
    pub waited_ms: u64,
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
        format!("Waiting for {who}; {} ahead of you.", self.ahead)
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
fn rough_duration(ms: u64) -> String {
    const MINUTE_MS: u64 = 60_000;
    if ms < MINUTE_MS {
        spoken_duration(ms)
    } else {
        spoken_duration(ms - ms % MINUTE_MS)
    }
}

/// What [`Queue::acquire`] reports while it works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueEvent {
    /// The lane is taken; the wait starts.
    Started(WaitStatus),
    /// Fewer runs are ahead than before.
    Moved(WaitStatus),
    /// Nothing was reported for five minutes.
    StillWaiting(WaitStatus),
    /// The queue cannot be used; the command runs without it.
    Unavailable(String),
}

/// Holder and waiters of one lane.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LaneSnapshot {
    /// True while a run holds the lane, even if its data cannot be read.
    pub busy: bool,
    pub holder: Option<Entry>,
    /// The waiters, next one first.
    pub waiting: Vec<Entry>,
}

/// Both lanes at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Snapshot {
    pub compute: LaneSnapshot,
    pub live: LaneSnapshot,
}

/// Permission to run. Dropping it frees the lane.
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
}

#[derive(Debug)]
struct HeldLane {
    record_path: PathBuf,
    token: String,
    /// Released after [`Drop::drop`] removed the record.
    _lock: FileLock,
}

impl Drop for HeldLane {
    fn drop(&mut self) {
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

/// Access to the queue folder.
#[derive(Debug, Clone)]
pub struct Queue {
    dir: Option<PathBuf>,
    tokens: Vec<String>,
    reminder: Duration,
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
        };
        queue.with_token(&std::env::var(QUEUE_TOKEN_ENV).unwrap_or_default())
    }

    /// A queue in `dir`, outside any surrounding run.
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: Some(dir.into()),
            tokens: Vec::new(),
            reminder: REMINDER_INTERVAL,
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

    /// Takes the lane of `request.target`, waiting for its turn.
    ///
    /// With `wait == false` a taken lane is [`PhaseError::LockBusy`], the only
    /// error this returns. When the queue folder cannot be used, it reports
    /// [`QueueEvent::Unavailable`] and returns a guard without a lane.
    pub fn acquire(
        &self,
        request: &Request,
        wait: bool,
        mut on_event: impl FnMut(QueueEvent),
    ) -> Result<QueueGuard, PhaseError> {
        let start = Instant::now();
        let result = match &self.dir {
            Some(dir) => {
                let files = LaneFiles {
                    dir,
                    lane: request.target.lane(),
                };
                self.acquire_in(&files, request, wait, start, &mut on_event)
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
    ) -> Result<QueueGuard, PhaseError> {
        let mut record = Record {
            entry: Entry::new(request),
            token: new_token(),
        };
        let mut ticket: Option<Ticket> = None;
        let mut reported: Option<(usize, Instant)> = None;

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

            if ticket.is_none() {
                match files.create_ticket(&record) {
                    Ok(created) => ticket = Some(created),
                    // Only the short-lived gate was busy.
                    Err(PhaseError::LockBusy { .. }) if wait => continue,
                    Err(err) => return Err(err),
                }
            }
            let own_name = ticket.as_ref().map(|t| t.name.as_str());
            let earlier = files.earlier_tickets(own_name)?;
            if earlier.is_empty() {
                match FileLock::try_acquire(files.lock_path()) {
                    Ok(lock) => {
                        record.entry.since = Utc::now().to_rfc3339();
                        let held = HeldLane {
                            record_path: files.record_path(),
                            token: record.token.clone(),
                            _lock: lock,
                        };
                        // Without the record, nested runs would wait forever,
                        // so a failure here gives the lane back.
                        write_record(&held.record_path, &record)?;
                        return Ok(QueueGuard {
                            waited_ms,
                            held: Some(held),
                            inherited,
                        });
                    }
                    Err(PhaseError::LockBusy { .. }) => {}
                    Err(err) => return Err(err),
                }
            }

            let status = files.wait_status(&earlier, elapsed_ms(start));
            if !wait {
                return Err(busy_error(&status, earlier.first()));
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
            thread::sleep(POLL_INTERVAL);
        }
    }

    /// The inherited tokens that belong to a current holder, and whether they
    /// let this process run without waiting for the lane of `files`.
    ///
    /// A compute run covers both lanes and a live run only its own. This
    /// cannot deadlock, because a compute run never waits for the live lane.
    fn surrounding(&self, files: &LaneFiles<'_>) -> (Vec<String>, bool) {
        if self.tokens.is_empty() {
            return (Vec::new(), false);
        }
        let holder_token = |lane| {
            LaneFiles {
                dir: files.dir,
                lane,
            }
            .holder()
            .1
            .map(|record| record.token)
        };
        let compute = holder_token(Lane::Compute);
        let live = holder_token(Lane::Live);
        let is_inside = |holder: &Option<String>| {
            holder
                .as_ref()
                .is_some_and(|token| self.tokens.contains(token))
        };
        let nested = is_inside(&compute) || (files.lane == Lane::Live && is_inside(&live));
        let valid = self
            .tokens
            .iter()
            .filter(|token| Some(*token) == compute.as_ref() || Some(*token) == live.as_ref())
            .cloned()
            .collect();
        (valid, nested)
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

/// The files of one lane.
struct LaneFiles<'a> {
    dir: &'a Path,
    lane: Lane,
}

impl LaneFiles<'_> {
    fn file(&self, extension: &str) -> PathBuf {
        self.dir.join(format!("{}.{extension}", self.lane.as_str()))
    }

    fn lock_path(&self) -> PathBuf {
        self.file("lock")
    }

    fn record_path(&self) -> PathBuf {
        self.file("json")
    }

    fn ticket_dir(&self) -> PathBuf {
        self.dir.join(self.lane.as_str())
    }

    /// Joins the end of the line.
    fn create_ticket(&self, record: &Record) -> Result<Ticket, PhaseError> {
        let _gate = FileLock::acquire(self.file("gate"))?;
        let dir = self.ticket_dir();
        fs::create_dir_all(&dir)?;
        // `is_locked` needs a byte to read. Nobody locks the lane before its
        // first ticket, so this never meets a held lock.
        let lock_path = self.lock_path();
        if fs::metadata(&lock_path).map_or(true, |meta| meta.len() == 0) {
            fs::write(&lock_path, b"1")?;
        }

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
    fn earlier_tickets(&self, own_name: Option<&str>) -> io::Result<Vec<Option<Record>>> {
        let dir = self.ticket_dir();
        let mut live = Vec::new();
        for name in self.ticket_names()? {
            if own_name.is_some_and(|own| name.as_str() >= own) {
                break;
            }
            let path = dir.join(&name);
            if seems_locked(&path) {
                live.push(read_record(&sibling(&path, ".json")));
            } else {
                for suffix in [".json", ".holder", ""] {
                    let _ = fs::remove_file(sibling(&path, suffix));
                }
            }
        }
        Ok(live)
    }

    /// Whether the lane is held, and by whom when that can be read.
    fn holder(&self) -> (bool, Option<Record>) {
        if !seems_locked(&self.lock_path()) {
            return (false, None);
        }
        (true, read_record(&self.record_path()))
    }

    fn wait_status(&self, earlier: &[Option<Record>], waited_ms: u64) -> WaitStatus {
        let (busy, holder) = self.holder();
        let waiting = earlier
            .iter()
            .filter(|ticket| !is_same_run(ticket.as_ref(), holder.as_ref()))
            .count();
        WaitStatus {
            lane: self.lane,
            ahead: (waiting + usize::from(busy)).max(1),
            holder: holder.map(|record| record.entry),
            waited_ms,
        }
    }

    fn snapshot(&self) -> LaneSnapshot {
        let (busy, holder) = self.holder();
        let dir = self.ticket_dir();
        let waiting = self
            .ticket_names()
            .unwrap_or_default()
            .iter()
            .map(|name| dir.join(name))
            .filter(|path| seems_locked(path))
            .filter_map(|path| read_record(&sibling(&path, ".json")))
            .filter(|ticket| !is_same_run(Some(ticket), holder.as_ref()))
            .map(|record| record.entry)
            .collect();
        LaneSnapshot {
            busy,
            holder: holder.map(|record| record.entry),
            waiting,
        }
    }
}

/// True for the ticket of a run that has just taken the lane.
fn is_same_run(ticket: Option<&Record>, holder: Option<&Record>) -> bool {
    matches!((ticket, holder), (Some(a), Some(b)) if a.token == b.token)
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

fn read_record(path: &Path) -> Option<Record> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn write_record(path: &Path, record: &Record) -> Result<(), PhaseError> {
    let bytes = serde_json::to_vec(record).map_err(io::Error::other)?;
    write_atomic(path, &bytes)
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
