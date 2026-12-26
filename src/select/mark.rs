//! The mark that `phase test-changed` leaves for `phase run test` (DEC-079).
//!
//! `phase run test` gives its commands the path of a new, empty file in
//! [`SELECTION_PATH_VAR`]. Every `phase test-changed` that runs tests appends
//! one JSON line to it ([`Mark`]), however deep in a script it was called.
//! `phase run test` then reads the lines of its own repository and records
//! them joined as one [`TestSelection`], so it knows what really ran and does
//! not judge the text of a command.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::atomic::write_atomic_str;
use crate::error::PhaseError;
use crate::select::Selection;
use crate::select::store::STORE_DIR;

/// Variable with the path of the file that `phase test-changed` appends to.
pub const SELECTION_PATH_VAR: &str = "PHASE_TEST_SELECTION_PATH";

/// File name of the last audit, next to the pass store.
pub const LAST_AUDIT_FILE: &str = "last-audit.json";

/// Keeps the files of several runs in one process apart.
static FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// How many units of one stack were found, picked and skipped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackCounts {
    /// The units found.
    pub units: usize,
    /// The units picked to run.
    pub picked: usize,
    /// The units skipped.
    pub skipped: usize,
}

/// One stack in a [`Mark`]: its counts, and which units were picked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackMark {
    /// The counts of this call.
    #[serde(flatten)]
    pub counts: StackCounts,
    /// The ids of the picked units, so that a unit picked by two calls counts
    /// once.
    #[serde(default)]
    pub picked_ids: BTreeSet<String>,
}

/// The line one `phase test-changed` leaves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    /// The repository root, as [`root_key`] writes it.
    pub root: String,
    /// True for `--all`.
    pub all: bool,
    /// True for `--audit`.
    pub audit: bool,
    /// True when the units ran under the tracer.
    pub traced: bool,
    /// Stack name -> its units, for every stack with a project.
    pub stacks: BTreeMap<String, StackMark>,
}

impl Mark {
    /// The mark of a run in the repository `root` that ran the selected units
    /// of `selection`. `stacks` names every stack found, also one without
    /// units.
    pub fn new<'a>(
        root: &Path,
        stacks: impl IntoIterator<Item = &'a str>,
        selection: &Selection,
    ) -> Self {
        let mut stacks: BTreeMap<String, StackMark> = stacks
            .into_iter()
            .map(|name| (name.to_owned(), StackMark::default()))
            .collect();
        for choice in &selection.selected {
            let stack = stacks.entry(choice.stack.name().to_owned()).or_default();
            stack.counts.units += 1;
            stack.counts.picked += 1;
            stack.picked_ids.insert(choice.id.clone());
        }
        for choice in &selection.skipped {
            let stack = stacks.entry(choice.stack.name().to_owned()).or_default();
            stack.counts.units += 1;
            stack.counts.skipped += 1;
        }
        Self {
            root: root_key(root),
            all: false,
            audit: false,
            traced: false,
            stacks,
        }
    }

    /// Appends this mark as one line to the file at `path`.
    pub fn append_to(&self, path: &Path) -> Result<(), PhaseError> {
        let mut line = serde_json::to_string(self).map_err(|err| {
            PhaseError::command_failed(format!("cannot serialize the test selection: {err}"))
        })?;
        line.push('\n');
        // One write, so the lines of two calls at the same time do not mix.
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?
            .write_all(line.as_bytes())?;
        Ok(())
    }
}

/// The repository root in one spelling: a script may reach the same folder with
/// another case, a short name or a link.
pub fn root_key(root: &Path) -> String {
    fs::canonicalize(root)
        .unwrap_or_else(|_| root.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

/// What `phase test-changed` picked in one `phase run test`, over all calls.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestSelection {
    /// True when a call ran with `--all`.
    pub all: bool,
    /// True when a call ran with `--audit`.
    pub audit: bool,
    /// True when every call ran its units under the tracer.
    pub traced: bool,
    /// Stack name -> its counts, for every stack found.
    pub stacks: BTreeMap<String, StackCounts>,
    /// The stacks that only calls with `--all` or `--audit` ran: every test ran
    /// and none was chosen. Left out when empty.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub whole: BTreeSet<String>,
}

impl TestSelection {
    /// Joins the marks of one repository; `None` without a mark.
    ///
    /// Every call looks at all units of the repository, so the calls of one run
    /// see the same units: a unit counts once, and as picked when any call
    /// picked it.
    pub fn join(marks: &[Mark]) -> Option<Self> {
        if marks.is_empty() {
            return None;
        }
        let mut joined: BTreeMap<&str, StackMark> = BTreeMap::new();
        for (name, stack) in marks.iter().flat_map(|mark| &mark.stacks) {
            let known = joined.entry(name).or_default();
            known.counts.units = known.counts.units.max(stack.counts.units);
            known.counts.picked = known.counts.picked.max(stack.counts.picked);
            known.picked_ids.extend(stack.picked_ids.iter().cloned());
        }
        let chosen: BTreeSet<&String> = marks
            .iter()
            .filter(|mark| !mark.all && !mark.audit)
            .flat_map(|mark| mark.stacks.keys())
            .collect();
        let whole = marks
            .iter()
            .flat_map(|mark| mark.stacks.keys())
            .filter(|name| !chosen.contains(name))
            .cloned()
            .collect();
        let stacks = joined
            .into_iter()
            .map(|(name, stack)| {
                let picked = stack.counts.picked.max(stack.picked_ids.len());
                // A test file added between two calls can make the picked ones more.
                let units = stack.counts.units.max(picked);
                let counts = StackCounts {
                    units,
                    picked,
                    skipped: units - picked,
                };
                (name.to_owned(), counts)
            })
            .collect();
        Some(Self {
            all: marks.iter().any(|mark| mark.all),
            audit: marks.iter().any(|mark| mark.audit),
            traced: marks.iter().all(|mark| mark.traced),
            stacks,
            whole,
        })
    }

    /// The counts of all stacks together.
    pub fn total(&self) -> StackCounts {
        self.stacks
            .values()
            .fold(StackCounts::default(), |sum, stack| StackCounts {
                units: sum.units + stack.units,
                picked: sum.picked + stack.picked,
                skipped: sum.skipped + stack.skipped,
            })
    }

    /// `tests: 21 of 161 picked, 140 skipped`.
    pub fn line(&self) -> String {
        let total = self.total();
        format!(
            "tests: {} of {} picked, {} skipped",
            total.picked, total.units, total.skipped
        )
    }
}

/// The file of one `phase run test` that collects the marks. No other run uses
/// it, so a second run of failed steps can still add to it after a wait. It is
/// removed when this value is dropped.
#[derive(Debug)]
pub struct SelectionFile {
    path: PathBuf,
}

impl SelectionFile {
    /// Creates a new, empty file in `run_dir`.
    pub fn create(run_dir: &Path) -> Result<Self, PhaseError> {
        let path = run_dir.join(format!(
            "test-selection-{}-{}-{}.jsonl",
            std::process::id(),
            Utc::now().timestamp_micros(),
            FILE_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        write_atomic_str(&path, "")?;
        Ok(Self { path })
    }

    /// Where the file is.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The joined marks of the repository `root`. Lines of another repository
    /// (the tests of a project may call phase in one of their own) and lines
    /// that are no mark are left out; a file that cannot be read has none.
    pub fn read(&self, root: &Path) -> Option<TestSelection> {
        let root = root_key(root);
        let bytes = fs::read(&self.path).unwrap_or_default();
        let marks: Vec<Mark> = String::from_utf8_lossy(&bytes)
            .lines()
            .filter_map(|line| serde_json::from_str::<Mark>(line).ok())
            .filter(|mark| mark.root == root)
            .collect();
        TestSelection::join(&marks)
    }
}

impl Drop for SelectionFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// The last `phase test-changed --audit`, kept in [`LAST_AUDIT_FILE`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastAudit {
    /// When the audit ended (RFC 3339, UTC).
    pub at: String,
    /// The commit HEAD pointed at.
    pub commit: String,
    /// The number of units that ran.
    pub units: usize,
    /// The failing units that the selection would have skipped.
    pub missed: Vec<String>,
}

impl LastAudit {
    /// `<phase_dir>/test-select/last-audit.json`.
    pub fn path_in(phase_dir: &Path) -> PathBuf {
        phase_dir.join(STORE_DIR).join(LAST_AUDIT_FILE)
    }

    /// Writes the file, replacing the audit before.
    pub fn save(&self, phase_dir: &Path) -> Result<(), PhaseError> {
        let mut text = serde_json::to_string_pretty(self).map_err(|err| {
            PhaseError::command_failed(format!("cannot serialize the audit: {err}"))
        })?;
        text.push('\n');
        write_atomic_str(Self::path_in(phase_dir), &text)
    }
}
