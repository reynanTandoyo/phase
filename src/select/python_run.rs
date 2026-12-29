//! Python (pytest) test runner for `phase test-changed` (T-186).
//!
//! Untraced, it runs pytest once per project with all selected test files
//! and `-o junit_family=xunit1 --junitxml=<phase_dir>/test-select/pytest.xml`,
//! parses the JUnit XML report to determine each test file's pass/fail outcome
//! and duration, and prints a `PHASE-STEP` line per unit.
//!
//! Traced (M25, T-204), every test file is one pytest run of its own with the
//! same base command and its own JUnit file ([`StackRunner::unit_command`]),
//! so the run's whole process tree belongs to that one unit.
//!
//! Test files (DEC-081): `<python_runner> -p no:cacheprovider --collect-only
//! --verbosity=-1` says which files pytest collects, including doctests (`--doctest-modules`,
//! `--doctest-glob`) and files collected by plugins
//! ([`StackRunner::list_test_files`]).
//!
//! Runs of named test files load the small plugin `src/assets/phase_pytest.py`
//! (T-374), which keeps pytest from looking at the files next to them. A
//! runner whose pytest cannot load it runs without it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::atomic::write_atomic_str;
use crate::config::{DEFAULT_PYTHON_RUNNER, UV_LOCK_FILE_NAME, UV_PYTHON_RUNNER};
use crate::error::PhaseError;
use crate::git::Repo;
use crate::runner::{Echo, RunOptions, RunOutcome, run_shell};
use crate::select::js_run::{RepoPaths, path_eq};
use crate::select::rust_run::format_step_line;
use crate::select::trace;
use crate::select::{Project, StackRunner, TestFiles, TestUnit, UnitCommand, UnitResult};

/// Pytest exit code when no tests were collected.
const PYTEST_EXIT_NO_TESTS: i32 = 5;

/// How long pytest may take to collect its test files. It runs no test.
const LIST_TIME_LIMIT: Duration = Duration::from_secs(120);

/// How many trailing non-empty lines of pytest output to include when listing fails.
const MAX_FAILURE_LINES: usize = 5;

/// The most characters kept from one output line in a listing failure reason.
const MAX_LINE_CHARS: usize = 160;

/// The most characters of pytest's own message in a listing failure reason.
const MAX_REASON_CHARS: usize = 500;

/// Relative path under `<phase_dir>` where pytest writes its JUnit XML report.
const REPORT_SUBDIR: &str = "test-select";
const REPORT_FILENAME: &str = "pytest.xml";

/// The plugin that keeps pytest away from files it was not asked to run.
const PLUGIN_SOURCE: &str = include_str!("../assets/phase_pytest.py");
const PLUGIN_MODULE: &str = "phase_pytest";

/// The plugin's folder under `<phase_dir>/test-select`. The folder of a single
/// unit run is emptied right before the run, so the plugin has its own.
const PLUGIN_SUBDIR: &str = "pytest-plugin";

/// Names the file the plugin writes when phase only asks whether it loads.
const PLUGIN_PROBE_VAR: &str = "PHASE_PYTEST_PROBE";

/// Names the file in which the plugin notes the folders that other code lists.
const PLUGIN_LISTINGS_VAR: &str = "PHASE_PYTEST_LISTINGS";

/// The file of one unit run, in its report folder, that holds those listings.
const LISTINGS_FILENAME: &str = "listings.txt";

/// How long pytest may take to load the plugin.
const PLUGIN_TIME_LIMIT: Duration = Duration::from_secs(60);

const PYTHONPATH: &str = "PYTHONPATH";

/// Gives every question about the plugin its own answer file.
static PROBES: AtomicU64 = AtomicU64::new(0);

/// Runs selected Python test units using pytest and a JUnit xunit1 XML report.
#[derive(Debug, Clone, Default)]
pub struct PythonRunner {
    /// Configured pytest runner from `[test_select] python_runner`.
    pub python_runner: Option<String>,
    /// The plugin folder for each base command and project folder asked so
    /// far; `None` when its pytest cannot load the plugin.
    plugins: Arc<Mutex<PluginFolders>>,
}

type PluginFolders = HashMap<(String, PathBuf), Option<PathBuf>>;

impl PythonRunner {
    /// Creates a runner with an optional `[test_select] python_runner` override.
    pub fn new(python_runner: Option<String>) -> Self {
        Self {
            python_runner,
            plugins: Arc::default(),
        }
    }

    /// The base command for `cwd` and its environment for a run of named test
    /// files: with the plugin when this pytest can load it, else unchanged.
    fn file_run_command(&self, root: &Path, cwd: &Path) -> (String, Vec<(OsString, OsString)>) {
        let base_cmd = self.resolve_command(cwd);
        let folder = self
            .plugins
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry((base_cmd.clone(), cwd.to_path_buf()))
            .or_insert_with(|| loadable_plugin(root, cwd, &base_cmd))
            .clone();
        match folder {
            Some(folder) => (with_plugin(&base_cmd), plugin_env(&folder)),
            None => (base_cmd, Vec::new()),
        }
    }

    /// Resolves the base pytest command for a project directory:
    /// `[test_select] python_runner`, else `uv run pytest` when `uv.lock`
    /// exists in `project_cwd`, else `python -m pytest`.
    pub fn resolve_command(&self, project_cwd: &Path) -> String {
        if let Some(cmd) = self
            .python_runner
            .as_deref()
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty())
        {
            return cmd.to_string();
        }
        if project_cwd.join(UV_LOCK_FILE_NAME).is_file() {
            UV_PYTHON_RUNNER.to_string()
        } else {
            DEFAULT_PYTHON_RUNNER.to_string()
        }
    }
}

impl StackRunner for PythonRunner {
    fn run(
        &self,
        root: &Path,
        project: &Project,
        units: &[&TestUnit],
        echo: Echo,
    ) -> Result<Vec<UnitResult>, PhaseError> {
        if units.is_empty() {
            return Ok(Vec::new());
        }

        let cwd = project_cwd(root, project);
        let report_path = junit_report_path(root);
        if let Some(parent) = report_path.parent() {
            fs::create_dir_all(parent)?;
        }
        // Remove any stale report from an earlier run so a failed pytest
        // invocation cannot accidentally reuse old results.
        let _ = fs::remove_file(&report_path);

        let (base_cmd, env) = self.file_run_command(root, &cwd);
        let command = build_pytest_command(&base_cmd, &report_path, &project.dir, units);
        let options = trace::strip_session_env_options(RunOptions::new().cwd(&cwd).echo(echo));
        let options = env
            .into_iter()
            .fold(options, |options, (key, value)| options.env(key, value));
        let outcome = run_shell(&command, &options)?;
        let results = report_results(&project.dir, units, &report_path, &outcome, echo);

        for result in &results {
            emit_step(result, echo);
        }

        Ok(results)
    }

    /// Asks pytest which files it collects as tests (DEC-081). It runs no
    /// test; exit code 5 means no tests were collected, and exit codes 2 to 4
    /// (or any other non-zero failure) report why listing failed with the last
    /// lines pytest printed.
    fn list_test_files(&self, root: &Path, project_dir: &str) -> Result<TestFiles, PhaseError> {
        let cwd = join_dir(root, project_dir);
        let base_cmd = self.resolve_command(&cwd);
        let command = build_list_command(&base_cmd);
        let options = RunOptions::new()
            .cwd(&cwd)
            .time_limit(LIST_TIME_LIMIT)
            .unset("FORCE_COLOR")
            .unset("PY_COLORS")
            .env("NO_COLOR", "1")
            .env("PYTHONDONTWRITEBYTECODE", "1");
        let outcome = run_shell(&command, &trace::strip_session_env_options(options))?;
        if outcome.timed_out || outcome.command_not_found() {
            return Ok(TestFiles::Failed(list_failure(&command, &outcome)));
        }
        if outcome.exit_code == PYTEST_EXIT_NO_TESTS {
            return Ok(TestFiles::Listed(BTreeSet::new()));
        }
        if !outcome.success() {
            return Ok(TestFiles::Failed(list_failure(&command, &outcome)));
        }
        let paths = RepoPaths::new(root, &cwd);
        let files = parse_collected_files(&outcome.stdout)
            .into_iter()
            .map(|file| paths.relative(&collected_path(root, &cwd, &file).to_string_lossy()))
            .collect::<BTreeSet<String>>();
        if files.is_empty() {
            return Ok(TestFiles::Failed(format!(
                "`{command}` printed no list of files"
            )));
        }
        Ok(TestFiles::Listed(files))
    }

    /// One pytest run for `unit` alone: the same base command as
    /// [`StackRunner::run`], with its own JUnit file in `report_dir`.
    fn unit_command(
        &self,
        root: &Path,
        project: &Project,
        unit: &TestUnit,
        report_dir: &Path,
    ) -> Result<Option<UnitCommand>, PhaseError> {
        let cwd = project_cwd(root, project);
        let report = report_dir.join(REPORT_FILENAME);
        let (base_cmd, mut env) = self.file_run_command(root, &cwd);
        // An old listings file is no answer for this run; it goes first.
        let listings = report_dir.join(LISTINGS_FILENAME);
        let _ = fs::remove_file(&listings);
        // The environment has the plugin's folder only when the plugin loads,
        // and only then does the plugin write the listings file.
        if !env.is_empty() {
            env.push((
                OsString::from(PLUGIN_LISTINGS_VAR),
                listings.into_os_string(),
            ));
        }
        let command = build_pytest_command(&base_cmd, &report, &project.dir, &[unit]);
        Ok(Some(UnitCommand {
            command,
            cwd,
            report: Some(report),
            env,
        }))
    }

    /// The unit's result from its own JUnit file, judged as in
    /// [`StackRunner::run`]; a missing or unreadable report fails the unit.
    fn unit_result(
        &self,
        unit: &TestUnit,
        command: &UnitCommand,
        outcome: &RunOutcome,
        echo: Echo,
    ) -> UnitResult {
        let report = command
            .report
            .clone()
            .unwrap_or_else(|| command.cwd.join(REPORT_FILENAME));
        let mut results = report_results(&unit.project_dir, &[unit], &report, outcome, echo);
        results.pop().unwrap_or_else(|| UnitResult {
            id: unit.id.clone(),
            passed: false,
            seconds: outcome.duration_ms as f64 / 1000.0,
        })
    }
}

/// `base_cmd` with the option that loads the plugin.
fn with_plugin(base_cmd: &str) -> String {
    format!("{} -p {PLUGIN_MODULE}", base_cmd.trim())
}

/// The environment in which Python finds the plugin in `folder`. The plugin
/// takes the folder out of `PYTHONPATH` again when it is loaded.
fn plugin_env(folder: &Path) -> Vec<(OsString, OsString)> {
    let mut value = folder.as_os_str().to_os_string();
    if let Some(inherited) = std::env::var_os(PYTHONPATH).filter(|value| !value.is_empty()) {
        value.push(PATH_LIST_SEPARATOR);
        value.push(inherited);
    }
    vec![(OsString::from(PYTHONPATH), value)]
}

/// What separates the folders in `PYTHONPATH`.
const PATH_LIST_SEPARATOR: &str = if cfg!(windows) { ";" } else { ":" };

/// Writes the plugin and asks the pytest of `base_cmd` to load it. Returns the
/// plugin's folder, or `None` when any of this fails: the tests then run
/// without the plugin, as they always could.
fn loadable_plugin(root: &Path, cwd: &Path, base_cmd: &str) -> Option<PathBuf> {
    let folder = junit_report_path(root).parent()?.join(PLUGIN_SUBDIR);
    if folder.to_string_lossy().contains(PATH_LIST_SEPARATOR) {
        return None;
    }
    let file = folder.join(format!("{PLUGIN_MODULE}.py"));
    // Runs in other worktrees share the folder: write only what differs.
    if fs::read(&file).ok().as_deref() != Some(PLUGIN_SOURCE.as_bytes()) {
        write_atomic_str(&file, PLUGIN_SOURCE).ok()?;
    }
    let number = PROBES.fetch_add(1, Ordering::Relaxed);
    let answer = folder.with_file_name(format!(
        "{PLUGIN_SUBDIR}-{}-{number}.answer",
        std::process::id()
    ));
    let _ = fs::remove_file(&answer);
    // `--help` runs no test, also when the runner ignores `-p`.
    let command = format!("{} --help", with_plugin(base_cmd));
    let options = plugin_env(&folder)
        .into_iter()
        .fold(
            RunOptions::new().cwd(cwd).time_limit(PLUGIN_TIME_LIMIT),
            |options, (key, value)| options.env(key, value),
        )
        .env(PLUGIN_PROBE_VAR, answer.as_os_str());
    let asked = run_shell(&command, &trace::strip_session_env_options(options));
    let loaded = asked.is_ok() && fs::read(&answer).is_ok_and(|text| !text.is_empty());
    let _ = fs::remove_file(&answer);
    loaded.then_some(folder)
}

/// The folders that the plugin noted in the listings file `path` during a run
/// of one unit (see `phase_pytest.py`): the paths in the file, in order. `None`
/// when the file is missing, its first line is not `ok`, or a line is no JSON
/// string; a `*` line, for a folder without a path, is no JSON string either.
/// Then phase cannot tell which code listed which folder.
pub fn read_listings(path: &Path) -> Option<Vec<String>> {
    let text = fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    if lines.next()? != "ok" {
        return None;
    }
    lines
        .map(|line| serde_json::from_str::<String>(line).ok())
        .collect()
}

/// The results of `units` from the JUnit report at `report_path` after a
/// pytest run that ended with `outcome`. Exit code 5 (no tests collected)
/// passes every unit; a missing or unreadable report fails every unit and
/// says why.
fn report_results(
    project_dir: &str,
    units: &[&TestUnit],
    report_path: &Path,
    outcome: &RunOutcome,
    echo: Echo,
) -> Vec<UnitResult> {
    let wall_seconds = outcome.duration_ms as f64 / 1000.0;
    if outcome.exit_code == PYTEST_EXIT_NO_TESTS {
        // Pytest exit 5 means no tests were collected; count those files as passed.
        return units
            .iter()
            .map(|unit| UnitResult {
                id: unit.id.clone(),
                passed: true,
                seconds: 0.0,
            })
            .collect();
    }
    match fs::read_to_string(report_path) {
        Ok(xml) => match parse_junit_xml(&xml) {
            Ok(testcases) => evaluate_units(project_dir, units, &testcases, outcome.exit_code),
            Err(reason) => {
                emit_report_error(echo, report_path, &reason);
                fail_all_units(units, wall_seconds)
            }
        },
        Err(err) => {
            emit_report_error(echo, report_path, &err.to_string());
            fail_all_units(units, wall_seconds)
        }
    }
}

/// One `<testcase>` entry parsed from a JUnit XML report.
#[derive(Debug, Clone, PartialEq)]
pub struct JunitTestcase {
    /// The `classname` attribute (dotted module and optional class name).
    pub classname: String,
    /// The `name` attribute (test function/method name).
    pub name: String,
    /// Optional `file` attribute when present.
    pub file: Option<String>,
    /// Execution duration in seconds (`time` attribute, defaulting to `0.0`).
    pub time: f64,
    /// True when the testcase passed or was skipped; false on `<failure>` or `<error>`.
    pub passed: bool,
}

/// Builds the command that makes pytest list every test it collects without
/// running any test or writing `.pytest_cache`. `--verbosity=-1` is `-q`, but it
/// also overrides a `-v` or `-q` in `addopts`, with which pytest would print a
/// tree or only the number of tests.
pub fn build_list_command(base_cmd: &str) -> String {
    format!(
        "{} -p no:cacheprovider --collect-only --verbosity=-1",
        base_cmd.trim()
    )
}

/// Extracts the unique test file paths from `pytest --collect-only -q` output,
/// in order of first appearance. Each collected item line gives the part
/// before the first `::`. A runner that sets a lower verbosity makes pytest
/// print `<file>: <count>` lines instead; those are read as a fallback when no `::`
/// line appears.
pub fn parse_collected_files(stdout: &str) -> Vec<String> {
    let mut files = Vec::new();
    let mut seen = HashSet::new();

    let mut body_lines = Vec::new();
    for raw_line in stdout.lines() {
        let line = raw_line.trim_end_matches('\r');
        if is_pytest_summary_header(line.trim()) {
            break;
        }
        body_lines.push(line);
    }

    for &line in &body_lines {
        if line.is_empty() || line.starts_with(char::is_whitespace) {
            continue;
        }
        if let Some((file, rest)) = line.split_once("::")
            && !file.is_empty()
            && !rest.trim().is_empty()
        {
            push_unique(&mut files, &mut seen, file);
        }
    }

    if files.is_empty() {
        for &line in &body_lines {
            if line.is_empty() || line.starts_with(char::is_whitespace) {
                continue;
            }
            if let Some(file) = parse_double_quiet_line(line) {
                push_unique(&mut files, &mut seen, file);
            }
        }
    }

    files
}

fn push_unique(files: &mut Vec<String>, seen: &mut HashSet<String>, file: &str) {
    let file = file.trim_end();
    if !file.is_empty() && seen.insert(file.to_string()) {
        files.push(file.to_string());
    }
}

/// True for a pytest section banner that follows the collected items
/// (`=== warnings summary ===`, `=== short test summary info ===`,
/// `=== ERRORS ===`, `=== FAILURES ===`).
fn is_pytest_summary_header(trimmed: &str) -> bool {
    if !(trimmed.starts_with("===") && trimmed.ends_with("===")) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.contains("warnings summary")
        || lower.contains("short test summary")
        || lower.contains(" errors ")
        || lower.contains(" failures ")
}

/// Parses a `-qq` pytest `--collect-only` line (`<file>: <positive-count>`).
fn parse_double_quiet_line(line: &str) -> Option<&str> {
    let (file, count) = line.rsplit_once(": ")?;
    let count: usize = count.trim().parse().ok()?;
    if count == 0 || file.is_empty() {
        return None;
    }
    if !(file.contains('.') || file.contains('/') || file.contains('\\')) {
        return None;
    }
    if file.contains(": ") {
        return None;
    }
    Some(file)
}

/// Why `command` could not list the test files: timeout, missing command, or
/// the exit code with the last non-empty lines pytest printed.
fn list_failure(command: &str, outcome: &RunOutcome) -> String {
    if outcome.timed_out {
        return format!(
            "`{command}` did not end within {} seconds",
            LIST_TIME_LIMIT.as_secs()
        );
    }
    if outcome.command_not_found() {
        return format!("the command of `{command}` was not found");
    }
    let mut lines: Vec<&str> = outcome
        .stdout
        .lines()
        .chain(outcome.stderr.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty() && !is_section_banner(line))
        .collect();
    if lines.len() > MAX_FAILURE_LINES {
        let start = lines.len() - MAX_FAILURE_LINES;
        lines.drain(..start);
    }
    let mut reason = format!("`{command}` ended with exit code {}", outcome.exit_code);
    if !lines.is_empty() {
        let tail = lines
            .into_iter()
            .map(|line| {
                if line.chars().count() > MAX_LINE_CHARS {
                    let mut shortened: String = line.chars().take(MAX_LINE_CHARS).collect();
                    shortened.push_str("...");
                    shortened
                } else {
                    line.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join(" | ");
        reason.push_str(": ");
        reason.extend(tail.chars().take(MAX_REASON_CHARS));
    }
    reason
}

/// True for a decorative rule or section banner such as `=== ERRORS ===` or
/// `=== short test summary info ===`.
fn is_section_banner(line: &str) -> bool {
    let all_rule = line.bytes().all(|b| matches!(b, b'=' | b'-' | b'_'));
    all_rule
        || (line.starts_with("===")
            && line.ends_with("===")
            && line.len() >= 6
            && !line.to_ascii_lowercase().contains("error:"))
}

/// The file that pytest printed as `file`. It prints paths relative to its
/// `rootdir`, which is the folder of the config it uses: the project folder
/// `cwd`, or one above it up to the repository `root`.
fn collected_path(root: &Path, cwd: &Path, file: &str) -> PathBuf {
    let direct = cwd.join(file);
    if direct.exists() {
        return direct;
    }
    cwd.ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(root))
        .map(|dir| dir.join(file))
        .find(|path| path.exists())
        .unwrap_or(direct)
}

/// Builds the full pytest shell command for one project run. The runner is
/// followed by `-p no:cacheprovider`, so pytest never reads or writes its
/// `.pytest_cache` (every unit would otherwise see the files of the others),
/// and then by the JUnit options and the test paths.
pub fn build_pytest_command(
    base_cmd: &str,
    report_path: &Path,
    project_dir: &str,
    units: &[&TestUnit],
) -> String {
    let mut parts = Vec::with_capacity(units.len() + 6);
    parts.push(base_cmd.trim().to_string());
    parts.push("-p".to_string());
    parts.push("no:cacheprovider".to_string());
    parts.push("-o".to_string());
    parts.push("junit_family=xunit1".to_string());
    let report_arg = format!("--junitxml={}", report_path.to_string_lossy());
    parts.push(shell_quote(&report_arg));

    for unit in units {
        let rel = project_relative_path(project_dir, &unit.run.target);
        parts.push(shell_quote(&rel));
        for arg in &unit.run.args {
            parts.push(shell_quote(arg));
        }
    }

    parts.join(" ")
}

/// Parses pytest's JUnit xunit1 XML into a list of [`JunitTestcase`] records.
///
/// A testcase is considered passed unless it contains a `<failure>` or
/// `<error>` child element; `<skipped>` counts as passed.
pub fn parse_junit_xml(xml: &str) -> Result<Vec<JunitTestcase>, String> {
    let trimmed = xml.trim();
    if trimmed.is_empty() {
        return Err("JUnit XML report is empty".to_string());
    }
    if !trimmed.contains("<testsuite") {
        return Err("JUnit XML report does not contain a <testsuite> element".to_string());
    }

    let bytes = trimmed.as_bytes();
    let mut i = 0;
    let mut cases = Vec::new();

    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        // Skip comments, CDATA, XML declarations and DOCTYPE.
        if trimmed[i..].starts_with("<!--") {
            if let Some(end) = trimmed[i + 4..].find("-->") {
                i = i + 4 + end + 3;
                continue;
            }
            return Err("unterminated XML comment in JUnit report".to_string());
        }
        if trimmed[i..].starts_with("<![CDATA[") {
            if let Some(end) = trimmed[i + 9..].find("]]>") {
                i = i + 9 + end + 3;
                continue;
            }
            return Err("unterminated CDATA section in JUnit report".to_string());
        }
        if trimmed[i..].starts_with("<?") {
            if let Some(end) = trimmed[i + 2..].find("?>") {
                i = i + 2 + end + 2;
                continue;
            }
            return Err("unterminated XML processing instruction".to_string());
        }

        if let Some(after_name) = trimmed[i..].strip_prefix("<testcase")
            && after_name
                .as_bytes()
                .first()
                .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/')
        {
            let (tag_end, self_closing) = find_tag_end(trimmed, i)?;
            let attr_slice = &trimmed[i + "<testcase".len()..tag_end];
            let attrs = parse_xml_attributes(attr_slice);
            let classname = attrs.get("classname").cloned().unwrap_or_default();
            let name = attrs.get("name").cloned().unwrap_or_default();
            let file = attrs.get("file").cloned().filter(|s| !s.is_empty());
            let time = attrs
                .get("time")
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v >= 0.0)
                .unwrap_or(0.0);

            let (passed, next_pos) = if self_closing {
                (true, tag_end + 2)
            } else {
                parse_testcase_body(trimmed, tag_end + 1)?
            };

            cases.push(JunitTestcase {
                classname,
                name,
                file,
                time,
                passed,
            });
            i = next_pos;
            continue;
        }

        i += 1;
    }

    Ok(cases)
}

/// Evaluates each selected unit against the parsed JUnit testcases and pytest
/// exit code.
pub fn evaluate_units(
    project_dir: &str,
    units: &[&TestUnit],
    testcases: &[JunitTestcase],
    exit_code: i32,
) -> Vec<UnitResult> {
    if exit_code == PYTEST_EXIT_NO_TESTS {
        return units
            .iter()
            .map(|unit| UnitResult {
                id: unit.id.clone(),
                passed: true,
                seconds: 0.0,
            })
            .collect();
    }

    let matchers: Vec<UnitMatcher<'_>> = units
        .iter()
        .map(|unit| UnitMatcher::new(project_dir, unit))
        .collect();

    let mut passed_flags = vec![true; units.len()];
    let mut seconds = vec![0.0_f64; units.len()];
    let mut unmatched_failure = false;

    for tc in testcases {
        if let Some(idx) = match_testcase_to_unit(tc, &matchers) {
            if !tc.passed {
                passed_flags[idx] = false;
            }
            seconds[idx] += tc.time;
        } else if !tc.passed {
            unmatched_failure = true;
        }
    }

    // If pytest exited non-zero (other than 5) and either a failure could not
    // be attributed to any selected unit or no unit was marked failed, fail
    // every selected unit so a real failure is never silently ignored.
    let any_unit_failed = passed_flags.iter().any(|&p| !p);
    if unmatched_failure || (exit_code != 0 && !any_unit_failed) {
        passed_flags.fill(false);
    }

    units
        .iter()
        .enumerate()
        .map(|(idx, unit)| UnitResult {
            id: unit.id.clone(),
            passed: passed_flags[idx],
            seconds: seconds[idx],
        })
        .collect()
}

struct UnitMatcher<'a> {
    repo_rel: &'a str,
    proj_rel: String,
    dotted_suffixes: Vec<String>,
}

impl<'a> UnitMatcher<'a> {
    fn new(project_dir: &str, unit: &'a TestUnit) -> Self {
        let proj_rel = project_relative_path(project_dir, &unit.run.target);
        let dotted = path_to_dotted(&proj_rel);
        let mut dotted_suffixes = Vec::new();
        if !dotted.is_empty() {
            dotted_suffixes.push(dotted.clone());
            let mut rest = dotted.as_str();
            while let Some((_, tail)) = rest.split_once('.') {
                if !tail.is_empty() {
                    dotted_suffixes.push(tail.to_string());
                }
                rest = tail;
            }
        }
        Self {
            repo_rel: &unit.run.target,
            proj_rel,
            dotted_suffixes,
        }
    }
}

fn match_testcase_to_unit(tc: &JunitTestcase, matchers: &[UnitMatcher<'_>]) -> Option<usize> {
    // 1. Direct match on the `file` attribute when present.
    if let Some(file) = &tc.file {
        let norm = normalize_rel_path(file);
        if let Some(idx) = matchers
            .iter()
            .position(|m| path_eq(&m.proj_rel, &norm) || path_eq(m.repo_rel, &norm))
        {
            return Some(idx);
        }
    }

    // 2. Dotted module match on `classname`, or on `name` when `classname` is
    //    empty (pytest collection errors). Prefer the longest matching suffix.
    let candidate = if !tc.classname.is_empty() {
        tc.classname.as_str()
    } else {
        tc.name.as_str()
    };
    if candidate.is_empty() {
        return None;
    }

    let mut best: Option<(usize, usize)> = None; // (unit_idx, matched_len)
    for (idx, matcher) in matchers.iter().enumerate() {
        for suffix in &matcher.dotted_suffixes {
            let matches = candidate == suffix
                || candidate
                    .strip_prefix(suffix.as_str())
                    .is_some_and(|rest| rest.starts_with('.'));
            if matches {
                let len = suffix.len();
                if best.is_none_or(|(_, best_len)| len > best_len) {
                    best = Some((idx, len));
                }
                break;
            }
        }
    }
    best.map(|(idx, _)| idx)
}

fn path_to_dotted(path: &str) -> String {
    let norm = normalize_rel_path(path);
    let stem = norm
        .strip_suffix(".py")
        .or_else(|| norm.strip_suffix(".pyi"))
        .unwrap_or(&norm);
    stem.replace('/', ".")
}

fn normalize_rel_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    let mut s = replaced.as_str();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    s.to_string()
}

fn project_relative_path(project_dir: &str, repo_rel: &str) -> String {
    if project_dir.is_empty() {
        return repo_rel.to_string();
    }
    if let Some(rest) = repo_rel
        .strip_prefix(project_dir)
        .and_then(|rest| rest.strip_prefix('/'))
    {
        return rest.to_string();
    }
    let from: Vec<&str> = project_dir
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let to: Vec<&str> = repo_rel.split('/').collect();
    let shared = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut parts = vec![".."; from.len() - shared];
    parts.extend(to.iter().skip(shared));
    parts.join("/")
}

fn project_cwd(root: &Path, project: &Project) -> PathBuf {
    join_dir(root, &project.dir)
}

fn join_dir(root: &Path, project_dir: &str) -> PathBuf {
    if project_dir.is_empty() {
        root.to_path_buf()
    } else {
        root.join(project_dir)
    }
}

fn junit_report_path(root: &Path) -> PathBuf {
    let phase_dir = Repo::discover(root)
        .map(|repo| repo.phase_dir())
        .unwrap_or_else(|_| root.join(".phase"));
    phase_dir.join(REPORT_SUBDIR).join(REPORT_FILENAME)
}

fn fail_all_units(units: &[&TestUnit], wall_seconds: f64) -> Vec<UnitResult> {
    units
        .iter()
        .map(|unit| UnitResult {
            id: unit.id.clone(),
            passed: false,
            seconds: wall_seconds,
        })
        .collect()
}

fn emit_report_error(echo: Echo, report_path: &Path, reason: &str) {
    if echo == Echo::Silent {
        return;
    }
    let mut err = io::stderr().lock();
    let _ = writeln!(
        err,
        "pytest JUnit report {} could not be read: {reason}",
        report_path.display()
    );
    let _ = err.flush();
}

fn emit_step(result: &UnitResult, echo: Echo) {
    let line = format_step_line(result);
    match echo {
        Echo::Silent => {}
        Echo::Split => {
            let mut out = io::stdout().lock();
            let _ = writeln!(out, "{line}");
            let _ = out.flush();
        }
        Echo::Stderr => {
            let mut err = io::stderr().lock();
            let _ = writeln!(err, "{line}");
            let _ = err.flush();
        }
    }
}

/// Quotes one command argument for the platform shell (`cmd /D /S /C` on
/// Windows, `/bin/sh -c` on Unix).
fn shell_quote(arg: &str) -> String {
    let safe = !arg.is_empty()
        && arg.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b':' | b'=')
        });
    if safe {
        return arg.to_string();
    }
    if cfg!(windows) {
        format!("\"{}\"", arg.replace('"', "\\\""))
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

/// Finds the end of an opening XML tag starting at `start` (the `<` byte).
/// Returns `(index, self_closing)` where `index` is the `/` of `/>` when
/// `self_closing` is true, or the `>` otherwise.
fn find_tag_end(xml: &str, start: usize) -> Result<(usize, bool), String> {
    let bytes = xml.as_bytes();
    let mut i = start + 1;
    let mut quote: Option<u8> = None;

    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'>' => {
                    if i > start + 1 && bytes[i - 1] == b'/' {
                        return Ok((i - 1, true));
                    }
                    return Ok((i, false));
                }
                _ => {}
            },
        }
        i += 1;
    }

    Err("unterminated XML tag in JUnit report".to_string())
}

/// Scans the body of `<testcase ...>...</testcase>` starting at `body_start`
/// (the byte right after `>`). Returns `(passed, next_index)` where
/// `next_index` is the byte right after `</testcase>`.
fn parse_testcase_body(xml: &str, body_start: usize) -> Result<(bool, usize), String> {
    let bytes = xml.as_bytes();
    let mut i = body_start;
    let mut depth: usize = 0;
    let mut passed = true;

    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if xml[i..].starts_with("<!--") {
            let Some(end) = xml[i + 4..].find("-->") else {
                return Err("unterminated XML comment inside <testcase>".to_string());
            };
            i = i + 4 + end + 3;
            continue;
        }
        if xml[i..].starts_with("<![CDATA[") {
            let Some(end) = xml[i + 9..].find("]]>") else {
                return Err("unterminated CDATA section inside <testcase>".to_string());
            };
            i = i + 9 + end + 3;
            continue;
        }
        if xml[i..].starts_with("</") {
            let (tag_end, _) = find_tag_end(xml, i)?;
            let name = xml[i + 2..tag_end].trim();
            if depth == 0 && name == "testcase" {
                return Ok((passed, tag_end + 1));
            }
            depth = depth.saturating_sub(1);
            i = tag_end + 1;
            continue;
        }
        // Opening child tag
        let (tag_end, self_closing) = find_tag_end(xml, i)?;
        let tag_content = &xml[i + 1..tag_end];
        let tag_name = tag_content
            .split(|c: char| c.is_ascii_whitespace())
            .next()
            .unwrap_or("");
        if depth == 0 && (tag_name == "failure" || tag_name == "error") {
            passed = false;
        }
        if !self_closing {
            depth += 1;
        }
        i = if self_closing {
            tag_end + 2
        } else {
            tag_end + 1
        };
    }

    Err("unterminated <testcase> element in JUnit report".to_string())
}

/// Parses `key="value"` and `key='value'` attributes from an XML tag's
/// attribute slice, decoding standard XML character entities.
fn parse_xml_attributes(slice: &str) -> HashMap<String, String> {
    let mut attrs = HashMap::new();
    let bytes = slice.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let key_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        if key_start == i || i >= bytes.len() {
            break;
        }
        let key = &slice[key_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1; // skip '='
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || (bytes[i] != b'"' && bytes[i] != b'\'') {
            continue;
        }
        let quote = bytes[i];
        i += 1;
        let val_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        let val = decode_xml_entities(&slice[val_start..i]);
        attrs.insert(key.to_string(), val);
        if i < bytes.len() {
            i += 1; // skip closing quote
        }
    }

    attrs
}

fn decode_xml_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}
