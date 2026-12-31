//! The `phase.toml` schema, its discovery and its validation (DEC-004).
//!
//! [`PhaseConfig`] is the raw file as written: serializable and comparable, so
//! the accepted-config diff can compare an old and a new copy. [`CompiledConfig`]
//! is what the guard, the gates and dispatch consume: the raw config plus the
//! preset and custom regexes merged and compiled, and the agent levels keyed by
//! number.
//!
//! Every invalid value fails with `PhaseError::ConfigError` (exit code 2). The
//! message names the file, the line when it can be found, and the offending
//! value or pattern.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::NaiveDate;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::error::PhaseError;
use crate::levels;
use crate::presets::{
    ANTIGRAVITY_EDIT_TOOLS, CLAUDE_CODE_EDIT_TOOLS, LIVE_TEST_EDIT_ALLOWLIST, StackPreset,
};
use crate::select::Stack;

/// Name of the configuration file at the repository root.
pub const CONFIG_FILE_NAME: &str = "phase.toml";

/// Branch that finished work must be merged into when `target_branch` is not set.
pub const DEFAULT_TARGET_BRANCH: &str = "main";

/// Paths that do not make a stamp stale when `clean_ignore` is not set (DEC-019).
pub const DEFAULT_CLEAN_IGNORE: &[&str] = &["TODO.md", "TODO-archive.md", "DOSSIER/"];

/// Default maximum build-cache size in GB before `phase status` warns (DEC-024).
/// `0.0` disables the check.
pub const DEFAULT_MAX_BUILD_CACHE_GB: f64 = 20.0;

/// Default wall-clock limit in minutes for each `phase run probe` (DEC-076).
/// `0.0` switches probes off.
pub const DEFAULT_PROBE_MINUTES: f64 = 10.0;

/// Default number of `phase run probe` runs allowed per cycle (DEC-076).
pub const DEFAULT_PROBES_PER_CYCLE: u32 = 5;

/// The file whose presence makes [`UV_PYTHON_RUNNER`] the default Python runner (M23).
pub const UV_LOCK_FILE_NAME: &str = "uv.lock";

/// The default Python test command of a project with a `uv.lock` (M23).
pub const UV_PYTHON_RUNNER: &str = "uv run pytest";

/// The default Python test command of a project without a `uv.lock` (M23).
pub const DEFAULT_PYTHON_RUNNER: &str = "python -m pytest";

/// Launch template of every runner when `[runners.<name>]` does not set one
/// (DEC-016). `phase dispatch` fills in the placeholders in
/// [`LAUNCH_PLACEHOLDERS`].
pub const DEFAULT_LAUNCH_TEMPLATE: &str = "orca orchestration worker-start --agent {runner} --model {model} --effort {effort} --spec-file {brief} --task-title \"{id}: {title}\" --worktree new-child --repo path:{repo} --name {id_lower} --json";

/// The placeholders a launch template may contain, without the braces.
///
/// `{brief}` is the work order file. `{repo}` is the main checkout of the
/// repository `phase dispatch` runs in, not the Orca workspace the caller sits
/// in (DEC-016). Like `{brief}`, `{repo}` is quoted when its path needs quotes.
pub const LAUNCH_PLACEHOLDERS: &[&str] = &[
    "runner", "model", "effort", "brief", "repo", "id", "id_lower", "title",
];

/// The difficulty levels that can be dispatched. Level 5 tasks must be split.
const LEVELS: &[&str] = &["1", "2", "3", "4"];

/// A worker harness that `phase dispatch` can start through Orca.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Runner {
    /// Claude Code.
    Claude,
    /// Antigravity.
    Antigravity,
}

impl Runner {
    /// Every runner, in phase.toml order.
    pub const ALL: [Self; 2] = [Self::Claude, Self::Antigravity];

    /// The name used in phase.toml, such as `claude`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Antigravity => "antigravity",
        }
    }
}

impl fmt::Display for Runner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The reasoning effort a worker runs with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    /// `low`
    Low,
    /// `medium`
    Medium,
    /// `high`
    High,
    /// `xhigh`
    Xhigh,
    /// `max`
    Max,
}

impl Effort {
    /// Every effort, from lowest to highest.
    pub const ALL: [Self; 5] = [Self::Low, Self::Medium, Self::High, Self::Xhigh, Self::Max];

    /// The name used in phase.toml and passed to `--effort`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }
}

impl fmt::Display for Effort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Which unverified done tasks `phase run test` checks (DEC-038).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeferredChecks {
    /// Only the tasks of the current cycle, the default.
    #[default]
    Cycle,
    /// Every unverified done task, the whole wave.
    All,
}

/// Whether the guard refuses whole-suite test commands in TEST (DEC-041).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TestScope {
    /// Only the changed tests: the guard refuses whole-suite test commands, the default.
    #[default]
    Changed,
    /// The guard lets whole-suite test commands through.
    All,
}

/// Whether `phase test-changed` traces the test runs (M25, DEC-044).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TracerMode {
    /// Trace every run with the tracer of this system, the default. A system
    /// without a working tracer runs every unit.
    #[default]
    Auto,
    /// Never trace: every unit runs.
    Off,
}

/// The default of `[test_select] jobs`: the number of logical CPUs
/// (`std::thread::available_parallelism`), or 1 when it cannot be read.
pub fn default_test_jobs() -> usize {
    std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
}

/// The end of a `[[test_select.exception]]` (DEC-079), written as a phase
/// version (`"1.9.0"`) or a date (`"2027-01-31"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum ExceptionEnd {
    /// The exception ends with this phase version: major, minor, patch.
    Version(u64, u64, u64),
    /// The exception ends on this day.
    Date(NaiveDate),
}

impl ExceptionEnd {
    /// True from the version or the day of this end on. `version` is a phase
    /// version; a suffix such as `-dev` is ignored, and a text that is no
    /// version counts as expired.
    pub fn is_expired(&self, version: &str, today: NaiveDate) -> bool {
        match *self {
            Self::Version(major, minor, patch) => {
                let core = version.split(['-', '+']).next().unwrap_or(version);
                numbers(core, '.').is_none_or(|current| current >= [major, minor, patch])
            }
            Self::Date(end) => today >= end,
        }
    }
}

impl TryFrom<String> for ExceptionEnd {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        if let Some([major, minor, patch]) = numbers(&text, '.') {
            return Ok(Self::Version(major, minor, patch));
        }
        // Exactly YYYY-MM-DD, so a short year such as 27-01-31 is refused.
        let date = numbers(&text, '-')
            .filter(|_| text.len() == 10 && text.find('-') == Some(4) && text.rfind('-') == Some(7))
            .and_then(|[year, month, day]| {
                NaiveDate::from_ymd_opt(
                    i32::try_from(year).ok()?,
                    u32::try_from(month).ok()?,
                    u32::try_from(day).ok()?,
                )
            });
        date.map(Self::Date).ok_or_else(|| {
            format!(
                "until `{text}` must be a phase version such as \"1.9.0\" or a date such as \"2027-01-31\""
            )
        })
    }
}

impl From<ExceptionEnd> for String {
    fn from(end: ExceptionEnd) -> Self {
        end.to_string()
    }
}

impl fmt::Display for ExceptionEnd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Version(major, minor, patch) => write!(f, "{major}.{minor}.{patch}"),
            Self::Date(date) => write!(f, "{date}"),
        }
    }
}

/// The three numbers of `text` between `separator`, or `None` for any other shape.
fn numbers(text: &str, separator: char) -> Option<[u64; 3]> {
    let parts = text
        .split(separator)
        .map(|part| {
            part.bytes()
                .all(|byte| byte.is_ascii_digit())
                .then(|| part.parse().ok())
                .flatten()
        })
        .collect::<Option<Vec<u64>>>()?;
    parts.try_into().ok()
}

/// One `[[test_select.exception]]` table (DEC-079): a stack whose tests may run
/// without `phase test-changed` until the end the owner accepted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestSelectException {
    /// The stack the exception is for; one exception per stack.
    pub stack: Stack,
    /// Why the stack cannot use `phase test-changed`. Must not be empty.
    pub reason: String,
    /// The phase version or date from which on the exception no longer holds.
    pub until: ExceptionEnd,
}

impl TestSelectException {
    /// True when the exception no longer holds for this phase version and
    /// date ([`ExceptionEnd::is_expired`]).
    pub fn is_expired(&self, version: &str, today: NaiveDate) -> bool {
        self.until.is_expired(version, today)
    }
}

/// The `[test_select]` table: paths that never or always trigger tests, the
/// command of each stack's tests, extra Python import roots (M23), the tracer
/// and the number of parallel unit runs (M25).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TestSelectConfig {
    /// Whether a cycle needs `phase test-changed` for its test stamp (DEC-079).
    pub enforce: bool,
    /// Glob-like path patterns that never trigger tests, added to the built-in ignore list.
    pub ignore: Vec<String>,
    /// Patterns of files that tests may write at the same time. A pattern
    /// matches a repository path as `ignore` does; one that starts with a drive
    /// letter or `%VAR%` matches an absolute path without regard to case.
    pub shared_files: Vec<String>,
    /// Extra environment variable names or prefixes (`NAME` or `PREFIX_*`) to
    /// leave out of the environment digest and strip from every test and test
    /// build (DEC-102).
    pub ignore_env: Vec<String>,
    /// Glob-like path patterns whose change triggers every test of the project.
    pub global: Vec<String>,
    /// The command that runs the Python tests. Unset picks [`UV_PYTHON_RUNNER`]
    /// when the project has a `uv.lock`, else [`DEFAULT_PYTHON_RUNNER`].
    pub python_runner: Option<String>,
    /// Cargo options such as `--all-features`, passed to every cargo call for
    /// the Rust tests, one argument per entry. An option that changes which
    /// tests run or where the output goes is refused
    /// ([`crate::select::rust::cargo_options`]).
    pub rust_args: Vec<String>,
    /// The command that runs the JS/TS tests. Unset lets phase detect the runner.
    pub js_runner: Option<String>,
    /// Whether the tests under `integration_test/` of Dart packages are selected too.
    pub dart_integration_tests: bool,
    /// Whether the selected test files of a Flutter package run in one traced
    /// `flutter test` call (DEC-078); `false` traces every file in its own call.
    pub dart_batch: bool,
    /// Whether the selected Vitest files of a project run in one traced call.
    /// Unset is on, but off when `js_runner` is set
    /// ([`PhaseConfig::vitest_batch`]).
    pub vitest_batch: Option<bool>,
    /// Extra Python import roots, as repository-relative folders.
    pub python_roots: Vec<String>,
    /// Repository-relative folders (`"mobile/"`) kept apart: a project inside
    /// one does not take the files outside it as inputs, and a project outside
    /// it does not take the files inside it.
    pub separate: Vec<String>,
    /// `"auto"` traces every run where the system has a tracer; `"off"` never
    /// traces, so every unit runs.
    pub tracer: TracerMode,
    /// How many units run at the same time, at least 1.
    pub jobs: usize,
    /// The `[[test_select.exception]]` tables: stacks left out of `enforce` (DEC-079).
    pub exception: Vec<TestSelectException>,
}

impl Default for TestSelectConfig {
    fn default() -> Self {
        Self {
            enforce: true,
            ignore: Vec::new(),
            shared_files: Vec::new(),
            ignore_env: Vec::new(),
            global: Vec::new(),
            python_runner: None,
            rust_args: Vec::new(),
            js_runner: None,
            dart_integration_tests: false,
            dart_batch: true,
            vitest_batch: None,
            python_roots: Vec::new(),
            separate: Vec::new(),
            tracer: TracerMode::default(),
            jobs: default_test_jobs(),
            exception: Vec::new(),
        }
    }
}

/// True when `path` matches one of the `[test_select] shared_files` patterns.
///
/// `path` is repository-relative, or absolute for a file outside the
/// repository. An absolute pattern (a drive letter or a leading `%VAR%`)
/// matches only absolute paths, without regard to case; every other pattern
/// matches only repository paths, as `ignore` does. A pattern whose variable is
/// not set matches nothing.
pub fn is_shared_file(path: &str, patterns: &[String]) -> bool {
    let path = path.replace('\\', "/");
    let absolute_path = path.starts_with('/') || starts_with_drive(&path);
    patterns.iter().any(|pattern| {
        let pattern = pattern.trim();
        if starts_with_drive(pattern) || pattern.starts_with('%') && pattern[1..].contains('%') {
            absolute_path
                && expand_leading_variable(pattern).is_some_and(|expanded| {
                    let expanded = expanded.replace('\\', "/").to_lowercase();
                    crate::select::is_ignored(&path.to_lowercase(), &[expanded])
                })
        } else {
            !absolute_path && crate::select::is_ignored(&path, &[pattern.to_string()])
        }
    })
}

fn starts_with_drive(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Replaces a leading `%VAR%` with the variable's value; `None` when it is unset.
fn expand_leading_variable(pattern: &str) -> Option<String> {
    let Some((name, rest)) = pattern.strip_prefix('%').and_then(|p| p.split_once('%')) else {
        return Some(pattern.to_string());
    };
    let value = std::env::var(name).ok()?;
    Some(format!("{}{rest}", value.trim_end_matches(['\\', '/'])))
}

/// One `[[test_stages]]` table (DEC-064): a named command that `phase run test`
/// runs before the deferred task checks and `test_cmd`. The stages run in the
/// order they are written; the first one that fails stops the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestStage {
    /// The stage's name: letters, digits, `-` and `_`, unique among the stages.
    /// The stage command receives it as `PHASE_STAGE`.
    pub name: String,
    /// The shell command the stage runs. Must not be empty.
    pub cmd: String,
}

/// True when `name` is a valid test stage name: not empty, and only ASCII
/// letters, digits, `-` and `_` (DEC-064).
pub fn is_valid_stage_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// One allowed worker for a todo level: the runner, the exact model id and an
/// optional effort (DEC-016, DEC-023).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSpec {
    /// The harness that runs the worker.
    pub runner: Runner,
    /// The exact model id passed to `--model`, such as `claude-sonnet-5-5`.
    pub model: String,
    /// The reasoning effort passed to `--effort`, or `None` to omit `--effort`
    /// and use the model's default effort (DEC-023).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
}

/// The `[agents]` table (DEC-016).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentsConfig {
    /// When true, finishing a task without a matching dispatch record refuses the advance.
    pub enforce: bool,
    /// The levels whose workers this repository sets itself. The keys are `"1"`
    /// to `"4"`; a level left out uses the built-in list ([`crate::levels`]).
    pub levels: BTreeMap<String, Vec<AgentSpec>>,
}

impl Default for AgentsConfig {
    fn default() -> Self {
        Self {
            enforce: true,
            levels: BTreeMap::new(),
        }
    }
}

/// One `[runners.<name>]` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RunnerConfig {
    /// The launch template, with the placeholders of [`LAUNCH_PLACEHOLDERS`].
    pub launch: String,
    /// Optional shell command that checks whether this runner is installed
    /// when `launch` is a custom template (exit 0 = installed; DEC-025).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_check: Option<String>,
}

impl Default for RunnerConfig {
    fn default() -> Self {
        Self {
            launch: DEFAULT_LAUNCH_TEMPLATE.to_string(),
            installed_check: None,
        }
    }
}

/// The raw content of `phase.toml`, exactly as written plus the defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PhaseConfig {
    /// Built-in preset names (`python`, `rust`, `flutter`, `node`) whose patterns are merged in.
    pub presets: Vec<String>,
    /// The branch finished work must be merged into.
    pub target_branch: String,
    /// The command `phase run test` runs.
    pub test_cmd: Option<String>,
    /// The `[[test_stages]]` tables (DEC-064): commands `phase run test` runs in
    /// order before the deferred task checks and `test_cmd`; the first failing
    /// stage stops the run. Empty by default.
    pub test_stages: Vec<TestStage>,
    /// The command `phase run build` runs.
    pub build_cmd: Option<String>,
    /// The command `phase run live-check` runs. Required and not empty (DEC-018).
    pub live_check_cmd: String,
    /// Replaces the built-in check for open todo tasks.
    pub open_tasks_cmd: Option<String>,
    /// Replaces the built-in check for unmerged worktrees.
    pub unmerged_cmd: Option<String>,
    /// The command `phase run clean` runs in DONE or OFF. When unset or empty,
    /// the default of the first preset that has one applies (DEC-024).
    pub clean_cmd: Option<String>,
    /// Command `phase land` runs in the worktree after rebasing, before merging (DEC-037).
    /// When unset or empty, the default of the first preset that has one applies.
    pub land_check_cmd: Option<String>,
    /// Which unverified done tasks `phase run test` checks: `cycle` (the default)
    /// checks only the cycle's tasks, `all` checks the whole wave (DEC-038).
    pub deferred_checks: DeferredChecks,
    /// Whether the guard refuses whole-suite test commands in TEST: `changed`
    /// (the default) refuses them, `all` allows them (DEC-041).
    pub test_scope: TestScope,
    /// Minutes after which `phase run test` warns that a run was slow (DEC-040).
    /// Unset by default; a value of 0 or less is a configuration error.
    pub max_test_minutes: Option<f64>,
    /// Whether `phase run test` runs the failed steps of `test_cmd` once more
    /// and counts the ones that pass then as passed (DEC-101). Off by default.
    pub retry_failed_alone: bool,
    /// Wall-clock time limit in minutes for each `phase run probe` (DEC-076).
    /// Defaults to 10; `0` switches probes off.
    pub probe_minutes: f64,
    /// Maximum number of `phase run probe` runs allowed in one cycle (DEC-076).
    /// Defaults to 5; `0` allows none.
    pub probes_per_cycle: u32,
    /// Maximum build-cache size in GB before `phase status` warns (DEC-024).
    /// Defaults to 20; `0` turns the check off.
    pub max_build_cache_gb: f64,
    /// Extra regexes of commands blocked in CODE, added to the presets' patterns.
    /// On Windows the patterns ignore case (DEC-052).
    pub blocked_in_code: Vec<String>,
    /// Exact commands that may run in CODE although `blocked_in_code` matches them,
    /// such as a generator run through a test target (DEC-048). A command is allowed
    /// only when it equals an entry after trimming outer whitespace.
    pub allowed_in_code: Vec<String>,
    /// Extra regexes of commands blocked in TEST, added to the presets' patterns.
    /// On Windows the patterns ignore case (DEC-052).
    pub blocked_in_test: Vec<String>,
    /// Whether the guard blocks source edits in LIVE_TEST.
    pub block_edits_in_live_test: bool,
    /// Paths that may still be edited in LIVE_TEST.
    pub live_edit_allowlist: Vec<String>,
    /// Paths that do not make a stamp stale (DEC-019).
    pub clean_ignore: Vec<String>,
    /// The `[agents]` table.
    pub agents: AgentsConfig,
    /// The `[runners.<name>]` tables.
    pub runners: BTreeMap<String, RunnerConfig>,
    /// The `[test_select]` table (M23).
    pub test_select: TestSelectConfig,
}

impl Default for PhaseConfig {
    fn default() -> Self {
        Self {
            presets: Vec::new(),
            target_branch: DEFAULT_TARGET_BRANCH.to_string(),
            test_cmd: None,
            test_stages: Vec::new(),
            build_cmd: None,
            live_check_cmd: String::new(),
            open_tasks_cmd: None,
            unmerged_cmd: None,
            clean_cmd: None,
            land_check_cmd: None,
            deferred_checks: DeferredChecks::Cycle,
            test_scope: TestScope::Changed,
            max_test_minutes: None,
            retry_failed_alone: false,
            probe_minutes: DEFAULT_PROBE_MINUTES,
            probes_per_cycle: DEFAULT_PROBES_PER_CYCLE,
            max_build_cache_gb: DEFAULT_MAX_BUILD_CACHE_GB,
            blocked_in_code: Vec::new(),
            allowed_in_code: Vec::new(),
            blocked_in_test: Vec::new(),
            block_edits_in_live_test: true,
            live_edit_allowlist: LIVE_TEST_EDIT_ALLOWLIST
                .iter()
                .map(ToString::to_string)
                .collect(),
            clean_ignore: DEFAULT_CLEAN_IGNORE
                .iter()
                .map(ToString::to_string)
                .collect(),
            agents: AgentsConfig::default(),
            runners: BTreeMap::new(),
            test_select: TestSelectConfig::default(),
        }
    }
}

impl PhaseConfig {
    /// Parses and validates `text`. `origin` names the file in error messages.
    ///
    /// Regexes are checked by [`CompiledConfig::from_toml`], not here.
    pub fn from_toml(text: &str, origin: &str) -> Result<Self, PhaseError> {
        let source = Source { origin, text };
        let config = parse(&source)?;
        config.validate_with(&source)?;
        Ok(config)
    }

    /// Checks every value that is not a regex. Errors name `phase.toml`.
    pub fn validate(&self) -> Result<(), PhaseError> {
        self.validate_with(&Source {
            origin: CONFIG_FILE_NAME,
            text: "",
        })
    }

    fn validate_with(&self, src: &Source<'_>) -> Result<(), PhaseError> {
        for name in &self.presets {
            if StackPreset::from_name(name).is_none() {
                let known = StackPreset::ALL.map(StackPreset::name).join(", ");
                return Err(src.error(
                    src.line_after_key("presets", name),
                    format!("unknown preset `{name}` in presets (known presets: {known})"),
                ));
            }
        }
        if self.target_branch.trim().is_empty() {
            return Err(src.error(
                src.key_line("target_branch"),
                "target_branch must not be empty".to_string(),
            ));
        }
        if self.live_check_cmd.trim().is_empty() {
            return Err(src
                .error(
                    src.key_line("live_check_cmd"),
                    "live_check_cmd is required and must not be empty".to_string(),
                )
                .with_hint(
                    "set live_check_cmd to the command that runs the project for real, such as `live_check_cmd = \"cargo run -- --help\"` (DEC-018)",
                ));
        }
        for (key, value) in [
            ("open_tasks_cmd", &self.open_tasks_cmd),
            ("unmerged_cmd", &self.unmerged_cmd),
            ("land_check_cmd", &self.land_check_cmd),
        ] {
            if value.as_deref().is_some_and(|cmd| cmd.trim().is_empty()) {
                return Err(src
                    .error(src.key_line(key), format!("{key} is set but empty"))
                    .with_hint(format!(
                        "remove {key} to use the built-in check, or set it to a command"
                    )));
            }
        }
        for (key, list) in [
            ("clean_ignore", &self.clean_ignore),
            ("live_edit_allowlist", &self.live_edit_allowlist),
            ("allowed_in_code", &self.allowed_in_code),
        ] {
            if list.iter().any(|entry| entry.trim().is_empty()) {
                return Err(src.error(src.key_line(key), format!("{key} contains an empty entry")));
            }
        }
        if let Some(minutes) = self
            .max_test_minutes
            .filter(|minutes| !minutes.is_finite() || *minutes <= 0.0)
        {
            return Err(src
                .error(
                    src.key_line("max_test_minutes"),
                    format!(
                        "max_test_minutes must be a positive number of minutes (got {minutes})"
                    ),
                )
                .with_hint(
                    "remove max_test_minutes to turn the warning off, or set it to a positive number of minutes such as 30",
                ));
        }
        if !self.probe_minutes.is_finite()
            || self.probe_minutes < 0.0
            || Duration::try_from_secs_f64(self.probe_minutes * 60.0).is_err()
        {
            return Err(src
                .error(
                    src.key_line("probe_minutes"),
                    format!(
                        "probe_minutes must be a non-negative number of minutes (got {})",
                        self.probe_minutes
                    ),
                )
                .with_hint(
                    "set probe_minutes to 0 to turn probes off, or a positive number of minutes such as 10",
                ));
        }
        if !self.max_build_cache_gb.is_finite() || self.max_build_cache_gb < 0.0 {
            return Err(src
                .error(
                    src.key_line("max_build_cache_gb"),
                    format!(
                        "max_build_cache_gb must be a non-negative number (got {})",
                        self.max_build_cache_gb
                    ),
                )
                .with_hint(
                    "set max_build_cache_gb to 0 to turn the check off, or a positive number of GB",
                ));
        }
        self.validate_test_stages(src)?;
        self.validate_test_select(src)?;
        self.validate_agents(src)?;
        self.validate_runners(src)
    }

    /// Checks the `[[test_stages]]` tables (DEC-064): each name is not empty,
    /// uses only letters, digits, `-` and `_`, and is unique; each command is
    /// not empty.
    fn validate_test_stages(&self, src: &Source<'_>) -> Result<(), PhaseError> {
        for (index, stage) in self.test_stages.iter().enumerate() {
            let line = src.table_line("test_stages", index);
            let position = index + 1;
            if stage.name.trim().is_empty() {
                return Err(src
                    .error(
                        line,
                        format!("test stage {position} has an empty name"),
                    )
                    .with_hint(
                        "give every [[test_stages]] table a name such as \"quick\" (letters, digits, '-' and '_')",
                    ));
            }
            if !is_valid_stage_name(&stage.name) {
                return Err(src
                    .error(
                        line,
                        format!(
                            "test stage name `{}` may only use letters, digits, '-' and '_'",
                            stage.name
                        ),
                    )
                    .with_hint("rename the stage, such as \"quick\" or \"unit_tests\""));
            }
            if self.test_stages[..index]
                .iter()
                .any(|earlier| earlier.name == stage.name)
            {
                return Err(src
                    .error(
                        line,
                        format!("test stage name `{}` is used more than once", stage.name),
                    )
                    .with_hint("give every [[test_stages]] table its own name"));
            }
            if stage.cmd.trim().is_empty() {
                return Err(src
                    .error(
                        line,
                        format!("test stage `{}` has an empty cmd", stage.name),
                    )
                    .with_hint("set cmd to the command the stage runs, or remove the stage"));
            }
        }
        Ok(())
    }

    fn validate_test_select(&self, src: &Source<'_>) -> Result<(), PhaseError> {
        let select = &self.test_select;
        for (key, list) in [
            ("ignore", &select.ignore),
            ("shared_files", &select.shared_files),
            ("global", &select.global),
            ("python_roots", &select.python_roots),
            ("separate", &select.separate),
        ] {
            if list.iter().any(|entry| entry.trim().is_empty()) {
                return Err(src.error(
                    src.key_line(key),
                    format!("test_select.{key} contains an empty entry"),
                ));
            }
        }
        for entry in &select.ignore_env {
            if entry.trim().is_empty() {
                return Err(src.error(
                    src.key_line("ignore_env"),
                    "test_select.ignore_env contains an empty entry".to_string(),
                ));
            }
            if let Err(problem) = crate::select::trace::parse_ignore_env(entry) {
                return Err(src
                    .error(
                        src.line_after_key("ignore_env", entry),
                        format!("test_select.ignore_env: {problem}"),
                    )
                    .with_hint(
                        "list variable names such as \"MY_TOOL_ID\" or prefixes ending in `*` such as \"MY_TOOL_*\" (never PATH)",
                    ));
            }
        }
        for entry in &select.separate {
            let entry = entry.trim();
            let bytes = entry.as_bytes();
            let absolute = entry.starts_with('/')
                || entry.starts_with('\\')
                || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':');
            if absolute || crate::select::normalize_dir(entry).is_empty() {
                return Err(src
                    .error(
                        src.key_line("separate"),
                        format!(
                            "test_select.separate entry `{entry}` must be a repository-relative folder such as \"mobile/\""
                        ),
                    )
                    .with_hint(
                        "name a folder below the repository root; an absolute path or the root itself is not allowed",
                    ));
            }
        }
        if let Err(problem) = crate::select::rust::cargo_options(&select.rust_args) {
            return Err(src
                .error(
                    src.key_line("rust_args"),
                    format!("test_select.rust_args {problem}"),
                )
                .with_hint(
                    "list cargo options that hold for every test, one argument per entry, such as [\"--all-features\"] or [\"--features\", \"a,b\"]",
                ));
        }
        for (key, value) in [
            ("python_runner", &select.python_runner),
            ("js_runner", &select.js_runner),
        ] {
            if value.as_deref().is_some_and(|cmd| cmd.trim().is_empty()) {
                return Err(src
                    .error(
                        src.key_line(key),
                        format!("test_select.{key} is set but empty"),
                    )
                    .with_hint(format!(
                        "remove {key} to use the default runner, or set it to a command"
                    )));
            }
        }
        if select.jobs == 0 {
            return Err(src
                .error(
                    src.key_line("jobs"),
                    "test_select.jobs must be at least 1 (got 0)".to_string(),
                )
                .with_hint(
                    "set jobs to the number of units to run at the same time (1 for one at a time), or remove it for the CPU count",
                ));
        }
        for (index, exception) in select.exception.iter().enumerate() {
            let line = src.table_line("test_select.exception", index);
            let stack = exception.stack;
            if exception.reason.trim().is_empty() {
                return Err(src
                    .error(
                        line,
                        format!("the test_select.exception for `{stack}` has an empty reason"),
                    )
                    .with_hint("say why this stack cannot use phase test-changed"));
            }
            if select.exception[..index]
                .iter()
                .any(|earlier| earlier.stack == stack)
            {
                return Err(src
                    .error(
                        line,
                        format!("test_select.exception for `{stack}` is set more than once"),
                    )
                    .with_hint("keep one [[test_select.exception]] table per stack"));
            }
        }
        Ok(())
    }

    fn validate_agents(&self, src: &Source<'_>) -> Result<(), PhaseError> {
        for (level, specs) in &self.agents.levels {
            if !LEVELS.contains(&level.as_str()) {
                return Err(src
                    .error(
                        src.level_line(level),
                        format!("agent level `{level}` is outside 1 to 4"),
                    )
                    .with_hint(
                        "use the levels 1, 2, 3 and 4; level 5 tasks must be split and are never dispatched",
                    ));
            }
            for spec in specs {
                if spec.model.trim().is_empty() {
                    return Err(src.error(
                        src.level_line(level),
                        format!("agent level {level} has an entry with an empty model"),
                    ));
                }
            }
        }
        Ok(())
    }

    fn validate_runners(&self, src: &Source<'_>) -> Result<(), PhaseError> {
        for (name, runner) in &self.runners {
            let line = src.line_containing(&format!("runners.{name}"));
            if !Runner::ALL.iter().any(|known| known.as_str() == name) {
                let known = Runner::ALL.map(Runner::as_str).join(", ");
                return Err(src.error(
                    line,
                    format!("unknown runner `{name}` in [runners.{name}] (known runners: {known})"),
                ));
            }
            if let Err(problem) = check_launch_template(&runner.launch) {
                return Err(src.error(line, format!("[runners.{name}] launch: {problem}")));
            }
            if runner
                .installed_check
                .as_deref()
                .is_some_and(|cmd| cmd.trim().is_empty())
            {
                return Err(src
                    .error(
                        line,
                        format!("[runners.{name}] installed_check is set but empty"),
                    )
                    .with_hint(
                        "remove installed_check to treat the runner as installed, or set it to a command",
                    ));
            }
        }
        Ok(())
    }
}

/// Where the effective land check came from (DEC-037, DEC-063, DEC-070).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LandCheckSource {
    /// Explicitly set in `phase.toml` as `land_check_cmd`.
    Configured,
    /// Built-in default of a stack preset.
    Preset(StackPreset),
}

/// The effective land check of a configuration: its command and whether it came
/// from `phase.toml` or a built-in preset default (DEC-037, DEC-063, DEC-070).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectiveLandCheck<'a> {
    /// The shell command to run in the task worktree.
    pub command: &'a str,
    /// Whether the owner configured `land_check_cmd` or a preset supplied it.
    pub source: LandCheckSource,
}

/// A validated configuration with the preset and custom regexes merged and
/// compiled. Guard rules, gates, the accepted-config diff and dispatch consume
/// this type.
#[derive(Debug, Clone)]
pub struct CompiledConfig {
    /// The configuration as written; compare these to diff two configs.
    pub raw: PhaseConfig,
    /// Preset patterns, then custom patterns, then the pattern of `test_cmd` and
    /// `build_cmd`, without duplicates.
    pub blocked_in_code: Vec<Regex>,
    /// Preset patterns, then custom patterns, then the pattern of `build_cmd`,
    /// without duplicates.
    pub blocked_in_test: Vec<Regex>,
    /// Test-runner patterns from the active presets, matched at command starts
    /// by `phase run probe` (DEC-076), without duplicates.
    pub test_runners: Vec<Regex>,
    /// The workers in force keyed by level 1 to 4: the list of `phase.toml` where
    /// it sets its own, else the one built into phase (DEC-067).
    pub agent_levels: BTreeMap<u8, Vec<AgentSpec>>,
}

impl CompiledConfig {
    /// Parses, validates and compiles `text`. `origin` names the file in error messages.
    pub fn from_toml(text: &str, origin: &str) -> Result<Self, PhaseError> {
        let source = Source { origin, text };
        let config = parse(&source)?;
        Self::compile_with(config, &source)
    }

    /// Validates and compiles a config that was not read from text.
    /// Errors cannot name a line.
    pub fn compile(config: PhaseConfig) -> Result<Self, PhaseError> {
        Self::compile_with(
            config,
            &Source {
                origin: CONFIG_FILE_NAME,
                text: "",
            },
        )
    }

    fn compile_with(raw: PhaseConfig, src: &Source<'_>) -> Result<Self, PhaseError> {
        raw.validate_with(src)?;
        let mut presets: Vec<StackPreset> = Vec::new();
        for preset in raw
            .presets
            .iter()
            .filter_map(|name| StackPreset::from_name(name))
        {
            if !presets.contains(&preset) {
                presets.push(preset);
            }
        }
        // The configured test and build commands are blocked too, whether or not
        // a preset matches: `test_cmd` in CODE, `build_cmd` in CODE and TEST.
        let mut custom_code = raw.blocked_in_code.clone();
        custom_code.extend(command_pattern(raw.test_cmd.as_deref()));
        custom_code.extend(command_pattern(raw.build_cmd.as_deref()));
        let mut custom_test = raw.blocked_in_test.clone();
        custom_test.extend(command_pattern(raw.build_cmd.as_deref()));
        let blocked_in_code = merge_patterns(
            src,
            "blocked_in_code",
            &custom_code,
            presets
                .iter()
                .map(|preset| preset.compile_blocked_in_code())
                .collect::<Result<Vec<_>, _>>()?,
        )?;
        let blocked_in_test = merge_patterns(
            src,
            "blocked_in_test",
            &custom_test,
            presets
                .iter()
                .map(|preset| preset.compile_blocked_in_test())
                .collect::<Result<Vec<_>, _>>()?,
        )?;
        let test_runners = merge_patterns(
            src,
            "presets",
            &[],
            presets
                .iter()
                .map(|preset| preset.compile_test_runners())
                .collect::<Result<Vec<_>, _>>()?,
        )?;
        let agent_levels = levels::effective(&raw.agents.levels);
        Ok(Self {
            raw,
            blocked_in_code,
            blocked_in_test,
            test_runners,
            agent_levels,
        })
    }

    /// The branch finished work must be merged into.
    pub fn target_branch(&self) -> &str {
        &self.raw.target_branch
    }

    /// Paths that do not make a stamp stale.
    pub fn clean_ignore(&self) -> &[String] {
        &self.raw.clean_ignore
    }

    /// Paths that may still be edited in LIVE_TEST.
    pub fn live_edit_allowlist(&self) -> &[String] {
        &self.raw.live_edit_allowlist
    }

    /// Exact commands that may run in CODE although `blocked_in_code` matches them (DEC-048).
    pub fn allowed_in_code(&self) -> &[String] {
        &self.raw.allowed_in_code
    }

    /// Whether the guard blocks source edits in LIVE_TEST.
    pub fn block_edits_in_live_test(&self) -> bool {
        self.raw.block_edits_in_live_test
    }

    /// Whether finishing a task without a matching dispatch record refuses the advance.
    pub fn agents_enforced(&self) -> bool {
        self.raw.agents.enforce
    }

    /// The allowed workers for a todo level; empty for a level with none or outside 1 to 4.
    pub fn agents_for_level(&self, level: u8) -> &[AgentSpec] {
        self.agent_levels
            .get(&level)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// Uses the workers frozen at `phase start` (DEC-067), so installing a phase
    /// with other built-in models never changes a running cycle. An empty map (no
    /// cycle, or one started by an older phase) changes nothing.
    pub fn with_frozen_levels(mut self, frozen: &BTreeMap<u8, Vec<AgentSpec>>) -> Self {
        if !frozen.is_empty() {
            self.agent_levels = frozen.clone();
        }
        self
    }

    /// The launch template of a runner: its `[runners.<name>]` setting, or the DEC-016 default.
    pub fn launch_template(&self, runner: Runner) -> &str {
        self.raw
            .runners
            .get(runner.as_str())
            .map_or(DEFAULT_LAUNCH_TEMPLATE, |config| config.launch.as_str())
    }

    /// True when `runner` uses the default Orca launch template rather than a
    /// custom launch template (DEC-025).
    pub fn uses_default_launcher(&self, runner: Runner) -> bool {
        self.launch_template(runner) == DEFAULT_LAUNCH_TEMPLATE
    }

    /// The optional `installed_check` command of a runner (DEC-025).
    pub fn installed_check(&self, runner: Runner) -> Option<&str> {
        self.raw
            .runners
            .get(runner.as_str())
            .and_then(|config| config.installed_check.as_deref())
    }

    /// The command `phase run clean` runs (DEC-024): `clean_cmd` when it is set
    /// and not empty, else the default of the first preset in `presets` that has
    /// one, else `None`.
    pub fn effective_clean_cmd(&self) -> Option<&str> {
        let configured = self
            .raw
            .clean_cmd
            .as_deref()
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty());
        configured.or_else(|| {
            self.raw
                .presets
                .iter()
                .filter_map(|name| StackPreset::from_name(name))
                .find_map(StackPreset::default_clean_cmd)
        })
    }

    /// The command `phase finish` runs in the folder `root` (DEC-035):
    /// `clean_cmd` when it is set and not empty, else the command of the first
    /// preset in `presets` that gives one in `root`, else `None`. The Rust preset
    /// cleans the Cargo workspaces at `root` or one or two folders below it; see
    /// [`rust_clean_cmd_in`].
    pub fn effective_clean_cmd_in(&self, root: &Path) -> Option<String> {
        let configured = self
            .raw
            .clean_cmd
            .as_deref()
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty());
        if let Some(cmd) = configured {
            return Some(cmd.to_owned());
        }
        self.raw
            .presets
            .iter()
            .filter_map(|name| StackPreset::from_name(name))
            .find_map(|preset| preset_clean_cmd_in(preset, root))
    }

    /// The effective land check of this configuration with its source (DEC-037,
    /// DEC-063, DEC-070): `land_check_cmd` when it is set and not empty, else
    /// the default of the first preset in `presets` that has one, else `None`.
    pub fn effective_land_check(&self) -> Option<EffectiveLandCheck<'_>> {
        let configured = self
            .raw
            .land_check_cmd
            .as_deref()
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty());
        if let Some(command) = configured {
            return Some(EffectiveLandCheck {
                command,
                source: LandCheckSource::Configured,
            });
        }
        self.raw
            .presets
            .iter()
            .filter_map(|name| StackPreset::from_name(name))
            .find_map(|preset| {
                preset
                    .default_land_check_cmd()
                    .map(|command| EffectiveLandCheck {
                        command,
                        source: LandCheckSource::Preset(preset),
                    })
            })
    }

    /// The command `phase land` runs in the worktree (DEC-037): `land_check_cmd`
    /// when it is set and not empty, else the default of the first preset in
    /// `presets` that has one, else `None`.
    pub fn effective_land_check_cmd(&self) -> Option<&str> {
        self.effective_land_check().map(|check| check.command)
    }

    /// The `[[test_stages]]` that `phase run test` runs first, in order (DEC-064).
    pub fn test_stages(&self) -> &[TestStage] {
        &self.raw.test_stages
    }

    /// Which unverified done tasks `phase run test` checks (DEC-038).
    pub fn deferred_checks(&self) -> DeferredChecks {
        self.raw.deferred_checks
    }

    /// Whether the guard refuses whole-suite test commands in TEST (DEC-041).
    pub fn test_scope(&self) -> TestScope {
        self.raw.test_scope
    }

    /// Minutes after which `phase run test` warns that a run was slow, or `None`
    /// when the warning is off (DEC-040).
    pub fn max_test_minutes(&self) -> Option<f64> {
        self.raw.max_test_minutes
    }

    /// Whether the failed steps of `test_cmd` run once more (DEC-101).
    pub fn retry_failed_alone(&self) -> bool {
        self.raw.retry_failed_alone
    }

    /// Wall-clock limit in minutes for each `phase run probe`; `0.0` turns
    /// probes off (DEC-076).
    pub fn probe_minutes(&self) -> f64 {
        self.raw.probe_minutes
    }

    /// Wall-clock time limit for each `phase run probe`, or `None` when
    /// `probe_minutes` is 0 (probes are switched off) (DEC-076).
    pub fn probe_time_limit(&self) -> Option<Duration> {
        (self.raw.probe_minutes > 0.0)
            .then(|| Duration::try_from_secs_f64(self.raw.probe_minutes * 60.0).ok())
            .flatten()
    }

    /// Maximum number of `phase run probe` runs allowed in one cycle (DEC-076).
    pub fn probes_per_cycle(&self) -> u32 {
        self.raw.probes_per_cycle
    }

    /// The first active-preset test-runner pattern that matches `start` at its
    /// beginning, if any (DEC-076).
    pub fn test_runner_match(&self, start: &str) -> Option<&str> {
        let trimmed = start.trim();
        self.test_runners
            .iter()
            .find(|regex| regex.find(trimmed).is_some_and(|found| found.start() == 0))
            .map(Regex::as_str)
    }

    /// Maximum build-cache size in GB before `phase status` warns; `0.0` turns
    /// the check off (DEC-024).
    pub fn max_build_cache_gb(&self) -> f64 {
        self.raw.max_build_cache_gb
    }

    /// Build-cache folder names from the configured presets, in preset order
    /// without duplicates (DEC-024).
    pub fn build_cache_dirs(&self) -> Vec<&'static str> {
        let mut dirs: Vec<&'static str> = Vec::new();
        for preset in self
            .raw
            .presets
            .iter()
            .filter_map(|name| StackPreset::from_name(name))
        {
            for &dir in preset.build_cache_dirs() {
                if !dirs.contains(&dir) {
                    dirs.push(dir);
                }
            }
        }
        dirs
    }

    /// The build-cache folders of the checkout `root`, relative to it: the
    /// folders of [`Self::build_cache_dirs`] and, with the rust preset, the
    /// `target` of every Cargo folder one or two levels below `root` (DEC-077).
    /// No folder is listed twice or lies inside another one of the list.
    pub fn build_cache_dirs_in(&self, root: &Path) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = self
            .build_cache_dirs()
            .into_iter()
            .map(PathBuf::from)
            .collect();
        let rust = self
            .raw
            .presets
            .iter()
            .any(|name| StackPreset::from_name(name) == Some(StackPreset::Rust));
        if rust {
            for folder in cargo_folders_below(root) {
                let target = folder.join("target");
                if !dirs.iter().any(|dir| target.starts_with(dir)) {
                    dirs.push(target);
                }
            }
        }
        dirs
    }

    /// Whether a cycle needs `phase test-changed` for its test stamp:
    /// `[test_select] enforce` (DEC-079).
    pub fn test_select_enforced(&self) -> bool {
        self.raw.test_select.enforce
    }

    /// The `[[test_select.exception]]` of `stack`, expired or not (DEC-079).
    pub fn test_select_exception(&self, stack: Stack) -> Option<&TestSelectException> {
        self.raw
            .test_select
            .exception
            .iter()
            .find(|exception| exception.stack == stack)
    }

    /// The `[test_select] ignore` patterns: paths that never trigger tests, on
    /// top of the built-in list.
    pub fn test_select_ignore(&self) -> &[String] {
        &self.raw.test_select.ignore
    }

    /// The `[test_select] shared_files` patterns: files that tests may write at
    /// the same time.
    pub fn test_select_shared_files(&self) -> &[String] {
        &self.raw.test_select.shared_files
    }

    /// The `[test_select] ignore_env` entries: extra environment variable names
    /// or prefixes (`NAME` or `PREFIX_*`) left out of the environment digest
    /// and stripped from every test and test build (DEC-102).
    pub fn test_select_ignore_env(&self) -> &[String] {
        &self.raw.test_select.ignore_env
    }

    /// The `[test_select] global` patterns: a change to a matching path triggers every test.
    pub fn test_select_global(&self) -> &[String] {
        &self.raw.test_select.global
    }

    /// The command that runs the Python tests of the project in `project_dir`:
    /// `[test_select] python_runner` when set, else [`UV_PYTHON_RUNNER`] when
    /// `project_dir` has a `uv.lock`, else [`DEFAULT_PYTHON_RUNNER`].
    pub fn python_runner_in(&self, project_dir: &Path) -> String {
        let configured = self
            .raw
            .test_select
            .python_runner
            .as_deref()
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty());
        match configured {
            Some(cmd) => cmd.to_owned(),
            None if project_dir.join(UV_LOCK_FILE_NAME).is_file() => UV_PYTHON_RUNNER.to_owned(),
            None => DEFAULT_PYTHON_RUNNER.to_owned(),
        }
    }

    /// The cargo options of `[test_select] rust_args`, one argument per entry.
    pub fn rust_args(&self) -> &[String] {
        &self.raw.test_select.rust_args
    }

    /// The configured JS/TS test command, or `None` when the selection engine
    /// detects the runner from the project.
    pub fn js_runner(&self) -> Option<&str> {
        self.raw
            .test_select
            .js_runner
            .as_deref()
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty())
    }

    /// Whether the tests under `integration_test/` of Dart packages are selected too.
    pub fn dart_integration_tests(&self) -> bool {
        self.raw.test_select.dart_integration_tests
    }

    /// Whether the selected test files of a Flutter package share one traced call.
    pub fn dart_batch(&self) -> bool {
        self.raw.test_select.dart_batch
    }

    /// Whether the selected Vitest files of a project share one traced call. An
    /// explicit `[test_select] vitest_batch` always counts; without it, a
    /// configured `js_runner` turns the shared call off, because a script of
    /// the project may expect exactly one file per call.
    pub fn vitest_batch(&self) -> bool {
        self.raw
            .test_select
            .vitest_batch
            .unwrap_or_else(|| self.js_runner().is_none())
    }

    /// The `[test_select] tracer` mode.
    pub fn tracer_mode(&self) -> TracerMode {
        self.raw.test_select.tracer
    }

    /// The `[test_select] jobs` value: units run at the same time, at least 1.
    pub fn test_jobs(&self) -> usize {
        self.raw.test_select.jobs.max(1)
    }

    /// The extra Python import roots of `[test_select] python_roots`.
    pub fn python_roots(&self) -> &[String] {
        &self.raw.test_select.python_roots
    }

    /// The `[test_select] separate` folders, as written (repository-relative).
    pub fn test_select_separate(&self) -> &[String] {
        &self.raw.test_select.separate
    }

    /// The first CODE pattern that matches `command`, if any.
    pub fn blocked_in_code_match(&self, command: &str) -> Option<&str> {
        first_match(&self.blocked_in_code, command)
    }

    /// The first TEST pattern that matches `command`, if any.
    pub fn blocked_in_test_match(&self, command: &str) -> Option<&str> {
        first_match(&self.blocked_in_test, command)
    }

    /// True when `tool` is the name of a Claude Code or Antigravity file-edit tool.
    pub fn is_edit_tool(&self, tool: &str) -> bool {
        CLAUDE_CODE_EDIT_TOOLS.contains(&tool) || ANTIGRAVITY_EDIT_TOOLS.contains(&tool)
    }
}

/// Finds `phase.toml` for a command run in `start_dir`.
///
/// Looks in `start_dir` and then in each parent up to and including the git
/// root (the first directory that has a `.git` entry, which is a folder in a
/// normal checkout and a file in a linked worktree). A file above the git root
/// is never used. Without any git root only `start_dir` is checked. Returns
/// `Ok(None)` when no file exists.
pub fn discover_config(start_dir: &Path) -> Result<Option<PathBuf>, PhaseError> {
    let start = if start_dir.is_absolute() {
        start_dir.to_path_buf()
    } else {
        std::env::current_dir()?.join(start_dir)
    };
    let has_git_root = start.ancestors().any(|dir| dir.join(".git").exists());
    for dir in start.ancestors() {
        let candidate = dir.join(CONFIG_FILE_NAME);
        if candidate.is_file() {
            return Ok(Some(candidate));
        }
        if dir.join(".git").exists() || !has_git_root {
            break;
        }
    }
    Ok(None)
}

/// Reads, validates and compiles the file at `path`.
pub fn load_config(path: &Path) -> Result<CompiledConfig, PhaseError> {
    let text = fs::read_to_string(path).map_err(|error| {
        PhaseError::config_error(format!("cannot read {}: {error}", path.display()))
    })?;
    CompiledConfig::from_toml(&text, &path.display().to_string())
}

/// Finds `phase.toml` with [`discover_config`] and loads it; `Ok(None)` when absent.
pub fn load_discovered(start_dir: &Path) -> Result<Option<CompiledConfig>, PhaseError> {
    match discover_config(start_dir)? {
        Some(path) => load_config(&path).map(Some),
        None => Ok(None),
    }
}

/// The text being read and the name to show for it in errors.
struct Source<'a> {
    origin: &'a str,
    text: &'a str,
}

impl Source<'_> {
    /// A configuration error naming the file and, when known, the 1-based line.
    fn error(&self, line: Option<usize>, message: String) -> PhaseError {
        let message = match line {
            Some(line) => format!("{} line {line}: {message}", self.origin),
            None => format!("{}: {message}", self.origin),
        };
        PhaseError::config_error(message)
    }

    /// The first line that contains `needle`.
    fn line_containing(&self, needle: &str) -> Option<usize> {
        self.text
            .lines()
            .position(|line| line.contains(needle))
            .map(|index| index + 1)
    }

    /// The first line that sets `key`.
    fn key_line(&self, key: &str) -> Option<usize> {
        self.text
            .lines()
            .position(|line| {
                line.trim_start().strip_prefix(key).is_some_and(|rest| {
                    rest.trim_start().starts_with('=') || rest.starts_with(['.', ' ', '\t'])
                })
            })
            .map(|index| index + 1)
    }

    /// The first line at or after the line of `key` that contains `needle`,
    /// also trying `needle` as it is written inside a basic string.
    fn line_after_key(&self, key: &str, needle: &str) -> Option<usize> {
        let start = self.key_line(key).unwrap_or(1) - 1;
        let escaped = needle.replace('\\', "\\\\").replace('"', "\\\"");
        self.text
            .lines()
            .enumerate()
            .skip(start)
            .find(|(_, line)| line.contains(needle) || line.contains(&escaped))
            .map(|(index, _)| index + 1)
            .or_else(|| self.key_line(key))
    }

    /// The line of the `index`-th (0-based) `[[table]]` header, else the line
    /// of the key that sets the same list inline, such as `test_stages = [...]`.
    fn table_line(&self, table: &str, index: usize) -> Option<usize> {
        self.text
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                line.trim_start()
                    .strip_prefix("[[")
                    .and_then(|rest| rest.trim_start().strip_prefix(table))
                    .is_some_and(|rest| rest.trim_start().starts_with("]]"))
            })
            .nth(index)
            .map(|(number, _)| number + 1)
            .or_else(|| self.key_line(table.rsplit('.').next().unwrap_or(table)))
    }

    /// The line of the table or key that names `level` under `agents.levels`.
    fn level_line(&self, level: &str) -> Option<usize> {
        self.line_containing(&format!("levels.{level}"))
            .or_else(|| self.line_containing(&format!("\"{level}\"")))
            .or_else(|| self.key_line("levels"))
    }
}

/// Parses `src.text` into a raw config without validating the values.
fn parse(src: &Source<'_>) -> Result<PhaseConfig, PhaseError> {
    let text = src.text.trim_start_matches('\u{feff}');
    toml::from_str::<PhaseConfig>(text).map_err(|error| {
        PhaseError::config_error(format!("{}: invalid configuration: {error}", src.origin))
            .with_hint(format!(
                "fix the reported line in {}; the keys are listed in the README",
                src.origin
            ))
    })
}

/// The CODE or TEST pattern for a configured command such as `test_cmd`.
///
/// The words of the command are escaped and joined with `\s+`, so any run of
/// whitespace between them matches. The pattern is anchored the way the preset
/// patterns are (DEC-020): it starts at a word boundary when the command starts
/// with a word character, and otherwise at the start of the text or after a
/// shell separator; it ends before whitespace, a shell separator or the end of
/// the text. Returns `None` for a blank command, which would match everything.
pub(crate) fn command_pattern(command: Option<&str>) -> Option<String> {
    let command = command?.trim();
    let words: Vec<String> = command.split_whitespace().map(regex::escape).collect();
    if words.is_empty() {
        return None;
    }
    let start = if command.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
        r"\b"
    } else {
        r"(?:^|[\s;&|(])"
    };
    Some(format!(r"{start}{}(?:[\s;&|):]|$)", words.join(r"\s+")))
}

/// Preset regexes first, then the custom ones; a pattern that is already there is skipped.
fn merge_patterns(
    src: &Source<'_>,
    key: &str,
    custom: &[String],
    from_presets: Vec<Vec<Regex>>,
) -> Result<Vec<Regex>, PhaseError> {
    let mut merged: Vec<Regex> = Vec::new();
    for regex in from_presets.into_iter().flatten() {
        push_unique(&mut merged, regex);
    }
    for pattern in custom {
        if pattern.trim().is_empty() {
            return Err(src.error(
                src.line_after_key(key, "\"\""),
                format!("{key} contains an empty pattern, which would match every command"),
            ));
        }
        let regex = crate::presets::block_regex(pattern).map_err(|error| {
            src.error(
                src.line_after_key(key, pattern),
                format!("{key} pattern `{pattern}` is not a valid regex: {error}"),
            )
        })?;
        push_unique(&mut merged, regex);
    }
    Ok(merged)
}

fn push_unique(patterns: &mut Vec<Regex>, regex: Regex) {
    if !patterns
        .iter()
        .any(|known| known.as_str() == regex.as_str())
    {
        patterns.push(regex);
    }
}

fn first_match<'a>(patterns: &'a [Regex], command: &str) -> Option<&'a str> {
    patterns
        .iter()
        .find(|regex| regex.is_match(command))
        .map(Regex::as_str)
}

/// The clean command of `preset` in the folder `root` (DEC-035). Only the Rust
/// preset depends on the folder; the others give their fixed default.
fn preset_clean_cmd_in(preset: StackPreset, root: &Path) -> Option<String> {
    match preset {
        StackPreset::Rust => rust_clean_cmd_in(root),
        other => other.default_clean_cmd().map(str::to_owned),
    }
}

/// The Rust clean command for the folder `root` (DEC-035). With a `Cargo.toml`
/// at `root` it is the preset default. Otherwise it cleans every Cargo workspace
/// one or two folders below `root` with `--manifest-path`, joined by ` && `: a
/// workspace inside another found one is dropped. `None` when none is found.
fn rust_clean_cmd_in(root: &Path) -> Option<String> {
    let base = StackPreset::Rust.default_clean_cmd()?;
    if root.join("Cargo.toml").is_file() {
        return Some(base.to_owned());
    }
    let folders = cargo_folders_below(root);
    let commands: Vec<String> = folders
        .iter()
        .filter(|folder| {
            !folders
                .iter()
                .any(|other| other != *folder && folder.starts_with(other))
        })
        .map(|folder| {
            format!(
                "{base} --manifest-path {}",
                manifest_arg(&folder.join("Cargo.toml"))
            )
        })
        .collect();
    (!commands.is_empty()).then(|| commands.join(" && "))
}

/// The folders one or two levels below `root` that hold a `Cargo.toml`, as paths
/// relative to `root`, sorted. Skipped folders are never entered.
fn cargo_folders_below(root: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    for first in subfolders(root, Path::new("")) {
        for second in subfolders(root, &first) {
            if has_cargo_manifest(root, &second) {
                found.push(second);
            }
        }
        if has_cargo_manifest(root, &first) {
            found.push(first);
        }
    }
    found.sort();
    found
}

fn has_cargo_manifest(root: &Path, folder: &Path) -> bool {
    root.join(folder).join("Cargo.toml").is_file()
}

/// The folders directly inside `root/relative` whose names are not skipped
/// (`target`, `node_modules`, or starting with `.`), as paths relative to `root`,
/// sorted. A folder that cannot be read has no sub-folders.
fn subfolders(root: &Path, relative: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(root.join(relative)) else {
        return Vec::new();
    };
    let mut folders: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| {
            let name = entry.file_name();
            let text = name.to_string_lossy();
            let skipped = text == "target" || text == "node_modules" || text.starts_with('.');
            (!skipped).then(|| relative.join(&name))
        })
        .collect();
    folders.sort();
    folders
}

/// A relative path as a command argument: `/` separators, and double quotes
/// when it holds a character a shell could split or expand.
fn manifest_arg(path: &Path) -> String {
    let text = path
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/");
    if text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
    {
        text
    } else {
        format!("\"{text}\"")
    }
}

/// A launch template must not be empty and may only use the known placeholders.
fn check_launch_template(template: &str) -> Result<(), String> {
    if template.trim().is_empty() {
        return Err("the launch template must not be empty".to_string());
    }
    let known = || {
        LAUNCH_PLACEHOLDERS
            .iter()
            .map(|name| format!("{{{name}}}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            return Err(format!(
                "`{{` is never closed in `{template}` (placeholders: {})",
                known()
            ));
        };
        let name = &after[..close];
        if !LAUNCH_PLACEHOLDERS.contains(&name) {
            return Err(format!(
                "unknown placeholder `{{{name}}}` (placeholders: {})",
                known()
            ));
        }
        rest = &after[close + 1..];
    }
    Ok(())
}
