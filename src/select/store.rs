//! The pass store of `phase test-changed` (T-178).
//!
//! `<phase_dir>/test-select/passes.json` records, for every unit that passed,
//! the digest and inputs it passed with, the toolchain line, when it passed
//! and at which commit. A unit that fails loses its record, so it stays
//! selected until it passes again. The file lives in the shared phase
//! directory, so every worktree of the repository profits from a pass:
//! inputs are content, not history, and equal content means an equal result.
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
use crate::select::engine::Choice;

/// Directory of the store inside the phase directory.
pub const STORE_DIR: &str = "test-select";
/// File name of the store.
pub const STORE_FILE: &str = "passes.json";
/// Format version written into the file.
pub const STORE_VERSION: u32 = 1;

/// What was recorded when a unit last passed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassRecord {
    /// The unit's digest at the pass.
    pub digest: String,
    /// The toolchain line at the pass.
    #[serde(default)]
    pub toolchain: String,
    /// The unit's inputs at the pass: path -> blob id.
    pub inputs: BTreeMap<String, String>,
    /// When the unit passed (RFC 3339, UTC).
    pub at: String,
    /// The commit HEAD pointed at when the unit passed.
    pub sha: String,
}

impl PassRecord {
    /// The record for a pass of `choice` at commit `sha` and time `at`.
    pub fn from_choice(choice: &Choice, sha: &str, at: &str) -> Self {
        Self {
            digest: choice.digest.clone(),
            toolchain: choice.toolchain.clone(),
            inputs: choice.inputs.clone(),
            at: at.to_string(),
            sha: sha.to_string(),
        }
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
}

/// The pass records of every unit, loaded from and saved to one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassStore {
    path: PathBuf,
    records: BTreeMap<String, PassRecord>,
    /// Units whose last recorded result was a failure.
    failed: BTreeSet<String>,
    /// Records set (`Some`) or removed (`None`) since the last load or save.
    changes: BTreeMap<String, Option<PassRecord>>,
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
            changes: BTreeMap::new(),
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
            changes: BTreeMap::new(),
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

    /// True when no unit has a pass or failure record.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty() && self.failed.is_empty()
    }

    /// True when records changed since the last load or save.
    pub fn is_dirty(&self) -> bool {
        !self.changes.is_empty()
    }

    /// Records that unit `id` passed.
    pub fn record_pass(&mut self, id: &str, record: PassRecord) {
        self.records.insert(id.to_string(), record.clone());
        self.failed.remove(id);
        self.changes.insert(id.to_string(), Some(record));
    }

    /// Records that unit `id` failed: its pass record is removed and its id is
    /// added to the failed set.
    pub fn record_fail(&mut self, id: &str) {
        self.records.remove(id);
        self.failed.insert(id.to_string());
        self.changes.insert(id.to_string(), None);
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
        let file = StoreFile {
            version: STORE_VERSION,
            units: current.units,
            failed: current.failed,
        };
        let mut text = serde_json::to_string_pretty(&file).map_err(|err| {
            PhaseError::command_failed(format!("cannot serialize the pass store: {err}"))
        })?;
        text.push('\n');
        write_atomic_str(&self.path, &text)?;
        self.records = file.units;
        self.failed = file.failed;
        self.changes.clear();
        Ok(())
    }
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
