//! The selection engine: unit inputs, digests and the fixed selection rules
//! (T-178).
//!
//! The inputs of a unit are:
//!
//! 1. its [`Deps`]: the listed files, or every file of its project directory
//!    for [`Deps::Global`] (ignored files excluded);
//! 2. the project's `global_files`;
//! 3. every other non-ignored file of the repository, except the source files
//!    of the project's own stack inside the project directory (the stack
//!    graph resolves those through [`Deps`]) and the files that the
//!    `[test_select] separate` folders keep apart. That covers fixtures and
//!    data a test reads at run time, source files of other stacks (FFI, a
//!    binary built from another language) and files outside the project.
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

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::{env, fs, io};

use sha2::{Digest, Sha256};

use crate::error::PhaseError;
use crate::select::files::{FileUniverse, is_ignored};
use crate::select::js_run::resolve_dots;
use crate::select::store::{PassStore, TracedPass};
use crate::select::trace::{self, ABS_PREFIX, DigestContext, EnvSnapshot, Observation};
use crate::select::{Deps, Project, Stack, TestUnit, id_path, in_dir, normalize_dir};

/// How many changed paths a [`Reason::Changed`] names before `and N more`.
pub const CHANGED_PATHS_SHOWN: usize = 3;

/// How many changed environment variable names a [`Reason::EnvChanged`] names
/// before `and N more` (T-340).
pub const CHANGED_ENV_VARS_SHOWN: usize = 5;

/// Untraceable reason recorded when a trace does not contain the unit itself
/// (M25, T-199).
pub const MISSING_SELF_REASON: &str = "the trace does not contain the unit itself";

/// Context for evaluating traced observations during selection (M25, T-199).
#[derive(Debug, Clone, Copy)]
pub struct TraceContext<'a> {
    /// The work tree root that repository paths are relative to.
    pub root: &'a Path,
    /// The environment digest now (from [`crate::select::trace::env_digest`]
    /// or [`crate::select::trace::current_env_digest`]).
    pub env_digest: &'a str,
    /// Counted variable names -> short value hashes of the environment now,
    /// when available, so [`Reason::EnvChanged`] can name what changed (T-340).
    pub env_vars: Option<&'a BTreeMap<String, String>>,
    /// The text of `PATH` now, when available (DEC-102).
    pub env_path: Option<&'a str>,
    /// The `PATH` folders read so far; `None` reads them for this selection only.
    pub path_folders: Option<&'a PathFolders>,
}

impl<'a> TraceContext<'a> {
    /// A context for the work tree at `root` with environment digest `env_digest`.
    pub fn new(root: &'a Path, env_digest: &'a str) -> Self {
        Self {
            root,
            env_digest,
            env_vars: None,
            env_path: None,
            path_folders: None,
        }
    }

    /// A context for the work tree at `root` with the environment snapshot
    /// `env`, so a changed environment names which variables differed.
    pub fn with_env(root: &'a Path, env: &'a EnvSnapshot) -> Self {
        Self {
            root,
            env_digest: &env.digest,
            env_vars: Some(&env.vars),
            env_path: env.path.as_deref(),
            path_folders: None,
        }
    }

    /// The same context with `folders`, so several selections of one run read
    /// each `PATH` folder once.
    pub fn with_path_folders(self, folders: &'a PathFolders) -> Self {
        Self {
            path_folders: Some(folders),
            ..self
        }
    }
}

/// Why a unit was selected or skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// Every unit was requested (`--all`).
    All,
    /// The unit has no pass record: it has never passed. `since` is the
    /// short commit the change set was measured from when the unit was
    /// selected because one of its inputs changed since then (DEC-054); `None`
    /// without a change set.
    New { since: Option<String> },
    /// The unit has no pass record, but none of its import-graph inputs
    /// changed since commit `since` (DEC-054).
    NoHistoryUnchanged { since: String },
    /// The unit has no pass record and failed its last run.
    Failed,
    /// The unit's last traced pass cannot be trusted to skip future runs.
    Untraceable(String),
    /// The toolchain line differs from the one recorded at the last pass.
    ToolchainChanged,
    /// The environment digest differs from the one recorded at the last pass.
    /// `vars` holds the first [`CHANGED_ENV_VARS_SHOWN`] changed variable
    /// names (added, modified or removed), sorted; `more` counts the rest.
    /// Empty when the pass store has no variable map for the recorded digest.
    EnvChanged { vars: Vec<String>, more: usize },
    /// Only `PATH` differs from the last pass, and `name`, which the unit looked
    /// for in its folders, is now another file, or found or missing for the
    /// first time (DEC-102).
    PathFindsAnother { name: String },
    /// The digest or one or more traced observations differ from the last
    /// pass. `paths` holds the first [`CHANGED_PATHS_SHOWN`] changed paths
    /// (added, modified or removed), sorted; `more` counts the rest.
    Changed { paths: Vec<String>, more: usize },
    /// `entry` left observations out of the last traced pass and is no longer
    /// in `[test_select] ignore`: whether those files changed is not known.
    IgnoreRemoved { entry: String },
    /// The digest and every traced observation equal the last pass, recorded
    /// at commit `sha`.
    Unchanged { sha: String },
    /// The unit always runs (`Untraceable`), but already passed earlier in this
    /// `phase run test` and is not among the steps being repeated (T-490).
    PassedEarlierInRun,
}

impl Reason {
    /// True when the reason selects the unit.
    pub fn selects(&self) -> bool {
        !matches!(
            self,
            Reason::Unchanged { .. }
                | Reason::NoHistoryUnchanged { .. }
                | Reason::PassedEarlierInRun
        )
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reason::All => f.write_str("all tests requested"),
            Reason::New { since: None } => f.write_str("new"),
            Reason::New { since: Some(since) } => {
                write!(f, "new, changed since {}", short_sha(since))
            }
            Reason::NoHistoryUnchanged { since } => {
                write!(f, "no history, unchanged since {}", short_sha(since))
            }
            Reason::Failed => f.write_str("failed last run"),
            Reason::Untraceable(reason) => write!(f, "always runs: {reason}"),
            Reason::ToolchainChanged => f.write_str("toolchain changed"),
            Reason::EnvChanged { vars, more } => {
                if vars.is_empty() {
                    return f.write_str("environment changed");
                }
                write!(f, "environment changed: {}", vars.join(", "))?;
                if *more > 0 {
                    write!(f, ", and {more} more")?;
                }
                Ok(())
            }
            Reason::PathFindsAnother { name } => {
                write!(f, "environment changed: PATH finds another {name}")
            }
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
            Reason::IgnoreRemoved { entry } => write!(f, "ignore no longer has {entry}"),
            Reason::Unchanged { sha } => {
                let short: String = sha.chars().take(8).collect();
                write!(f, "unchanged since it passed at {short}")
            }
            Reason::PassedEarlierInRun => f.write_str("passed earlier in this run"),
        }
    }
}

/// The first 8 characters of a commit id.
fn short_sha(sha: &str) -> String {
    sha.chars().take(8).collect()
}

/// The change set a unit without pass history is judged by (DEC-054): the
/// repository-relative paths (with `/`) that changed between commit `sha` and
/// the working tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoHistoryBase {
    /// The commit the change set is measured from (the cycle's start commit,
    /// or the merge-base of HEAD and the target branch).
    pub sha: String,
    /// The paths that changed since `sha`, committed or dirty.
    pub paths: BTreeSet<String>,
}

impl NoHistoryBase {
    /// The base `sha` with the changed `paths`.
    pub fn new(sha: impl Into<String>, paths: impl IntoIterator<Item = String>) -> Self {
        Self {
            sha: sha.into(),
            paths: paths.into_iter().collect(),
        }
    }

    /// The first 8 characters of the base commit.
    pub fn short(&self) -> String {
        short_sha(&self.sha)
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
/// non-ignored file of the whole universe, except
///
/// - the source files of the project's own stack inside the project
///   directory: the stack graph resolves those exactly and they enter only
///   through [`Deps`];
/// - the files `separate` keeps apart from the project (see
///   [`is_separated`]).
///
/// Source files of other stacks and files outside the project directory are
/// inputs: a Dart test may call Rust code through FFI, and a Python test may
/// run a Rust binary, and no import names either.
pub fn project_inputs(
    project: &Project,
    universe: &FileUniverse,
    ignore: &[String],
    separate: &[String],
) -> BTreeMap<String, String> {
    let mut inputs = BTreeMap::new();
    for path in &project.global_files {
        if let Some(blob) = universe.blob(path) {
            inputs.insert(path.clone(), blob.to_string());
        }
    }
    let separate: Vec<String> = separate
        .iter()
        .map(|dir| normalize_dir(dir.trim()))
        .collect();
    let own_extensions = project.stack.source_extensions();
    for (path, blob) in universe.iter() {
        if is_ignored(path, ignore) || is_separated(path, &project.dir, &separate) {
            continue;
        }
        if in_dir(path, &project.dir) && has_extension(path, own_extensions) {
            continue;
        }
        inputs.insert(path.to_string(), blob.to_string());
    }
    inputs
}

/// True when `path` is kept apart from the project in `project_dir` by one of
/// the `separate` folders (normalized as by [`normalize_dir`]): a project
/// inside a folder takes no file outside it, a project outside a folder takes
/// no file inside it.
fn is_separated(path: &str, project_dir: &str, separate: &[String]) -> bool {
    separate
        .iter()
        .any(|folder| !folder.is_empty() && in_dir(project_dir, folder) != in_dir(path, folder))
}

/// True when the file name of `path` has one of `extensions` (case-insensitive).
fn has_extension(path: &str, extensions: &[&str]) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => {
            let ext = ext.to_ascii_lowercase();
            extensions.contains(&ext.as_str())
        }
        _ => false,
    }
}

/// The inputs of `unit` in `project`: path -> blob id, sorted by path.
pub fn unit_inputs(
    project: &Project,
    unit: &TestUnit,
    universe: &FileUniverse,
    ignore: &[String],
    separate: &[String],
) -> BTreeMap<String, String> {
    let base = project_inputs(project, universe, ignore, separate);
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

/// The resolved static file dependencies of `unit` (used for traced units:
/// [`Deps::Global`] and [`project_inputs`] do not apply because the trace
/// observed what the unit actually read).
pub fn static_deps(unit: &TestUnit, universe: &FileUniverse) -> BTreeMap<String, String> {
    let mut inputs = BTreeMap::new();
    if let Deps::Files(paths) = &unit.deps {
        for path in paths {
            if let Some(blob) = universe.blob(path) {
                inputs.insert(path.clone(), blob.to_string());
            }
        }
    }
    inputs
}

/// The inputs of a traced unit: its [`static_deps`] plus every universe file
/// matching the owner's `[test_select] global` entries (`user_global`), minus
/// every path matching the owner's `[test_select] ignore` entries
/// (`user_ignore`) (DEC-053). The built-in default ignore list does not apply:
/// a traced unit that reads a Markdown file must run when that file changes.
pub fn traced_inputs(
    unit: &TestUnit,
    universe: &FileUniverse,
    user_ignore: &[String],
    user_global: &[String],
) -> BTreeMap<String, String> {
    let mut inputs = static_deps(unit, universe);
    if !user_global.is_empty() {
        for (path, blob) in universe.iter() {
            if is_ignored(path, user_global) {
                inputs.insert(path.to_string(), blob.to_string());
            }
        }
    }
    if !user_ignore.is_empty() {
        inputs.retain(|path, _| !is_ignored(path, user_ignore));
    }
    inputs
}

/// The first of the owner's `[test_select] ignore` entries that matches the
/// repository path `path`. Paths outside the work tree (`abs:`) never match:
/// the entries are repository-relative.
pub fn ignoring_entry<'i>(path: &str, user_ignore: &'i [String]) -> Option<&'i String> {
    if path.starts_with(ABS_PREFIX) {
        return None;
    }
    user_ignore
        .iter()
        .find(|entry| is_ignored(path, std::slice::from_ref(*entry)))
}

fn observation_ignored(obs: &Observation, user_ignore: &[String]) -> bool {
    ignoring_entry(obs.path(), user_ignore).is_some()
}

/// The first entry that left something out of `traced` and is not in
/// `user_ignore` any more.
fn removed_entry<'t>(traced: &'t TracedPass, user_ignore: &[String]) -> Option<&'t String> {
    traced
        .ignored
        .iter()
        .find(|entry| !user_ignore.contains(entry))
}

/// The repository-relative test file path of a file-based unit (Python, JS/TS
/// or Dart), or `None` for Rust or a unit with an empty target.
pub fn unit_test_file(unit: &TestUnit) -> Option<String> {
    let target = unit.run.target.trim().replace('\\', "/");
    let target = target.strip_prefix("./").unwrap_or(&target);
    if target.is_empty() {
        return None;
    }
    match unit.stack {
        Stack::Python => Some(target.to_string()),
        Stack::Js | Stack::Dart => {
            let dir = normalize_dir(&unit.project_dir);
            if dir.is_empty() {
                Some(target.to_string())
            } else {
                // A file outside the project directory starts with `../`.
                Some(resolve_dots(&format!("{dir}/{target}")))
            }
        }
        Stack::Rust => None,
    }
}

/// True when `observations` contains the unit itself as opened (M25, T-199):
///
/// - Python, JS/TS, Dart: the unit's own test file appears as
///   [`Observation::Read`].
/// - Rust: `executable` (the test binary path) appears as [`Observation::Read`].
///   If `executable` is `None` or empty, returns `false`.
pub fn trace_contains_unit<'a, I>(
    unit: &TestUnit,
    observations: I,
    executable: Option<&str>,
) -> bool
where
    I: IntoIterator<Item = &'a Observation>,
{
    let expected = match unit.stack {
        Stack::Rust => match executable.map(str::trim).filter(|path| !path.is_empty()) {
            Some(path) => path.to_string(),
            None => return false,
        },
        Stack::Python | Stack::Js | Stack::Dart => match unit_test_file(unit) {
            Some(path) => path,
            None => return false,
        },
    };
    observations.into_iter().any(|obs| match obs {
        Observation::Read(path) => trace_paths_match(path, &expected),
        Observation::Listed(_)
        | Observation::Searched { .. }
        | Observation::Absent(_)
        | Observation::Written(_) => false,
    })
}

/// Compares a normalized observation path with an expected path (test file or
/// executable), stripping `abs:` / `\\?\` prefixes and normalizing separators.
fn trace_paths_match(observed: &str, expected: &str) -> bool {
    let norm = |raw: &str| -> String {
        let stripped = raw.strip_prefix(ABS_PREFIX).unwrap_or(raw);
        let stripped = stripped
            .strip_prefix(r"\\?\")
            .or_else(|| stripped.strip_prefix(r"\??\"))
            .unwrap_or(stripped);
        let slashed = stripped.replace('\\', "/");
        let trimmed = slashed.strip_prefix("./").unwrap_or(&slashed);
        if cfg!(windows) {
            trimmed.to_lowercase()
        } else {
            trimmed.to_string()
        }
    };
    let a = norm(observed);
    let b = norm(expected);
    !a.is_empty() && a == b
}

/// Decides for every unit of `projects` whether it runs (untraced selection).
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
    separate: &[String],
    store: &PassStore,
    all: bool,
) -> Selection {
    select_since(projects, universe, ignore, separate, store, all, None)
}

/// Like [`select`], but a unit without a pass record that did not fail is
/// judged by `no_history` (DEC-054): selected (`new, changed since <sha>`)
/// only when one of its import-graph inputs is in the change set, else skipped
/// (`no history, unchanged since <sha>`). Without a change set it is selected
/// as `new`.
pub fn select_since(
    projects: &[Project],
    universe: &FileUniverse,
    ignore: &[String],
    separate: &[String],
    store: &PassStore,
    all: bool,
    no_history: Option<&NoHistoryBase>,
) -> Selection {
    let listed_digests = BTreeMap::new();
    select_with_digests(
        projects,
        universe,
        ignore,
        separate,
        store,
        all,
        None,
        &EnvReasons::new(),
        &listed_digests,
        &[],
        &[],
        no_history,
    )
}

/// Decides for every unit of `projects` whether it runs, evaluating traced
/// observations against `trace_ctx` (M25, T-199).
///
/// For units with a traced pass record, only the toolchain line, the
/// environment digest, the resolved static dependencies (`Deps::Files`) and
/// the recorded observations matter (`Deps::Global` and `project_inputs` no
/// longer apply). The distinct paths of all records are looked up first, on
/// several threads and once each ([`DigestContext::look_up`], T-381). Listed and
/// searched folder observations are then re-digested in one batched call to
/// [`trace::digest_all`]; file observations are compared through
/// [`trace::digest_matches`], each pair of path and recorded digest once. Units
/// without a traced record keep the static selection rules of [`select`].
///
/// `user_ignore` and `user_global` are the owner's own `[test_select] ignore`
/// and `global` entries, without the built-in default ignore list (DEC-053):
/// a change to a file matching `user_global` selects every traced unit, and
/// a path matching `user_ignore` is left out of the inputs and of the
/// observations that are compared. A record does not hold the paths that were
/// ignored when the unit passed, so the unit runs when `user_ignore` no longer
/// has an entry that left something out ([`Reason::IgnoreRemoved`]).
#[allow(clippy::too_many_arguments)]
pub fn select_traced(
    projects: &[Project],
    universe: &FileUniverse,
    ignore: &[String],
    separate: &[String],
    store: &PassStore,
    all: bool,
    trace_ctx: TraceContext<'_>,
    user_ignore: &[String],
    user_global: &[String],
) -> Result<Selection, PhaseError> {
    select_traced_since(
        projects,
        universe,
        ignore,
        separate,
        store,
        all,
        trace_ctx,
        user_ignore,
        user_global,
        None,
    )
}

/// Like [`select_traced`], with the change set that judges the units without
/// pass history (see [`select_since`], DEC-054).
#[allow(clippy::too_many_arguments)]
pub fn select_traced_since(
    projects: &[Project],
    universe: &FileUniverse,
    ignore: &[String],
    separate: &[String],
    store: &PassStore,
    all: bool,
    trace_ctx: TraceContext<'_>,
    user_ignore: &[String],
    user_global: &[String],
    no_history: Option<&NoHistoryBase>,
) -> Result<Selection, PhaseError> {
    select_traced_in(
        projects,
        ignore,
        separate,
        store,
        all,
        trace_ctx,
        user_ignore,
        user_global,
        no_history,
        &DigestContext::new(trace_ctx.root, universe),
    )
}

/// Like [`select_traced_since`], with the root, the file universe and the
/// remembered look-ups of `digest_ctx`, which must be new for this selection.
#[allow(clippy::too_many_arguments)]
pub fn select_traced_in(
    projects: &[Project],
    ignore: &[String],
    separate: &[String],
    store: &PassStore,
    all: bool,
    trace_ctx: TraceContext<'_>,
    user_ignore: &[String],
    user_global: &[String],
    no_history: Option<&NoHistoryBase>,
    digest_ctx: &DigestContext<'_>,
) -> Result<Selection, PhaseError> {
    let env_reasons = if all {
        EnvReasons::new()
    } else {
        env_reasons(projects, store, trace_ctx)
    };
    let listed_digests = if all {
        BTreeMap::new()
    } else {
        let needed = needed_observations(projects, store, &env_reasons, user_ignore);
        digest_ctx.look_up(needed.iter().copied());
        let listed = needed.into_iter().filter(|obs| obs.pattern().is_some());
        trace::digest_all(listed, digest_ctx)?
    };
    Ok(select_with_digests(
        projects,
        digest_ctx.universe,
        ignore,
        separate,
        store,
        all,
        Some(digest_ctx),
        &env_reasons,
        &listed_digests,
        user_ignore,
        user_global,
        no_history,
    ))
}

/// The observations whose state on disk decides about a unit of `projects`,
/// one per path (and one more for each pattern its entries were asked for with,
/// see [`Observation::pattern`]). Records that are decided without their
/// observations and written outputs need none.
fn needed_observations<'s>(
    projects: &[Project],
    store: &'s PassStore,
    env_reasons: &EnvReasons,
    user_ignore: &[String],
) -> Vec<&'s Observation> {
    let mut seen: HashSet<(Option<&str>, &str)> = HashSet::new();
    let mut needed = Vec::new();
    for project in projects {
        let toolchain = project.toolchain.trim();
        for unit in &project.units {
            let Some(record) = store.get(&unit.id) else {
                continue;
            };
            let Some(traced) = &record.trace else {
                continue;
            };
            if traced.untraceable.is_some()
                || record.toolchain.trim() != toolchain
                || env_reasons.contains_key(&unit.id)
                || removed_entry(traced, user_ignore).is_some()
            {
                continue;
            }
            for (obs, recorded) in &traced.observations {
                let pattern = obs.pattern();
                if (pattern.is_some() || recorded != trace::OUTPUT)
                    && seen.insert((pattern, obs.path()))
                    && !observation_ignored(obs, user_ignore)
                {
                    needed.push(obs);
                }
            }
        }
    }
    needed
}

/// Whether an observation still holds, by its [`Observation::pattern`], its path
/// and its recorded digest: many units share the same ones.
type Compared<'s> = HashMap<(Option<&'s str>, &'s str, &'s str), bool>;

#[allow(clippy::too_many_arguments)]
fn select_with_digests(
    projects: &[Project],
    universe: &FileUniverse,
    ignore: &[String],
    separate: &[String],
    store: &PassStore,
    all: bool,
    digest_ctx: Option<&DigestContext<'_>>,
    env_reasons: &EnvReasons,
    listed_digests: &BTreeMap<Observation, String>,
    user_ignore: &[String],
    user_global: &[String],
    no_history: Option<&NoHistoryBase>,
) -> Selection {
    let mut selection = Selection::default();
    let mut compared = Compared::new();
    for project in projects {
        let mut base: Option<BTreeMap<String, String>> = None;
        let toolchain = project.toolchain.trim().to_string();
        for unit in &project.units {
            let has_trace = store
                .get(&unit.id)
                .is_some_and(|record| record.trace.is_some());
            let inputs = if has_trace {
                traced_inputs(unit, universe, user_ignore, user_global)
            } else {
                let shared =
                    base.get_or_insert_with(|| project_inputs(project, universe, ignore, separate));
                with_deps(shared.clone(), project, unit, universe, ignore)
            };
            let unit_digest = digest(&inputs, &toolchain);
            let no_history_reason = match no_history {
                Some(base)
                    if !all && store.get(&unit.id).is_none() && !store.is_failed(&unit.id) =>
                {
                    Some(no_history_reason(project, unit, universe, ignore, base))
                }
                _ => None,
            };
            let reason = no_history_reason.unwrap_or_else(|| {
                decide(
                    store,
                    &unit.id,
                    &inputs,
                    &toolchain,
                    &unit_digest,
                    all,
                    digest_ctx,
                    env_reasons,
                    listed_digests,
                    user_ignore,
                    &mut compared,
                )
            });
            let choice = Choice {
                id: unit.id.clone(),
                stack: unit.stack,
                project_dir: project.dir.clone(),
                reason,
                inputs,
                toolchain: toolchain.clone(),
                digest: unit_digest,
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

/// The reason for a unit with no pass record that did not fail, judged by the
/// change set `base` (DEC-054): the unit is selected when one of its
/// import-graph inputs changed since `base.sha`, else skipped. Its inputs are
/// its [`static_deps`], its test file and the project's `global_files`
/// (manifests, lock and config files); a unit that depends on its whole
/// project ([`Deps::Global`], an unresolvable import) has every non-ignored
/// file of the project as an input.
fn no_history_reason(
    project: &Project,
    unit: &TestUnit,
    universe: &FileUniverse,
    ignore: &[String],
    base: &NoHistoryBase,
) -> Reason {
    let touched = |path: &str| base.paths.contains(path);
    let changed = static_deps(unit, universe).keys().any(|path| touched(path))
        || project.global_files.iter().any(|path| touched(path))
        || unit_test_file(unit).is_some_and(|path| touched(&path))
        || (matches!(unit.deps, Deps::Global)
            && base
                .paths
                .iter()
                .any(|path| in_dir(path, &project.dir) && !is_ignored(path, ignore)));
    if changed {
        Reason::New {
            since: Some(base.sha.clone()),
        }
    } else {
        Reason::NoHistoryUnchanged {
            since: base.sha.clone(),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn decide<'s>(
    store: &'s PassStore,
    id: &str,
    inputs: &BTreeMap<String, String>,
    toolchain: &str,
    digest: &str,
    all: bool,
    digest_ctx: Option<&DigestContext<'_>>,
    env_reasons: &EnvReasons,
    listed_digests: &BTreeMap<Observation, String>,
    user_ignore: &[String],
    compared: &mut Compared<'s>,
) -> Reason {
    if all {
        return Reason::All;
    }
    let Some(record) = store.get(id) else {
        return if store.is_failed(id) {
            Reason::Failed
        } else {
            Reason::New { since: None }
        };
    };
    if let Some(traced) = &record.trace {
        if let Some(reason) = &traced.untraceable {
            return Reason::Untraceable(reason.clone());
        }
        if record.toolchain.trim() != toolchain {
            return Reason::ToolchainChanged;
        }
        let Some(digest_ctx) = digest_ctx else {
            return Reason::Untraceable("no trace context available".to_string());
        };
        if let Some(reason) = env_reasons.get(id) {
            return reason.clone();
        }
        if let Some(entry) = removed_entry(traced, user_ignore) {
            return Reason::IgnoreRemoved {
                entry: entry.clone(),
            };
        }
        let mut changed: BTreeSet<String> = BTreeSet::new();
        if record.digest != digest {
            changed.extend(changed_paths(&record.inputs, inputs));
        }
        for (obs, recorded) in &traced.observations {
            let pattern = obs.pattern();
            let unchanged = *compared
                .entry((pattern, obs.path(), recorded.as_str()))
                .or_insert_with(|| {
                    observation_ignored(obs, user_ignore)
                        || if pattern.is_some() {
                            listed_digests.get(obs) == Some(recorded)
                        } else {
                            trace::digest_matches(recorded, obs.path(), digest_ctx)
                        }
                });
            if !unchanged {
                changed.insert(obs.shown());
            }
        }
        if changed.is_empty() && record.digest == digest {
            return Reason::Unchanged {
                sha: record.sha.clone(),
            };
        }
        let more = changed.len().saturating_sub(CHANGED_PATHS_SHOWN);
        return Reason::Changed {
            paths: changed.into_iter().take(CHANGED_PATHS_SHOWN).collect(),
            more,
        };
    }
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

/// Unit id -> why its environment counts as changed, for the traced units where
/// it does.
type EnvReasons = HashMap<String, Reason>;

/// Compares the environment of every traced pass with the one now. When only
/// `PATH` differs, the environment counts as unchanged for a unit when every
/// program it looked for in the `PATH` folders is still the same (DEC-102).
fn env_reasons(projects: &[Project], store: &PassStore, trace_ctx: TraceContext<'_>) -> EnvReasons {
    let own_folders = PathFolders::default();
    let folders = trace_ctx.path_folders.unwrap_or(&own_folders);
    let mut changes: HashMap<&str, (Reason, Option<PathChange>)> = HashMap::new();
    let mut reasons = EnvReasons::new();
    for unit in projects.iter().flat_map(|project| &project.units) {
        let Some(traced) = store.get(&unit.id).and_then(|it| it.trace.as_ref()) else {
            continue;
        };
        if traced.untraceable.is_some() || traced.env == trace_ctx.env_digest {
            continue;
        }
        let (reason, change) = changes.entry(&traced.env).or_insert_with(|| {
            let reason = env_changed_reason(store.env(&traced.env), trace_ctx.env_vars);
            let is_path_only = matches!(&reason, Reason::EnvChanged { vars, more: 0 }
                if matches!(vars.as_slice(), [name] if name == "PATH"));
            let paths = store.env_path(&traced.env).zip(trace_ctx.env_path);
            let change = paths
                .filter(|_| is_path_only)
                .map(|(old, new)| PathChange::new(old, new, folders));
            (reason, change)
        });
        let verdict = match change {
            Some(change) => change.judge(unit, traced, trace_ctx.root),
            None => Verdict::Unknown,
        };
        let reason = match verdict {
            Verdict::Same => continue,
            Verdict::Another(name) => Reason::PathFindsAnother { name },
            Verdict::Unknown => reason.clone(),
        };
        reasons.insert(unit.id.clone(), reason);
    }
    reasons
}

/// The entries of the `PATH` folders, each folder read at most once.
#[derive(Debug, Default)]
pub struct PathFolders(Mutex<HashMap<String, FolderEntries>>);

/// What is in a `PATH` folder now.
#[derive(Debug, Clone)]
enum FolderEntries {
    /// The names, folded as by [`fold_name`], each with whether it is a folder.
    Names(Arc<HashMap<String, bool>>),
    /// There is no such folder.
    Missing,
    /// It cannot be read, or its place depends on the current folder.
    Unknown,
}

impl PathFolders {
    fn entries(&self, folder: &PathFolder) -> FolderEntries {
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        known
            .entry(folder.key.clone())
            .or_insert_with(|| {
                if folder.path.is_absolute() {
                    read_entries(&folder.path)
                } else {
                    FolderEntries::Unknown
                }
            })
            .clone()
    }
}

fn read_entries(dir: &Path) -> FolderEntries {
    let names = fs::read_dir(dir).and_then(|entries| {
        entries
            .map(|entry| {
                let entry = entry?;
                let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
                Ok((fold_name(&entry.file_name().to_string_lossy()), is_folder))
            })
            .collect::<io::Result<HashMap<_, _>>>()
    });
    match names {
        Ok(names) => FolderEntries::Names(Arc::new(names)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            FolderEntries::Missing
        }
        Err(_) => FolderEntries::Unknown,
    }
}

/// One entry of `PATH`.
struct PathFolder {
    /// [`folder_key`] of the path.
    key: String,
    path: PathBuf,
}

/// The folders of the `PATH` text `path` in their order, without empty and
/// repeated entries.
fn path_folders(path: &str) -> Vec<PathFolder> {
    let mut seen = HashSet::new();
    env::split_paths(path)
        .filter(|entry| !entry.as_os_str().is_empty())
        .map(|entry| {
            let path = if entry.is_absolute() {
                std::path::absolute(&entry).unwrap_or(entry)
            } else {
                entry
            };
            let key = folder_key(&path.to_string_lossy());
            PathFolder { key, path }
        })
        .filter(|folder| seen.insert(folder.key.clone()))
        .collect()
}

/// A folder path for comparing: `/` between the names, none at the end, and
/// lower case on Windows.
fn folder_key(path: &str) -> String {
    if cfg!(windows) {
        fold_name(path.replace('\\', "/").trim_end_matches('/'))
    } else {
        path.trim_end_matches('/').to_string()
    }
}

fn fold_name(name: &str) -> String {
    if cfg!(windows) {
        name.to_lowercase()
    } else {
        name.to_string()
    }
}

/// The endings with which Windows starts a program by its bare name.
const PROGRAM_ENDINGS: &[&str] = &[".com", ".exe", ".bat", ".cmd"];
/// The ending of a script that only PowerShell finds by its bare name.
const POWERSHELL_ENDING: &str = ".ps1";

/// What a unit looked for in the `PATH` folders. Names are folded as by
/// [`fold_name`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum LookedFor {
    /// A program by its bare name, with any of [`PROGRAM_ENDINGS`] on Windows.
    Program(&'static str),
    /// One file name.
    Name(String),
    /// The names that match a pattern ([`trace::matches_pattern`]).
    Pattern(String),
}

impl LookedFor {
    /// Whether `names` has a match, and whether the search surely ends there. A
    /// search goes on behind a match that may not be what was looked for.
    fn find(&self, names: &HashMap<String, bool>) -> (bool, bool) {
        let is_file = |name: &str| names.get(name) == Some(&false);
        match self {
            LookedFor::Program(name) => {
                let found = if cfg!(windows) {
                    PROGRAM_ENDINGS
                        .iter()
                        .any(|ending| is_file(&format!("{name}{ending}")))
                } else {
                    is_file(name)
                };
                (found, found)
            }
            LookedFor::Name(name) => {
                if is_file(name) {
                    return (true, true);
                }
                (names.contains_key(name) || has_sibling(name, names), false)
            }
            LookedFor::Pattern(pattern) => {
                let is_name = !pattern.contains(['*', '?', '<', '>', '"']);
                let mut found = false;
                for (name, is_folder) in names {
                    if trace::matches_pattern(pattern, name) {
                        found = true;
                        let is_program =
                            is_name || PROGRAM_ENDINGS.iter().any(|end| name.ends_with(end));
                        if is_program && !is_folder {
                            return (true, true);
                        }
                    }
                }
                (found, false)
            }
        }
    }
}

/// True when `names` has the program `name` with another ending. A search that
/// ended at `tool.exe` never asked for `tool.cmd`, but would find it in a folder
/// further in front.
fn has_sibling(name: &str, names: &HashMap<String, bool>) -> bool {
    if !cfg!(windows) {
        return false;
    }
    let endings = || PROGRAM_ENDINGS.iter().chain([&POWERSHELL_ENDING]);
    let stem = endings()
        .find_map(|ending| name.strip_suffix(ending))
        .unwrap_or(name);
    names.contains_key(stem) || endings().any(|end| names.contains_key(&format!("{stem}{end}")))
}

/// What a changed `PATH` means for a unit.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    /// Everything it looked for is the same file, or still missing.
    Same,
    /// This name is another file now.
    Another(String),
    /// It cannot be told.
    Unknown,
}

/// The folders of one recorded `PATH` and of the one now.
struct PathChange {
    /// The folders with what is in them, in order. A folder that is missing now
    /// is left out, but [`FolderEntries::Unknown`] when only the recorded `PATH`
    /// has it: nothing tells what the unit found there.
    old: Vec<(String, FolderEntries)>,
    new: Vec<(String, FolderEntries)>,
    /// The keys of all folders -> whether both lists have the folder.
    in_both: HashMap<String, bool>,
    /// Whether each thing looked for so far is the same.
    known: HashMap<LookedFor, Verdict>,
}

impl PathChange {
    fn new(old: &str, new: &str, folders: &PathFolders) -> Self {
        let (old, new) = (path_folders(old), path_folders(new));
        let mut in_both: HashMap<String, bool> =
            old.iter().map(|it| (it.key.clone(), false)).collect();
        for folder in &new {
            in_both
                .entry(folder.key.clone())
                .and_modify(|both| *both = true)
                .or_insert(false);
        }
        let read = |list: Vec<PathFolder>, is_old: bool| {
            list.into_iter()
                .filter_map(|folder| {
                    let entries = match folders.entries(&folder) {
                        FolderEntries::Missing if is_old && !in_both[&folder.key] => {
                            FolderEntries::Unknown
                        }
                        FolderEntries::Missing => return None,
                        entries => entries,
                    };
                    Some((folder.key, entries))
                })
                .collect::<Vec<_>>()
        };
        let (old, new) = (read(old, true), read(new, false));
        Self {
            old,
            new,
            in_both,
            known: HashMap::new(),
        }
    }

    fn judge(&mut self, unit: &TestUnit, traced: &TracedPass, root: &Path) -> Verdict {
        let programs: &[&'static str] = match unit.stack {
            Stack::Rust => &["cargo", "rustc", "link"],
            Stack::Python => &["python", "uv"],
            Stack::Js => &["node"],
            Stack::Dart => &["dart", "flutter"],
        };
        // With the name that a report shows.
        let mut looked: BTreeMap<LookedFor, String> = programs
            .iter()
            .map(|name| (LookedFor::Program(name), (*name).to_string()))
            .collect();
        // The folder of an observation as it is written -> whether `PATH` has it,
        // and in both lists. Most observations share few folders.
        let mut seen: HashMap<&str, Option<bool>> = HashMap::new();
        for (obs, _) in &traced.observations {
            let path = obs.path();
            let (folder, name) = match obs {
                Observation::Listed(_) | Observation::Searched { .. } => (path, ""),
                _ => split_name(path),
            };
            let in_path = *seen.entry(folder).or_insert_with(|| {
                let key = match folder.strip_prefix(ABS_PREFIX) {
                    Some(abs) => folder_key(abs),
                    None => folder_key(&root.join(folder).to_string_lossy()),
                };
                self.in_both.get(&key).copied()
            });
            let Some(in_both) = in_path else {
                continue;
            };
            match obs {
                Observation::Listed(_) if !in_both => return Verdict::Unknown,
                Observation::Listed(_) => {}
                Observation::Searched { pattern, .. } => {
                    looked
                        .entry(LookedFor::Pattern(fold_name(pattern)))
                        .or_insert_with(|| trace::shown_pattern(pattern));
                }
                _ => {
                    looked
                        .entry(LookedFor::Name(fold_name(name)))
                        .or_insert_with(|| name.to_string());
                }
            }
        }
        for (looked_for, shown) in looked {
            match self.verdict(looked_for, shown) {
                Verdict::Same => {}
                other => return other,
            }
        }
        Verdict::Same
    }

    /// Whether `looked_for`, called `shown` in a report, is the same in both lists.
    fn verdict(&mut self, looked_for: LookedFor, shown: String) -> Verdict {
        if let Some(known) = self.known.get(&looked_for) {
            return known.clone();
        }
        let (old, old_known) = find_in(&looked_for, &self.old);
        let (new, new_known) = find_in(&looked_for, &self.new);
        // Equal steps lead to the same file, also through a folder that cannot
        // be read.
        let verdict = if old == new {
            Verdict::Same
        } else if old_known && new_known {
            Verdict::Another(shown)
        } else {
            Verdict::Unknown
        };
        self.known.insert(looked_for, verdict.clone());
        verdict
    }
}

/// The folders where a search for `looked_for` finds something or cannot tell, up
/// to the one where it surely ends, and whether all of them could be read.
fn find_in<'f>(
    looked_for: &LookedFor,
    folders: &'f [(String, FolderEntries)],
) -> (Vec<&'f str>, bool) {
    let mut steps = Vec::new();
    let mut is_known = true;
    for (key, entries) in folders {
        let (found, ends) = match entries {
            FolderEntries::Names(names) => looked_for.find(names),
            FolderEntries::Missing => (false, false),
            FolderEntries::Unknown => {
                is_known = false;
                (true, false)
            }
        };
        if found {
            steps.push(key.as_str());
        }
        if ends {
            break;
        }
    }
    (steps, is_known)
}

/// The folder and the name of an observed path. The folder keeps its
/// [`ABS_PREFIX`].
fn split_name(path: &str) -> (&str, &str) {
    let separators: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };
    path.rsplit_once(separators).unwrap_or(("", path))
}

/// Builds [`Reason::EnvChanged`] naming up to [`CHANGED_ENV_VARS_SHOWN`]
/// variables that changed between `recorded` and `current`, or an empty list
/// when either variable map is missing.
fn env_changed_reason(
    recorded: Option<&BTreeMap<String, String>>,
    current: Option<&BTreeMap<String, String>>,
) -> Reason {
    let (Some(recorded), Some(current)) = (recorded, current) else {
        return Reason::EnvChanged {
            vars: Vec::new(),
            more: 0,
        };
    };
    let changed = trace::changed_env_vars(recorded, current);
    let more = changed.len().saturating_sub(CHANGED_ENV_VARS_SHOWN);
    Reason::EnvChanged {
        vars: changed.into_iter().take(CHANGED_ENV_VARS_SHOWN).collect(),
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
