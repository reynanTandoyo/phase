//! The trace model of traced test selection (M25, T-198, DEC-044).
//!
//! A tracer (Windows: phase's own Detours tracer, DEC-045) runs one test
//! unit and reports a [`TraceLog`]: the absolute OS paths its whole process
//! tree opened, wrote, listed and looked up without finding them. This module
//! turns such a log into [`Observation`]s and computes the digest of each one,
//! so the selection engine can tell whether anything the unit observed has
//! changed since it last passed.
//!
//! - [`normalize`] (or a reusable [`Normalizer`]) places every raw path:
//!   paths inside the repository become repository-relative with `/`; paths
//!   outside stay absolute behind [`ABS_PREFIX`]; paths under the system temp
//!   folder, the git common folder or the work tree's own `.git` are dropped;
//!   a `__pycache__` `.pyc` read becomes a read of its source (PEP 3147) and
//!   every other `__pycache__` path is dropped.
//! - [`digest`] and [`digest_all`] compute the digest of each observation: a
//!   git blob id for a repository file, length and modification time for any
//!   other file, a hash of the entry names for a listed folder, and
//!   [`ABSENT`] for a path that does not exist. Written paths are digested
//!   after the run, every other observation before it
//!   ([`Observation::after_run`]); the caller decides when to call.
//! - [`env_digest`] hashes the environment a unit ran with.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::{self, Write as _};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::PhaseError;
use crate::git::{Repo, normalize_path};
use crate::runner::{RunOptions, RunOutcome};
use crate::select::files::FileUniverse;

/// Why [`NoTracer`] fails its check.
pub const NO_TRACER_REASON: &str = "no tracer on this system yet (phase traces on Windows)";

/// Why the Windows tracer fails its check until it is built (T-202).
pub const NOT_BUILT_REASON: &str = "not built yet";

/// Runs a test command and reports what its whole process tree observed.
///
/// A unit may be skipped only when its last passing run went through a
/// tracer; without a working tracer every unit runs (DEC-044).
pub trait Tracer {
    /// `Ok` when this tracer can trace runs now; else the reason it cannot.
    fn check(&self) -> Result<(), String>;

    /// Runs `command` under the tracer and returns its outcome and what it
    /// observed. `log_dir` is a folder the tracer may write its raw logs to.
    fn run(
        &self,
        command: &str,
        options: &RunOptions,
        log_dir: &Path,
    ) -> Result<(RunOutcome, TraceLog), PhaseError>;
}

/// The tracer of a system that has none: its check always fails.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoTracer;

impl Tracer for NoTracer {
    fn check(&self) -> Result<(), String> {
        Err(NO_TRACER_REASON.to_string())
    }

    fn run(
        &self,
        _command: &str,
        _options: &RunOptions,
        _log_dir: &Path,
    ) -> Result<(RunOutcome, TraceLog), PhaseError> {
        Err(
            PhaseError::command_failed(format!("cannot trace a run: {NO_TRACER_REASON}"))
                .with_hint("set `tracer = \"off\"` under [test_select] to run every unit untraced"),
        )
    }
}

#[cfg(windows)]
pub use crate::select::trace_windows::WindowsTracer;

/// The Windows tracer stub on non-Windows hosts: its check always fails.
#[cfg(not(windows))]
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsTracer;

#[cfg(not(windows))]
impl Tracer for WindowsTracer {
    fn check(&self) -> Result<(), String> {
        Err(NOT_BUILT_REASON.to_string())
    }

    fn run(
        &self,
        _command: &str,
        _options: &RunOptions,
        _log_dir: &Path,
    ) -> Result<(RunOutcome, TraceLog), PhaseError> {
        Err(PhaseError::command_failed(format!(
            "cannot trace a run: the Windows tracer is {NOT_BUILT_REASON}"
        )))
    }
}

/// The tracer of this system: the Windows tracer on Windows, else [`NoTracer`].
/// Both compile on every platform.
pub fn tracer() -> Box<dyn Tracer> {
    if cfg!(windows) {
        Box::new(WindowsTracer::default())
    } else {
        Box::new(NoTracer)
    }
}

/// Prefix of a normalized path that lies outside the repository, such as
/// `abs:C:\Python313\Lib\os.py`.
pub const ABS_PREFIX: &str = "abs:";

/// The digest of a path that does not exist.
pub const ABSENT: &str = "absent";

/// The digest of a path that is a folder where a file was observed.
pub const DIR: &str = "dir";

/// The digest of a path whose metadata cannot be read (other than missing).
pub const UNREADABLE: &str = "unreadable";

/// Environment variables with this prefix (any case) are phase's own run
/// variables, such as `PHASE_CHANGED_FILES`; [`env_digest`] leaves them out.
pub const RUN_ENV_PREFIX: &str = "PHASE_";

/// Python's compiled-module folder (PEP 3147).
const PYCACHE: &str = "__pycache__";

/// Environment variables that would point git at another repository.
const GIT_REDIRECT_ENV: [&str; 5] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_PREFIX",
];

/// Windows process creation flag that stops a console window from opening.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// What one traced run reported, as raw absolute OS paths.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceLog {
    /// Paths that were opened (read, executed or opened for any access).
    #[serde(default)]
    pub opened: BTreeSet<String>,
    /// Paths that were created, written, renamed or deleted.
    #[serde(default)]
    pub written: BTreeSet<String>,
    /// Folders whose entries were listed.
    #[serde(default)]
    pub listed: BTreeSet<String>,
    /// Paths that were looked up and did not exist.
    #[serde(default)]
    pub absent: BTreeSet<String>,
    /// Why the run cannot be trusted as a complete trace (such as a child
    /// process the tracer could not follow); `None` when it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untraceable: Option<String>,
}

impl TraceLog {
    /// Adds everything `other` observed, such as the log of another process
    /// of the same unit. Untraceable reasons are kept, each once, joined
    /// with `; `.
    pub fn merge(&mut self, other: TraceLog) {
        self.opened.extend(other.opened);
        self.written.extend(other.written);
        self.listed.extend(other.listed);
        self.absent.extend(other.absent);
        self.untraceable = join_reasons(self.untraceable.take(), other.untraceable);
    }

    /// One log with everything `logs` observed (see [`TraceLog::merge`]).
    pub fn merged<I: IntoIterator<Item = TraceLog>>(logs: I) -> TraceLog {
        let mut all = TraceLog::default();
        for log in logs {
            all.merge(log);
        }
        all
    }

    /// Marks the log untraceable for `reason` (added to any earlier reason).
    pub fn mark_untraceable(&mut self, reason: impl Into<String>) {
        self.untraceable = join_reasons(self.untraceable.take(), Some(reason.into()));
    }

    /// True when the log reports no path and no untraceable reason.
    pub fn is_empty(&self) -> bool {
        self.opened.is_empty()
            && self.written.is_empty()
            && self.listed.is_empty()
            && self.absent.is_empty()
            && self.untraceable.is_none()
    }
}

/// Joins two optional reasons; a reason already present is not repeated.
fn join_reasons(first: Option<String>, second: Option<String>) -> Option<String> {
    match (first, second) {
        (None, second) => second,
        (first, None) => first,
        (Some(first), Some(second)) => {
            if first.split("; ").any(|reason| reason == second) {
                Some(first)
            } else {
                Some(format!("{first}; {second}"))
            }
        }
    }
}

/// One thing a unit observed. The path is repository-relative with `/`
/// (empty for the repository root), or absolute behind [`ABS_PREFIX`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Observation {
    /// A file that was opened and not written.
    Read(String),
    /// A folder whose entries were listed.
    Listed(String),
    /// A path that was looked up and did not exist.
    Absent(String),
    /// A path that was written (whether or not it was also opened).
    Written(String),
}

impl Observation {
    /// The observed path.
    pub fn path(&self) -> &str {
        match self {
            Observation::Read(path)
            | Observation::Listed(path)
            | Observation::Absent(path)
            | Observation::Written(path) => path,
        }
    }

    /// The kind as one word: `read`, `listed`, `absent` or `written`.
    pub fn kind(&self) -> &'static str {
        match self {
            Observation::Read(_) => "read",
            Observation::Listed(_) => "listed",
            Observation::Absent(_) => "absent",
            Observation::Written(_) => "written",
        }
    }

    /// True when the observation is digested after the run (a written path:
    /// what the run left behind); every other one is digested before it.
    pub fn after_run(&self) -> bool {
        matches!(self, Observation::Written(_))
    }

    /// True when the path lies outside the repository.
    pub fn is_outside_repo(&self) -> bool {
        self.path().starts_with(ABS_PREFIX)
    }
}

impl fmt::Display for Observation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let path = self.path();
        if path.is_empty() {
            write!(f, "{} .", self.kind())
        } else {
            write!(f, "{} {path}", self.kind())
        }
    }
}

/// The normalized observations of one unit run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observed {
    /// Every observation, sorted.
    pub observations: BTreeSet<Observation>,
    /// Why the trace cannot be trusted, from the [`TraceLog`] or from a path
    /// that could not be placed; `None` when it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untraceable: Option<String>,
}

impl Observed {
    /// The observations digested before the run (all but written ones).
    pub fn before_run(&self) -> impl Iterator<Item = &Observation> {
        self.observations.iter().filter(|obs| !obs.after_run())
    }

    /// The observations digested after the run (written ones).
    pub fn after_run(&self) -> impl Iterator<Item = &Observation> {
        self.observations.iter().filter(|obs| obs.after_run())
    }
}

/// The folders [`normalize`] needs: the repository root (and other spellings
/// of it) and the folders whose paths are dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceRoots {
    /// The repository root and any other spelling of it. A path under one of
    /// them is a repository path.
    pub repo: Vec<PathBuf>,
    /// Folders whose paths are dropped: the system temp folder and the git
    /// common folder. When a path lies under a repository root and a dropped
    /// folder, the more specific (longer) one decides.
    pub dropped: Vec<PathBuf>,
    /// Windows path rules: `\` and `/` separate, names compare
    /// case-insensitively, `\\?\` prefixes are removed. Defaults to the
    /// system phase runs on.
    pub windows: bool,
}

impl TraceRoots {
    /// Roots with `repo_root` only and nothing dropped.
    pub fn new(repo_root: impl Into<PathBuf>) -> Self {
        Self {
            repo: vec![repo_root.into()],
            dropped: Vec::new(),
            windows: cfg!(windows),
        }
    }

    /// Adds another spelling of the repository root.
    pub fn with_repo_alias(mut self, alias: impl Into<PathBuf>) -> Self {
        push_unique(&mut self.repo, alias.into());
        self
    }

    /// Adds a folder whose paths are dropped.
    pub fn with_dropped(mut self, dir: impl Into<PathBuf>) -> Self {
        push_unique(&mut self.dropped, dir.into());
        self
    }

    /// Chooses Windows (`true`) or Unix (`false`) path rules.
    pub fn with_windows_rules(mut self, windows: bool) -> Self {
        self.windows = windows;
        self
    }

    /// The roots of `repo`: its work tree root, the system temp folder and
    /// the git common folder, each also in its canonical spelling.
    pub fn for_repo(repo: &Repo) -> Self {
        let mut roots = Self::new(repo.root());
        let temp = std::env::temp_dir();
        push_unique(&mut roots.dropped, normalize_path(&temp));
        push_unique(&mut roots.dropped, temp);
        push_unique(&mut roots.dropped, repo.common_dir().to_path_buf());
        roots
    }

    /// The roots of the checkout that contains `dir` (see [`TraceRoots::for_repo`]).
    pub fn detect(dir: &Path) -> Result<Self, PhaseError> {
        Ok(Self::for_repo(&Repo::discover(dir)?))
    }
}

fn push_unique(list: &mut Vec<PathBuf>, path: PathBuf) {
    if !list.contains(&path) {
        list.push(path);
    }
}

/// Normalizes `log` (see [`Normalizer::normalize`]).
pub fn normalize(log: &TraceLog, roots: &TraceRoots, universe: &FileUniverse) -> Observed {
    Normalizer::new(roots, universe).normalize(log)
}

/// An absolute path split into its prefix and its names.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AbsPath {
    /// `C:` (upper-case drive letter) or `\\server\share` on Windows; empty
    /// on Unix.
    prefix: String,
    /// The names below the prefix, with `.` and `..` resolved.
    parts: Vec<String>,
}

/// What a raw path turned out to be.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Parsed {
    Abs(AbsPath),
    /// A device such as `\\.\pipe\x` or `\\.\NUL`: not a file.
    Device,
    /// Not absolute: the tracer broke its contract.
    Relative,
}

/// Where a raw path belongs.
enum Place {
    /// Inside the repository: the names below the root.
    Repo(Vec<String>),
    /// Outside the repository.
    Outside(AbsPath),
    /// Not an observation (temp, git, device, empty).
    Dropped,
}

/// The kind a raw path was reported as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RawKind {
    Opened,
    Written,
    Listed,
    Absent,
}

/// Normalizes trace logs against one repository and file universe; build it
/// once and use it for every unit.
#[derive(Debug, Clone)]
pub struct Normalizer {
    windows: bool,
    repo: Vec<AbsPath>,
    dropped: Vec<AbsPath>,
    /// Windows only: lower-case repository path (file or folder) -> the
    /// spelling the universe lists.
    casing: HashMap<String, String>,
}

impl Normalizer {
    /// A normalizer for `roots`, taking path spellings from `universe`.
    pub fn new(roots: &TraceRoots, universe: &FileUniverse) -> Self {
        let windows = roots.windows;
        let parse_roots = |list: &[PathBuf]| -> Vec<AbsPath> {
            list.iter()
                .filter_map(|path| match parse(&path.to_string_lossy(), windows) {
                    Parsed::Abs(abs) => Some(abs),
                    Parsed::Device | Parsed::Relative => None,
                })
                .collect()
        };
        let mut casing = HashMap::new();
        if windows {
            for (path, _) in universe.iter() {
                let dirs = path
                    .char_indices()
                    .filter(|(_, ch)| *ch == '/')
                    .map(|(index, _)| &path[..index]);
                for known in dirs.chain(std::iter::once(path)) {
                    casing
                        .entry(known.to_lowercase())
                        .or_insert_with(|| known.to_string());
                }
            }
        }
        Self {
            windows,
            repo: parse_roots(&roots.repo),
            dropped: parse_roots(&roots.dropped),
            casing,
        }
    }

    /// The observations of `log`:
    ///
    /// - a path that was written is one [`Observation::Written`], even when
    ///   it was also opened or looked up;
    /// - a listed folder is one [`Observation::Listed`], even when it was
    ///   also opened or looked up;
    /// - an opened path is an [`Observation::Read`], a path looked up and
    ///   not found an [`Observation::Absent`];
    /// - the repository root itself is only kept as a listed folder.
    ///
    /// A path that is not absolute makes the result untraceable: the tracer
    /// reports absolute paths, and guessing a base could skip a test.
    pub fn normalize(&self, log: &TraceLog) -> Observed {
        let mut untraceable = log.untraceable.clone();
        let mut sets: [BTreeSet<String>; 4] = Default::default();
        let groups = [
            (RawKind::Opened, &log.opened),
            (RawKind::Written, &log.written),
            (RawKind::Listed, &log.listed),
            (RawKind::Absent, &log.absent),
        ];
        for (slot, (kind, raws)) in groups.into_iter().enumerate() {
            for raw in raws {
                match self.resolve(raw, kind) {
                    Ok(Some(path)) => {
                        sets[slot].insert(path);
                    }
                    Ok(None) => {}
                    Err(reason) => untraceable = join_reasons(untraceable, Some(reason)),
                }
            }
        }
        let [opened, written, listed, absent] = sets;
        let mut observations = BTreeSet::new();
        for path in &written {
            if !path.is_empty() {
                observations.insert(Observation::Written(path.clone()));
            }
        }
        for path in &listed {
            observations.insert(Observation::Listed(path.clone()));
        }
        for path in &opened {
            if !path.is_empty() && !written.contains(path) && !listed.contains(path) {
                observations.insert(Observation::Read(path.clone()));
            }
        }
        for path in &absent {
            if !path.is_empty()
                && !written.contains(path)
                && !listed.contains(path)
                && !opened.contains(path)
            {
                observations.insert(Observation::Absent(path.clone()));
            }
        }
        Observed {
            observations,
            untraceable,
        }
    }

    /// The normalized path of `raw`, `None` when it is dropped, or an
    /// untraceable reason.
    fn resolve(&self, raw: &str, kind: RawKind) -> Result<Option<String>, String> {
        Ok(match self.place(raw)? {
            Place::Dropped => None,
            Place::Repo(parts) => self
                .pycache(parts, kind)
                .map(|parts| self.repo_spelling(&parts)),
            Place::Outside(AbsPath { prefix, parts }) => self
                .pycache(parts, kind)
                .map(|parts| format!("{ABS_PREFIX}{}", self.render_abs(&prefix, &parts))),
        })
    }

    /// Places `raw` inside or outside the repository, or drops it.
    fn place(&self, raw: &str) -> Result<Place, String> {
        if raw.is_empty() {
            return Ok(Place::Dropped);
        }
        let abs = match parse(raw, self.windows) {
            Parsed::Abs(abs) => abs,
            Parsed::Device => return Ok(Place::Dropped),
            Parsed::Relative => {
                return Err(format!("the trace has a path that is not absolute: {raw}"));
            }
        };
        // The most specific root decides; on a tie the repository wins, so
        // an observation is kept rather than lost.
        let best_repo = self
            .repo
            .iter()
            .filter(|root| self.under(&abs, root))
            .map(|root| root.parts.len())
            .max();
        let best_dropped = self
            .dropped
            .iter()
            .filter(|root| self.under(&abs, root))
            .map(|root| root.parts.len())
            .max();
        match best_repo {
            Some(repo) if best_dropped.is_none_or(|dropped| repo >= dropped) => {
                let rel: Vec<String> = abs.parts.get(repo..).unwrap_or_default().to_vec();
                if rel
                    .first()
                    .is_some_and(|first| self.same_name(first, ".git"))
                {
                    return Ok(Place::Dropped);
                }
                Ok(Place::Repo(rel))
            }
            _ if best_dropped.is_some() => Ok(Place::Dropped),
            _ => Ok(Place::Outside(abs)),
        }
    }

    /// True when `path` is `root` or lies below it.
    fn under(&self, path: &AbsPath, root: &AbsPath) -> bool {
        self.same_name(&path.prefix, &root.prefix)
            && path.parts.len() >= root.parts.len()
            && path
                .parts
                .iter()
                .zip(&root.parts)
                .all(|(a, b)| self.same_name(a, b))
    }

    fn same_name(&self, a: &str, b: &str) -> bool {
        if self.windows {
            a == b || a.to_lowercase() == b.to_lowercase()
        } else {
            a == b
        }
    }

    /// Applies the `__pycache__` rules (PEP 3147): an opened
    /// `__pycache__/NAME.TAG[.opt-N].pyc` becomes its source `NAME.py` in the
    /// parent folder; every other path with a `__pycache__` folder name is
    /// dropped (`None`).
    fn pycache(&self, parts: Vec<String>, kind: RawKind) -> Option<Vec<String>> {
        let Some(index) = parts.iter().position(|part| self.same_name(part, PYCACHE)) else {
            return Some(parts);
        };
        if kind != RawKind::Opened || index + 2 != parts.len() {
            return None;
        }
        let stem = pyc_source_stem(&parts[index + 1], self.windows)?;
        let mut source: Vec<String> = parts[..index].to_vec();
        source.push(format!("{stem}.py"));
        Some(source)
    }

    /// The repository-relative spelling of `parts`: on Windows the longest
    /// leading part the universe lists takes the universe's casing.
    fn repo_spelling(&self, parts: &[String]) -> String {
        if self.windows {
            for end in (1..=parts.len()).rev() {
                let key = parts[..end].join("/").to_lowercase();
                if let Some(known) = self.casing.get(&key) {
                    let mut out = known.clone();
                    for part in &parts[end..] {
                        out.push('/');
                        out.push_str(part);
                    }
                    return out;
                }
            }
        }
        parts.join("/")
    }

    fn render_abs(&self, prefix: &str, parts: &[String]) -> String {
        if self.windows {
            format!("{prefix}\\{}", parts.join("\\"))
        } else {
            format!("/{}", parts.join("/"))
        }
    }
}

/// The `NAME` of a PEP 3147 file name `NAME.TAG.pyc` or `NAME.TAG.opt-N.pyc`.
fn pyc_source_stem(name: &str, windows: bool) -> Option<&str> {
    let cut = name.len().checked_sub(4)?;
    let (base, ext) = (name.get(..cut)?, name.get(cut..)?);
    let is_pyc = if windows {
        ext.eq_ignore_ascii_case(".pyc")
    } else {
        ext == ".pyc"
    };
    if !is_pyc {
        return None;
    }
    let base = match base.rsplit_once('.') {
        Some((head, opt)) if opt.starts_with("opt-") => head,
        _ => base,
    };
    let (stem, tag) = base.rsplit_once('.')?;
    (!stem.is_empty() && !tag.is_empty()).then_some(stem)
}

/// Parses a raw tracer path under Windows or Unix rules.
fn parse(raw: &str, windows: bool) -> Parsed {
    if !windows {
        let Some(rest) = raw.strip_prefix('/') else {
            return Parsed::Relative;
        };
        return Parsed::Abs(AbsPath {
            prefix: String::new(),
            parts: lexical(rest.split('/')),
        });
    }
    let path = raw.replace('/', "\\");
    let path = if let Some(rest) =
        strip_prefix_ci(&path, r"\\?\UNC\").or_else(|| strip_prefix_ci(&path, r"\??\UNC\"))
    {
        format!(r"\\{rest}")
    } else if let Some(rest) = path
        .strip_prefix(r"\\?\")
        .or_else(|| path.strip_prefix(r"\??\"))
        .or_else(|| path.strip_prefix(r"\\.\"))
    {
        if !has_drive(rest) {
            return Parsed::Device;
        }
        rest.to_string()
    } else {
        path
    };
    if has_drive(&path) {
        let rest = &path[2..];
        if !rest.is_empty() && !rest.starts_with('\\') {
            // `C:name` is relative to the drive's current folder.
            return Parsed::Relative;
        }
        let letter = path[..1].to_ascii_uppercase();
        return Parsed::Abs(AbsPath {
            prefix: format!("{letter}:"),
            parts: lexical(rest.split('\\')),
        });
    }
    if let Some(rest) = path.strip_prefix(r"\\") {
        let mut names = rest.split('\\');
        let (Some(server), Some(share)) = (names.next(), names.next()) else {
            return Parsed::Relative;
        };
        if server.is_empty() || share.is_empty() {
            return Parsed::Relative;
        }
        return Parsed::Abs(AbsPath {
            prefix: format!(r"\\{server}\{share}"),
            parts: lexical(names),
        });
    }
    Parsed::Relative
}

/// Names without empty parts and `.`, with `..` resolved lexically.
fn lexical<'a, I: Iterator<Item = &'a str>>(names: I) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    for name in names {
        match name {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            name => parts.push(name.to_string()),
        }
    }
    parts
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

fn has_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Where digests are computed: the work tree root and its file universe.
#[derive(Debug, Clone, Copy)]
pub struct DigestContext<'a> {
    /// The work tree root that repository paths are relative to.
    pub root: &'a Path,
    /// The file universe at the time of digesting.
    pub universe: &'a FileUniverse,
}

impl<'a> DigestContext<'a> {
    /// A context for the work tree at `root` with `universe`.
    pub fn new(root: &'a Path, universe: &'a FileUniverse) -> Self {
        Self { root, universe }
    }
}

/// The digest of one observation (see [`digest_all`]).
pub fn digest(observation: &Observation, ctx: &DigestContext<'_>) -> Result<String, PhaseError> {
    let mut all = digest_all(std::iter::once(observation), ctx)?;
    Ok(all
        .remove(observation)
        .unwrap_or_else(|| ABSENT.to_string()))
}

/// The digest of every observation:
///
/// - a file inside the repository: its git blob id from the universe; a
///   repository path the universe does not list (a git-ignored file such as
///   a package in `.venv`) is digested like a file outside the repository;
/// - a file outside the repository: `len:<bytes>:mtime:<ns since 1970>`;
/// - a path that does not exist: [`ABSENT`]; a folder: [`DIR`];
/// - a listed folder: SHA-256 over its sorted entry names, without
///   `__pycache__` and, inside the repository, without the entries git
///   ignores (inside a submodule every entry counts; [`ABSENT`] when the
///   folder does not exist);
/// - [`Observation::Absent`]: [`ABSENT`] while the path is still missing,
///   else the digest of what is there now.
///
/// Git-ignored entries of all listed repository folders are found with one
/// `git check-ignore` call.
pub fn digest_all<'o, I>(
    observations: I,
    ctx: &DigestContext<'_>,
) -> Result<BTreeMap<Observation, String>, PhaseError>
where
    I: IntoIterator<Item = &'o Observation>,
{
    let mut digests = BTreeMap::new();
    let mut listings: Vec<RepoListing> = Vec::new();
    for observation in observations {
        match observation {
            Observation::Listed(dir) => {
                if let Some(abs) = dir.strip_prefix(ABS_PREFIX) {
                    let digest = match read_names(Path::new(abs)) {
                        Ok(Some(names)) => names_digest(names.into_iter().map(|(name, _)| name)),
                        Ok(None) => stat_digest(Path::new(abs)),
                        Err(_) => UNREADABLE.to_string(),
                    };
                    digests.insert(observation.clone(), digest);
                } else {
                    let on_disk = ctx.root.join(dir);
                    match read_names(&on_disk) {
                        Ok(Some(names)) if in_gitlink(ctx.universe, dir) => {
                            // Inside a submodule git cannot judge ignores:
                            // every entry counts.
                            digests.insert(
                                observation.clone(),
                                names_digest(names.into_iter().map(|(name, _)| name)),
                            );
                        }
                        Ok(Some(names)) => {
                            let known = universe_children(ctx.universe, dir);
                            let (kept, unknown): (Vec<_>, Vec<_>) = names
                                .into_iter()
                                .partition(|(name, _)| known.contains(&fold(name)));
                            listings.push(RepoListing {
                                observation: observation.clone(),
                                kept: kept.into_iter().map(|(name, _)| name).collect(),
                                unknown,
                            });
                        }
                        Ok(None) => {
                            digests.insert(observation.clone(), stat_digest(&on_disk));
                        }
                        Err(_) => {
                            digests.insert(observation.clone(), UNREADABLE.to_string());
                        }
                    }
                }
            }
            Observation::Read(path) | Observation::Absent(path) | Observation::Written(path) => {
                digests.insert(observation.clone(), path_digest(path, ctx));
            }
        }
    }
    if listings.is_empty() {
        return Ok(digests);
    }
    let mut candidates: Vec<String> = Vec::new();
    for listing in &listings {
        for (name, is_dir) in &listing.unknown {
            candidates.push(check_path(listing.observation.path(), name, *is_dir));
        }
    }
    let ignored = git_ignored(ctx.root, &candidates)?;
    for listing in listings {
        let RepoListing {
            observation,
            mut kept,
            unknown,
        } = listing;
        for (name, is_dir) in unknown {
            if !ignored.contains(&check_path(observation.path(), &name, is_dir)) {
                kept.push(name);
            }
        }
        digests.insert(observation, names_digest(kept));
    }
    Ok(digests)
}

/// A listed repository folder waiting for `git check-ignore`.
struct RepoListing {
    /// The [`Observation::Listed`] itself.
    observation: Observation,
    /// Entry names the universe explains (not ignored).
    kept: Vec<String>,
    /// Entry names the universe does not list, each with whether it is a
    /// folder: git may ignore them.
    unknown: Vec<(String, bool)>,
}

/// The digest of a path that was opened, written or looked up.
fn path_digest(path: &str, ctx: &DigestContext<'_>) -> String {
    if let Some(abs) = path.strip_prefix(ABS_PREFIX) {
        return stat_digest(Path::new(abs));
    }
    if let Some(blob) = ctx.universe.blob(path) {
        return blob.to_string();
    }
    if path.is_empty() {
        return DIR.to_string();
    }
    stat_digest(&ctx.root.join(path))
}

/// [`ABSENT`], [`DIR`], `len:<bytes>:mtime:<ns>` or [`UNREADABLE`].
fn stat_digest(path: &Path) -> String {
    match fs::metadata(path) {
        Ok(meta) if meta.is_dir() => DIR.to_string(),
        Ok(meta) => format!("len:{}:mtime:{}", meta.len(), mtime_ns(&meta)),
        Err(error) if is_missing(&error) => ABSENT.to_string(),
        Err(_) => UNREADABLE.to_string(),
    }
}

fn is_missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// Nanoseconds since 1970 of the modification time (negative before it).
fn mtime_ns(meta: &fs::Metadata) -> String {
    match meta.modified() {
        Ok(time) => match time.duration_since(UNIX_EPOCH) {
            Ok(after) => after.as_nanos().to_string(),
            Err(before) => format!("-{}", before.duration().as_nanos()),
        },
        Err(_) => "unknown".to_string(),
    }
}

/// The entry names of folder `dir` without `__pycache__`, each with whether
/// it is a folder; `None` when `dir` is missing or not a folder.
fn read_names(dir: &Path) -> io::Result<Option<Vec<(String, bool)>>> {
    match fs::metadata(dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(None),
        Err(error) if is_missing(&error) => return Ok(None),
        Err(error) => return Err(error),
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if fold(&name) == PYCACHE {
            continue;
        }
        let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
        names.push((name, is_dir));
    }
    Ok(Some(names))
}

/// The names (folded as by [`fold`]) of the entries directly inside the
/// repository folder `dir` that the universe lists or that hold files it lists.
fn universe_children(universe: &FileUniverse, dir: &str) -> BTreeSet<String> {
    let mut children = BTreeSet::new();
    for (path, _) in universe.under(dir) {
        let rest = if dir.is_empty() {
            path
        } else {
            match path.get(dir.len() + 1..) {
                Some(rest) => rest,
                None => continue,
            }
        };
        let child = rest.split('/').next().unwrap_or(rest);
        if !child.is_empty() {
            children.insert(fold(child));
        }
    }
    children
}

/// True when the repository folder `dir` is a submodule (a gitlink entry of
/// the universe) or lies inside one.
fn in_gitlink(universe: &FileUniverse, dir: &str) -> bool {
    !dir.is_empty()
        && dir
            .char_indices()
            .filter(|(_, ch)| *ch == '/')
            .map(|(index, _)| &dir[..index])
            .chain(std::iter::once(dir))
            .any(|prefix| universe.contains(prefix))
}

/// A name for comparing entries: lower case on Windows, as is elsewhere.
fn fold(name: &str) -> String {
    if cfg!(windows) {
        name.to_lowercase()
    } else {
        name.to_string()
    }
}

/// The repository-relative path of entry `name` of folder `dir` for
/// `git check-ignore`, with a trailing `/` for a folder.
fn check_path(dir: &str, name: &str, is_dir: bool) -> String {
    let mut path = if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    };
    if is_dir {
        path.push('/');
    }
    path
}

/// SHA-256 (lower-case hex) over the sorted `names`, each ended by NUL.
fn names_digest<I: IntoIterator<Item = String>>(names: I) -> String {
    let sorted: BTreeSet<String> = names.into_iter().collect();
    let mut hasher = Sha256::new();
    for name in &sorted {
        hasher.update(name.as_bytes());
        hasher.update(b"\0");
    }
    hex(hasher.finalize().as_slice())
}

/// The digest of the environment a unit ran with: SHA-256 (lower-case hex)
/// over the sorted `NAME=VALUE` pairs, each ended by NUL. Phase's own run
/// variables ([`RUN_ENV_PREFIX`], any case) and names with `=` (such as
/// the hidden per-drive `=C:` variables of Windows) are left out, so no two
/// environments hash the same text.
pub fn env_digest<I, K, V>(vars: I) -> String
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    let pairs: BTreeSet<(String, String)> = vars
        .into_iter()
        .filter(|(name, _)| {
            let name = name.as_ref();
            !name.is_empty() && !name.contains('=') && !is_run_variable(name)
        })
        .map(|(name, value)| (name.as_ref().to_string(), value.as_ref().to_string()))
        .collect();
    let mut hasher = Sha256::new();
    for (name, value) in &pairs {
        hasher.update(name.as_bytes());
        hasher.update(b"=");
        hasher.update(value.as_bytes());
        hasher.update(b"\0");
    }
    hex(hasher.finalize().as_slice())
}

/// [`env_digest`] of this process's environment.
pub fn current_env_digest() -> String {
    env_digest(std::env::vars_os().map(|(name, value)| {
        (
            name.to_string_lossy().into_owned(),
            value.to_string_lossy().into_owned(),
        )
    }))
}

/// True for phase's own run variables (`PHASE_*`, any case).
pub fn is_run_variable(name: &str) -> bool {
    name.as_bytes()
        .get(..RUN_ENV_PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(RUN_ENV_PREFIX.as_bytes()))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The `paths` (repository-relative, a folder with a trailing `/`) that git
/// ignores in the work tree at `root`.
fn git_ignored(root: &Path, paths: &[String]) -> Result<BTreeSet<String>, PhaseError> {
    if paths.is_empty() {
        return Ok(BTreeSet::new());
    }
    let mut input = Vec::new();
    for path in paths {
        input.extend_from_slice(path.as_bytes());
        input.push(0);
    }
    let mut command = Command::new("git");
    command
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(root)
        .args(["check-ignore", "--stdin", "-z"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in GIT_REDIRECT_ENV {
        command.env_remove(name);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            PhaseError::prereq_missing("git is not installed or not on PATH")
                .with_hint("install git and make sure `git` runs in a terminal")
        } else {
            PhaseError::from(error)
        }
    })?;
    let writer = child.stdin.take().map(|mut stdin| {
        // Written on its own thread so a full stdout pipe cannot deadlock us.
        thread::spawn(move || -> io::Result<()> {
            stdin.write_all(&input)?;
            stdin.flush()
        })
    });
    let output = child.wait_with_output()?;
    if let Some(handle) = writer {
        match handle.join() {
            Ok(result) => result?,
            Err(_) => {
                return Err(PhaseError::git_error(
                    "writing paths to `git check-ignore` failed",
                ));
            }
        }
    }
    // Exit 1 means that no path is ignored.
    match output.status.code() {
        Some(0) | Some(1) => {}
        code => {
            let status =
                code.map_or_else(|| "was killed".to_string(), |c| format!("exited with {c}"));
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(PhaseError::git_error(format!(
                "`git check-ignore` {status}: {stderr}"
            )));
        }
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pyc_names() {
        assert_eq!(pyc_source_stem("a.cpython-313.pyc", true), Some("a"));
        assert_eq!(pyc_source_stem("a.cpython-313.opt-1.pyc", true), Some("a"));
        assert_eq!(pyc_source_stem("a.cpython-313.opt-2.PYC", true), Some("a"));
        assert_eq!(pyc_source_stem("a.cpython-313.opt-2.PYC", false), None);
        assert_eq!(pyc_source_stem("a.pyc", true), None);
        assert_eq!(pyc_source_stem("a.txt", true), None);
        assert_eq!(pyc_source_stem(".pyc", true), None);
    }

    #[test]
    fn windows_parse() {
        let abs = |prefix: &str, parts: &[&str]| {
            Parsed::Abs(AbsPath {
                prefix: prefix.to_string(),
                parts: parts.iter().map(|p| (*p).to_string()).collect(),
            })
        };
        assert_eq!(parse(r"c:\a\.\b\..\c", true), abs("C:", &["a", "c"]));
        assert_eq!(parse(r"\\?\C:\a", true), abs("C:", &["a"]));
        assert_eq!(parse(r"\??\C:\a", true), abs("C:", &["a"]));
        assert_eq!(parse(r"\\.\C:\a", true), abs("C:", &["a"]));
        assert_eq!(parse(r"\\?\UNC\srv\sh\a", true), abs(r"\\srv\sh", &["a"]));
        assert_eq!(parse("//srv/sh/a", true), abs(r"\\srv\sh", &["a"]));
        assert_eq!(parse(r"\\.\pipe\x", true), Parsed::Device);
        assert_eq!(parse(r"\\.\NUL", true), Parsed::Device);
        assert_eq!(parse("C:a", true), Parsed::Relative);
        assert_eq!(parse(r"src\a.py", true), Parsed::Relative);
        assert_eq!(parse(r"\\srv", true), Parsed::Relative);
        assert_eq!(parse("/a/b", false), abs("", &["a", "b"]));
        assert_eq!(parse("a/b", false), Parsed::Relative);
    }

    #[test]
    fn no_tracer_check_fails_and_run_is_refused() {
        let tracer = NoTracer;
        assert_eq!(tracer.check(), Err(NO_TRACER_REASON.to_string()));
        assert!(NO_TRACER_REASON.contains("phase traces on Windows"));
        let error = tracer
            .run("echo", &RunOptions::new(), Path::new("."))
            .expect_err("no tracer cannot run");
        assert_eq!(error.code(), "command_failed");
    }

    #[test]
    #[cfg(not(all(windows, has_trace_bins)))]
    fn stub_windows_tracer_is_not_built_yet() {
        assert_eq!(
            WindowsTracer::default().check(),
            Err(NOT_BUILT_REASON.to_string())
        );
        assert!(
            WindowsTracer::default()
                .run("echo", &RunOptions::new(), Path::new("."))
                .is_err()
        );
    }

    #[test]
    fn tracer_picks_by_platform() {
        let result = tracer().check();
        if cfg!(all(windows, has_trace_bins)) {
            assert!(
                result.is_ok(),
                "expected working Windows tracer: {result:?}"
            );
        } else if cfg!(windows) {
            assert!(result.is_err());
        } else {
            assert_eq!(result, Err(NO_TRACER_REASON.to_string()));
        }
    }
}
