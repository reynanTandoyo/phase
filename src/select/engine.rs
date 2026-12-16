//! The selection engine: unit inputs, digests and the fixed selection rules
//! (T-178).
//!
//! The inputs of a unit are:
//!
//! 1. its [`Deps`]: the listed files, or every file of its project for
//!    [`Deps::Global`] (ignored files excluded);
//! 2. the project's `global_files`;
//! 3. every file in the project directory whose kind no stack knows (not a
//!    source file of any stack and not ignored): fixtures, data, assets, which
//!    a test may read at run time without any import naming them.
//!
//! A file listed explicitly in [`Deps::Files`] or `global_files` stays an
//! input even when it matches the ignore list: the stack resolved it as a
//! real input (such as an `include_str!` of a README), and skipping it could
//! skip a needed test. Paths that are not in the [`FileUniverse`] (deleted
//! files) are not inputs; a deleted input therefore shows up as a change.
//!
//! The digest of a unit is a SHA-256 over the sorted `path blob` lines of its
//! inputs and the project's toolchain line. [`select`] compares it with the
//! digest recorded when the unit last passed; it is a pure function.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};

use sha2::{Digest, Sha256};

use crate::select::files::{FileUniverse, is_ignored};
use crate::select::store::PassStore;
use crate::select::{Deps, Project, Stack, TestUnit, id_path, is_source_file};

/// How many changed paths a [`Reason::Changed`] names before `and N more`.
pub const CHANGED_PATHS_SHOWN: usize = 3;

/// Why a unit was selected or skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// Every unit was requested (`--all`).
    All,
    /// The unit has no pass record: it never passed, or failed last time.
    New,
    /// The toolchain line differs from the one recorded at the last pass.
    ToolchainChanged,
    /// The digest differs from the last pass. `paths` holds the first
    /// [`CHANGED_PATHS_SHOWN`] changed input paths (added, modified or
    /// removed), sorted; `more` counts the rest.
    Changed { paths: Vec<String>, more: usize },
    /// The digest equals the last pass, recorded at commit `sha`.
    Unchanged { sha: String },
}

impl Reason {
    /// True when the reason selects the unit.
    pub fn selects(&self) -> bool {
        !matches!(self, Reason::Unchanged { .. })
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reason::All => f.write_str("all tests requested"),
            Reason::New => f.write_str("new"),
            Reason::ToolchainChanged => f.write_str("toolchain changed"),
            Reason::Changed { paths, more } => {
                if paths.is_empty() {
                    return f.write_str("changed: inputs differ");
                }
                write!(f, "changed: {}", paths.join(", "))?;
                if *more > 0 {
                    write!(f, ", and {more} more")?;
                }
                Ok(())
            }
            Reason::Unchanged { sha } => {
                let short: String = sha.chars().take(8).collect();
                write!(f, "unchanged since it passed at {short}")
            }
        }
    }
}

/// The decision for one unit, with what is needed to record its result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// The unit's id.
    pub id: String,
    /// The unit's stack.
    pub stack: Stack,
    /// The unit's project directory.
    pub project_dir: String,
    /// Why the unit was selected or skipped.
    pub reason: Reason,
    /// The unit's inputs now: path -> blob id, sorted.
    pub inputs: BTreeMap<String, String>,
    /// The project's toolchain line now.
    pub toolchain: String,
    /// The unit's digest now.
    pub digest: String,
}

/// The result of [`select`]: selected and skipped units, each sorted by id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    /// Units to run.
    pub selected: Vec<Choice>,
    /// Units whose inputs are unchanged since they passed.
    pub skipped: Vec<Choice>,
}

impl Selection {
    /// The ids of the selected units, in order.
    pub fn selected_ids(&self) -> Vec<&str> {
        self.selected
            .iter()
            .map(|choice| choice.id.as_str())
            .collect()
    }

    /// The ids of the skipped units, in order.
    pub fn skipped_ids(&self) -> Vec<&str> {
        self.skipped
            .iter()
            .map(|choice| choice.id.as_str())
            .collect()
    }

    /// The choice for unit `id`, selected or skipped.
    pub fn get(&self, id: &str) -> Option<&Choice> {
        self.selected
            .iter()
            .chain(self.skipped.iter())
            .find(|choice| choice.id == id)
    }
}

/// The inputs every unit of `project` shares: its `global_files` and every
/// project file whose kind no stack knows, excluding ignored files.
pub fn project_inputs(
    project: &Project,
    universe: &FileUniverse,
    ignore: &[String],
) -> BTreeMap<String, String> {
    let mut inputs = BTreeMap::new();
    for path in &project.global_files {
        if let Some(blob) = universe.blob(path) {
            inputs.insert(path.clone(), blob.to_string());
        }
    }
    for (path, blob) in universe.under(&project.dir) {
        if !is_source_file(path) && !is_ignored(path, ignore) {
            inputs.insert(path.to_string(), blob.to_string());
        }
    }
    inputs
}

/// The inputs of `unit` in `project`: path -> blob id, sorted by path.
pub fn unit_inputs(
    project: &Project,
    unit: &TestUnit,
    universe: &FileUniverse,
    ignore: &[String],
) -> BTreeMap<String, String> {
    let base = project_inputs(project, universe, ignore);
    with_deps(base, project, unit, universe, ignore)
}

/// Adds the unit's own dependencies to the shared project inputs.
fn with_deps(
    mut inputs: BTreeMap<String, String>,
    project: &Project,
    unit: &TestUnit,
    universe: &FileUniverse,
    ignore: &[String],
) -> BTreeMap<String, String> {
    match &unit.deps {
        Deps::Files(paths) => {
            for path in paths {
                if let Some(blob) = universe.blob(path) {
                    inputs.insert(path.clone(), blob.to_string());
                }
            }
        }
        Deps::Global => {
            for (path, blob) in universe.under(&project.dir) {
                if !is_ignored(path, ignore) {
                    inputs.insert(path.to_string(), blob.to_string());
                }
            }
        }
    }
    inputs
}

/// SHA-256 (lower-case hex) over one `path blob` line per input, in path
/// order, followed by a `toolchain <line>` line. Paths are written as by
/// [`id_path`], so a path with spaces or line breaks cannot collide with
/// another input list.
pub fn digest(inputs: &BTreeMap<String, String>, toolchain: &str) -> String {
    let mut hasher = Sha256::new();
    for (path, blob) in inputs {
        hasher.update(id_path(path).as_bytes());
        hasher.update(b" ");
        hasher.update(blob.as_bytes());
        hasher.update(b"\n");
    }
    hasher.update(b"toolchain ");
    hasher.update(toolchain.trim().as_bytes());
    hasher.update(b"\n");
    let mut out = String::with_capacity(64);
    for byte in hasher.finalize() {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Decides for every unit of `projects` whether it runs.
///
/// A unit is selected when `all` is set, when it has no pass record (`new`),
/// when the toolchain line differs from the recorded one (`toolchain
/// changed`) or when its digest differs (`changed: ...`). Otherwise it is
/// skipped (`unchanged since it passed at <sha8>`). The result depends only
/// on the arguments; both lists are sorted by unit id.
pub fn select(
    projects: &[Project],
    universe: &FileUniverse,
    ignore: &[String],
    store: &PassStore,
    all: bool,
) -> Selection {
    let mut selection = Selection::default();
    for project in projects {
        let base = project_inputs(project, universe, ignore);
        let toolchain = project.toolchain.trim().to_string();
        for unit in &project.units {
            let inputs = with_deps(base.clone(), project, unit, universe, ignore);
            let digest = digest(&inputs, &toolchain);
            let reason = decide(store, &unit.id, &inputs, &toolchain, &digest, all);
            let choice = Choice {
                id: unit.id.clone(),
                stack: unit.stack,
                project_dir: project.dir.clone(),
                reason,
                inputs,
                toolchain: toolchain.clone(),
                digest,
            };
            if choice.reason.selects() {
                selection.selected.push(choice);
            } else {
                selection.skipped.push(choice);
            }
        }
    }
    // Stable sorts: units with the same id keep their discovery order.
    selection.selected.sort_by(|a, b| a.id.cmp(&b.id));
    selection.skipped.sort_by(|a, b| a.id.cmp(&b.id));
    selection
}

fn decide(
    store: &PassStore,
    id: &str,
    inputs: &BTreeMap<String, String>,
    toolchain: &str,
    digest: &str,
    all: bool,
) -> Reason {
    if all {
        return Reason::All;
    }
    let Some(record) = store.get(id) else {
        return Reason::New;
    };
    if record.toolchain.trim() != toolchain {
        return Reason::ToolchainChanged;
    }
    if record.digest == digest {
        return Reason::Unchanged {
            sha: record.sha.clone(),
        };
    }
    let changed = changed_paths(&record.inputs, inputs);
    let more = changed.len().saturating_sub(CHANGED_PATHS_SHOWN);
    Reason::Changed {
        paths: changed.into_iter().take(CHANGED_PATHS_SHOWN).collect(),
        more,
    }
}

/// Paths added, removed or with a different blob between `old` and `new`, sorted.
pub fn changed_paths(
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut changed: Vec<String> = new
        .iter()
        .filter(|(path, blob)| old.get(*path) != Some(*blob))
        .map(|(path, _)| path.clone())
        .chain(old.keys().filter(|path| !new.contains_key(*path)).cloned())
        .collect();
    changed.sort();
    changed
}
