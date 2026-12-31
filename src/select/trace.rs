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
//!   folder, the git common folder, the work tree's own `.git`, phase's queue
//!   folder and the run state of other programs ([`run_state_paths`]) are dropped,
//!   and so is npm's log folder `_logs` with its files when `_cacache` (npm's
//!   cache) lies next to it (FND-059); cargo's `.rustc_info.json` is dropped
//!   too when its folder also holds `CACHEDIR.TAG`, as every cargo target
//!   folder does (T-371), and Vitest's `_manifest-*.json` directly in a
//!   `.vitest-cache` folder and its `results.json` in `.vite/vitest` or one
//!   folder below it are dropped too (T-398); a listed folder of these kinds
//!   leaves the names out as well; Flutter's notes about a build hook in
//!   `.dart_tool/hooks_runner` are dropped and left out of listings the same way
//!   ([`is_flutter_hook_note`], GitHub #72); Flutter's notes in the `bin/cache`
//!   folder of its SDK are dropped and left out the same way
//!   ([`is_flutter_sdk_note`], GitHub #77), pub's cached package version and
//!   advisory lists under `hosted/<server>/.cache/` are dropped and left out of
//!   listings the same way ([`is_pub_version_list`]; which packages a test uses
//!   is fixed by `pubspec.lock` and `.dart_tool/package_config.json`, which
//!   stay inputs), and so are the packages that cargo
//!   downloads for every project ([`is_cargo_registry`], GitHub #86); a `__pycache__` `.pyc` read becomes a
//!   read of its source (PEP 3147) and every other `__pycache__` path is dropped.
//! - [`digest`] and [`digest_all`] compute the digest of each observation: a
//!   git blob id for a repository file, length, modification time and (up to
//!   [`MAX_CONTENT_HASH_BYTES`]) SHA-256 content hash for any other file —
//!   except pub's `.dart_tool/package_graph.json` (without `version` on root
//!   packages) and `.flutter-plugins-dependencies` (without `date_created`),
//!   which digest to `json:<sha256>` so a new build number or date selects no
//!   test (GitHub #79) — a `pubspec.yaml` read only by the shared Flutter tool
//!   digests to `without-version:<sha256>` (without its top-level `version:`
//!   line, GitHub #79) — a hash of the entry names for a listed folder, a hash
//!   of the names that match for a folder searched with a pattern
//!   ([`Observation::Searched`], T-394), and [`ABSENT`] for a path that does
//!   not exist. Written paths are digested after the run, every other
//!   observation before it ([`Observation::after_run`]); the caller decides
//!   when to call. [`digest_matches`] compares a recorded non-listing digest
//!   against what is on disk now, hashing lazily at most once per path.
//! - [`env_digest`] and [`env_snapshot`] hash the environment a unit ran with,
//!   leaving out `PHASE_*` run variables and the session/terminal/agent
//!   variables of [`SESSION_ENV_RULES`]. Every unit run and test build starts
//!   without the session variables ([`strip_session_env`],
//!   [`strip_session_env_options`]), so selection stays complete (DEC-044).
//!
//! # Outputs are not inputs (T-228)
//!
//! A file the test writes during its run is treated as its output, not as an
//! input: the unit's record keeps a [`Observation::Written`] for it (so a
//! parallel batch can still detect two units that clash), but records the
//! digest [`OUTPUT`], which matches whatever the file holds later. A path the
//! run both read and wrote is one `Written` observation (see
//! [`Normalizer::normalize`]); its earlier reads and look-ups are dropped, in
//! any process of the unit's tree. Listed folders stay. The unit's own test
//! file (and, for Rust, its executable and dep-info files) is the exception:
//! it stays a read even when the run writes it, because the self check needs
//! it.
//!
//! A test whose result depends on the old content of a file it overwrites is
//! flaky, not changed: phase does not select it when that file changes.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::fmt::{self, Write as _};
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{PoisonError, RwLock};
use std::thread;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::PhaseError;
use crate::git::{Repo, normalize_path};
use crate::queue::QUEUE_DIR_ENV;
use crate::runner::{RunOptions, RunOutcome};
use crate::select::files::FileUniverse;

/// Why [`NoTracer`] fails its check.
pub const NO_TRACER_REASON: &str = "no tracer on this system yet (phase traces on Windows)";

/// Why the Windows tracer fails its check until it is built (T-202).
pub const NOT_BUILT_REASON: &str = "not built yet";

/// Why a tracer that only has [`Tracer::run`] gives no log per test file.
pub const CANNOT_SPLIT_REASON: &str = "this tracer cannot tell the test files of one command apart";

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

    /// Runs `command`, which runs several test files, as [`Tracer::run`] does
    /// and returns what it observed split by test file (DEC-078). A tracer
    /// that cannot tell the files apart puts everything in the shared log.
    fn run_split(
        &self,
        command: &str,
        options: &RunOptions,
        log_dir: &Path,
    ) -> Result<(RunOutcome, SplitTrace), PhaseError> {
        let (outcome, log) = self.run(command, options, log_dir)?;
        Ok((
            outcome,
            SplitTrace::not_split(log, None, CANNOT_SPLIT_REASON),
        ))
    }

    /// Runs `command`, one Vitest call of several test files, as [`Tracer::run`]
    /// does and returns what it observed split by worker process (DEC-084):
    /// [`SplitTrace::files`] has the number of each worker, its
    /// `VITEST_WORKER_ID`, in the place of a test file. Only Vitest knows which
    /// file it gave to which worker; [`SplitTrace::by_test_file`] takes that and
    /// puts the files in.
    fn run_split_by_worker(
        &self,
        command: &str,
        options: &RunOptions,
        log_dir: &Path,
    ) -> Result<(RunOutcome, SplitTrace), PhaseError> {
        let (outcome, log) = self.run(command, options, log_dir)?;
        Ok((
            outcome,
            SplitTrace::not_split(log, None, CANNOT_SPLIT_REASON),
        ))
    }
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

/// The recorded digest of a path the unit wrote during its run (T-228). A
/// written path is an output of the unit, not an input: [`digest_matches`]
/// accepts whatever the path holds later, so a log, lock or cache file that
/// every run rewrites never makes the unit "changed". A path that cargo made has
/// it too: the unit has what it was built from as its inputs (T-376).
pub const OUTPUT: &str = "output";

/// Maximum file size (64 MiB) for which a content SHA-256 hash is computed for
/// non-tracked files (git-ignored repository files and files outside the
/// repository). Files above this limit keep `len:<bytes>:mtime:<ns>` only.
pub const MAX_CONTENT_HASH_BYTES: u64 = 64 * 1024 * 1024;

/// Environment variables with this prefix (any case) are phase's own run
/// variables, such as `PHASE_CHANGED_FILES`; [`env_digest`] leaves them out
/// while unit runs keep them.
pub const RUN_ENV_PREFIX: &str = "PHASE_";

/// Number of hex characters stored per variable value in [`EnvSnapshot::vars`]
/// (first 8 bytes of SHA-256).
pub const ENV_VALUE_HASH_LEN: usize = 16;

/// How a session, terminal or agent environment variable name is matched
/// (ASCII case-insensitively).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvRule {
    /// Exact variable name, compared without ASCII case.
    Exact(&'static str),
    /// Variable name prefix, compared without ASCII case.
    Prefix(&'static str),
}

impl EnvRule {
    /// True when `name` matches this rule (ASCII case-insensitive).
    pub fn matches(self, name: &str) -> bool {
        match self {
            EnvRule::Exact(exact) => matches_exact(exact, name),
            EnvRule::Prefix(prefix) => matches_prefix(prefix, name),
        }
    }
}

/// A parsed `[test_select] ignore_env` rule (DEC-102), matched ASCII
/// case-insensitively like [`EnvRule`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnedEnvRule {
    /// Exact variable name (`FOO`).
    Exact(String),
    /// Variable name prefix (`FOO_*`, stored without the trailing `*`).
    Prefix(String),
}

impl OwnedEnvRule {
    /// True when `name` matches this rule (ASCII case-insensitive).
    pub fn matches(&self, name: &str) -> bool {
        match self {
            OwnedEnvRule::Exact(exact) => matches_exact(exact, name),
            OwnedEnvRule::Prefix(prefix) => matches_prefix(prefix, name),
        }
    }
}

fn matches_exact(exact: &str, name: &str) -> bool {
    name.eq_ignore_ascii_case(exact)
}

fn matches_prefix(prefix: &str, name: &str) -> bool {
    name.as_bytes()
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
}

/// Parses one `[test_select] ignore_env` entry (DEC-102).
///
/// An entry is an ASCII variable name (`[A-Za-z_][A-Za-z0-9_]*`), with at most
/// one `*` allowed at its end for a prefix match. An empty name, `*` alone,
/// anything else and `PATH` (or any prefix that matches `PATH`) are rejected.
pub fn parse_ignore_env(entry: &str) -> Result<OwnedEnvRule, String> {
    if entry.is_empty() {
        return Err("is empty".to_string());
    }
    let (stem, is_prefix) = match entry.strip_suffix('*') {
        Some(stem) => (stem, true),
        None => (entry, false),
    };
    if stem.is_empty() {
        return Err("`*` alone would ignore every environment variable".to_string());
    }
    let mut chars = stem.chars();
    let valid_start = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    let valid_rest = chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid_start || !valid_rest {
        return Err(format!(
            "`{entry}` must be a variable name (ASCII letters, digits and `_`, not starting with a digit) with at most one `*` at its end"
        ));
    }
    let rule = if is_prefix {
        OwnedEnvRule::Prefix(stem.to_string())
    } else {
        OwnedEnvRule::Exact(stem.to_string())
    };
    if rule.matches("PATH") {
        return Err(format!("`{entry}` matches PATH, which cannot be ignored"));
    }
    Ok(rule)
}

/// Extra `[test_select] ignore_env` rules active for the current
/// `phase test-changed` run (DEC-102).
static EXTRA_IGNORE_ENV: RwLock<Vec<OwnedEnvRule>> = RwLock::new(Vec::new());

/// Guard returned by [`with_ignore_env`]: restores the previous extra
/// `ignore_env` rules when dropped.
pub struct IgnoreEnvGuard {
    previous: Vec<OwnedEnvRule>,
}

impl Drop for IgnoreEnvGuard {
    fn drop(&mut self) {
        let mut guard = EXTRA_IGNORE_ENV
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        *guard = std::mem::take(&mut self.previous);
    }
}

/// Activates `entries` (already validated from `[test_select] ignore_env`) for
/// [`is_session_variable`], [`env_snapshot`], [`strip_session_env`] and
/// [`strip_session_env_options`] until the returned guard is dropped (DEC-102).
pub fn with_ignore_env(entries: &[String]) -> IgnoreEnvGuard {
    let parsed: Vec<OwnedEnvRule> = entries
        .iter()
        .filter_map(|entry| parse_ignore_env(entry).ok())
        .collect();
    let mut guard = EXTRA_IGNORE_ENV
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    let previous = std::mem::replace(&mut *guard, parsed);
    IgnoreEnvGuard { previous }
}

/// Built-in list of environment variables that only identify a session, a
/// terminal or an agent (T-340). Every unit run and test build of
/// `phase test-changed` starts without them ([`strip_session_env`],
/// [`strip_session_env_options`]), so [`env_digest`] can leave them out while
/// keeping selection complete (DEC-044). Every other `PHASE_*` variable stays untouched.
pub const SESSION_ENV_RULES: &[EnvRule] = &[
    // AI coding agents and their session/messaging handles.
    EnvRule::Prefix("CLAUDE_"),
    EnvRule::Exact("CLAUDECODE"),
    EnvRule::Exact("AI_AGENT"),
    EnvRule::Prefix("ORCA_"),
    EnvRule::Prefix("ANTIGRAVITY_"),
    EnvRule::Prefix("AGY_"),
    EnvRule::Prefix("GEMINI_CLI"),
    EnvRule::Prefix("CODEX_"),
    // What coding agents set for the programs they start.
    EnvRule::Exact("GIT_EDITOR"),
    EnvRule::Exact("COREPACK_ENABLE_AUTO_PIN"),
    EnvRule::Exact("BUN_ENABLE_CRASH_REPORTING"),
    EnvRule::Exact("NoDefaultCurrentDirectoryInExePath"),
    // Workflow tools (todo / dossier) agent and session identifiers.
    EnvRule::Exact("TODO_AGENT"),
    EnvRule::Exact("TODO_SESSION"),
    EnvRule::Exact("DOSSIER_AGENT"),
    // Shell invocation depth, working directory and last command.
    EnvRule::Exact("SHLVL"),
    EnvRule::Exact("PWD"),
    EnvRule::Exact("OLDPWD"),
    EnvRule::Exact("_"),
    // What the shell that starts phase sets: Git Bash, PowerShell and cmd.exe
    // differ in these (T-396). `HOME` is handled by [`home_is_user_folder`].
    EnvRule::Exact("SHELL"),
    EnvRule::Exact("EXEPATH"),
    EnvRule::Exact("MSYSTEM"),
    EnvRule::Exact("PLINK_PROTOCOL"),
    EnvRule::Exact("TERM"),
    EnvRule::Exact("COLORTERM"),
    EnvRule::Exact("GIT_ASKPASS"),
    EnvRule::Exact("SSH_ASKPASS"),
    EnvRule::Exact("GCM_INTERACTIVE"),
    EnvRule::Exact("GIT_TERMINAL_PROMPT"),
    EnvRule::Prefix("POWERSHELL_"),
    EnvRule::Exact("!EXITCODE"),
    // The prompt text that cmd.exe sets for everything it starts.
    EnvRule::Exact("PROMPT"),
    // Electron / Chromium host process handles.
    EnvRule::Prefix("EFC_"),
    EnvRule::Exact("CHROME_CRASHPAD_PIPE_NAME"),
    // Terminal emulators, editors and Windows session markers.
    EnvRule::Exact("WT_SESSION"),
    EnvRule::Exact("WT_PROFILE_ID"),
    EnvRule::Exact("TERM_SESSION_ID"),
    EnvRule::Prefix("VSCODE_"),
    EnvRule::Exact("SESSIONNAME"),
    EnvRule::Prefix("FPS_BROWSER_"),
    // Meant only for `phase test-changed` itself, not for the tests it starts.
    EnvRule::Exact("PHASE_TEST_ALL"),
    EnvRule::Exact("PHASE_TEST_SELECTION_PATH"),
];

/// Python's compiled-module folder (PEP 3147).
const PYCACHE: &str = "__pycache__";

/// npm's log folder: npx writes a log file into it at each start (FND-059).
const NPM_LOG_DIR: &str = "_logs";

/// npm's cache folder, which holds [`NPM_LOG_DIR`] next to it, wherever
/// `npm_config_cache` puts it.
const NPM_CACHE_DIR: &str = "_cacache";

/// The file cargo rewrites in its target folder with the answers of
/// `rustc -vV` (T-371). The toolchain is already part of the digest, so the
/// file is no input of a test.
const CARGO_RUSTC_INFO: &str = ".rustc_info.json";

/// The tag file cargo writes into every target folder (T-371). A folder that
/// holds it is a cargo target folder, and [`CARGO_RUSTC_INFO`] there is no
/// input.
const CACHEDIR_TAG: &str = "CACHEDIR.TAG";

/// The folder in cargo's home for what cargo downloads from a registry, which
/// also holds [`CACHEDIR_TAG`], and its folders for the index, the packed and
/// the unpacked packages (GitHub #86).
const CARGO_REGISTRY: &str = "registry";
const CARGO_REGISTRY_FOLDERS: [&str; 3] = ["index", "cache", "src"];

/// Vitest 5's cache folder. Its module manifest `_manifest-<name>-<8 hex>.json`
/// lies directly in it; Vitest writes it when a key changed and reads it only
/// to write it again, so it is no input of a test (T-398).
const VITEST_CACHE_DIR: &str = ".vitest-cache";

/// The start of the name of that manifest (T-398).
const VITEST_MANIFEST_START: &str = "_manifest-";

/// Vite's folder, which holds [`VITEST_DIR`] (T-398).
const VITE_DIR: &str = ".vite";

/// Vitest's folder under [`VITE_DIR`] (T-398).
const VITEST_DIR: &str = "vitest";

/// Vitest's results file, in [`VITEST_DIR`] or one folder below it. It keeps
/// the run times and failures of the last run, only to order the files, so it
/// is no input of a test (T-398).
const VITEST_RESULTS: &str = "results.json";

/// Dart's folder of a package, which holds [`HOOKS_RUNNER_DIR`].
const DART_TOOL_DIR: &str = ".dart_tool";

/// The folder in which Flutter keeps the state of the build hooks.
const HOOKS_RUNNER_DIR: &str = "hooks_runner";

/// The folder in [`HOOKS_RUNNER_DIR`] with what a package's hooks share.
const HOOKS_SHARED_DIR: &str = "shared";

/// The lock of a build hook.
const HOOK_LOCK: &str = ".lock";

/// The notes in the `<hash>` folder of a build hook that are no input of a test.
const HOOK_NOTES: [&str; 4] = [
    HOOK_LOCK,
    "stdout.txt",
    "stderr.txt",
    "dependencies.dependencies_hash_file.json",
];

/// Flutter's notes in the `bin/cache` folder of its SDK, which are no input of a
/// test: they hold when Flutter last looked for a new version and who holds a
/// lock (GitHub #77). `flutter.version.json`, `engine.stamp` and every other file
/// there stay inputs, so a Flutter upgrade runs every test.
const FLUTTER_SDK_NOTES: [&str; 3] = [
    "flutter_version_check.stamp",
    "lockfile",
    "flutter.bat.lock",
];

/// The file in the `<hash>` folder of a build hook that names what it built.
const HOOK_OUTPUT: &str = "output.json";

/// The key of [`HOOK_OUTPUT`] that says when the hook ran.
const HOOK_OUTPUT_TIME: &str = "timestamp";

/// The file pub writes with the dependency graph of the package, directly in
/// [`DART_TOOL_DIR`] (GitHub #79).
const PUB_PACKAGE_GRAPH: &str = "package_graph.json";

/// The file Flutter writes with its plugin paths and `date_created` (GitHub #79).
const FLUTTER_PLUGINS_DEPS: &str = ".flutter-plugins-dependencies";

/// Prefix of a content-only SHA-256 digest for a JSON file whose ignored fields
/// can change its length (GitHub #79).
const JSON_DIGEST_PREFIX: &str = "json:";

/// Prefix of a content-only SHA-256 digest of a `pubspec.yaml` without its
/// top-level `version:` line (a line that starts with `version:` in column 1)
/// (GitHub #79).
pub const WITHOUT_VERSION: &str = "without-version:";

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
    /// Folders that were asked only for the entries that match a pattern, each
    /// with the pattern as NT got it (`pnpm"*` for `pnpm.*`, see
    /// [`Observation::Searched`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub searched: BTreeSet<(String, String)>,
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
        self.searched.extend(other.searched);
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

    /// Adds everything `other` observed, like [`TraceLog::merge`], but also
    /// keeps each reason once when `other` has several.
    pub fn add(&mut self, other: &TraceLog) {
        self.opened.extend(other.opened.iter().cloned());
        self.written.extend(other.written.iter().cloned());
        self.listed.extend(other.listed.iter().cloned());
        self.searched.extend(other.searched.iter().cloned());
        self.absent.extend(other.absent.iter().cloned());
        for reason in other.untraceable.iter().flat_map(|all| all.split("; ")) {
            self.mark_untraceable(reason);
        }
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
            && self.searched.is_empty()
            && self.absent.is_empty()
            && self.untraceable.is_none()
    }
}

/// Why a run could not be split by test file, and what is known of its test
/// programs all the same. It reads as the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotSplit {
    /// Why the run could not be split.
    pub reason: String,
    /// What all test programs of the run and the processes below them observed
    /// together, as opposed to the tool and the compiler. `None` when the
    /// tracer cannot tell which processes those are.
    pub testers: Option<TraceLog>,
}

impl std::ops::Deref for NotSplit {
    type Target = str;

    fn deref(&self) -> &str {
        &self.reason
    }
}

/// What one traced run of several test files observed, split by test file
/// (DEC-078, DEC-084).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SplitTrace {
    /// Absolute OS path of a test file -> what the process that ran it and all
    /// processes below that one observed. A file no process ran is missing:
    /// nothing is known about it alone, only [`SplitTrace::whole`] holds it.
    /// After [`Tracer::run_split_by_worker`] the key is the worker number.
    pub files: BTreeMap<String, TraceLog>,
    /// What all other processes observed: it belongs to every file.
    pub shared: TraceLog,
    /// Why the run could not be split; `None` when it could. With a reason,
    /// `files` is empty and `shared` holds everything the run observed.
    pub unusable: Option<NotSplit>,
}

impl SplitTrace {
    /// A run that could not be split because of `reason`: all of `log` is
    /// shared. `testers` is the part of it that the test programs observed
    /// ([`NotSplit::testers`]).
    pub fn not_split(log: TraceLog, testers: Option<TraceLog>, reason: impl Into<String>) -> Self {
        Self {
            files: BTreeMap::new(),
            shared: log,
            unusable: Some(NotSplit {
                reason: reason.into(),
                testers,
            }),
        }
    }

    /// Gives each test file what its worker processes observed, in a run that is
    /// split by worker number ([`Tracer::run_split_by_worker`]). `workers` has
    /// every test file the command was to run, with the numbers of the workers
    /// that Vitest ran it in: more than one when several Vitest projects have the
    /// file, none when Vitest named none.
    ///
    /// The run counts as not split when a file has no process of its own (it ran
    /// in a thread or a browser), when two files ran in one process (Vitest does
    /// not isolate them), or when a worker process ran none of the files: the log
    /// of a file could then miss something. Which processes ran tests is not
    /// known in such a run, so [`NotSplit::testers`] is `None`.
    pub fn by_test_file(self, workers: &BTreeMap<String, BTreeSet<String>>) -> Self {
        if self.unusable.is_some() {
            return self;
        }
        match self.logs_by_test_file(workers) {
            Ok(files) => Self { files, ..self },
            Err(reason) => Self::not_split(self.whole(), None, reason),
        }
    }

    /// The log of each test file of `workers`, or why it is not known (see
    /// [`SplitTrace::by_test_file`]).
    fn logs_by_test_file(
        &self,
        workers: &BTreeMap<String, BTreeSet<String>>,
    ) -> Result<BTreeMap<String, TraceLog>, String> {
        let mut logs: BTreeMap<String, TraceLog> = BTreeMap::new();
        let mut file_of: BTreeMap<&str, &str> = BTreeMap::new();
        for (file, numbers) in workers {
            if numbers.is_empty() {
                return Err(format!("no worker process is known for {file}"));
            }
            let log = logs.entry(file.clone()).or_default();
            for number in numbers {
                let Some(worker) = self.files.get(number) else {
                    return Err(format!(
                        "no process has the number {number} of the worker that ran {file}"
                    ));
                };
                if let Some(other) = file_of.insert(number, file) {
                    return Err(format!(
                        "the worker process with the number {number} ran both {other} and {file}"
                    ));
                }
                log.add(worker);
            }
        }
        match self
            .files
            .keys()
            .find(|number| !file_of.contains_key(number.as_str()))
        {
            Some(number) => Err(format!(
                "the worker process with the number {number} ran no test file of the call"
            )),
            None => Ok(logs),
        }
    }

    /// Everything the run observed, in one log.
    pub fn whole(&self) -> TraceLog {
        let mut all = self.shared.clone();
        for log in self.files.values() {
            all.add(log);
        }
        all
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
    /// A folder that was asked only for the entries that match a pattern, as
    /// cmd does in each `PATH` folder for the program it starts (T-394).
    Searched {
        /// The folder.
        folder: String,
        /// The pattern as NT got it. Win32 passes `*` and `?` on as `<`, `>`
        /// and `"` where DOS had rules of its own, see [`matches_pattern`].
        pattern: String,
    },
    /// A path that was looked up and did not exist.
    Absent(String),
    /// A path that was written (whether or not it was also opened).
    Written(String),
}

impl Observation {
    /// The observed path; for a search the folder.
    pub fn path(&self) -> &str {
        match self {
            Observation::Read(path)
            | Observation::Listed(path)
            | Observation::Searched { folder: path, .. }
            | Observation::Absent(path)
            | Observation::Written(path) => path,
        }
    }

    /// Which entries of the folder were asked for, as a pattern: `*` for all of
    /// them. `None` when the observation is not about the entries of a folder.
    pub fn pattern(&self) -> Option<&str> {
        match self {
            Observation::Listed(_) => Some(ALL_NAMES),
            Observation::Searched { pattern, .. } => Some(pattern),
            Observation::Read(_) | Observation::Absent(_) | Observation::Written(_) => None,
        }
    }

    /// The path as a report names it: `.` for the repository root, and a search
    /// with its pattern the way a person writes it, such as
    /// `abs:C:\tools (pnpm.*)`.
    pub fn shown(&self) -> String {
        let path = match self.path() {
            "" => ".",
            path => path,
        };
        match self {
            Observation::Searched { pattern, .. } => {
                format!("{path} ({})", shown_pattern(pattern))
            }
            _ => path.to_string(),
        }
    }

    /// The kind as one word: `read`, `listed`, `searched`, `absent` or
    /// `written`.
    pub fn kind(&self) -> &'static str {
        match self {
            Observation::Read(_) => "read",
            Observation::Listed(_) => "listed",
            Observation::Searched { .. } => "searched",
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
        write!(f, "{} {}", self.kind(), self.shown())
    }
}

/// The pattern of a listing: every name matches it.
const ALL_NAMES: &str = "*";

/// `pattern` as a person writes it, without the signs of NT.
pub fn shown_pattern(pattern: &str) -> String {
    pattern
        .chars()
        .map(|sign| match sign {
            '<' => '*',
            '>' => '?',
            '"' => '.',
            other => other,
        })
        .collect()
}

/// True when phase can tell which names `pattern` matches. The others count as a
/// listing of the whole folder: `*`, one with a sign that no file name can hold,
/// and one that could not be written to the log as it was (`\u{FFFD}` stands for
/// half of a UTF-16 pair).
fn is_judgeable(pattern: &str) -> bool {
    pattern != ALL_NAMES
        && !pattern.is_empty()
        && !pattern
            .chars()
            .any(|sign| sign.is_control() || "\\/|\u{FFFD}".contains(sign))
}

/// True when NT finds an entry called `name` with `pattern`
/// (`FsRtlIsNameInExpression`). Letters match without case, and these signs
/// stand for:
///
/// - `*`: any characters, also none;
/// - `?`: one character;
/// - `<` (`DOS_STAR`, from the `*` in `*.txt`): any characters up to the last
///   `.` of the name, which may be the last one it takes;
/// - `>` (`DOS_QM`, from `?`): one character, but nothing before a `.` and at
///   the end of the name;
/// - `"` (`DOS_DOT`, from the `.` in `pnpm.*`): a `.`, or nothing at the end of
///   the name.
///
/// A character is one UTF-16 unit, as in NT. When in doubt a name matches: one
/// too many can only select a test that need not run, one too few would leave
/// out a test that must run.
pub fn matches_pattern(pattern: &str, name: &str) -> bool {
    const DOT: u16 = b'.' as u16;
    let pattern: Vec<u16> = pattern.encode_utf16().collect();
    let name: Vec<u16> = name.encode_utf16().collect();
    let end = pattern.len();
    // From the end of the name to its start: `rest[p]` says whether the pattern
    // from sign `p` on matches the name behind this character.
    let mut rest = vec![false; end + 1];
    let mut here = vec![false; end + 1];
    for at in (0..=name.len()).rev() {
        let letter = name.get(at).copied();
        // NT also counts the last character as taken when only signs are left
        // that may stand for nothing.
        here[end] = at + 1 >= name.len();
        for (p, &sign) in pattern.iter().enumerate().rev() {
            here[p] = match (u8::try_from(sign), letter) {
                (Ok(b'*' | b'<' | b'>' | b'"'), None) => here[p + 1],
                (_, None) => false,
                (Ok(b'<'), Some(DOT)) if !name[at + 1..].contains(&DOT) => {
                    here[p + 1] || rest[p + 1]
                }
                (Ok(b'*' | b'<'), Some(_)) => here[p + 1] || rest[p],
                (Ok(b'>'), Some(DOT)) => here[p + 1],
                (Ok(b'>' | b'?'), Some(_)) => rest[p + 1],
                (Ok(b'"'), Some(letter)) => letter == DOT && rest[p + 1],
                (_, Some(letter)) => is_same_letter(sign, letter) && rest[p + 1],
            };
        }
        here[end] = at == name.len();
        std::mem::swap(&mut rest, &mut here);
    }
    rest[0]
}

/// True when two UTF-16 units may be the same letter for NT, which compares
/// them in upper case by a table of its own. Rust's rules join all pairs that
/// the table joins, and a few more.
fn is_same_letter(a: u16, b: u16) -> bool {
    if a == b {
        return true;
    }
    let (Some(a), Some(b)) = (char::from_u32(a.into()), char::from_u32(b.into())) else {
        return false;
    };
    a.to_uppercase().eq(b.to_uppercase()) || a.to_lowercase().eq(b.to_lowercase())
}

/// True when a search for `pattern` in the folder of `path` finds the entry
/// `path`: by its name, or by the 8.3 name it has on disk.
pub fn search_finds(pattern: &str, path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    matches_pattern(pattern, &name.to_string_lossy())
        || short_names(path)
            .is_ok_and(|short| short.values().any(|short| matches_pattern(pattern, short)))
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

    /// What this and `other`, the observations of two logs, are together: the
    /// same as [`Normalizer::normalize`] of the merged logs. With it, what all
    /// test files of a call share is normalized once.
    pub fn joined(&self, other: &Observed) -> Observed {
        let all = || self.observations.iter().chain(&other.observations);
        let (mut written, mut listed) = (BTreeSet::new(), BTreeSet::new());
        let (mut searched, mut read) = (BTreeSet::new(), BTreeSet::new());
        for observation in all() {
            match observation {
                Observation::Written(path) => written.insert(path),
                Observation::Listed(path) => listed.insert(path),
                Observation::Searched { folder, .. } => searched.insert(folder),
                Observation::Read(path) => read.insert(path),
                Observation::Absent(_) => false,
            };
        }
        let is_known = |path: &String| {
            written.contains(path) || listed.contains(path) || searched.contains(path)
        };
        let stays = |observation: &&Observation| match observation {
            Observation::Written(_) | Observation::Listed(_) => true,
            Observation::Searched { folder, .. } => !listed.contains(folder),
            Observation::Read(path) => !is_known(path),
            Observation::Absent(path) => !is_known(path) && !read.contains(path),
        };
        Observed {
            observations: all().filter(stays).cloned().collect(),
            untraceable: join_reasons(self.untraceable.clone(), other.untraceable.clone()),
        }
    }
}

/// The folders [`normalize`] needs: the repository root (and other spellings
/// of it) and the folders whose paths are dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceRoots {
    /// The repository root and any other spelling of it. A path under one of
    /// them is a repository path.
    pub repo: Vec<PathBuf>,
    /// Folders and files whose paths are dropped: the system temp folder, the
    /// git common folder, and the run state of phase and other programs (see
    /// [`run_state_paths`]). A
    /// path under one of them is dropped, and the file path names exactly
    /// that file. When a path lies under a repository root and a dropped
    /// entry, the more specific (longer) one decides.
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
    /// the git common folder, each also in its canonical spelling, and the
    /// run state of phase and other programs (see [`run_state_paths`]). Phase's queue
    /// folder (`%LOCALAPPDATA%\phase\queue`, or `PHASE_QUEUE_DIR`) changes
    /// with every phase run, and Dart's telemetry files
    /// (`%APPDATA%\.dart-tool\dart-flutter-telemetry-session.json` and
    /// `dart-flutter-telemetry.log`) change with every Flutter run on the PC.
    /// They only say when something ran and hold no content a test depends
    /// on (DEC-044, DEC-082), so they are dropped.
    pub fn for_repo(repo: &Repo) -> Self {
        let mut roots = Self::new(repo.root());
        let temp = std::env::temp_dir();
        push_unique(&mut roots.dropped, normalize_path(&temp));
        push_unique(&mut roots.dropped, temp);
        push_unique(&mut roots.dropped, repo.common_dir().to_path_buf());
        for path in run_state_paths(|name| std::env::var_os(name)) {
            push_unique(&mut roots.dropped, path);
        }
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

/// The files in which Cargo notes when it last used which package, with those
/// SQLite puts next to them, and its two empty lock files. Every start of Cargo
/// opens them for writing.
const CARGO_LAST_USE: [&str; 6] = [
    ".package-cache",
    ".package-cache-mutate",
    ".global-cache",
    ".global-cache-journal",
    ".global-cache-wal",
    ".global-cache-shm",
];

/// The run state of phase, Dart, Cargo and PowerShell, which is no input of a
/// test (DEC-082):
/// phase's queue folder (`PHASE_QUEUE_DIR` when set, else
/// `%LOCALAPPDATA%\phase\queue`, the folder the queue uses), and Dart's two
/// telemetry files `%APPDATA%\.dart-tool\dart-flutter-telemetry-session.json`
/// and `%APPDATA%\.dart-tool\dart-flutter-telemetry.log`, [`CARGO_LAST_USE`]
/// in the home folder of Cargo, and the start-up profiles of PowerShell, which
/// only say what to compile first. `get` reads one
/// environment variable, such as `std::env::var_os`; an empty value counts as
/// unset, as it does for the queue itself.
pub fn run_state_paths(get: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let non_empty = |name: &str| get(name).filter(|value| !value.is_empty());
    let queue = non_empty(QUEUE_DIR_ENV).map(PathBuf::from).or_else(|| {
        non_empty("LOCALAPPDATA").map(|base| PathBuf::from(base).join("phase").join("queue"))
    });
    let mut paths: Vec<PathBuf> = queue.into_iter().collect();
    if let Some(appdata) = non_empty("APPDATA") {
        let dart_tool = PathBuf::from(appdata).join(".dart-tool");
        paths.push(dart_tool.join("dart-flutter-telemetry-session.json"));
        paths.push(dart_tool.join("dart-flutter-telemetry.log"));
    }
    let cargo_home = non_empty("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| non_empty("USERPROFILE").map(|home| PathBuf::from(home).join(".cargo")));
    if let Some(home) = cargo_home {
        paths.extend(CARGO_LAST_USE.map(|name| home.join(name)));
    }
    if let Some(local) = non_empty("LOCALAPPDATA") {
        let microsoft = PathBuf::from(local).join("Microsoft");
        for shell in ["PowerShell", r"Windows\PowerShell"] {
            for mode in ["Interactive", "NonInteractive"] {
                paths.push(
                    microsoft
                        .join(shell)
                        .join(format!("StartupProfileData-{mode}")),
                );
            }
        }
    }
    paths
}

/// True when `file` (absolute) is one of the [`run_state_paths`] or below one.
/// A trace does not hold them any more, but a mark of an older phase may.
pub fn is_run_state(file: &str) -> bool {
    let plain = |path: &str| path.replace('\\', "/").to_lowercase();
    let file = plain(file);
    run_state_paths(|name| std::env::var_os(name))
        .iter()
        .filter_map(|path| path.to_str())
        .any(|path| {
            file.strip_prefix(&plain(path))
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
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
    /// Not an observation (temp, git, device, npm's log folder, cargo's
    /// `.rustc_info.json` in a target folder, Vitest's manifest and results
    /// file, empty).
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
    ///   also opened, looked up or searched with a pattern;
    /// - a folder that was only searched is one [`Observation::Searched`] for
    ///   each pattern. It counts as listed when phase cannot tell what matches
    ///   ([`is_judgeable`]) or when it is on the network, where the server
    ///   compares by rules of its own;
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
        let [opened, written, mut listed, absent] = sets;
        let mut searched: BTreeSet<(String, &str)> = BTreeSet::new();
        for (raw, pattern) in &log.searched {
            match self.resolve(raw, RawKind::Listed) {
                Ok(Some(folder)) if is_judgeable(pattern) && !self.is_on_network(raw) => {
                    searched.insert((folder, pattern));
                }
                Ok(Some(folder)) => {
                    listed.insert(folder);
                }
                Ok(None) => {}
                Err(reason) => untraceable = join_reasons(untraceable, Some(reason)),
            }
        }
        searched.retain(|(folder, _)| !listed.contains(folder));
        let folders: BTreeSet<&String> = searched.iter().map(|(folder, _)| folder).collect();
        let is_folder = |path: &String| listed.contains(path) || folders.contains(path);
        let mut observations = BTreeSet::new();
        for path in &written {
            if !path.is_empty() {
                observations.insert(Observation::Written(path.clone()));
            }
        }
        for path in &listed {
            observations.insert(Observation::Listed(path.clone()));
        }
        for (folder, pattern) in &searched {
            observations.insert(Observation::Searched {
                folder: folder.clone(),
                pattern: (*pattern).to_string(),
            });
        }
        for path in &opened {
            if !path.is_empty() && !written.contains(path) && !is_folder(path) {
                observations.insert(Observation::Read(path.clone()));
            }
        }
        for path in &absent {
            if !path.is_empty()
                && !written.contains(path)
                && !is_folder(path)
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

    /// True when `raw` lies on a network share.
    fn is_on_network(&self, raw: &str) -> bool {
        matches!(parse(raw, self.windows), Parsed::Abs(abs) if abs.prefix.starts_with('\\'))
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
        if self.is_npm_log_path(&abs)
            || self.is_cargo_rustc_info(&abs)
            || self.is_vitest_cache_file(&abs)
            || self.is_flutter_hook_file(&abs)
            || self.is_flutter_sdk_file(&abs)
            || self.is_pub_version_list_file(&abs)
            || self.is_cargo_registry_file(&abs)
        {
            return Ok(Place::Dropped);
        }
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

    /// True when `abs` is npm's log folder or lies below it: a folder named
    /// `_logs` whose parent folder also holds `_cacache`, npm's cache. npx
    /// writes a log file there at each start and lists the folder, which
    /// would select every unit that runs through npx, while the folder is no
    /// input of a test (FND-059). A `_logs` folder with no `_cacache` beside
    /// it stays.
    fn is_npm_log_path(&self, abs: &AbsPath) -> bool {
        abs.parts.iter().enumerate().any(|(index, part)| {
            self.same_name(part, NPM_LOG_DIR)
                && Path::new(&self.render_abs(&abs.prefix, &abs.parts[..index]))
                    .join(NPM_CACHE_DIR)
                    .is_dir()
        })
    }

    /// True when `abs` is cargo's `.rustc_info.json` in a target folder, that
    /// is a file of that name whose folder also holds `CACHEDIR.TAG` (T-371).
    /// Cargo rewrites it on every clippy run, and it holds only what
    /// `rustc -vV` answered, which the toolchain part of the digest covers.
    fn is_cargo_rustc_info(&self, abs: &AbsPath) -> bool {
        let Some((name, dir)) = abs.parts.split_last() else {
            return false;
        };
        self.same_name(name, CARGO_RUSTC_INFO)
            && is_cargo_target_folder(Path::new(&self.render_abs(&abs.prefix, dir)))
    }

    /// True when `abs` is one of Vitest's cache files that no test reads
    /// (T-398), see [`is_vitest_cache_path`].
    fn is_vitest_cache_file(&self, abs: &AbsPath) -> bool {
        is_vitest_cache_path(Path::new(&self.render_abs(&abs.prefix, &abs.parts)))
    }

    /// True when `abs` is one of Flutter's notes about a build hook, see
    /// [`is_flutter_hook_note`].
    fn is_flutter_hook_file(&self, abs: &AbsPath) -> bool {
        is_flutter_hook_note(Path::new(&self.render_abs(&abs.prefix, &abs.parts)))
    }

    /// True when `abs` is one of Flutter's notes in an SDK's `bin/cache` folder,
    /// see [`is_flutter_sdk_note`].
    fn is_flutter_sdk_file(&self, abs: &AbsPath) -> bool {
        is_flutter_sdk_note(Path::new(&self.render_abs(&abs.prefix, &abs.parts)))
    }

    /// True when `abs` is one of pub's cached package version or advisory lists,
    /// see [`is_pub_version_list`].
    fn is_pub_version_list_file(&self, abs: &AbsPath) -> bool {
        is_pub_version_list(Path::new(&self.render_abs(&abs.prefix, &abs.parts)))
    }

    /// True when `abs` is something cargo downloads for every project, see
    /// [`is_cargo_registry`].
    fn is_cargo_registry_file(&self, abs: &AbsPath) -> bool {
        is_cargo_registry(Path::new(&self.render_abs(&abs.prefix, &abs.parts)))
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

/// What `fs::metadata` said about a path.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PathState {
    /// A file with its length and its modification time (see [`mtime_ns`]).
    File { len: u64, mtime: String },
    /// A folder.
    Folder,
    /// Nothing is there.
    Missing,
    /// The look-up failed for another reason.
    Unreadable,
}

/// The entry names of a folder without `__pycache__`, each with whether it is
/// a folder; `None` when the folder cannot be read.
type FolderNames = Option<Vec<(String, bool)>>;

/// What one look-up on a thread of [`DigestContext::look_up`] found.
type Found = (PathBuf, PathState, Option<FolderNames>);

/// The fewest paths worth a thread of their own in [`DigestContext::look_up`].
const MIN_PATHS_PER_THREAD: usize = 64;

/// Where digests are computed: the work tree root, its file universe and what
/// was found out about the paths git does not track. Each such path is looked
/// up, listed and hashed at most once per context (T-381), so a context lives
/// for one selection or one recording, during which no test or build runs. A
/// new selection or recording needs a new context to see changes on disk.
#[derive(Debug, Clone)]
pub struct DigestContext<'a> {
    /// The work tree root that repository paths are relative to.
    pub root: &'a Path,
    /// The file universe at the time of digesting.
    pub universe: &'a FileUniverse,
    /// Cached SHA-256 content hashes for non-tracked files, keyed by OS path.
    /// Computed lazily and at most once per path per context.
    content_hashes: RefCell<HashMap<PathBuf, Result<String, io::ErrorKind>>>,
    /// Cached SHA-256 content hashes without a top-level `version:` line, keyed
    /// by OS path. Computed lazily and at most once per path per context.
    without_version_hashes: RefCell<HashMap<PathBuf, Result<String, io::ErrorKind>>>,
    /// What each path is, keyed by OS path.
    states: RefCell<HashMap<PathBuf, PathState>>,
    /// The entry names of each listed or searched folder, keyed by OS path.
    listings: RefCell<HashMap<PathBuf, FolderNames>>,
    /// The [`short_names`] of each searched folder, keyed by OS path; `None`
    /// when they cannot be read.
    short_names: RefCell<HashMap<PathBuf, Option<ShortNames>>>,
    /// How many paths were looked up on disk.
    lookups: Cell<usize>,
}

impl<'a> DigestContext<'a> {
    /// A context for the work tree at `root` with `universe`.
    pub fn new(root: &'a Path, universe: &'a FileUniverse) -> Self {
        Self {
            root,
            universe,
            content_hashes: RefCell::new(HashMap::new()),
            without_version_hashes: RefCell::new(HashMap::new()),
            states: RefCell::new(HashMap::new()),
            listings: RefCell::new(HashMap::new()),
            short_names: RefCell::new(HashMap::new()),
            lookups: Cell::new(0),
        }
    }

    /// How many times this context asked the file system what a path is.
    pub fn lookups(&self) -> usize {
        self.lookups.get()
    }

    /// Looks up the paths of `observations` that git does not track, and lists
    /// the listed and searched folders, on several threads (at most the number of cores
    /// minus one). [`digest_all`] and [`digest_matches`] then answer from
    /// memory; a path that is not looked up here is looked up when needed.
    pub fn look_up<'o, I>(&self, observations: I)
    where
        I: IntoIterator<Item = &'o Observation>,
    {
        // Each path once, with whether its entry names are needed too.
        let mut wanted: BTreeMap<PathBuf, bool> = BTreeMap::new();
        for observation in observations {
            let path = observation.path();
            let list = observation.pattern().is_some();
            let on_disk = match path.strip_prefix(ABS_PREFIX) {
                Some(abs) => PathBuf::from(abs),
                None if !list && (path.is_empty() || self.universe.contains(path)) => continue,
                None => self.root.join(path),
            };
            *wanted.entry(on_disk).or_default() |= list;
        }
        wanted.retain(|path, _| !self.states.borrow().contains_key(path));
        let wanted: Vec<(PathBuf, bool)> = wanted.into_iter().collect();
        if wanted.is_empty() {
            return;
        }
        let cores = thread::available_parallelism().map_or(1, usize::from);
        let threads = cores
            .saturating_sub(1)
            .min(wanted.len().div_ceil(MIN_PATHS_PER_THREAD))
            .max(1);
        let found: Vec<Found> = thread::scope(|scope| {
            // A thread that cannot start or fails leaves its paths to the
            // look-up on demand.
            let handles: Vec<_> = wanted
                .chunks(wanted.len().div_ceil(threads))
                .filter_map(|chunk| {
                    thread::Builder::new()
                        .spawn_scoped(scope, move || find_all(chunk))
                        .ok()
                })
                .collect();
            handles
                .into_iter()
                .filter_map(|handle| handle.join().ok())
                .flatten()
                .collect()
        });
        self.lookups.set(self.lookups.get() + found.len());
        let mut states = self.states.borrow_mut();
        let mut listings = self.listings.borrow_mut();
        for (path, state, names) in found {
            if let Some(names) = names {
                listings.insert(path.clone(), names);
            }
            states.insert(path, state);
        }
    }

    /// What is at `path`, looked up once for the lifetime of this context.
    fn state(&self, path: &Path) -> PathState {
        if let Some(known) = self.states.borrow().get(path) {
            return known.clone();
        }
        let state = path_state(path);
        self.lookups.set(self.lookups.get() + 1);
        self.states
            .borrow_mut()
            .insert(path.to_path_buf(), state.clone());
        state
    }

    /// The entry names of the folder `dir`, read once for the lifetime of this
    /// context.
    fn names(&self, dir: &Path) -> Listing {
        match self.state(dir) {
            PathState::Folder => {}
            PathState::File { .. } | PathState::Missing => return Listing::NoFolder,
            PathState::Unreadable => return Listing::Unreadable,
        }
        let known = self.listings.borrow().get(dir).cloned();
        let names = known.unwrap_or_else(|| {
            let names = read_names(dir).ok();
            self.listings
                .borrow_mut()
                .insert(dir.to_path_buf(), names.clone());
            names
        });
        names.map_or(Listing::Unreadable, Listing::Names)
    }

    /// The entry names of the folder `dir` that a search for `pattern` finds,
    /// by the name itself or by the 8.3 name next to it.
    fn names_like(&self, dir: &Path, pattern: &str) -> Listing {
        let mut names = match self.names(dir) {
            Listing::Names(names) if pattern != ALL_NAMES => names,
            all => return all,
        };
        let mut known = self.short_names.borrow_mut();
        let short = known
            .entry(dir.to_path_buf())
            .or_insert_with(|| short_names(&dir.join(ALL_NAMES)).ok());
        let Some(short) = short else {
            return Listing::Unreadable;
        };
        names.retain(|(name, _)| {
            matches_pattern(pattern, name)
                || short
                    .get(name)
                    .is_some_and(|short| matches_pattern(pattern, short))
        });
        Listing::Names(names)
    }

    /// The SHA-256 hex digest of the file at `path`, computed lazily and
    /// cached for the lifetime of this context.
    fn file_sha256(&self, path: &Path) -> Result<String, io::ErrorKind> {
        if let Some(cached) = self.content_hashes.borrow().get(path) {
            return cached.clone();
        }
        let result = if let Some(content) = pub_file_content(path) {
            content
                .map(|bytes| hex(Sha256::digest(&bytes).as_slice()))
                .map_err(|error| error.kind())
        } else if is_flutter_hook_output(path) {
            sha256_hook_output(path)
        } else {
            sha256_file(path)
        };
        self.content_hashes
            .borrow_mut()
            .insert(path.to_path_buf(), result.clone());
        result
    }

    /// The SHA-256 hex digest of the file at `path` without any top-level
    /// `version:` line, computed lazily and cached for the lifetime of this
    /// context.
    fn file_sha256_without_version(&self, path: &Path) -> Result<String, io::ErrorKind> {
        if let Some(cached) = self.without_version_hashes.borrow().get(path) {
            return cached.clone();
        }
        let result = sha256_without_version(path);
        self.without_version_hashes
            .borrow_mut()
            .insert(path.to_path_buf(), result.clone());
        result
    }
}

/// What listing a path gives.
enum Listing {
    /// The entry names, each with whether it is a folder.
    Names(Vec<(String, bool)>),
    /// The path is missing or not a folder.
    NoFolder,
    /// The folder cannot be read.
    Unreadable,
}

/// Looks up every path of `wanted` and lists the folders marked for it.
fn find_all(wanted: &[(PathBuf, bool)]) -> Vec<Found> {
    wanted
        .iter()
        .map(|(path, list)| {
            let state = path_state(path);
            let names = (*list && state == PathState::Folder).then(|| read_names(path).ok());
            (path.clone(), state, names)
        })
        .collect()
}

/// Asks the file system what is at `path`.
fn path_state(path: &Path) -> PathState {
    match fs::metadata(path) {
        Ok(meta) if meta.is_dir() => PathState::Folder,
        Ok(meta) => PathState::File {
            len: meta.len(),
            mtime: mtime_ns(&meta),
        },
        Err(error) if is_missing(&error) => PathState::Missing,
        Err(_) => PathState::Unreadable,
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
/// - a tracked file inside the repository: its git blob id from the universe;
///   a repository path the universe does not list (a git-ignored file such as
///   a package in `.venv` or build output) is digested like a file outside the
///   repository;
/// - a non-tracked file (git-ignored repository file or file outside the
///   repository): `len:<bytes>:mtime:<ns since 1970>:sha256:<hex>` for files
///   up to [`MAX_CONTENT_HASH_BYTES`], or `len:<bytes>:mtime:<ns since 1970>`
///   for larger files;
/// - a path that does not exist: [`ABSENT`]; a folder: [`DIR`];
/// - a listed folder: SHA-256 over its sorted entry names, without
///   `__pycache__`, without cargo's `.rustc_info.json` in a cargo target
///   folder (T-371), without Vitest's manifest and results file in their
///   folders (T-398) and, inside the repository, without the entries git
///   ignores (inside a submodule every entry counts; [`ABSENT`] when the
///   folder does not exist);
/// - a searched folder: the same over the names that its pattern finds now, by
///   the name itself or by its 8.3 name ([`matches_pattern`]);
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
            Observation::Listed(dir) | Observation::Searched { folder: dir, .. } => {
                let pattern = observation.pattern().unwrap_or(ALL_NAMES);
                if let Some(abs) = dir.strip_prefix(ABS_PREFIX) {
                    let digest = match ctx.names_like(Path::new(abs), pattern) {
                        Listing::Names(names) => {
                            names_digest(names.into_iter().map(|(name, _)| name))
                        }
                        Listing::NoFolder => stat_digest(Path::new(abs), ctx),
                        Listing::Unreadable => UNREADABLE.to_string(),
                    };
                    digests.insert(observation.clone(), digest);
                } else {
                    let on_disk = ctx.root.join(dir);
                    match ctx.names_like(&on_disk, pattern) {
                        Listing::Names(names) if in_gitlink(ctx.universe, dir) => {
                            // Inside a submodule git cannot judge ignores:
                            // every entry counts.
                            digests.insert(
                                observation.clone(),
                                names_digest(names.into_iter().map(|(name, _)| name)),
                            );
                        }
                        Listing::Names(names) => {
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
                        Listing::NoFolder => {
                            digests.insert(observation.clone(), stat_digest(&on_disk, ctx));
                        }
                        Listing::Unreadable => {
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

/// A listed or searched repository folder waiting for `git check-ignore`.
struct RepoListing {
    /// The observation itself.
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
        return stat_digest(Path::new(abs), ctx);
    }
    if let Some(blob) = ctx.universe.blob(path) {
        return blob.to_string();
    }
    if path.is_empty() {
        return DIR.to_string();
    }
    stat_digest(&ctx.root.join(path), ctx)
}

/// Compares a recorded non-listing observation digest against the current
/// state of `path` (repository-relative or behind [`ABS_PREFIX`]).
///
/// - Digests starting with [`WITHOUT_VERSION`] compare against the SHA-256 of
///   the file's text without any top-level `version:` line (for a file that
///   git lists as well as any other file); a missing file does not match.
/// - Tracked repository files compare by git blob id from `ctx.universe`.
/// - Non-tracked files (git-ignored repository files and files outside the
///   repository) compare by length and modification time first: equal length
///   and mtime means unchanged without reading. Otherwise, equal length and
///   equal content SHA-256 (for files up to [`MAX_CONTENT_HASH_BYTES`], hashed
///   lazily and cached in `ctx`) means unchanged. Anything else is changed.
/// - [`OUTPUT`] (a path the unit wrote) matches anything.
/// - Folders ([`DIR`]), missing paths ([`ABSENT`]) and unreadable paths
///   ([`UNREADABLE`]) compare by exact digest equality.
pub fn digest_matches(recorded: &str, path: &str, ctx: &DigestContext<'_>) -> bool {
    // A record of an older phase may still have one of these files.
    let file = Path::new(path.strip_prefix(ABS_PREFIX).unwrap_or(path));
    if is_flutter_hook_note(file)
        || is_flutter_sdk_note(file)
        || is_pub_version_list(file)
        || is_cargo_registry(file)
    {
        return true;
    }
    if recorded == OUTPUT {
        return true;
    }
    if recorded.starts_with(WITHOUT_VERSION) {
        return without_version_digest_matches(recorded, path, ctx);
    }
    if let Some(abs) = path.strip_prefix(ABS_PREFIX) {
        return stat_digest_matches(recorded, Path::new(abs), ctx);
    }
    if let Some(blob) = ctx.universe.blob(path) {
        return recorded == blob;
    }
    if path.is_empty() {
        return recorded == DIR;
    }
    stat_digest_matches(recorded, &ctx.root.join(path), ctx)
}

/// Digests the file at `path` as `without-version:<sha256>`: the SHA-256 of
/// its text without any line starting with `version:` in column 1 (GitHub #79).
/// Returns `None` when `path` is not a readable file within
/// [`MAX_CONTENT_HASH_BYTES`].
pub fn digest_without_version(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_CONTENT_HASH_BYTES {
        return None;
    }
    sha256_without_version(path)
        .ok()
        .map(|hash| format!("{WITHOUT_VERSION}{hash}"))
}

/// Compares a [`WITHOUT_VERSION`] digest against the file on disk now (tracked
/// or untracked, inside or outside the repository). A missing file does not
/// match.
fn without_version_digest_matches(recorded: &str, path: &str, ctx: &DigestContext<'_>) -> bool {
    let Some(expected_hash) = parse_without_version_digest(recorded) else {
        return false;
    };
    let on_disk = match path.strip_prefix(ABS_PREFIX) {
        Some(abs) => PathBuf::from(abs),
        None if path.is_empty() => return false,
        None => ctx.root.join(path),
    };
    match ctx.state(&on_disk) {
        PathState::File { len, .. } if len <= MAX_CONTENT_HASH_BYTES => ctx
            .file_sha256_without_version(&on_disk)
            .is_ok_and(|actual| actual == expected_hash),
        PathState::File { .. } | PathState::Folder | PathState::Missing | PathState::Unreadable => {
            false
        }
    }
}

/// Parses `without-version:<64-hex-chars>` and returns the SHA-256 hex digest.
fn parse_without_version_digest(digest: &str) -> Option<&str> {
    let hash = digest.strip_prefix(WITHOUT_VERSION)?;
    (hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(hash)
}

/// [`ABSENT`], [`DIR`], `json:<hex>`, `len:<bytes>:mtime:<ns>[:sha256:<hex>]`
/// or [`UNREADABLE`].
fn stat_digest(path: &Path, ctx: &DigestContext<'_>) -> String {
    match ctx.state(path) {
        PathState::Folder => DIR.to_string(),
        PathState::File { len, mtime } => {
            if len <= MAX_CONTENT_HASH_BYTES {
                match ctx.file_sha256(path) {
                    Ok(hash) if pub_file_kind(path).is_some() => {
                        format!("{JSON_DIGEST_PREFIX}{hash}")
                    }
                    Ok(hash) => format!("len:{len}:mtime:{mtime}:sha256:{hash}"),
                    Err(kind) if is_missing_kind(kind) => ABSENT.to_string(),
                    Err(_) => UNREADABLE.to_string(),
                }
            } else {
                format!("len:{len}:mtime:{mtime}")
            }
        }
        PathState::Missing => ABSENT.to_string(),
        PathState::Unreadable => UNREADABLE.to_string(),
    }
}

/// Compares `recorded` against the file, folder or missing path at `path`.
fn stat_digest_matches(recorded: &str, path: &Path, ctx: &DigestContext<'_>) -> bool {
    match ctx.state(path) {
        PathState::Folder => recorded == DIR,
        PathState::File { len, mtime } => {
            if let Some(expected_hash) = parse_json_digest(recorded) {
                if len > MAX_CONTENT_HASH_BYTES {
                    return false;
                }
                return ctx
                    .file_sha256(path)
                    .is_ok_and(|actual| actual == expected_hash);
            }
            let Some(rec) = parse_stat_digest(recorded) else {
                return false;
            };
            if len != rec.len {
                return false;
            }
            if rec.mtime != "unknown" && mtime == rec.mtime {
                return true;
            }
            let Some(expected_hash) = rec.sha256 else {
                return false;
            };
            if len > MAX_CONTENT_HASH_BYTES {
                return false;
            }
            ctx.file_sha256(path)
                .is_ok_and(|actual| actual == expected_hash)
        }
        PathState::Missing => recorded == ABSENT,
        PathState::Unreadable => recorded == UNREADABLE,
    }
}

/// Parses `json:<64-hex-chars>` and returns the SHA-256 hex digest.
fn parse_json_digest(digest: &str) -> Option<&str> {
    let hash = digest.strip_prefix(JSON_DIGEST_PREFIX)?;
    (hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(hash)
}

/// Parsed fields of `len:<bytes>:mtime:<ns>[:sha256:<hex>]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StatDigest<'a> {
    len: u64,
    mtime: &'a str,
    sha256: Option<&'a str>,
}

fn parse_stat_digest(digest: &str) -> Option<StatDigest<'_>> {
    let rest = digest.strip_prefix("len:")?;
    let (len_str, rest) = rest.split_once(":mtime:")?;
    let len = len_str.parse::<u64>().ok()?;
    let (mtime, sha256) = match rest.split_once(":sha256:") {
        Some((mtime, hash)) => {
            if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
            (mtime, Some(hash))
        }
        None => (rest, None),
    };
    if mtime.is_empty() || mtime.contains(':') {
        return None;
    }
    Some(StatDigest { len, mtime, sha256 })
}

/// Streams `path` through SHA-256 and returns the lower-case hex digest.
fn sha256_file(path: &Path) -> Result<String, io::ErrorKind> {
    let mut file = fs::File::open(path).map_err(|error| error.kind())?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let count = file.read(&mut buf).map_err(|error| error.kind())?;
        if count == 0 {
            break;
        }
        hasher.update(&buf[..count]);
    }
    Ok(hex(hasher.finalize().as_slice()))
}

/// SHA-256 (lower-case hex) of the text of `path` without any top-level
/// `version:` line (a line that starts with `version:` in column 1).
fn sha256_without_version(path: &Path) -> Result<String, io::ErrorKind> {
    let bytes = fs::read(path).map_err(|error| error.kind())?;
    Ok(sha256_bytes_without_version(&bytes))
}

fn sha256_bytes_without_version(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    for line in bytes.split_inclusive(|&byte| byte == b'\n') {
        if !line.starts_with(b"version:") {
            hasher.update(line);
        }
    }
    hex(hasher.finalize().as_slice())
}

/// The SHA-256 of a build hook's `output.json` without its `timestamp`, which
/// Flutter renews even when the hook built the same. A file that is no JSON
/// object is hashed as it is. The length check of [`digest_matches`] stays as
/// it is: the time stamp always has the same length.
fn sha256_hook_output(path: &Path) -> Result<String, io::ErrorKind> {
    let bytes = fs::read(path).map_err(|error| error.kind())?;
    let without_time = match serde_json::from_slice(&bytes) {
        Ok(serde_json::Value::Object(mut object)) => {
            object.remove(HOOK_OUTPUT_TIME);
            serde_json::to_vec(&object).ok()
        }
        _ => None,
    };
    let content = without_time.as_deref().unwrap_or(&bytes);
    Ok(hex(Sha256::digest(content).as_slice()))
}

/// Which of pub's generated JSON files `path` is, if any (GitHub #79).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PubFile {
    /// `.dart_tool/package_graph.json`.
    PackageGraph,
    /// `.flutter-plugins-dependencies`.
    FlutterPluginsDeps,
}

/// Identifies `.dart_tool/package_graph.json` (directly in `.dart_tool`) and
/// `.flutter-plugins-dependencies`, comparing names with [`fold`].
fn pub_file_kind(path: &Path) -> Option<PubFile> {
    let name = fold(&path.file_name()?.to_string_lossy());
    if name == PUB_PACKAGE_GRAPH {
        let dir = path.parent()?;
        (folded_name_at(dir, 0).as_deref() == Some(DART_TOOL_DIR)).then_some(PubFile::PackageGraph)
    } else if name == FLUTTER_PLUGINS_DEPS {
        Some(PubFile::FlutterPluginsDeps)
    } else {
        None
    }
}

/// The content to hash for one of pub's generated JSON files (GitHub #79):
/// - `.dart_tool/package_graph.json` without `version` on packages named in
///   `roots`, and with the packages and roots sorted by name, because every
///   `pub get` writes them in another order;
/// - `.flutter-plugins-dependencies` without `date_created` at the top level.
///
/// Returns `None` for any other path. A file that is not a JSON object of the
/// expected shape counts by its raw bytes.
fn pub_file_content(path: &Path) -> Option<io::Result<Vec<u8>>> {
    let kind = pub_file_kind(path)?;
    Some(fs::read(path).map(|bytes| {
        let stripped = match kind {
            PubFile::PackageGraph => strip_package_graph(&bytes),
            PubFile::FlutterPluginsDeps => strip_flutter_plugins_deps(&bytes),
        };
        stripped.unwrap_or(bytes)
    }))
}

fn strip_package_graph(bytes: &[u8]) -> Option<Vec<u8>> {
    let serde_json::Value::Object(mut object) = serde_json::from_slice(bytes).ok()? else {
        return None;
    };
    let roots: BTreeSet<String> = object
        .get("roots")?
        .as_array()?
        .iter()
        .map(|item| item.as_str().map(str::to_string))
        .collect::<Option<_>>()?;
    let packages = object.get_mut("packages")?.as_array_mut()?;
    for package in &mut *packages {
        let entry = package.as_object_mut()?;
        if entry
            .get("name")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|name| roots.contains(name))
        {
            entry.remove("version");
        }
    }
    packages.sort_by_cached_key(|package| {
        let name = package.get("name").and_then(serde_json::Value::as_str);
        name.map(str::to_string)
    });
    object.insert("roots".to_string(), roots.into_iter().collect());
    serde_json::to_vec(&object).ok()
}

fn strip_flutter_plugins_deps(bytes: &[u8]) -> Option<Vec<u8>> {
    let serde_json::Value::Object(mut object) = serde_json::from_slice(bytes).ok()? else {
        return None;
    };
    object.remove("date_created");
    serde_json::to_vec(&object).ok()
}

fn is_missing(error: &io::Error) -> bool {
    is_missing_kind(error.kind())
}

fn is_missing_kind(kind: io::ErrorKind) -> bool {
    matches!(kind, io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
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

/// True when `dir` is a cargo target folder: it holds the `CACHEDIR.TAG` file
/// cargo writes into every target folder (T-371).
fn is_cargo_target_folder(dir: &Path) -> bool {
    dir.join(CACHEDIR_TAG).is_file()
}

/// True when `dir` is Vitest's cache folder, named `.vitest-cache` (T-398).
fn is_vitest_cache_dir(dir: &Path) -> bool {
    folded_name_at(dir, 0).as_deref() == Some(VITEST_CACHE_DIR)
}

/// True when `dir` is Vitest's results folder: `.vite/vitest`, or one folder
/// below it (T-398).
fn is_vitest_results_dir(dir: &Path) -> bool {
    let is = |up: usize, name: &str| folded_name_at(dir, up).as_deref() == Some(name);
    (is(0, VITEST_DIR) && is(1, VITE_DIR)) || (is(1, VITEST_DIR) && is(2, VITE_DIR))
}

/// True when `path` is a folder that Vitest makes for its own cache or results, or
/// an entry of one of them. Every Vitest process makes what is missing there, and a
/// module copy in the cache is named by its content, so two processes at the same
/// time do not disturb each other (T-364).
pub fn is_vitest_own(path: &str) -> bool {
    let path = Path::new(path);
    folded_name_at(path, 0).as_deref() == Some(VITE_DIR)
        || is_vitest_cache_dir(path)
        || path.parent().is_some_and(is_vitest_cache_dir)
        || is_vitest_results_dir(path)
}

/// True when `path` is a file that Vitest keeps and no test reads (T-398): the
/// manifest directly in a `.vitest-cache` folder, or the results file in a
/// results folder. Any kind of path counts, a folder too.
fn is_vitest_cache_path(path: &Path) -> bool {
    let (Some(name), Some(dir)) = (path.file_name(), path.parent()) else {
        return false;
    };
    let name = fold(&name.to_string_lossy());
    (name.starts_with(VITEST_MANIFEST_START) && name.ends_with(".json") && is_vitest_cache_dir(dir))
        || (name == VITEST_RESULTS && is_vitest_results_dir(dir))
}

/// True when `dir` is the folder `.dart_tool/hooks_runner/<package>/<hash>`, in
/// which Flutter keeps the state of one build hook.
fn is_flutter_hook_dir(dir: &Path) -> bool {
    let is = |up: usize, name: &str| folded_name_at(dir, up).as_deref() == Some(name);
    is(2, HOOKS_RUNNER_DIR) && is(3, DART_TOOL_DIR) && !is(1, HOOKS_SHARED_DIR)
}

/// True when `dir` is the folder `.dart_tool/hooks_runner/shared/<package>`.
fn is_flutter_shared_hook_dir(dir: &Path) -> bool {
    let is = |up: usize, name: &str| folded_name_at(dir, up).as_deref() == Some(name);
    is(1, HOOKS_SHARED_DIR) && is(2, HOOKS_RUNNER_DIR) && is(3, DART_TOOL_DIR)
}

/// True when `path` is one of Flutter's notes about a build hook (GitHub #72):
/// `.lock`, `stdout.txt`, `stderr.txt` or
/// `dependencies.dependencies_hash_file.json` directly in a
/// `.dart_tool/hooks_runner/<package>/<hash>` folder, or `.lock` directly in a
/// `.dart_tool/hooks_runner/shared/<package>` folder. They hold who took the
/// lock, the output of the hook, and hashes of environment variables such as
/// `PATH`, so they are no input of a test. A name anywhere else, also deeper
/// such as below `out/` or `shared/<package>/build/`, is not one.
fn is_flutter_hook_note(path: &Path) -> bool {
    let (Some(name), Some(dir)) = (path.file_name(), path.parent()) else {
        return false;
    };
    let name = fold(&name.to_string_lossy());
    (HOOK_NOTES.contains(&name.as_str()) && is_flutter_hook_dir(dir))
        || (name == HOOK_LOCK && is_flutter_shared_hook_dir(dir))
}

/// True when `path` is the `output.json` of a build hook.
fn is_flutter_hook_output(path: &Path) -> bool {
    let (Some(name), Some(dir)) = (path.file_name(), path.parent()) else {
        return false;
    };
    fold(&name.to_string_lossy()) == HOOK_OUTPUT && is_flutter_hook_dir(dir)
}

/// True when `path` is one of Flutter's notes in the `bin/cache` folder of its
/// SDK (see [`FLUTTER_SDK_NOTES`], GitHub #77): the folder is named `cache`, lies
/// directly in a folder named `bin`, and that `bin` folder holds `flutter.bat` or
/// `flutter`. Any other `cache` folder, or a `bin` folder without the script,
/// keeps its files.
fn is_flutter_sdk_note(path: &Path) -> bool {
    let (Some(name), Some(dir)) = (path.file_name(), path.parent()) else {
        return false;
    };
    let name = fold(&name.to_string_lossy());
    let is = |up: usize, name: &str| folded_name_at(dir, up).as_deref() == Some(name);
    FLUTTER_SDK_NOTES.contains(&name.as_str())
        && is(0, "cache")
        && is(1, "bin")
        && dir
            .parent()
            .is_some_and(|bin| bin.join("flutter.bat").is_file() || bin.join("flutter").is_file())
}

/// True when `path` is one of pub's cached package version or advisory lists
/// (`<pub cache>/hosted/<server>/.cache/<package>-versions.json` or
/// `<package>-advisories.json`, T-501). Every online `flutter pub get` in any
/// project on the PC rewrites these files with a new `_fetchedAt`; which
/// packages a test uses is fixed by `pubspec.lock` and
/// `.dart_tool/package_config.json`, which stay inputs.
fn is_pub_version_list(path: &Path) -> bool {
    let (Some(name), Some(dir)) = (path.file_name(), path.parent()) else {
        return false;
    };
    let name = name.to_string_lossy().to_ascii_lowercase();
    let is_list = name.ends_with("-versions.json") || name.ends_with("-advisories.json");
    let named_at = |up: usize, expected: &str| {
        dir.ancestors()
            .nth(up)
            .and_then(Path::file_name)
            .is_some_and(|found| found.eq_ignore_ascii_case(expected))
    };
    is_list && named_at(0, ".cache") && named_at(2, "hosted")
}

/// True when `path` is the `index`, `cache` or `src` folder of a cargo registry
/// or lies below one (see [`CARGO_REGISTRY`], GitHub #86). All projects of the
/// PC share these files, so another project's `cargo update` rewrites them.
/// Which packages cargo takes from there is fixed by `Cargo.lock`, which cargo
/// reads too. It looks at the form of the path and not at `CARGO_HOME`, because
/// a test can set another one.
fn is_cargo_registry(path: &Path) -> bool {
    let named = |dir: &Path, name: &str| {
        dir.file_name()
            .is_some_and(|found| found.eq_ignore_ascii_case(name))
    };
    path.ancestors()
        .zip(path.ancestors().skip(1))
        .any(|(dir, parent)| {
            named(parent, CARGO_REGISTRY)
                && CARGO_REGISTRY_FOLDERS.iter().any(|name| named(dir, name))
                && is_cargo_target_folder(parent)
        })
}

/// The folded name of the folder `up` levels above `dir` (0 is `dir` itself),
/// when it has one.
fn folded_name_at(dir: &Path, up: usize) -> Option<String> {
    let name = dir.ancestors().nth(up)?.file_name()?;
    Some(fold(&name.to_string_lossy()))
}

/// The entry names of folder `dir` without `__pycache__`, without
/// `.rustc_info.json` when `dir` is a cargo target folder (T-371), without
/// Vitest's cache files in their folders (T-398) and without Flutter's notes
/// about build hooks (GitHub #72) and its SDK notes (GitHub #77), each with
/// whether it is a folder.
fn read_names(dir: &Path) -> io::Result<Vec<(String, bool)>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if fold(&name) == PYCACHE {
            continue;
        }
        if fold(&name) == CARGO_RUSTC_INFO && is_cargo_target_folder(dir) {
            continue;
        }
        let path = dir.join(&name);
        if is_vitest_cache_path(&path)
            || is_flutter_hook_note(&path)
            || is_flutter_sdk_note(&path)
            || is_pub_version_list(&path)
        {
            continue;
        }
        let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
        names.push((name, is_dir));
    }
    Ok(names)
}

/// The name of a folder entry -> the 8.3 name that the volume keeps next to it.
type ShortNames = HashMap<String, String>;

/// The 8.3 names of the entries that `search` finds: a path, or a folder joined
/// with `*`. An entry without one is left out: its name is short enough, or the
/// volume keeps none. Empty when `search` finds nothing.
#[cfg(windows)]
fn short_names(search: &Path) -> io::Result<ShortNames> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FIND_FIRST_EX_LARGE_FETCH, FindClose, FindExInfoStandard, FindExSearchNameMatch,
        FindFirstFileExW, FindNextFileW, WIN32_FIND_DATAW,
    };

    let text = |units: &[u16]| {
        let end = units.iter().position(|unit| *unit == 0);
        String::from_utf16_lossy(&units[..end.unwrap_or(units.len())])
    };
    // The prefix allows paths of more than 260 characters.
    let search = std::path::absolute(search)?;
    let prefix = if search.as_os_str().to_string_lossy().starts_with('\\') {
        ""
    } else {
        r"\\?\"
    };
    let search: Vec<u16> = prefix
        .encode_utf16()
        .chain(search.as_os_str().encode_wide())
        .chain(std::iter::once(0))
        .collect();

    let mut entry = WIN32_FIND_DATAW::default();
    // SAFETY: `search` is a null-terminated UTF-16 string and `entry` a live
    // structure of the kind that `FindExInfoStandard` fills.
    let find = unsafe {
        FindFirstFileExW(
            search.as_ptr(),
            FindExInfoStandard,
            ptr::from_mut(&mut entry).cast(),
            FindExSearchNameMatch,
            ptr::null(),
            FIND_FIRST_EX_LARGE_FETCH,
        )
    };
    if find == INVALID_HANDLE_VALUE {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) {
            Ok(ShortNames::new())
        } else {
            Err(error)
        };
    }
    let mut names = ShortNames::new();
    loop {
        let short = text(&entry.cAlternateFileName);
        if !short.is_empty() {
            names.insert(text(&entry.cFileName), short);
        }
        // SAFETY: `find` is an open search handle and `entry` a live structure.
        if unsafe { FindNextFileW(find, &mut entry) } == 0 {
            break;
        }
    }
    let end = io::Error::last_os_error();
    // SAFETY: `find` is an open search handle, used here for the last time.
    unsafe { FindClose(find) };
    if end.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
        Ok(names)
    } else {
        Err(end)
    }
}

/// Only Windows keeps 8.3 names.
#[cfg(not(windows))]
fn short_names(_search: &Path) -> io::Result<ShortNames> {
    Ok(ShortNames::new())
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

/// True when `digest` is that of a listed folder in which no entry counts
/// ([`digest_all`]): it is empty, or git ignores everything in it.
pub fn is_empty_listing(digest: &str) -> bool {
    digest == names_digest([])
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

/// The digest of an environment together with a short hash of each counted
/// variable's value, so a changed environment can name which variables differed
/// (T-340), and the text of `PATH`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvSnapshot {
    /// SHA-256 (lower-case hex) over the counted `NAME=VALUE` pairs.
    pub digest: String,
    /// Counted variable name -> [`ENV_VALUE_HASH_LEN`]-character SHA-256 prefix
    /// of its value (never the raw value). On Windows names are canonicalized
    /// to upper case so `Path` and `PATH` compare equal.
    pub vars: BTreeMap<String, String>,
    /// The text of `PATH`, the one value that is kept as it is: a changed `PATH`
    /// is compared by the programs found in it (DEC-102). `None` without one.
    pub path: Option<String>,
}

/// Short lower-case hex hash of one environment variable's value (never the
/// value itself).
pub fn env_value_hash(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    hex(&digest[..ENV_VALUE_HASH_LEN / 2])
}

/// Computes [`EnvSnapshot`] under explicit Windows (`windows = true`,
/// case-insensitive variable names) or Unix (`windows = false`, case-sensitive)
/// rules. Phase's own run variables ([`RUN_ENV_PREFIX`]), session/terminal/agent
/// variables ([`SESSION_ENV_RULES`]) and names that are empty or contain `=`
/// (such as Windows' hidden per-drive `=C:` variables) are left out, and so is
/// a `HOME` that is the same folder as `USERPROFILE` ([`home_is_user_folder`]).
pub fn env_snapshot_for<I, K, V>(vars: I, windows: bool) -> EnvSnapshot
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    let mut entries: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in vars {
        let name = name.as_ref();
        if name.is_empty()
            || name.contains('=')
            || is_run_variable(name)
            || is_session_variable(name)
        {
            continue;
        }
        let key = if windows {
            name.to_uppercase()
        } else {
            name.to_string()
        };
        entries.insert(key, value.as_ref().to_string());
    }
    // On Windows the keys are upper case, so these find any spelling.
    if let (Some(home), Some(profile)) = (entries.get("HOME"), entries.get("USERPROFILE"))
        && home_is_user_folder(home, profile, windows)
    {
        entries.remove("HOME");
    }
    let mut hasher = Sha256::new();
    for (name, value) in &entries {
        hasher.update(name.as_bytes());
        hasher.update(b"=");
        hasher.update(value.as_bytes());
        hasher.update(b"\0");
    }
    let digest = hex(hasher.finalize().as_slice());
    let path = entries.get("PATH").cloned();
    let vars = entries
        .into_iter()
        .map(|(name, value)| (name, env_value_hash(&value)))
        .collect();
    EnvSnapshot { digest, vars, path }
}

/// [`env_snapshot_for`] using this platform's variable-name case rules.
pub fn env_snapshot<I, K, V>(vars: I) -> EnvSnapshot
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    env_snapshot_for(vars, cfg!(windows))
}

/// [`env_snapshot`] of this process's environment.
pub fn current_env_snapshot() -> EnvSnapshot {
    env_snapshot(std::env::vars_os().map(|(name, value)| {
        (
            name.to_string_lossy().into_owned(),
            value.to_string_lossy().into_owned(),
        )
    }))
}

/// The digest of the environment a unit ran with: SHA-256 (lower-case hex)
/// over the sorted `NAME=VALUE` pairs, each ended by NUL. Phase's own run
/// variables ([`RUN_ENV_PREFIX`], any case), session/terminal/agent variables
/// ([`SESSION_ENV_RULES`], any case) and names with `=` (such as the hidden
/// per-drive `=C:` variables of Windows) are left out, and so is a `HOME` that
/// is the same folder as `USERPROFILE`. On Windows variable names compare
/// without case.
pub fn env_digest<I, K, V>(vars: I) -> String
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    env_snapshot(vars).digest
}

/// [`env_digest`] under explicit Windows (`windows = true`) or Unix
/// (`windows = false`) variable-name case rules.
pub fn env_digest_for<I, K, V>(vars: I, windows: bool) -> String
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    env_snapshot_for(vars, windows).digest
}

/// [`env_digest`] of this process's environment.
pub fn current_env_digest() -> String {
    current_env_snapshot().digest
}

/// Variable names added, removed or whose value hash differs between `old` and
/// `new`, sorted. Compares names without case when `windows` is true.
pub fn changed_env_vars_for(
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
    windows: bool,
) -> Vec<String> {
    fn fold_map(map: &BTreeMap<String, String>, windows: bool) -> BTreeMap<String, &str> {
        map.iter()
            .map(|(name, hash)| {
                let key = if windows {
                    name.to_uppercase()
                } else {
                    name.clone()
                };
                (key, hash.as_str())
            })
            .collect()
    }
    let old = fold_map(old, windows);
    let new = fold_map(new, windows);
    let mut changed: BTreeSet<String> = BTreeSet::new();
    for (name, hash) in &new {
        if old.get(name) != Some(hash) {
            changed.insert(name.clone());
        }
    }
    for name in old.keys() {
        if !new.contains_key(name) {
            changed.insert(name.clone());
        }
    }
    changed.into_iter().collect()
}

/// Like [`changed_env_vars_for`] using this platform's case rules.
pub fn changed_env_vars(
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
) -> Vec<String> {
    changed_env_vars_for(old, new, cfg!(windows))
}

/// True for phase's own run variables (`PHASE_*`, any case).
pub fn is_run_variable(name: &str) -> bool {
    name.as_bytes()
        .get(..RUN_ENV_PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(RUN_ENV_PREFIX.as_bytes()))
}

/// True when `name` matches one of [`SESSION_ENV_RULES`] or an active
/// `[test_select] ignore_env` rule (ASCII case-insensitive).
pub fn is_session_variable(name: &str) -> bool {
    SESSION_ENV_RULES.iter().any(|rule| rule.matches(name))
        || EXTRA_IGNORE_ENV
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|rule| rule.matches(name))
}

/// True when `HOME` names the same folder as `USERPROFILE`, as Git Bash sets it
/// (T-396). Either slash and a trailing slash count as equal, and on Windows
/// letter case does too. Any other `HOME` is an input of the tests.
fn home_is_user_folder(home: &str, profile: &str, windows: bool) -> bool {
    let fold = |path: &str| {
        let path = path.replace('\\', "/");
        let path = path.trim_end_matches('/');
        if windows {
            path.to_lowercase()
        } else {
            path.to_string()
        }
    };
    !home.is_empty() && fold(home) == fold(profile)
}

/// Returns every name from `names` that matches [`SESSION_ENV_RULES`], keeping
/// its exact OS spelling so [`Command::env_remove`] removes it on any platform.
pub fn session_env_names_in<I>(names: I) -> Vec<OsString>
where
    I: IntoIterator<Item = OsString>,
{
    names
        .into_iter()
        .filter(|name| is_session_variable(&name.to_string_lossy()))
        .collect()
}

/// Names of every session, terminal or agent variable currently set in this
/// process's environment, in their exact OS spelling, and `HOME` when it is the
/// same folder as `USERPROFILE`.
pub fn current_session_env_names() -> Vec<OsString> {
    let mut names = session_env_names_in(std::env::vars_os().map(|(name, _)| name));
    if let (Some(home), Some(profile)) = (std::env::var_os("HOME"), std::env::var_os("USERPROFILE"))
        && home_is_user_folder(
            &home.to_string_lossy(),
            &profile.to_string_lossy(),
            cfg!(windows),
        )
    {
        names.extend(
            std::env::vars_os()
                .map(|(name, _)| name)
                .filter(|name| name.eq_ignore_ascii_case("HOME")),
        );
    }
    names
}

/// Removes every session, terminal or agent variable from `cmd` so a test run
/// or test build cannot observe variables left out of the environment digest
/// (DEC-044). Every other `PHASE_*` variable stays untouched.
pub fn strip_session_env(cmd: &mut Command) {
    for name in current_session_env_names() {
        cmd.env_remove(name);
    }
}

/// Returns `options` with every session, terminal or agent variable scheduled
/// for removal before the command starts (DEC-044). Every other `PHASE_*`
/// variable stays untouched.
pub fn strip_session_env_options(options: RunOptions) -> RunOptions {
    current_session_env_names()
        .into_iter()
        .fold(options, |options, name| options.unset(name))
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

    #[test]
    fn parse_stat_digest_accepts_valid_and_rejects_malformed() {
        let sha = "a".repeat(64);
        assert_eq!(
            parse_stat_digest(&format!("len:12:mtime:345:sha256:{sha}")),
            Some(StatDigest {
                len: 12,
                mtime: "345",
                sha256: Some(sha.as_str()),
            })
        );
        assert_eq!(
            parse_stat_digest("len:67108865:mtime:-99"),
            Some(StatDigest {
                len: 67_108_865,
                mtime: "-99",
                sha256: None,
            })
        );
        assert_eq!(
            parse_stat_digest(&format!("len:0:mtime:unknown:sha256:{sha}")),
            Some(StatDigest {
                len: 0,
                mtime: "unknown",
                sha256: Some(sha.as_str()),
            })
        );
        assert_eq!(parse_stat_digest(ABSENT), None);
        assert_eq!(parse_stat_digest(DIR), None);
        assert_eq!(parse_stat_digest(UNREADABLE), None);
        assert_eq!(parse_stat_digest("len:12:mtime:345:sha256:short"), None);
        assert_eq!(parse_stat_digest("len:12:mtime::sha256:"), None);
        assert_eq!(parse_stat_digest("len:12:mtime:345:extra"), None);
        assert_eq!(parse_stat_digest("len:notanumber:mtime:345"), None);
    }

    #[test]
    fn digest_matches_hashes_lazily_and_caches_per_context() {
        use std::time::Duration;

        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("ignored.bin");
        fs::write(&file, "abcd").unwrap();
        let uni = FileUniverse::from_entries(Vec::<(&str, &str)>::new());

        let record_ctx = DigestContext::new(tmp.path(), &uni);
        let recorded = digest(&Observation::Read("ignored.bin".to_string()), &record_ctx).unwrap();
        assert!(recorded.contains(":sha256:"), "{recorded}");

        // Equal len and mtime: matches without hashing.
        let sel_ctx = DigestContext::new(tmp.path(), &uni);
        assert!(digest_matches(&recorded, "ignored.bin", &sel_ctx));
        assert!(sel_ctx.content_hashes.borrow().is_empty());

        // New mtime, same content: hashes lazily once and caches it.
        let mtime = fs::metadata(&file).unwrap().modified().unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(mtime + Duration::from_secs(2))
            .unwrap();
        // The first context remembers what it looked up (T-381).
        assert!(digest_matches(&recorded, "ignored.bin", &sel_ctx));
        assert!(sel_ctx.content_hashes.borrow().is_empty());
        let sel_ctx = DigestContext::new(tmp.path(), &uni);
        assert!(digest_matches(&recorded, "ignored.bin", &sel_ctx));
        assert_eq!(sel_ctx.content_hashes.borrow().len(), 1);

        // Changing the file on disk while reusing the same context still hits
        // what it knows (proving each path is looked up and hashed at most once
        // per context).
        fs::write(&file, "wxyz").unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(mtime + Duration::from_secs(4))
            .unwrap();
        assert!(digest_matches(&recorded, "ignored.bin", &sel_ctx));
        assert_eq!(sel_ctx.content_hashes.borrow().len(), 1);

        // A fresh selection context sees the changed content.
        let fresh_ctx = DigestContext::new(tmp.path(), &uni);
        assert!(!digest_matches(&recorded, "ignored.bin", &fresh_ctx));
        assert_eq!(fresh_ctx.content_hashes.borrow().len(), 1);
    }

    #[test]
    fn joined_observations_are_those_of_both_logs_together() {
        let root = if cfg!(windows) { "C:/repo" } else { "/repo" };
        let kinds = 7;
        let (mut one, mut other) = (TraceLog::default(), TraceLog::default());
        // Every pair of kinds has a path of its own.
        for (first, second) in (0..kinds).flat_map(|a| (0..kinds).map(move |b| (a, b))) {
            let path = format!("{root}/path_{first}_{second}");
            for (log, kind) in [(&mut one, first), (&mut other, second)] {
                match kind {
                    0 => log.opened.insert(path.clone()),
                    1 => log.written.insert(path.clone()),
                    2 => log.listed.insert(path.clone()),
                    3 => log.absent.insert(path.clone()),
                    4 => log.searched.insert((path.clone(), "a.txt".to_string())),
                    5 => log.searched.insert((path.clone(), "b.txt".to_string())),
                    _ => false,
                };
            }
        }
        one.untraceable = Some("one".to_string());
        other.untraceable = Some("other".to_string());
        let nothing: [(&str, &str); 0] = [];
        let universe = FileUniverse::from_entries(nothing);
        let normalizer = Normalizer::new(&TraceRoots::new(root), &universe);
        let (first, second) = (normalizer.normalize(&one), normalizer.normalize(&other));
        let both = normalizer.normalize(&TraceLog::merged([one, other]));
        assert_eq!(first.joined(&second), both);
        assert_eq!(second.joined(&first).observations, both.observations);
    }

    #[test]
    fn without_version_digest_matches_tracked_untracked_and_outside_files() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let tracked = tmp.path().join("pubspec.yaml");
        let untracked = tmp.path().join("ignored.yaml");
        let external = outside.path().join("pubspec.yaml");
        let initial = "name: demo\nversion: 1.0.0+9\nmeta:\n  version: 1\nversion_code: 1\n";
        for file in [&tracked, &untracked, &external] {
            fs::write(file, initial).unwrap();
        }
        let abs_ext = format!("{ABS_PREFIX}{}", external.display());
        let uni = FileUniverse::from_entries([("pubspec.yaml", "blob-1")]);

        let rec_tracked = digest_without_version(&tracked).unwrap();
        let rec_untracked = digest_without_version(&untracked).unwrap();
        let rec_ext = digest_without_version(&external).unwrap();
        assert!(rec_tracked.starts_with(WITHOUT_VERSION), "{rec_tracked}");
        assert_eq!(rec_tracked.len(), WITHOUT_VERSION.len() + 64);
        assert_eq!(rec_tracked, rec_untracked);
        assert_eq!(rec_tracked, rec_ext);

        // Changing the top-level version line (including its length) still matches
        // even when the git blob id in the universe changed.
        let bumped = "name: demo\nversion: 2.3.4+1000\nmeta:\n  version: 1\nversion_code: 1\n";
        for file in [&tracked, &untracked, &external] {
            fs::write(file, bumped).unwrap();
        }
        let uni_changed = FileUniverse::from_entries([("pubspec.yaml", "blob-2")]);
        let ctx = DigestContext::new(tmp.path(), &uni_changed);
        assert!(digest_matches(&rec_tracked, "pubspec.yaml", &ctx));
        assert!(digest_matches(&rec_untracked, "ignored.yaml", &ctx));
        assert!(digest_matches(&rec_ext, &abs_ext, &ctx));
        assert!(!digest_matches(
            "without-version:short",
            "pubspec.yaml",
            &ctx
        ));

        // Indented version line counts as content.
        fs::write(
            &tracked,
            "name: demo\nversion: 2.3.4+1000\nmeta:\n  version: 2\nversion_code: 1\n",
        )
        .unwrap();
        let ctx = DigestContext::new(tmp.path(), &uni_changed);
        assert!(!digest_matches(&rec_tracked, "pubspec.yaml", &ctx));

        // A key merely starting with `version` (not `version:`) counts as content.
        fs::write(
            &tracked,
            "name: demo\nversion: 2.3.4+1000\nmeta:\n  version: 1\nversion_code: 2\n",
        )
        .unwrap();
        let ctx = DigestContext::new(tmp.path(), &uni_changed);
        assert!(!digest_matches(&rec_tracked, "pubspec.yaml", &ctx));

        // A missing file never matches, whether listed by git or not.
        for file in [&tracked, &untracked, &external] {
            fs::remove_file(file).unwrap();
        }
        let ctx = DigestContext::new(tmp.path(), &uni);
        assert!(!digest_matches(&rec_tracked, "pubspec.yaml", &ctx));
        assert!(!digest_matches(&rec_untracked, "ignored.yaml", &ctx));
        assert!(!digest_matches(&rec_ext, &abs_ext, &ctx));
        assert_eq!(digest_without_version(&tracked), None);
    }
}
