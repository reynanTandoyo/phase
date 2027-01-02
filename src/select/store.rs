//! The pass store of `phase test-changed` (T-178).
//!
//! `<phase_dir>/test-select/passes.json` records, for every unit that passed,
//! the digest and inputs it passed with, the toolchain line, when it passed
//! and at which commit. A unit that fails loses its record, so it stays
//! selected until it passes again. The file lives in the shared phase
//! directory, so every worktree of the repository profits from a pass:
//! inputs are content, not history, and equal content means an equal result.
//!
//! The same file keeps the last answer of every project's own test runner about
//! its test files ([`TestList`], DEC-081).
//!
//! With the pass of a Rust unit it also keeps which program ran and what that
//! program observed ([`ProgramPass`], T-403).
//!
//! # Two files (T-382, GitHub #51)
//!
//! Units observe thousands of files, and mostly the same ones. `passes.json`,
//! the main file, therefore holds each path and each digest once, and the
//! units refer to them by number ([`Rows`]).
//!
//! While a run goes on, [`PassStore::add`] only appends what changed to
//! [`ADDED_EXTENSION`], one line per change ([`Line`]). The main file is
//! written again by [`PassStore::save`] at the end of a run, and by `add` when
//! the second file would be larger than a quarter of it. Only then are the
//! rows dropped that no unit uses any more.
//!
//! The first line of the second file names the id of the main file it belongs
//! to, and every main file gets a new id. A second file with another id is
//! left over from before the main file was written, which has all its lines,
//! and is ignored.
//!
//! Both files are changed only under the lock [`LOCK_EXTENSION`], after reading
//! what other runs wrote. Reading needs no lock.
//!
//! The main file is written through [`crate::atomic`]. A missing or unreadable
//! (corrupt) one counts as an empty store: every unit is then selected,
//! which is always safe. A line that an interrupted write cut off is ignored.

use std::borrow::{Borrow, Cow};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File, OpenOptions};
use std::hash::Hash;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::mem;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Deserializer, Serialize};

use crate::atomic::write_atomic_str;
use crate::error::PhaseError;
use crate::git::Repo;
use crate::lock::FileLock;
use crate::select::engine::{
    Choice, MISSING_SELF_REASON, digest, ignoring_entry, static_deps, trace_contains_unit,
};
use crate::select::files::FileUniverse;
use crate::select::trace::{EnvSnapshot, Observation};
use crate::select::{Stack, TestUnit};

/// Directory of the store inside the phase directory.
pub const STORE_DIR: &str = "test-select";
/// File name of the main file of the store.
pub const STORE_FILE: &str = "passes.json";
/// Extension of the second file, next to the main file: the changes since the
/// main file was written.
pub const ADDED_EXTENSION: &str = "added.jsonl";
/// Extension of the lock file of both files.
pub const LOCK_EXTENSION: &str = "lock";
/// Format version written into both files (v4: each path and digest once,
/// T-382).
pub const STORE_VERSION: u32 = 4;
/// The version before, one file with every path in full. It is still read, and
/// the next write replaces it.
const OLD_VERSION: u32 = 3;

/// The second file may have this fraction of the size of the main file.
const ADDED_FRACTION: u64 = 4;
/// How long a run waits while another one writes the files.
const LOCK_TIMEOUT: Duration = Duration::from_secs(60);
/// The id of a main file stands within its first bytes, see [`MainFile`].
const ID_WITHIN: u64 = 128;
/// How many recent pass times per unit and full run times are kept (T-506).
const MAX_TIME_HISTORY: usize = 5;

/// Untraceable reason recorded when a unit fails alone under the tracer but
/// passes when run without the tracer (M25, T-216, DEC-045).
pub const TRACER_ONLY_FAILURE_REASON: &str = "fails only under the tracer";

/// Every normalized observation of a run and its digest. Copies share one map,
/// and so do the units of a loaded store that observed the same.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Observations(Arc<BTreeMap<Observation, String>>);

impl Deref for Observations {
    type Target = BTreeMap<Observation, String>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl From<BTreeMap<Observation, String>> for Observations {
    fn from(observations: BTreeMap<Observation, String>) -> Self {
        Self(Arc::new(observations))
    }
}

impl FromIterator<(Observation, String)> for Observations {
    fn from_iter<I: IntoIterator<Item = (Observation, String)>>(observations: I) -> Self {
        BTreeMap::from_iter(observations).into()
    }
}

impl<'a> IntoIterator for &'a Observations {
    type Item = (&'a Observation, &'a String);
    type IntoIter = std::collections::btree_map::Iter<'a, Observation, String>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// The traced observations and environment of one passing run (M25, T-199).
/// [`Deserialize`] reads the form of [`OLD_VERSION`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct TracedPass {
    /// Every normalized observation and its digest at the pass.
    #[serde(default, deserialize_with = "old_observations")]
    pub observations: Observations,
    /// The `[test_select] ignore` entries that left something out of
    /// `observations`, see [`PassRecord::leave_out`].
    #[serde(default)]
    pub ignored: BTreeSet<String>,
    /// The environment digest at the pass (from [`crate::select::trace::env_digest`]).
    #[serde(default)]
    pub env: String,
    /// Why this trace cannot be trusted to skip future runs, if any.
    #[serde(default)]
    pub untraceable: Option<String>,
    /// The version of phase whose tracer the unit failed under, written only
    /// with [`TRACER_ONLY_FAILURE_REASON`] (T-348). `None` in older records.
    #[serde(default)]
    pub phase_version: Option<String>,
    /// For Rust units: `observations` hold what the build scripts read and the
    /// files cargo reads its settings from (T-399). False in older records, which
    /// do not say when one of these changed.
    #[serde(default)]
    pub build_inputs: bool,
}

/// Inputs for recording a traced pass of a unit (M25, T-199).
#[derive(Debug, Clone)]
pub struct TracedPassInput<'a> {
    /// The unit that passed.
    pub unit: &'a TestUnit,
    /// The project's toolchain line.
    pub toolchain: &'a str,
    /// The file universe at the pass (used to record resolved static deps).
    pub universe: &'a FileUniverse,
    /// Every normalized observation and its digest at the pass.
    pub observations: BTreeMap<Observation, String>,
    /// The environment digest at the pass (`trace::env_digest`).
    pub env: String,
    /// Untraceable reason from the tracer or normalizer, if any.
    pub untraceable: Option<String>,
    /// For Rust units: the normalized path of the test executable that must
    /// appear as opened in `observations`. Ignored for Python, JS/TS and Dart
    /// units (which verify the unit's own test file).
    pub executable: Option<&'a str>,
}

/// What was recorded when a unit last passed. [`Deserialize`] reads the form of
/// [`OLD_VERSION`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PassRecord {
    /// The unit's static dependency digest at the pass.
    pub digest: String,
    /// The toolchain line at the pass.
    #[serde(default)]
    pub toolchain: String,
    /// The unit's static inputs at the pass: path -> blob id.
    #[serde(default)]
    pub inputs: BTreeMap<String, String>,
    /// The traced observations and environment of the pass, when the unit ran
    /// under a tracer (`None` for an untraced pass).
    #[serde(default)]
    pub trace: Option<TracedPass>,
    /// When the unit passed (RFC 3339, UTC).
    pub at: String,
    /// The commit HEAD pointed at when the unit passed.
    pub sha: String,
}

impl PassRecord {
    /// The record for an untraced pass of `choice` at commit `sha` and time `at`.
    pub fn from_choice(choice: &Choice, sha: &str, at: &str) -> Self {
        Self {
            digest: choice.digest.clone(),
            toolchain: choice.toolchain.clone(),
            inputs: choice.inputs.clone(),
            trace: None,
            at: at.to_string(),
            sha: sha.to_string(),
        }
    }

    /// The record for a traced pass at commit `sha` and time `at`.
    ///
    /// Static dependencies are the unit's resolved [`crate::select::Deps::Files`]
    /// only (`Deps::Global` and `project_inputs` do not apply). If the trace is
    /// not already untraceable and does not contain the unit itself (its own
    /// test file for Python/JS/Dart, or its test executable for Rust), the
    /// record is marked untraceable with [`MISSING_SELF_REASON`].
    pub fn from_traced(input: TracedPassInput<'_>, sha: &str, at: &str) -> Self {
        let toolchain = input.toolchain.trim().to_string();
        let static_inputs = static_deps(input.unit, input.universe);
        let static_digest = digest(&static_inputs, &toolchain);
        let mut untraceable = input.untraceable;
        if untraceable.is_none()
            && !trace_contains_unit(input.unit, input.observations.keys(), input.executable)
        {
            untraceable = Some(MISSING_SELF_REASON.to_string());
        }
        let phase_version = (untraceable.as_deref() == Some(TRACER_ONLY_FAILURE_REASON))
            .then(|| env!("CARGO_PKG_VERSION").to_string());
        Self {
            digest: static_digest,
            toolchain,
            inputs: static_inputs,
            trace: Some(TracedPass {
                observations: input.observations.into(),
                ignored: BTreeSet::new(),
                env: input.env,
                untraceable,
                phase_version,
                build_inputs: input.unit.stack == Stack::Rust,
            }),
            at: at.to_string(),
            sha: sha.to_string(),
        }
    }

    /// Drops the traced observations that the owner's `[test_select] ignore`
    /// entries `user_ignore` match (T-383): the selection does not look at them.
    /// For each one the first entry that matches it is kept in
    /// [`TracedPass::ignored`]; while that entry stays in the list, the path is
    /// ignored, whatever happens to the others.
    ///
    /// A unit that fails only under the tracer keeps its one observation, its
    /// own file, which tells when to try the tracer again.
    pub fn leave_out(&mut self, user_ignore: &[String]) {
        let Some(trace) = &mut self.trace else {
            return;
        };
        if user_ignore.is_empty()
            || trace.untraceable.as_deref() == Some(TRACER_ONLY_FAILURE_REASON)
        {
            return;
        }
        let mut kept = BTreeMap::new();
        for (observation, digest) in &trace.observations {
            match ignoring_entry(observation.path(), user_ignore) {
                Some(entry) => {
                    trace.ignored.insert(entry.clone());
                }
                None => {
                    kept.insert(observation.clone(), digest.clone());
                }
            }
        }
        if kept.len() < trace.observations.len() {
            trace.observations = kept.into();
        }
    }
}

/// What a Rust unit ran when it last passed (T-403, DEC-090). While all of this is
/// the same, the unit need not run, whatever changed in the sources.
/// [`crate::select::rust_run::CargoOutputs`] makes it and compares it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProgramPass {
    /// The digest of the test program and of how it was started.
    pub start: String,
    /// When the build scripts last ran, for a unit that could see more of what
    /// they did than `observations` tell.
    pub scripts: Option<String>,
    /// What the unit observed while it ran, without what only its build read. The
    /// files that cargo made have digests of their own here.
    pub observations: Observations,
}

/// How long one full test run took compared to its raw estimate (T-506, T-508).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RunTimes {
    /// Expected test time before correction, in seconds.
    pub raw_seconds: f64,
    /// Actual wall-clock time of the run's tests, in seconds.
    pub actual_seconds: f64,
    /// Time before the first test started (mostly building), in seconds.
    pub prepare_seconds: f64,
}

fn is_valid_seconds(seconds: f64) -> bool {
    seconds.is_finite() && seconds > 0.0
}

fn is_valid_run_times(times: &RunTimes) -> bool {
    is_valid_seconds(times.raw_seconds)
        && is_valid_seconds(times.actual_seconds)
        && times.prepare_seconds.is_finite()
        && times.prepare_seconds >= 0.0
}

fn push_seconds(map: &mut BTreeMap<String, Vec<f64>>, unit: &str, seconds: f64) {
    if !is_valid_seconds(seconds) {
        return;
    }
    let times = map.entry(unit.to_string()).or_default();
    times.push(seconds);
    if times.len() > MAX_TIME_HISTORY {
        let drop = times.len() - MAX_TIME_HISTORY;
        times.drain(..drop);
    }
}

fn push_run_times(list: &mut Vec<RunTimes>, times: RunTimes) {
    if !is_valid_run_times(&times) {
        return;
    }
    list.push(times);
    if list.len() > MAX_TIME_HISTORY {
        let drop = list.len() - MAX_TIME_HISTORY;
        list.drain(..drop);
    }
}

/// The last answer of a project's own test runner about its test files
/// (DEC-081).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestList {
    /// The digest of everything the answer depends on.
    pub digest: String,
    /// The test files that get a unit, repository-relative with `/`.
    pub files: BTreeSet<String>,
    /// Test files that get no unit because git does not list them.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub not_in_git: BTreeSet<String>,
    /// Test files that get no unit because `[test_select] ignore` matches them.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub ignored: BTreeSet<String>,
    /// When the runner answered (RFC 3339, UTC).
    pub at: String,
}

/// The key of a project's [`TestList`].
fn list_key(stack: Stack, project_dir: &str) -> String {
    format!("{stack}:{project_dir}")
}

/// The [`TestList::files`] of every project of `stack`, by project directory,
/// from the pass store of the repository at `root`. Empty when there is no
/// repository or no readable store: the runners were not asked yet.
pub fn listed_files(root: &Path, stack: Stack) -> BTreeMap<String, BTreeSet<String>> {
    let lists = Repo::discover(root)
        .ok()
        .and_then(|repo| read_lists(&PassStore::path_in(&repo.phase_dir())))
        .unwrap_or_default();
    let prefix = list_key(stack, "");
    lists
        .into_iter()
        .filter_map(|(key, list)| Some((key.strip_prefix(&prefix)?.to_string(), list.files)))
        .collect()
}

/// The answers of the runners in the store at `path`, without building its pass
/// records, which are the bulk of it. `None` when there is no readable store.
fn read_lists(path: &Path) -> Option<BTreeMap<String, TestList>> {
    #[derive(Deserialize)]
    struct Lists {
        version: u32,
        #[serde(default)]
        id: String,
        #[serde(default)]
        lists: BTreeMap<String, TestList>,
    }
    // The second file first, see `read_files`.
    let added = fs::read(added_path(path)).unwrap_or_default();
    let main: Lists = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    if ![STORE_VERSION, OLD_VERSION].contains(&main.version) {
        return None;
    }
    let mut lists = main.lists;
    for (line, _) in lines_in(after_header(&added, &main.id).unwrap_or_default()) {
        if let Change::List { key, list } = line.change {
            lists.insert(key, list);
        }
    }
    Some(lists)
}

/// Variable name -> short hash of its value (never the raw value).
type EnvVars = BTreeMap<String, String>;

/// The file of [`OLD_VERSION`].
#[derive(Deserialize)]
struct OldFile {
    version: u32,
    #[serde(default)]
    units: BTreeMap<String, PassRecord>,
    #[serde(default)]
    failed: BTreeSet<String>,
    /// Called `serial` up to phase 1.8.0, which marked any two Flutter files of
    /// a batch: every `flutter test` call writes the same build cache. A marked
    /// file never joins a shared call, so those marks are not read (T-329).
    #[serde(default, rename = "serial_units")]
    serial: BTreeSet<String>,
    #[serde(default)]
    envs: BTreeMap<String, EnvVars>,
    #[serde(default)]
    lists: BTreeMap<String, TestList>,
}

/// Reads the observations of [`OLD_VERSION`]: an array of
/// `{ "observation": ..., "digest": ... }` entries.
fn old_observations<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Observations, D::Error> {
    #[derive(Deserialize)]
    struct Seen {
        observation: Observation,
        digest: String,
    }
    let seen = Vec::<Seen>::deserialize(deserializer)?;
    Ok(seen
        .into_iter()
        .map(|seen| (seen.observation, seen.digest))
        .collect())
}

/// The main file, `passes.json`.
#[derive(Serialize, Deserialize)]
struct MainFile {
    // `version` and `id` stay the first two fields: `main_on_disk` reads only
    // the start of the file.
    version: u32,
    /// New for every main file; the second file names the one it belongs to.
    id: String,
    #[serde(default)]
    tables: Rows,
    #[serde(default)]
    units: BTreeMap<String, Entry>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    failed: BTreeSet<String>,
    /// See [`OldFile::serial`] for the name.
    #[serde(
        default,
        rename = "serial_units",
        skip_serializing_if = "BTreeSet::is_empty"
    )]
    serial: BTreeSet<String>,
    /// Why, for the units in `serial` where it is known (T-378).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    serial_causes: BTreeMap<String, SerialCause>,
    /// Environment digest -> variables. Only digests referenced by at least one
    /// traced record in `units` are kept (T-340).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    envs: BTreeMap<String, EnvVars>,
    /// Environment digest -> the text of its `PATH` (T-496), for the digests in
    /// `envs`. Older stores have none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    env_paths: BTreeMap<String, String>,
    /// [`list_key`] -> the last answer of the project's runner (DEC-081).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    lists: BTreeMap<String, TestList>,
    /// Unit id -> how long its last passes took, in seconds, newest last
    /// (T-506). Older stores have none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    seconds: BTreeMap<String, Vec<f64>>,
    /// How long the last full runs took, newest last (T-506). Older stores have
    /// none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    run_times: Vec<RunTimes>,
}

/// The first line of the second file.
#[derive(Serialize, Deserialize)]
struct Header {
    version: u32,
    /// The [`MainFile::id`] of the main file the lines belong to.
    id: String,
}

/// Every other line of the second file: one change and the rows it needs that
/// neither the main file nor an earlier line has.
#[derive(Serialize, Deserialize)]
struct Line {
    #[serde(default, skip_serializing_if = "Rows::is_empty")]
    tables: Rows,
    change: Change,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Change {
    Pass {
        unit: String,
        record: Entry,
    },
    Fail {
        unit: String,
    },
    Serial {
        unit: String,
        on: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cause: Option<SerialCause>,
    },
    Env {
        digest: String,
        vars: EnvVars,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    List {
        key: String,
        list: TestList,
    },
    Seconds {
        unit: String,
        seconds: f64,
    },
    RunTime {
        times: RunTimes,
    },
}

/// A [`PassRecord`] in a file, with the [`ProgramPass`] of the unit: its paths and
/// digests are in the tables.
#[derive(Serialize, Deserialize)]
struct Entry {
    digest: String,
    toolchain: String,
    /// The number of the set with the static inputs.
    inputs: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trace: Option<TraceEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    program: Option<ProgramEntry>,
    at: String,
    sha: String,
}

/// A [`TracedPass`] in a file.
#[derive(Serialize, Deserialize)]
struct TraceEntry {
    /// The number of the set with the observations.
    observations: usize,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    ignored: BTreeSet<String>,
    env: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    untraceable: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    phase_version: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    build_inputs: bool,
}

/// A [`ProgramPass`] in a file.
#[derive(Serialize, Deserialize)]
struct ProgramEntry {
    start: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scripts: Option<String>,
    /// The number of the set with the observations.
    observations: usize,
}

impl Entry {
    /// `record` and `program` as an entry; what `tables` does not have yet is added
    /// to them.
    fn new(record: &PassRecord, program: Option<&ProgramPass>, tables: &mut Tables) -> Self {
        let inputs = record.inputs.iter();
        Self {
            digest: record.digest.clone(),
            toolchain: record.toolchain.clone(),
            inputs: tables.set(inputs.map(|(path, digest)| (READ, path.as_str(), digest.as_str()))),
            trace: record.trace.as_ref().map(|trace| TraceEntry {
                observations: tables.set_of(&trace.observations),
                ignored: trace.ignored.clone(),
                env: trace.env.clone(),
                untraceable: trace.untraceable.clone(),
                phase_version: trace.phase_version.clone(),
                build_inputs: trace.build_inputs,
            }),
            program: program.map(|program| ProgramEntry {
                start: program.start.clone(),
                scripts: program.scripts.clone(),
                observations: tables.set_of(&program.observations),
            }),
            at: record.at.clone(),
            sha: record.sha.clone(),
        }
    }

    /// True when the sets of the entry are among the first `count` sets.
    fn fits(&self, count: usize) -> bool {
        let trace = self.trace.as_ref();
        let program = self.program.as_ref();
        self.inputs < count
            && trace.is_none_or(|trace| trace.observations < count)
            && program.is_none_or(|program| program.observations < count)
    }

    /// The program of an entry that [`Entry::fits`] `tables`, with `shared` as in
    /// [`Entry::into_record`].
    fn take_program(
        &mut self,
        tables: &Tables,
        shared: &mut HashMap<usize, Observations>,
    ) -> Option<ProgramPass> {
        let program = self.program.take()?;
        Some(ProgramPass {
            start: program.start,
            scripts: program.scripts,
            observations: tables.observations(program.observations, shared),
        })
    }

    /// The record of an entry that [`Entry::fits`] `tables`. `shared` holds the
    /// observations built so far, by the number of their set.
    fn into_record(self, tables: &Tables, shared: &mut HashMap<usize, Observations>) -> PassRecord {
        let inputs = tables.facts(self.inputs);
        PassRecord {
            digest: self.digest,
            toolchain: self.toolchain,
            inputs: inputs
                .map(|(_, path, digest)| (path.to_string(), digest.to_string()))
                .collect(),
            trace: self.trace.map(|trace| TracedPass {
                observations: tables.observations(trace.observations, shared),
                ignored: trace.ignored,
                env: trace.env,
                untraceable: trace.untraceable,
                phase_version: trace.phase_version,
                build_inputs: trace.build_inputs,
            }),
            at: self.at,
            sha: self.sha,
        }
    }
}

/// The kinds of [`Observation`] in [`Rows::seen`]. A static input is a [`READ`]
/// too.
const READ: u8 = 0;
const LISTED: u8 = 1;
const ABSENT: u8 = 2;
const WRITTEN: u8 = 3;

fn kind_of(observation: &Observation) -> u8 {
    match observation {
        Observation::Read(_) => READ,
        Observation::Listed(_) | Observation::Searched { .. } => LISTED,
        Observation::Absent(_) => ABSENT,
        Observation::Written(_) => WRITTEN,
    }
}

/// Stands between the folder and the pattern of a search in [`Rows::paths`]. No
/// file name on Windows can hold it.
const PATTERN_SIGN: char = '|';

/// The path of an observation in [`Rows::paths`]. A search is a [`LISTED`] row
/// with `<folder>|<pattern>` (T-394): a phase that does not know searches takes
/// it for a folder that it cannot read, so it runs the unit.
fn row_path(observation: &Observation) -> Cow<'_, str> {
    match observation {
        Observation::Searched { folder, pattern } => {
            Cow::Owned(format!("{folder}{PATTERN_SIGN}{pattern}"))
        }
        _ => Cow::Borrowed(observation.path()),
    }
}

/// The observation of a row, see [`kind_of`] and [`row_path`].
fn observation(kind: u8, path: &str) -> Observation {
    if kind == LISTED
        && let Some((folder, pattern)) = path.split_once(PATTERN_SIGN)
    {
        return Observation::Searched {
            folder: folder.to_string(),
            pattern: pattern.to_string(),
        };
    }
    let path = path.to_string();
    match kind {
        LISTED => Observation::Listed(path),
        ABSENT => Observation::Absent(path),
        WRITTEN => Observation::Written(path),
        _ => Observation::Read(path),
    }
}

/// One row of [`Rows::seen`]: the kind, the number of the path and the number
/// of its digest.
type Seen = (u8, usize, usize);

/// A [`Seen`] row with its path and digest.
type Fact<'a> = (u8, &'a str, &'a str);

/// Rows of the tables as they are in a file. A row is referred to by its
/// number: its place in the table of the main file, continued by the lines of
/// the second file.
#[derive(Default, Serialize, Deserialize)]
struct Rows {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    digests: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    seen: Vec<Seen>,
    /// Sets of numbers of `seen`, see [`pack`]. Units that observed the same
    /// share one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sets: Vec<Vec<usize>>,
}

impl Rows {
    fn is_empty(&self) -> bool {
        // Every row of the other tables is there for a new set.
        self.sets.is_empty()
    }
}

/// A sorted set of numbers as `[gap, count, gap, count, ...]`: leave out `gap`
/// numbers, take the next `count`. Units mostly share long runs of numbers.
fn pack(mut numbers: Vec<usize>) -> Vec<usize> {
    numbers.sort_unstable();
    numbers.dedup();
    let mut packed: Vec<usize> = Vec::new();
    let mut end = 0;
    for number in numbers {
        match packed.last_mut() {
            Some(count) if number == end => *count += 1,
            _ => packed.extend([number - end, 1]),
        }
        end = number + 1;
    }
    packed
}

/// The numbers in a [`pack`]ed set that has a [`packed_end`].
fn unpack(packed: &[usize]) -> impl Iterator<Item = usize> {
    let (pairs, _) = packed.as_chunks();
    let mut end = 0;
    pairs.iter().flat_map(move |[gap, count]| {
        let start = end + gap;
        end = start + count;
        start..end
    })
}

/// The number after the last one in `packed`, `None` when it is no packed set.
fn packed_end(packed: &[usize]) -> Option<usize> {
    let (_, rest) = packed.as_chunks::<2>();
    let mut numbers = packed.iter();
    rest.is_empty()
        .then(|| numbers.try_fold(0_usize, |end, number| end.checked_add(*number)))?
}

/// Values that are kept once and have a number.
#[derive(Debug, Clone, Default)]
struct Table<T> {
    rows: Vec<T>,
    numbers: HashMap<T, usize>,
}

impl<T: Clone + Eq + Hash> Table<T> {
    fn push(&mut self, row: T) -> usize {
        let number = self.rows.len();
        self.numbers.insert(row.clone(), number);
        self.rows.push(row);
        number
    }

    /// The number of `row`, which is added when it is new.
    fn number<Q>(&mut self, row: &Q) -> usize
    where
        T: Borrow<Q>,
        Q: Eq + Hash + ToOwned<Owned = T> + ?Sized,
    {
        match self.numbers.get(row) {
            Some(number) => *number,
            None => self.push(row.to_owned()),
        }
    }

    /// The rows from number `first` on.
    fn since(&self, first: usize) -> Vec<T> {
        self.rows.iter().skip(first).cloned().collect()
    }
}

/// The tables of the main file and of the lines after it, see [`Rows`].
#[derive(Debug, Clone, Default)]
struct Tables {
    paths: Table<String>,
    digests: Table<String>,
    seen: Table<Seen>,
    sets: Table<Vec<usize>>,
}

impl Tables {
    /// Adds rows read from a file. Returns false and adds nothing when one of
    /// them refers to a row that does not exist.
    fn add(&mut self, rows: Rows) -> bool {
        let paths = self.paths.rows.len() + rows.paths.len();
        let digests = self.digests.rows.len() + rows.digests.len();
        let seen = self.seen.rows.len() + rows.seen.len();
        let mut new_seen = rows.seen.iter();
        let mut new_sets = rows.sets.iter();
        let fits = new_seen
            .all(|(kind, path, digest)| *kind <= WRITTEN && *path < paths && *digest < digests)
            && new_sets.all(|set| packed_end(set).is_some_and(|end| end <= seen));
        if fits {
            rows.paths.into_iter().for_each(|row| {
                self.paths.push(row);
            });
            rows.digests.into_iter().for_each(|row| {
                self.digests.push(row);
            });
            rows.seen.into_iter().for_each(|row| {
                self.seen.push(row);
            });
            rows.sets.into_iter().for_each(|row| {
                self.sets.push(row);
            });
        }
        fits
    }

    /// The number of rows in each table, for [`Tables::since`].
    fn sizes(&self) -> [usize; 4] {
        [
            self.paths.rows.len(),
            self.digests.rows.len(),
            self.seen.rows.len(),
            self.sets.rows.len(),
        ]
    }

    /// The rows added since the tables had `sizes`.
    fn since(&self, sizes: [usize; 4]) -> Rows {
        let [paths, digests, seen, sets] = sizes;
        Rows {
            paths: self.paths.since(paths),
            digests: self.digests.since(digests),
            seen: self.seen.since(seen),
            sets: self.sets.since(sets),
        }
    }

    /// The row `number` of `seen`.
    fn fact(&self, number: usize) -> Option<Fact<'_>> {
        let (kind, path, digest) = *self.seen.rows.get(number)?;
        let path = self.paths.rows.get(path)?;
        Some((kind, path, self.digests.rows.get(digest)?))
    }

    /// The rows of `seen` in the set `number`. [`Tables::add`] made sure that
    /// all of them exist.
    fn facts(&self, number: usize) -> impl Iterator<Item = Fact<'_>> {
        let set = self.sets.rows.get(number);
        unpack(set.map(Vec::as_slice).unwrap_or_default()).filter_map(|number| self.fact(number))
    }

    /// The number of the set of `facts`; what is new is added.
    fn set<'a>(&mut self, facts: impl Iterator<Item = Fact<'a>>) -> usize {
        let mut numbers = Vec::new();
        let mut next = 0;
        for fact in facts {
            // Units mostly observe the same files in the same order, so the
            // next number is usually right and saves three look-ups.
            if self.fact(next) != Some(fact) {
                let (kind, path, digest) = fact;
                let seen = (kind, self.paths.number(path), self.digests.number(digest));
                next = self.seen.number(&seen);
            }
            numbers.push(next);
            next += 1;
        }
        self.sets.number(pack(numbers).as_slice())
    }

    /// The number of the set of `observations`; what is new is added.
    fn set_of(&mut self, observations: &Observations) -> usize {
        let paths: Vec<Cow<'_, str>> = observations.keys().map(row_path).collect();
        let facts = observations.iter().zip(&paths);
        self.set(facts.map(|((observation, digest), path)| {
            (kind_of(observation), path.as_ref(), digest.as_str())
        }))
    }

    /// The observations in the set `number`. `shared` holds those built so far.
    fn observations(
        &self,
        number: usize,
        shared: &mut HashMap<usize, Observations>,
    ) -> Observations {
        let built = shared.entry(number).or_insert_with(|| {
            self.facts(number)
                .map(|(kind, path, digest)| (observation(kind, path), digest.to_string()))
                .collect()
        });
        built.clone()
    }
}

/// The version of the rules that find a clash (1: opening an existing folder
/// with write rights is no write, GitHub #68; 2: a mark says whether the unit had
/// a call of its own, GitHub #71).
pub const CLASH_RULE: u8 = 2;

/// Why a unit is marked serial. A mark of phase 1.13 or older has none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SerialCause {
    /// The unit and another one used the same path at the same time, and at
    /// least one of them wrote it.
    Clash {
        /// The path as in an [`Observation`]: repository-relative, or absolute
        /// behind [`crate::select::trace::ABS_PREFIX`].
        path: String,
        kind: ClashKind,
        /// The [`CLASH_RULE`] that found the clash; 0 in an older mark.
        #[serde(default)]
        rule: u8,
        /// The clash was found while the unit ran in a call of its own. A mark
        /// of a rule before 2 does not know.
        #[serde(default)]
        own_call: bool,
        /// The other paths the unit clashed on in the same run.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        more: Vec<OtherClash>,
    },
    /// The unit failed beside other units and passed alone.
    FailedBesideOthers,
}

/// One path of a [`SerialCause::Clash`]; its fields are those of the variant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtherClash {
    pub path: String,
    pub kind: ClashKind,
}

/// What a unit did with the path of a [`SerialCause::Clash`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClashKind {
    Wrote,
    Read,
    /// It looked for the path while it was missing.
    LookedFor,
    /// It listed the path or its folder.
    Listed,
}

/// What the store knows.
#[derive(Debug, Clone, Default, PartialEq)]
struct Contents {
    records: BTreeMap<String, PassRecord>,
    /// The programs of the passes in `records`, for the Rust units that have one.
    programs: BTreeMap<String, ProgramPass>,
    /// Units whose last recorded result was a failure.
    failed: BTreeSet<String>,
    /// Units that must run one at a time (after parallel batches) because they
    /// clashed with another unit.
    serial: BTreeSet<String>,
    /// Why, for the units in `serial` where it is known.
    serial_causes: BTreeMap<String, SerialCause>,
    /// Environment digest -> variables, kept once per digest in use (T-340).
    envs: BTreeMap<String, EnvVars>,
    /// Environment digest -> the text of its `PATH`, kept as long as `envs`.
    env_paths: BTreeMap<String, String>,
    /// The last answer of every project's runner, by [`list_key`] (DEC-081).
    lists: BTreeMap<String, TestList>,
    /// Unit id -> how long its last passes took, in seconds, newest last (T-506).
    seconds: BTreeMap<String, Vec<f64>>,
    /// How long the last full runs took, newest last (T-506).
    run_times: Vec<RunTimes>,
}

impl Contents {
    /// Sets the record of `unit`. The program of its last pass goes with that pass.
    fn set_unit(&mut self, unit: &str, record: Option<PassRecord>) {
        self.programs.remove(unit);
        match record {
            Some(record) => {
                self.records.insert(unit.to_string(), record);
                self.failed.remove(unit);
            }
            None => {
                self.records.remove(unit);
                self.failed.insert(unit.to_string());
            }
        }
    }

    fn set_serial(&mut self, unit: &str, on: bool, cause: Option<SerialCause>) {
        if on {
            self.serial.insert(unit.to_string());
        } else {
            self.serial.remove(unit);
        }
        match cause.filter(|_| on) {
            Some(cause) => {
                self.serial_causes.insert(unit.to_string(), cause);
            }
            None => {
                self.serial_causes.remove(unit);
            }
        }
    }

    fn apply(&mut self, pending: &Pending) {
        for (unit, record) in &pending.units {
            self.set_unit(unit, record.clone());
        }
        self.programs.extend(pending.programs.clone());
        for (unit, (on, cause)) in &pending.serial {
            self.set_serial(unit, *on, cause.clone());
        }
        self.envs.extend(pending.envs.clone());
        self.env_paths.extend(pending.env_paths.clone());
        self.lists.extend(pending.lists.clone());
        for (unit, times) in &pending.seconds {
            for &seconds in times {
                push_seconds(&mut self.seconds, unit, seconds);
            }
        }
        for &times in &pending.run_times {
            push_run_times(&mut self.run_times, times);
        }
        self.prune_envs();
        self.prune_seconds();
    }

    /// Drops every environment that no traced record refers to.
    fn prune_envs(&mut self) {
        if self.envs.is_empty() {
            return;
        }
        let used: BTreeSet<&str> = self
            .records
            .values()
            .filter_map(|record| record.trace.as_ref())
            .map(|traced| traced.env.as_str())
            .filter(|digest| !digest.is_empty())
            .collect();
        self.envs.retain(|digest, _| used.contains(digest.as_str()));
        let envs = &self.envs;
        self.env_paths.retain(|digest, _| envs.contains_key(digest));
    }

    /// Drops pass times of units that have neither a pass nor a failure record
    /// in the store.
    fn prune_seconds(&mut self) {
        let records = &self.records;
        let failed = &self.failed;
        self.seconds
            .retain(|unit, _| records.contains_key(unit) || failed.contains(unit));
    }
}

/// What changed since the store was last loaded or written.
#[derive(Debug, Clone, Default, PartialEq)]
struct Pending {
    /// Records set (`Some`) or removed by a failure (`None`).
    units: BTreeMap<String, Option<PassRecord>>,
    /// The programs of the records that `units` sets.
    programs: BTreeMap<String, ProgramPass>,
    /// Serial marks set (`true`, with the cause) or cleared (`false`).
    serial: BTreeMap<String, (bool, Option<SerialCause>)>,
    /// Environments; only those a record refers to are written.
    envs: BTreeMap<String, EnvVars>,
    env_paths: BTreeMap<String, String>,
    lists: BTreeMap<String, TestList>,
    /// New pass times recorded since the last load or save, newest last.
    seconds: BTreeMap<String, Vec<f64>>,
    /// New full run times recorded since the last load or save, newest last.
    run_times: Vec<RunTimes>,
}

/// The two files as a store last read or wrote them.
#[derive(Debug, Clone, Default)]
struct Files {
    /// Id and length of the main file; `None` when there is none of
    /// [`STORE_VERSION`].
    main: Option<(String, u64)>,
    /// Length of the usable part of the second file, 0 when none belongs to
    /// the main file.
    added: u64,
    tables: Tables,
    /// The environments in the files, also those no record refers to now.
    envs: BTreeMap<String, EnvVars>,
    env_paths: BTreeMap<String, String>,
    /// The unit pass times in the files, before applying pending changes.
    seconds: BTreeMap<String, Vec<f64>>,
    /// The full run times in the files, before applying pending changes.
    run_times: Vec<RunTimes>,
}

impl Files {
    /// Applies `bytes`, the second file from [`Files::added`] on, to
    /// `contents`. Stops at the first line that is not complete: it and
    /// everything after it come from one interrupted write, because every write
    /// first cuts the file off there ([`Files::append`]).
    fn read_lines(&mut self, bytes: &[u8], contents: &mut Contents) {
        let mut lines = bytes;
        if self.added == 0 {
            let main = self.main.as_ref();
            let Some(rest) = main.and_then(|(id, _)| after_header(bytes, id)) else {
                return;
            };
            self.added = length(bytes) - length(rest);
            lines = rest;
        }
        for (line, length) in lines_in(lines) {
            if !self.apply(line, contents) {
                break;
            }
            self.added += length;
        }
        contents.envs.extend(self.envs.clone());
        contents.env_paths.extend(self.env_paths.clone());
        contents.seconds = self.seconds.clone();
        contents.run_times = self.run_times.clone();
        contents.prune_envs();
        contents.prune_seconds();
    }

    /// Applies one line. Returns false and changes nothing when it refers to a
    /// row that does not exist.
    fn apply(&mut self, line: Line, contents: &mut Contents) -> bool {
        let sets = self.tables.sets.rows.len() + line.tables.sets.len();
        if let Change::Pass { record, .. } = &line.change
            && !record.fits(sets)
        {
            return false;
        }
        if !self.tables.add(line.tables) {
            return false;
        }
        match line.change {
            Change::Pass { unit, mut record } => {
                let mut shared = HashMap::new();
                let program = record.take_program(&self.tables, &mut shared);
                let record = record.into_record(&self.tables, &mut shared);
                contents.set_unit(&unit, Some(record));
                contents.programs.extend(program.map(|it| (unit, it)));
            }
            Change::Fail { unit } => contents.set_unit(&unit, None),
            Change::Serial { unit, on, cause } => contents.set_serial(&unit, on, cause),
            Change::Env { digest, vars, path } => {
                if let Some(path) = path {
                    self.env_paths.insert(digest.clone(), path);
                }
                self.envs.insert(digest, vars);
            }
            Change::List { key, list } => {
                contents.lists.insert(key, list);
            }
            Change::Seconds { unit, seconds } => {
                push_seconds(&mut self.seconds, &unit, seconds);
            }
            Change::RunTime { times } => {
                push_run_times(&mut self.run_times, times);
            }
        }
        true
    }

    /// Appends `lines` to the second file `path`, or starts it when there is
    /// none for the main file `id`.
    fn append(&mut self, path: &Path, id: &str, lines: &str) -> Result<(), PhaseError> {
        if self.added == 0 {
            let mut text = to_line(&Header {
                version: STORE_VERSION,
                id: id.to_string(),
            })?;
            text.push_str(lines);
            write_atomic_str(path, &text)?;
            self.added = length(text.as_bytes());
            return Ok(());
        }
        let mut file = OpenOptions::new().write(true).open(path)?;
        // Without what an interrupted write left behind.
        file.set_len(self.added)?;
        file.seek(SeekFrom::End(0))?;
        file.write_all(lines.as_bytes())?;
        file.sync_data()?;
        self.added += length(lines.as_bytes());
        Ok(())
    }
}

/// The second file of the store with the main file `path`.
fn added_path(path: &Path) -> PathBuf {
    path.with_extension(ADDED_EXTENSION)
}

fn length(bytes: &[u8]) -> u64 {
    bytes.len() as u64
}

/// `value` as one line of JSON.
fn to_line(value: &impl Serialize) -> Result<String, PhaseError> {
    let mut line = serde_json::to_string(value).map_err(|err| {
        PhaseError::command_failed(format!("cannot serialize the pass store: {err}"))
    })?;
    line.push('\n');
    Ok(line)
}

/// The lines of a second file after its header, `None` when it does not belong
/// to the main file `id`.
fn after_header<'a>(bytes: &'a [u8], id: &str) -> Option<&'a [u8]> {
    let end = bytes.iter().position(|byte| *byte == b'\n')?;
    let (header, lines) = bytes.split_at(end + 1);
    let header: Header = serde_json::from_slice(header).ok()?;
    (header.version == STORE_VERSION && header.id == id).then_some(lines)
}

/// The lines in `bytes` with their lengths, up to the first one that is cut
/// off or not readable.
fn lines_in(bytes: &[u8]) -> impl Iterator<Item = (Line, u64)> {
    bytes
        .split_inclusive(|byte| *byte == b'\n')
        .take_while(|line| line.ends_with(b"\n"))
        .map_while(|line| Some((serde_json::from_slice(line).ok()?, length(line))))
}

/// Reads both files of the store at `path`. A missing or corrupt main file
/// gives an empty store.
fn read_files(path: &Path) -> Result<(Contents, Files), PhaseError> {
    // The second file first. When another run writes the main file in between,
    // the new one has all lines that were read here, and their id does not fit
    // it. The other way round, those lines would be missing.
    let added = read_from(&added_path(path), 0)?.unwrap_or_default();
    let main = read_from(path, 0)?.unwrap_or_default();
    let (mut contents, mut files) = read_main(&main).unwrap_or_default();
    files.read_lines(&added, &mut contents);
    Ok((contents, files))
}

/// Reads the text of a main file, also of [`OLD_VERSION`]. `None` when it is
/// corrupt or has another version: starting over only selects more units.
fn read_main(bytes: &[u8]) -> Option<(Contents, Files)> {
    let main = match serde_json::from_slice::<MainFile>(bytes) {
        Ok(main) if main.version == STORE_VERSION => main,
        _ => {
            let old: OldFile = serde_json::from_slice(bytes).ok()?;
            let contents = Contents {
                records: old.units,
                programs: BTreeMap::new(),
                failed: old.failed,
                serial: old.serial,
                serial_causes: BTreeMap::new(),
                envs: old.envs,
                env_paths: BTreeMap::new(),
                lists: old.lists,
                seconds: BTreeMap::new(),
                run_times: Vec::new(),
            };
            return (old.version == OLD_VERSION).then(|| (contents, Files::default()));
        }
    };
    let mut files = Files {
        main: Some((main.id, length(bytes))),
        envs: main.envs,
        env_paths: main.env_paths,
        seconds: main.seconds,
        run_times: main.run_times,
        ..Files::default()
    };
    let sets = main.tables.sets.len();
    if !files.tables.add(main.tables) || !main.units.values().all(|entry| entry.fits(sets)) {
        return None;
    }
    let mut shared = HashMap::new();
    let mut records = BTreeMap::new();
    let mut programs = BTreeMap::new();
    for (unit, mut entry) in main.units {
        let program = entry.take_program(&files.tables, &mut shared);
        programs.extend(program.map(|it| (unit.clone(), it)));
        records.insert(unit, entry.into_record(&files.tables, &mut shared));
    }
    let mut contents = Contents {
        records,
        programs,
        failed: main.failed,
        serial: main.serial,
        serial_causes: main.serial_causes,
        envs: files.envs.clone(),
        env_paths: files.env_paths.clone(),
        lists: main.lists,
        seconds: files.seconds.clone(),
        run_times: files.run_times.clone(),
    };
    contents.prune_seconds();
    Some((contents, files))
}

/// The bytes of the file at `path` from `start` on, `None` when it is missing
/// or shorter.
fn read_from(path: &Path, start: u64) -> Result<Option<Vec<u8>>, PhaseError> {
    let Some(mut file) = open(path)? else {
        return Ok(None);
    };
    if file.metadata()?.len() < start {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

fn open(path: &Path) -> Result<Option<File>, PhaseError> {
    match File::open(path) {
        Ok(file) => Ok(Some(file)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

/// Id and length of the main file at `path`, as in [`Files::main`], from its
/// start only. `None` when phase did not write it in this form.
fn main_on_disk(path: &Path) -> Result<Option<(String, u64)>, PhaseError> {
    let Some(file) = open(path)? else {
        return Ok(None);
    };
    let length = file.metadata()?.len();
    let mut start = Vec::new();
    file.take(ID_WITHIN).read_to_end(&mut start)?;
    let start = String::from_utf8_lossy(&start);
    let id = start
        .strip_prefix(&format!(r#"{{"version":{STORE_VERSION},"id":""#))
        .and_then(|rest| rest.split_once('"'));
    Ok(id.map(|(id, _)| (id.to_string(), length)))
}

/// The pass records of every unit, loaded from and saved to two files (see the
/// module documentation).
#[derive(Debug, Clone)]
pub struct PassStore {
    path: PathBuf,
    contents: Contents,
    pending: Pending,
    files: Files,
}

/// Two stores are equal when they know the same; how their files number it does
/// not matter.
impl PartialEq for PassStore {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path && self.contents == other.contents && self.pending == other.pending
    }
}

impl PassStore {
    /// `<phase_dir>/test-select/passes.json`.
    pub fn path_in(phase_dir: &Path) -> PathBuf {
        phase_dir.join(STORE_DIR).join(STORE_FILE)
    }

    /// An empty store that saves to `path`.
    pub fn empty(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            contents: Contents::default(),
            pending: Pending::default(),
            files: Files::default(),
        }
    }

    /// Loads the store of the phase directory `phase_dir`.
    pub fn load(phase_dir: &Path) -> Result<Self, PhaseError> {
        Self::load_file(Self::path_in(phase_dir))
    }

    /// Loads the store with the main file `path`. A missing or corrupt file
    /// gives an empty store; any other read failure is an error.
    pub fn load_file(path: impl Into<PathBuf>) -> Result<Self, PhaseError> {
        let path = path.into();
        let (contents, files) = read_files(&path)?;
        Ok(Self {
            path,
            contents,
            pending: Pending::default(),
            files,
        })
    }

    /// The main file of this store.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The pass record of unit `id`.
    pub fn get(&self, id: &str) -> Option<&PassRecord> {
        self.contents.records.get(id)
    }

    /// What unit `id` ran at the pass that [`PassStore::get`] gives. `None` for a
    /// unit of another stack, and when it is not known.
    pub fn program(&self, id: &str) -> Option<&ProgramPass> {
        self.contents.programs.get(id)
    }

    /// Every record, sorted by unit id.
    pub fn records(&self) -> &BTreeMap<String, PassRecord> {
        &self.contents.records
    }

    /// Number of recorded units.
    pub fn len(&self) -> usize {
        self.contents.records.len()
    }

    /// True when unit `id` failed its last recorded run.
    pub fn is_failed(&self, id: &str) -> bool {
        self.contents.failed.contains(id)
    }

    /// Units whose last recorded result was a failure, sorted by unit id.
    pub fn failed(&self) -> &BTreeSet<String> {
        &self.contents.failed
    }

    /// True when unit `id` is marked serial (runs one at a time after parallel
    /// batches).
    pub fn is_serial(&self, id: &str) -> bool {
        self.contents.serial.contains(id)
    }

    /// Why unit `id` is marked serial. `None` when it is not marked, or when an
    /// older phase marked it without a cause.
    pub fn serial_cause(&self, id: &str) -> Option<&SerialCause> {
        self.contents.serial_causes.get(id)
    }

    /// Units marked serial, sorted by unit id.
    pub fn serial(&self) -> &BTreeSet<String> {
        &self.contents.serial
    }

    /// The stored variable name -> value-hash map for environment digest
    /// `digest`, when recorded (T-340).
    pub fn env(&self, digest: &str) -> Option<&BTreeMap<String, String>> {
        self.contents.envs.get(digest)
    }

    /// The text of `PATH` in the environment with digest `digest`. `None` when it
    /// had none or an older phase recorded it (T-496).
    pub fn env_path(&self, digest: &str) -> Option<&str> {
        self.contents.env_paths.get(digest).map(String::as_str)
    }

    /// Every stored environment map, keyed by environment digest.
    pub fn envs(&self) -> &BTreeMap<String, BTreeMap<String, String>> {
        &self.contents.envs
    }

    /// Stores the variable value-hash map for `snapshot.digest` so a future
    /// environment change can name which variables differed (T-340). The only raw
    /// value is that of `PATH` (T-496). Digests that no record references are pruned when records
    /// change and when saving.
    pub fn record_env(&mut self, snapshot: &EnvSnapshot) {
        if snapshot.digest.is_empty() {
            return;
        }
        for envs in [&mut self.contents.envs, &mut self.pending.envs] {
            if envs.get(&snapshot.digest) != Some(&snapshot.vars) {
                envs.insert(snapshot.digest.clone(), snapshot.vars.clone());
            }
        }
        if let Some(path) = &snapshot.path {
            for paths in [&mut self.contents.env_paths, &mut self.pending.env_paths] {
                paths.insert(snapshot.digest.clone(), path.clone());
            }
        }
    }

    /// The last answer of the runner of the `stack` project in `project_dir`
    /// about its test files, `None` when it never answered (DEC-081).
    pub fn test_list(&self, stack: Stack, project_dir: &str) -> Option<&TestList> {
        self.contents.lists.get(&list_key(stack, project_dir))
    }

    /// Records the answer of the runner of the `stack` project in
    /// `project_dir`, in place of its last one.
    pub fn record_test_list(&mut self, stack: Stack, project_dir: &str, list: TestList) {
        let key = list_key(stack, project_dir);
        self.contents.lists.insert(key.clone(), list.clone());
        self.pending.lists.insert(key, list);
    }

    /// The recorded durations of unit `id`'s last passes (up to 5, newest
    /// last), empty when none were recorded (T-506).
    pub fn seconds(&self, id: &str) -> &[f64] {
        self.contents
            .seconds
            .get(id)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// The usual duration of unit `id` in seconds: the median of its recorded
    /// pass times, `None` when none were recorded (T-506).
    pub fn usual_seconds(&self, id: &str) -> Option<f64> {
        let mut values: Vec<f64> = self
            .contents
            .seconds
            .get(id)?
            .iter()
            .copied()
            .filter(|seconds| is_valid_seconds(*seconds))
            .collect();
        if values.is_empty() {
            return None;
        }
        values.sort_by(f64::total_cmp);
        let mid = values.len() / 2;
        if values.len().is_multiple_of(2) {
            Some((values[mid - 1] + values[mid]) / 2.0)
        } else {
            Some(values[mid])
        }
    }

    /// Records how long a passing run of unit `id` took, in seconds (T-506).
    /// Keeps the last 5 values, newest last. Ignores values that are not finite
    /// or not above 0.
    pub fn record_seconds(&mut self, id: &str, seconds: f64) {
        if !is_valid_seconds(seconds) {
            return;
        }
        push_seconds(&mut self.contents.seconds, id, seconds);
        push_seconds(&mut self.pending.seconds, id, seconds);
    }

    /// How long the last full runs took, up to 5 entries, newest last (T-506).
    pub fn run_times(&self) -> &[RunTimes] {
        &self.contents.run_times
    }

    /// Records how long one full run took compared to its raw estimate (T-506).
    /// Keeps the last 5 entries, newest last. Ignores entries with non-finite
    /// values, non-positive `raw_seconds` or `actual_seconds`, or negative
    /// `prepare_seconds`.
    pub fn record_run_times(&mut self, times: RunTimes) {
        if !is_valid_run_times(&times) {
            return;
        }
        push_run_times(&mut self.contents.run_times, times);
        push_run_times(&mut self.pending.run_times, times);
    }

    /// True when no unit has a pass, failure or serial record.
    pub fn is_empty(&self) -> bool {
        let Contents {
            records,
            failed,
            serial,
            ..
        } = &self.contents;
        records.is_empty() && failed.is_empty() && serial.is_empty()
    }

    /// True when records, serial flags, environment maps or answers of runners
    /// changed since the last load or save.
    pub fn is_dirty(&self) -> bool {
        self.pending != Pending::default()
    }

    /// Marks unit `id` as serial so future runs execute it one at a time.
    /// The mark has no cause, see [`PassStore::mark_serial_because`].
    pub fn mark_serial(&mut self, id: &str) {
        self.set_serial(id, None);
    }

    /// Marks unit `id` as serial and keeps `cause`.
    pub fn mark_serial_because(&mut self, id: &str, cause: SerialCause) {
        self.set_serial(id, Some(cause));
    }

    fn set_serial(&mut self, id: &str, cause: Option<SerialCause>) {
        self.contents.set_serial(id, true, cause.clone());
        self.pending.serial.insert(id.to_string(), (true, cause));
    }

    /// Clears the serial mark for unit `id`, if it was marked serial.
    pub fn clear_serial(&mut self, id: &str) {
        if self.is_serial(id) {
            self.contents.set_serial(id, false, None);
            self.pending.serial.insert(id.to_string(), (false, None));
        }
    }

    /// Records that unit `id` passed. If its recorded observations changed
    /// since the previous traced pass, any serial mark for the unit is cleared.
    pub fn record_pass(&mut self, id: &str, record: PassRecord) {
        if observations_changed(self.get(id), &record) {
            self.clear_serial(id);
        }
        self.set_unit(id, Some(record));
    }

    /// Records what unit `id` ran at its last pass, whose record is there already.
    /// The next record of the unit drops it again.
    pub fn record_program(&mut self, id: &str, program: ProgramPass) {
        let Some(record) = self.contents.records.get(id) else {
            return;
        };
        // The record may have been written already, and a program is written with it.
        let record = Some(record.clone());
        self.pending.units.insert(id.to_string(), record);
        for programs in [&mut self.contents.programs, &mut self.pending.programs] {
            programs.insert(id.to_string(), program.clone());
        }
    }

    /// Records that unit `id` failed: its pass record is removed and its id is
    /// added to the failed set.
    pub fn record_fail(&mut self, id: &str) {
        self.set_unit(id, None);
    }

    fn set_unit(&mut self, id: &str, record: Option<PassRecord>) {
        self.contents.set_unit(id, record.clone());
        self.pending.units.insert(id.to_string(), record);
        self.pending.programs.remove(id);
        self.contents.prune_envs();
    }

    /// Records the result of the unit of `choice`: a pass at commit `sha`
    /// and time `at` stores its inputs and digest, a failure removes them.
    pub fn record_result(&mut self, choice: &Choice, passed: bool, sha: &str, at: &str) {
        if passed {
            self.record_pass(&choice.id, PassRecord::from_choice(choice, sha, at));
        } else {
            self.record_fail(&choice.id);
        }
    }

    /// Records the result of a traced unit run: a pass stores its traced
    /// observations, environment digest and resolved static dependencies
    /// (marking it untraceable when the trace does not contain the unit
    /// itself); a failure removes its pass record and adds it to the failed
    /// set.
    pub fn record_traced_result(
        &mut self,
        input: TracedPassInput<'_>,
        passed: bool,
        sha: &str,
        at: &str,
    ) {
        if passed {
            let id = input.unit.id.clone();
            self.record_pass(&id, PassRecord::from_traced(input, sha, at));
        } else {
            self.record_fail(&input.unit.id);
        }
    }

    /// Adds the changes to the second file, for a save while a run goes on. The
    /// main file is written instead when there is none yet, and when the
    /// second file would be larger than a quarter of it.
    pub fn add(&mut self) -> Result<(), PhaseError> {
        if self.is_dirty() {
            self.write(false)?;
        }
        Ok(())
    }

    /// Writes the main file with all changes, for the end of a run.
    pub fn save(&mut self) -> Result<(), PhaseError> {
        self.write(true)
    }

    /// Writes the changes. What other runs wrote is read first and only the
    /// units this store changed are applied to it, so a concurrent run in
    /// another worktree keeps its records.
    fn write(&mut self, at_end: bool) -> Result<(), PhaseError> {
        let lock = self.path.with_extension(LOCK_EXTENSION);
        let _lock = FileLock::acquire_with_timeout(lock, LOCK_TIMEOUT)?;
        // `self.files` stays empty when a step fails, so the next write reads
        // both files again.
        let mut files = self.catch_up()?;
        self.contents.prune_seconds();
        let lines = self.pending_lines(&mut files)?;
        let added = files.added + length(lines.as_bytes());
        match files.main.clone() {
            Some((id, main)) if added <= main / ADDED_FRACTION && !(at_end && added > 0) => {
                if !lines.is_empty() {
                    files.append(&added_path(&self.path), &id, &lines)?;
                }
            }
            _ => files = self.write_main()?,
        }
        self.files = files;
        self.pending = Pending::default();
        Ok(())
    }

    /// Reads what other runs wrote since this store last read or wrote the
    /// files, and returns them as they are now. Needs the lock.
    fn catch_up(&mut self) -> Result<Files, PhaseError> {
        let mut files = mem::take(&mut self.files);
        let is_same_main = files.main.is_some() && files.main == main_on_disk(&self.path)?;
        let news = if !is_same_main {
            None
        } else if files.added == 0 {
            Some(read_from(&added_path(&self.path), 0)?.unwrap_or_default())
        } else {
            read_from(&added_path(&self.path), files.added)?
        };
        match news {
            Some(news) if news.is_empty() => return Ok(files),
            Some(news) => files.read_lines(&news, &mut self.contents),
            None => (self.contents, files) = read_files(&self.path)?,
        }
        self.contents.apply(&self.pending);
        Ok(files)
    }

    /// The changes as lines of the second file. The rows they add are added to
    /// `files`.
    fn pending_lines(&self, files: &mut Files) -> Result<String, PhaseError> {
        let mut lines = String::new();
        let mut push = |tables: Rows, change: Change| -> Result<(), PhaseError> {
            lines.push_str(&to_line(&Line { tables, change })?);
            Ok(())
        };
        for (digest, vars) in &self.pending.envs {
            let path = self.pending.env_paths.get(digest);
            let is_known = files.envs.get(digest) == Some(vars)
                && (path.is_none() || files.env_paths.get(digest) == path);
            if self.contents.envs.contains_key(digest) && !is_known {
                files.envs.insert(digest.clone(), vars.clone());
                if let Some(path) = path {
                    files.env_paths.insert(digest.clone(), path.clone());
                }
                let (digest, vars, path) = (digest.clone(), vars.clone(), path.cloned());
                push(Rows::default(), Change::Env { digest, vars, path })?;
            }
        }
        for (unit, record) in &self.pending.units {
            let unit = unit.clone();
            let sizes = files.tables.sizes();
            let change = match record {
                Some(record) => {
                    let program = self.pending.programs.get(&unit);
                    let record = Entry::new(record, program, &mut files.tables);
                    Change::Pass { unit, record }
                }
                None => Change::Fail { unit },
            };
            push(files.tables.since(sizes), change)?;
        }
        for (unit, (on, cause)) in &self.pending.serial {
            let (unit, on, cause) = (unit.clone(), *on, cause.clone());
            push(Rows::default(), Change::Serial { unit, on, cause })?;
        }
        for (key, list) in &self.pending.lists {
            let (key, list) = (key.clone(), list.clone());
            push(Rows::default(), Change::List { key, list })?;
        }
        for (unit, times) in &self.pending.seconds {
            if self.contents.seconds.contains_key(unit) {
                for &seconds in times {
                    push_seconds(&mut files.seconds, unit, seconds);
                    push(
                        Rows::default(),
                        Change::Seconds {
                            unit: unit.clone(),
                            seconds,
                        },
                    )?;
                }
            }
        }
        for &times in &self.pending.run_times {
            push_run_times(&mut files.run_times, times);
            push(Rows::default(), Change::RunTime { times })?;
        }
        Ok(lines)
    }

    /// Writes a new main file with everything this store knows, and only the
    /// rows that its records use.
    fn write_main(&mut self) -> Result<Files, PhaseError> {
        self.contents.prune_envs();
        self.contents.prune_seconds();
        let contents = &self.contents;
        let mut tables = Tables::default();
        let units = contents.records.iter();
        let units = units
            .map(|(unit, record)| {
                let program = contents.programs.get(unit);
                (unit.clone(), Entry::new(record, program, &mut tables))
            })
            .collect();
        // Only one run at a time writes, and no write takes less than a
        // microsecond, so this is unique.
        let now = Utc::now().timestamp_micros();
        let id = format!("{:x}-{now:x}", std::process::id());
        let text = to_line(&MainFile {
            version: STORE_VERSION,
            id: id.clone(),
            tables: tables.since([0; 4]),
            units,
            failed: contents.failed.clone(),
            serial: contents.serial.clone(),
            serial_causes: contents.serial_causes.clone(),
            envs: contents.envs.clone(),
            env_paths: contents.env_paths.clone(),
            lists: contents.lists.clone(),
            seconds: contents.seconds.clone(),
            run_times: contents.run_times.clone(),
        })?;
        write_atomic_str(&self.path, &text)?;
        // Its lines are in the main file now. One that cannot be removed is
        // ignored because of its id, and replaced by the next line.
        let _ = fs::remove_file(added_path(&self.path));
        Ok(Files {
            main: Some((id, length(text.as_bytes()))),
            added: 0,
            tables,
            envs: contents.envs.clone(),
            env_paths: contents.env_paths.clone(),
            seconds: contents.seconds.clone(),
            run_times: contents.run_times.clone(),
        })
    }
}

/// True when both `old` and `new` carry traced observations and the set of
/// observed paths/kinds changed. What `ignore` left out of one of them does not
/// count in the other either.
fn observations_changed(old: Option<&PassRecord>, new: &PassRecord) -> bool {
    let Some(old_trace) = old.and_then(|record| record.trace.as_ref()) else {
        return false;
    };
    let Some(new_trace) = new.trace.as_ref() else {
        return false;
    };
    if old_trace.ignored == new_trace.ignored {
        return !old_trace
            .observations
            .keys()
            .eq(new_trace.observations.keys());
    }
    let ignored: Vec<String> = old_trace
        .ignored
        .union(&new_trace.ignored)
        .cloned()
        .collect();
    let counts =
        |observation: &&Observation| ignoring_entry(observation.path(), &ignored).is_none();
    !old_trace
        .observations
        .keys()
        .filter(counts)
        .eq(new_trace.observations.keys().filter(counts))
}

/// The current time as RFC 3339 in UTC, seconds precision, for [`PassRecord::at`].
pub fn timestamp_now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}
