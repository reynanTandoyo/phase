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
//! The file is written through [`crate::atomic`]. A missing or unreadable
//! (corrupt) file counts as an empty store: every unit is then selected,
//! which is always safe.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use crate::atomic::write_atomic_str;
use crate::error::PhaseError;
use crate::git::Repo;
use crate::select::engine::{
    Choice, MISSING_SELF_REASON, digest, static_deps, trace_contains_unit,
};
use crate::select::files::FileUniverse;
use crate::select::trace::{EnvSnapshot, Observation};
use crate::select::{Stack, TestUnit};

/// Directory of the store inside the phase directory.
pub const STORE_DIR: &str = "test-select";
/// File name of the store.
pub const STORE_FILE: &str = "passes.json";
/// Format version written into the file (v3: content hashes on non-tracked
/// file digests, M28).
pub const STORE_VERSION: u32 = 3;

/// Untraceable reason recorded when a unit fails alone under the tracer but
/// passes when run without the tracer (M25, T-216, DEC-045).
pub const TRACER_ONLY_FAILURE_REASON: &str = "fails only under the tracer";

/// The traced observations and environment of one passing run (M25, T-199).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TracedPass {
    /// Every normalized observation and its digest at the pass.
    #[serde(default, with = "observation_map")]
    pub observations: BTreeMap<Observation, String>,
    /// The environment digest at the pass (from [`crate::select::trace::env_digest`]).
    #[serde(default)]
    pub env: String,
    /// Why this trace cannot be trusted to skip future runs, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untraceable: Option<String>,
    /// The version of phase whose tracer the unit failed under, written only
    /// with [`TRACER_ONLY_FAILURE_REASON`] (T-348). `None` in older records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase_version: Option<String>,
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

/// What was recorded when a unit last passed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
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
                observations: input.observations,
                env: input.env,
                untraceable,
                phase_version,
            }),
            at: at.to_string(),
            sha: sha.to_string(),
        }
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
    /// The store without its pass records, which are the bulk of it.
    #[derive(Deserialize)]
    struct Lists {
        version: u32,
        #[serde(default)]
        lists: BTreeMap<String, TestList>,
    }
    let lists = Repo::discover(root)
        .ok()
        .and_then(|repo| fs::read_to_string(PassStore::path_in(&repo.phase_dir())).ok())
        .and_then(|text| serde_json::from_str::<Lists>(&text).ok())
        .filter(|file| file.version == STORE_VERSION)
        .map(|file| file.lists)
        .unwrap_or_default();
    let prefix = list_key(stack, "");
    lists
        .into_iter()
        .filter_map(|(key, list)| Some((key.strip_prefix(&prefix)?.to_string(), list.files)))
        .collect()
}

/// Serializes `BTreeMap<Observation, String>` as a JSON array of
/// `{ "observation": ..., "digest": ... }` entries, because `serde_json`
/// requires JSON object keys to be strings.
mod observation_map {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use crate::select::trace::Observation;

    #[derive(Serialize, Deserialize)]
    struct Entry {
        observation: Observation,
        digest: String,
    }

    pub fn serialize<S>(
        map: &BTreeMap<Observation, String>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let entries: Vec<Entry> = map
            .iter()
            .map(|(observation, digest)| Entry {
                observation: observation.clone(),
                digest: digest.clone(),
            })
            .collect();
        entries.serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<BTreeMap<Observation, String>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let entries = Vec::<Entry>::deserialize(deserializer)?;
        Ok(entries
            .into_iter()
            .map(|entry| (entry.observation, entry.digest))
            .collect())
    }
}

/// The on-disk layout of `passes.json`.
#[derive(Debug, Default, Serialize, Deserialize)]
struct StoreFile {
    version: u32,
    #[serde(default)]
    units: BTreeMap<String, PassRecord>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    failed: BTreeSet<String>,
    /// Called `serial` up to phase 1.8.0, which marked any two Flutter files of
    /// a batch: every `flutter test` call writes the same build cache. A marked
    /// file never joins a shared call, so those marks are not read (T-329).
    #[serde(
        default,
        rename = "serial_units",
        skip_serializing_if = "BTreeSet::is_empty"
    )]
    serial: BTreeSet<String>,
    /// Environment digest -> variable name -> short hash of its value (never
    /// the raw value). Only digests referenced by at least one traced record in
    /// `units` are kept (T-340).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    envs: BTreeMap<String, BTreeMap<String, String>>,
    /// [`list_key`] -> the last answer of the project's runner (DEC-081).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    lists: BTreeMap<String, TestList>,
}

/// The pass records of every unit, loaded from and saved to one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassStore {
    path: PathBuf,
    records: BTreeMap<String, PassRecord>,
    /// Units whose last recorded result was a failure.
    failed: BTreeSet<String>,
    /// Units that must run one at a time (after parallel batches) because they
    /// clashed with another unit.
    serial: BTreeSet<String>,
    /// Environment digest -> variable name -> short hash of its value (never
    /// the raw value), kept once per digest in use (T-340).
    envs: BTreeMap<String, BTreeMap<String, String>>,
    /// The last answer of every project's runner, by [`list_key`] (DEC-081).
    lists: BTreeMap<String, TestList>,
    /// Records set (`Some`) or removed (`None`) since the last load or save.
    changes: BTreeMap<String, Option<PassRecord>>,
    /// Serial flags set (`true`) or cleared (`false`) since the last load or save.
    serial_changes: BTreeMap<String, bool>,
    /// Environment maps added since the last load or save; pruned on save to
    /// only the digests still referenced by recorded units.
    env_changes: BTreeMap<String, BTreeMap<String, String>>,
    /// Answers of runners recorded since the last load or save.
    list_changes: BTreeMap<String, TestList>,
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
            records: BTreeMap::new(),
            failed: BTreeSet::new(),
            serial: BTreeSet::new(),
            envs: BTreeMap::new(),
            lists: BTreeMap::new(),
            changes: BTreeMap::new(),
            serial_changes: BTreeMap::new(),
            env_changes: BTreeMap::new(),
            list_changes: BTreeMap::new(),
        }
    }

    /// Loads the store of the phase directory `phase_dir`.
    pub fn load(phase_dir: &Path) -> Result<Self, PhaseError> {
        Self::load_file(Self::path_in(phase_dir))
    }

    /// Loads the store at `path`. A missing or corrupt file gives an empty
    /// store; any other read failure is an error.
    pub fn load_file(path: impl Into<PathBuf>) -> Result<Self, PhaseError> {
        let path = path.into();
        let file = read_store_file(&path)?;
        Ok(Self {
            path,
            records: file.units,
            failed: file.failed,
            serial: file.serial,
            envs: file.envs,
            lists: file.lists,
            changes: BTreeMap::new(),
            serial_changes: BTreeMap::new(),
            env_changes: BTreeMap::new(),
            list_changes: BTreeMap::new(),
        })
    }

    /// The file this store saves to.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The pass record of unit `id`.
    pub fn get(&self, id: &str) -> Option<&PassRecord> {
        self.records.get(id)
    }

    /// Every record, sorted by unit id.
    pub fn records(&self) -> &BTreeMap<String, PassRecord> {
        &self.records
    }

    /// Number of recorded units.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// True when unit `id` failed its last recorded run.
    pub fn is_failed(&self, id: &str) -> bool {
        self.failed.contains(id)
    }

    /// Units whose last recorded result was a failure, sorted by unit id.
    pub fn failed(&self) -> &BTreeSet<String> {
        &self.failed
    }

    /// True when unit `id` is marked serial (runs one at a time after parallel
    /// batches).
    pub fn is_serial(&self, id: &str) -> bool {
        self.serial.contains(id)
    }

    /// Units marked serial, sorted by unit id.
    pub fn serial(&self) -> &BTreeSet<String> {
        &self.serial
    }

    /// The stored variable name -> value-hash map for environment digest
    /// `digest`, when recorded (T-340).
    pub fn env(&self, digest: &str) -> Option<&BTreeMap<String, String>> {
        self.envs.get(digest)
    }

    /// Every stored environment map, keyed by environment digest.
    pub fn envs(&self) -> &BTreeMap<String, BTreeMap<String, String>> {
        &self.envs
    }

    /// Stores the variable value-hash map for `snapshot.digest` (never raw
    /// values) so a future environment change can name which variables differed
    /// (T-340). Digests that no record references are pruned when records
    /// change and when saving.
    pub fn record_env(&mut self, snapshot: &EnvSnapshot) {
        if snapshot.digest.is_empty() {
            return;
        }
        if self.envs.get(&snapshot.digest) != Some(&snapshot.vars) {
            self.envs
                .insert(snapshot.digest.clone(), snapshot.vars.clone());
        }
        if !self.env_changes.contains_key(&snapshot.digest) {
            self.env_changes
                .insert(snapshot.digest.clone(), snapshot.vars.clone());
        }
    }

    /// The last answer of the runner of the `stack` project in `project_dir`
    /// about its test files, `None` when it never answered (DEC-081).
    pub fn test_list(&self, stack: Stack, project_dir: &str) -> Option<&TestList> {
        self.lists.get(&list_key(stack, project_dir))
    }

    /// Records the answer of the runner of the `stack` project in
    /// `project_dir`, in place of its last one.
    pub fn record_test_list(&mut self, stack: Stack, project_dir: &str, list: TestList) {
        let key = list_key(stack, project_dir);
        self.lists.insert(key.clone(), list.clone());
        self.list_changes.insert(key, list);
    }

    /// True when no unit has a pass, failure or serial record.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty() && self.failed.is_empty() && self.serial.is_empty()
    }

    /// True when records, serial flags, environment maps or answers of runners
    /// changed since the last load or save.
    pub fn is_dirty(&self) -> bool {
        !self.changes.is_empty()
            || !self.serial_changes.is_empty()
            || !self.env_changes.is_empty()
            || !self.list_changes.is_empty()
    }

    /// Marks unit `id` as serial so future runs execute it one at a time.
    pub fn mark_serial(&mut self, id: &str) {
        self.serial.insert(id.to_string());
        self.serial_changes.insert(id.to_string(), true);
    }

    /// Clears the serial mark for unit `id`, if it was marked serial.
    pub fn clear_serial(&mut self, id: &str) {
        if self.serial.remove(id) {
            self.serial_changes.insert(id.to_string(), false);
        }
    }

    /// Records that unit `id` passed. If its recorded observations changed
    /// since the previous traced pass, any serial mark for the unit is cleared.
    pub fn record_pass(&mut self, id: &str, record: PassRecord) {
        if observations_changed(self.records.get(id), &record) {
            self.clear_serial(id);
        }
        self.records.insert(id.to_string(), record.clone());
        self.failed.remove(id);
        self.changes.insert(id.to_string(), Some(record));
        prune_unused_envs(&self.records, &mut self.envs);
    }

    /// Records that unit `id` failed: its pass record is removed and its id is
    /// added to the failed set.
    pub fn record_fail(&mut self, id: &str) {
        self.records.remove(id);
        self.failed.insert(id.to_string());
        self.changes.insert(id.to_string(), None);
        prune_unused_envs(&self.records, &mut self.envs);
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

    /// Writes the store atomically. The file is read again first and only
    /// the units this store changed are applied to it, so a concurrent run
    /// in another worktree keeps its records.
    pub fn save(&mut self) -> Result<(), PhaseError> {
        let mut current = read_store_file(&self.path)?;
        for (id, change) in &self.changes {
            match change {
                Some(record) => {
                    current.units.insert(id.clone(), record.clone());
                    current.failed.remove(id);
                }
                None => {
                    current.units.remove(id);
                    current.failed.insert(id.clone());
                }
            }
        }
        for (id, is_serial) in &self.serial_changes {
            if *is_serial {
                current.serial.insert(id.clone());
            } else {
                current.serial.remove(id);
            }
        }
        for (digest, vars) in &self.env_changes {
            current.envs.insert(digest.clone(), vars.clone());
        }
        prune_unused_envs(&current.units, &mut current.envs);
        for (key, list) in &self.list_changes {
            current.lists.insert(key.clone(), list.clone());
        }
        let file = StoreFile {
            version: STORE_VERSION,
            units: current.units,
            failed: current.failed,
            serial: current.serial,
            envs: current.envs,
            lists: current.lists,
        };
        // Without indentation: a large project has millions of lines (GitHub #51).
        let mut text = serde_json::to_string(&file).map_err(|err| {
            PhaseError::command_failed(format!("cannot serialize the pass store: {err}"))
        })?;
        text.push('\n');
        write_atomic_str(&self.path, &text)?;
        self.records = file.units;
        self.failed = file.failed;
        self.serial = file.serial;
        self.envs = file.envs;
        self.lists = file.lists;
        self.changes.clear();
        self.serial_changes.clear();
        self.env_changes.clear();
        self.list_changes.clear();
        Ok(())
    }
}

/// Drops every entry in `envs` whose digest is not referenced by any traced
/// record in `records`.
fn prune_unused_envs(
    records: &BTreeMap<String, PassRecord>,
    envs: &mut BTreeMap<String, BTreeMap<String, String>>,
) {
    if envs.is_empty() {
        return;
    }
    let used: BTreeSet<&str> = records
        .values()
        .filter_map(|record| record.trace.as_ref())
        .map(|traced| traced.env.as_str())
        .filter(|digest| !digest.is_empty())
        .collect();
    envs.retain(|digest, _| used.contains(digest.as_str()));
}

/// True when both `old` and `new` carry traced observations and the set of
/// observed paths/kinds changed.
fn observations_changed(old: Option<&PassRecord>, new: &PassRecord) -> bool {
    let Some(old_trace) = old.and_then(|record| record.trace.as_ref()) else {
        return false;
    };
    let Some(new_trace) = new.trace.as_ref() else {
        return false;
    };
    old_trace.observations.len() != new_trace.observations.len()
        || !old_trace
            .observations
            .keys()
            .eq(new_trace.observations.keys())
}

/// The current time as RFC 3339 in UTC, seconds precision, for [`PassRecord::at`].
pub fn timestamp_now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn read_store_file(path: &Path) -> Result<StoreFile, PhaseError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(StoreFile::default()),
        // Not UTF-8: as corrupt as bad JSON.
        Err(err) if err.kind() == io::ErrorKind::InvalidData => return Ok(StoreFile::default()),
        Err(err) => return Err(err.into()),
    };
    match serde_json::from_str::<StoreFile>(&text) {
        Ok(file) if file.version == STORE_VERSION => Ok(file),
        // A corrupt file or another format version: start over, which only
        // selects more units.
        _ => Ok(StoreFile::default()),
    }
}
