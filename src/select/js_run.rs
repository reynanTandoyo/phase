//! JS/TS (Vitest / Jest) test runner for `phase test-changed` (T-187).
//!
//! Untraced, it runs Vitest or Jest once per project with all selected test
//! files and a JSON report at `<phase_dir>/test-select/js.json`, parses the
//! report to determine each test file's pass/fail outcome and duration, and
//! prints a `PHASE-STEP` line per unit.
//!
//! Traced (M25, T-204), every test file is one Vitest or Jest run of its own
//! with the same base command and its own JSON report
//! ([`StackRunner::unit_command`]), so the run's whole process tree belongs
//! to that one unit.
//!
//! Test files (DEC-081): `vitest list --filesOnly --json` or `jest --listTests
//! --json`, with the same base command, says which files the project's own
//! config makes test files ([`StackRunner::list_test_files`]).
//!
//! Without a configured `js_runner`, a file for Node's own test runner
//! ([`NODE_KIND`], T-387) runs alone with `node --test <file>` and its exit
//! code decides. Before a found runner starts, phase looks whether it is
//! installed, so a missing one is one error and not a failure of every file.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use crate::error::PhaseError;
use crate::git::Repo;
use crate::runner::{Echo, RunOptions, RunOutcome, run_shell};
use crate::select::js::NODE_KIND;
use crate::select::rust_run::format_step_line;
use crate::select::trace;
use crate::select::{Project, StackRunner, TestFiles, TestUnit, UnitCommand, UnitResult};

/// Relative path under `<phase_dir>` where Vitest/Jest writes its JSON report.
const REPORT_SUBDIR: &str = "test-select";
const REPORT_FILENAME: &str = "js.json";

/// How long Vitest or Jest may take to list its test files. It loads the
/// project's config and runs no test.
const LIST_TIME_LIMIT: Duration = Duration::from_secs(120);

/// How long a runner may take to print its version.
const VERSION_TIME_LIMIT: Duration = Duration::from_secs(60);

/// The npm error codes of a registry that gives no package. npx asks the
/// registry only for a runner that is not installed.
const NPM_FETCH_ERRORS: [&str; 8] = [
    "e404",
    "eai_again",
    "econnrefused",
    "econnreset",
    "enotcached",
    "enotfound",
    "etarget",
    "etimedout",
];

/// The most characters of the runner's own message in a reason.
const MAX_REASON_CHARS: usize = 300;

/// Which JS/TS test runner CLI conventions to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsRunnerKind {
    /// Vitest (`run <files> --reporter=json --outputFile=...`).
    Vitest,
    /// Jest (`--runTestsByPath <files> --json --outputFile=...`).
    Jest,
}

/// Resolved JS/TS test runner command and kind for one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedJsRunner {
    /// The base shell command (for example `pnpm exec vitest` or `npx jest`).
    pub command: String,
    /// Which CLI flag convention to use.
    pub kind: JsRunnerKind,
}

/// Runs selected JS/TS test units using Vitest or Jest and a JSON report.
#[derive(Debug, Clone, Default)]
pub struct JsRunner {
    /// Configured JS/TS runner from `[test_select] js_runner`.
    pub js_runner: Option<String>,
    /// The project folder and command of each found runner that is installed.
    installed: Arc<Mutex<BTreeSet<(PathBuf, String)>>>,
}

impl JsRunner {
    /// Creates a runner with an optional `[test_select] js_runner` override.
    pub fn new(js_runner: Option<String>) -> Self {
        Self {
            js_runner,
            installed: Arc::default(),
        }
    }

    /// The configured `js_runner`, `None` when it is unset or blank.
    fn configured(&self) -> Option<&str> {
        self.js_runner
            .as_deref()
            .map(str::trim)
            .filter(|command| !command.is_empty())
    }

    /// True when `unit` runs with `node --test`. A configured `js_runner` gets
    /// every file.
    fn uses_node(&self, unit: &TestUnit) -> bool {
        unit.run.kind == NODE_KIND && self.configured().is_none()
    }

    /// Refuses when the runner that phase found for the project is not
    /// installed. A configured `js_runner` is not checked.
    fn check_installed(
        &self,
        root: &Path,
        project_dir: &str,
        runner: &ResolvedJsRunner,
    ) -> Result<(), PhaseError> {
        if self.configured().is_some() {
            return Ok(());
        }
        let cwd = join_dir(root, project_dir);
        let (name, bin) = match runner.kind {
            JsRunnerKind::Vitest => ("Vitest", "vitest"),
            JsRunnerKind::Jest => ("Jest", "jest"),
        };
        let key = (cwd, runner.command.clone());
        // Held during the check, so a project is looked at once.
        let mut installed = self
            .installed
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if installed.contains(&key) {
            return Ok(());
        }
        let cwd = &key.0;
        let manager = runner.command.split_whitespace().next().unwrap_or_default();
        let has_files = has_local_bin(root, cwd, bin) && is_on_path(manager);
        if !has_files {
            let command = build_version_command(&runner.command);
            let options = RunOptions::new()
                .cwd(cwd)
                .time_limit(VERSION_TIME_LIMIT)
                .env("NO_COLOR", "1")
                .env("npm_config_yes", "false");
            let outcome = run_shell(&command, &trace::strip_session_env_options(options))?;
            if says_not_installed(bin, &outcome) {
                let project = if project_dir.is_empty() {
                    "in the repository root".to_string()
                } else {
                    format!("`{project_dir}`")
                };
                return Err(PhaseError::prereq_missing(format!(
                    "{name}, the test runner found for the JS/TS project {project}, is not installed: `{}` does not start",
                    runner.command
                ))
                .with_hint(format!(
                    "install the packages of the project with {name}, or set js_runner under [test_select] in phase.toml to the command that runs its tests"
                )));
            }
        }
        installed.insert(key);
        Ok(())
    }

    /// Resolves the base command and runner kind for `project_cwd` (walking up
    /// to `root` for workspace `package.json` and lock files).
    pub fn resolve_runner(&self, root: &Path, project_cwd: &Path) -> ResolvedJsRunner {
        if let Some(cmd) = self.configured() {
            let lower = cmd.to_ascii_lowercase();
            let kind = if lower.contains("vitest") {
                JsRunnerKind::Vitest
            } else if lower.contains("jest") {
                JsRunnerKind::Jest
            } else if has_vitest_dependency(root, project_cwd) {
                JsRunnerKind::Vitest
            } else {
                JsRunnerKind::Jest
            };
            return ResolvedJsRunner {
                command: cmd.to_string(),
                kind,
            };
        }

        let kind = if has_vitest_dependency(root, project_cwd) {
            JsRunnerKind::Vitest
        } else {
            JsRunnerKind::Jest
        };
        let pm = detect_package_manager_exec(root, project_cwd);
        let bin = match kind {
            JsRunnerKind::Vitest => "vitest",
            JsRunnerKind::Jest => "jest",
        };
        ResolvedJsRunner {
            command: format!("{pm} {bin}"),
            kind,
        }
    }
}

impl StackRunner for JsRunner {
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

        let (node_units, units): (Vec<&TestUnit>, Vec<&TestUnit>) =
            units.iter().partition(|unit| self.uses_node(unit));
        let units = units.as_slice();
        let cwd = project_cwd(root, project);
        let resolved = self.resolve_runner(root, &cwd);
        if !units.is_empty() {
            self.check_installed(root, &project.dir, &resolved)?;
        }
        let mut node_results = run_node_units(&cwd, project, &node_units, echo)?;
        if units.is_empty() {
            return Ok(node_results);
        }

        let report_path = json_report_path(root);
        if let Some(parent) = report_path.parent() {
            fs::create_dir_all(parent)?;
        }
        // Remove any stale report from an earlier run so a failed invocation
        // cannot accidentally reuse old results.
        let _ = fs::remove_file(&report_path);

        let command = build_js_command(
            &resolved.command,
            resolved.kind,
            &report_path,
            &project.dir,
            units,
        );
        let options = trace::strip_session_env_options(RunOptions::new().cwd(&cwd).echo(echo));
        let outcome = run_shell(&command, &options)?;
        let results = report_results(&project.dir, &cwd, units, &report_path, &outcome, echo);

        for result in &results {
            emit_step(result, echo);
        }

        node_results.extend(results);
        Ok(node_results)
    }

    /// Asks Vitest or Jest. npx must not download a runner that is not
    /// installed only to ask it, so it may not say yes to that.
    fn list_test_files(&self, root: &Path, project_dir: &str) -> Result<TestFiles, PhaseError> {
        let cwd = join_dir(root, project_dir);
        let resolved = self.resolve_runner(root, &cwd);
        let command = build_list_command(&resolved.command, resolved.kind);
        let options = RunOptions::new()
            .cwd(&cwd)
            .time_limit(LIST_TIME_LIMIT)
            .unset("FORCE_COLOR")
            .env("NO_COLOR", "1")
            .env("npm_config_yes", "false");
        let outcome = run_shell(&command, &trace::strip_session_env_options(options))?;
        if !outcome.success() {
            let reason = list_failure(&command, &outcome);
            return Ok(TestFiles::Failed(reason));
        }
        Ok(match parse_file_list(&outcome.stdout) {
            Some(files) => {
                let paths = RepoPaths::new(root, &cwd);
                TestFiles::Listed(files.iter().map(|file| paths.relative(file)).collect())
            }
            None => TestFiles::Failed(format!("`{command}` printed no list of files")),
        })
    }

    /// One Vitest or Jest run for `unit` alone: the same base command as
    /// [`StackRunner::run`], with its own JSON report in `report_dir`. A file
    /// for Node's own runner gets `node --test` and no report.
    fn unit_command(
        &self,
        root: &Path,
        project: &Project,
        unit: &TestUnit,
        report_dir: &Path,
    ) -> Result<Option<UnitCommand>, PhaseError> {
        let cwd = project_cwd(root, project);
        if self.uses_node(unit) {
            return Ok(Some(UnitCommand {
                command: build_node_command(&project.dir, unit),
                cwd,
                report: None,
                env: Vec::new(),
            }));
        }
        let report = report_dir.join(REPORT_FILENAME);
        let resolved = self.resolve_runner(root, &cwd);
        self.check_installed(root, &project.dir, &resolved)?;
        let command = build_js_command(
            &resolved.command,
            resolved.kind,
            &report,
            &project.dir,
            &[unit],
        );
        Ok(Some(UnitCommand {
            command,
            cwd,
            report: Some(report),
            env: Vec::new(),
        }))
    }

    /// The unit's result from its own JSON report, judged as in
    /// [`StackRunner::run`]; a missing or unreadable report fails the unit. The
    /// exit code decides for a file that ran with `node --test`.
    fn unit_result(
        &self,
        unit: &TestUnit,
        command: &UnitCommand,
        outcome: &RunOutcome,
        echo: Echo,
    ) -> UnitResult {
        if self.uses_node(unit) {
            return node_result(unit, outcome);
        }
        let report = command
            .report
            .clone()
            .unwrap_or_else(|| command.cwd.join(REPORT_FILENAME));
        let mut results = report_results(
            &unit.project_dir,
            &command.cwd,
            &[unit],
            &report,
            outcome,
            echo,
        );
        results.pop().unwrap_or_else(|| UnitResult {
            id: unit.id.clone(),
            passed: false,
            seconds: outcome.duration_ms as f64 / 1000.0,
        })
    }
}

/// Runs each of `units` alone with `node --test`.
fn run_node_units(
    cwd: &Path,
    project: &Project,
    units: &[&TestUnit],
    echo: Echo,
) -> Result<Vec<UnitResult>, PhaseError> {
    let mut results = Vec::with_capacity(units.len());
    for unit in units {
        let options = trace::strip_session_env_options(RunOptions::new().cwd(cwd).echo(echo));
        let outcome = run_shell(&build_node_command(&project.dir, unit), &options)?;
        let result = node_result(unit, &outcome);
        emit_step(&result, echo);
        results.push(result);
    }
    Ok(results)
}

/// The result of a `node --test` run of `unit`, by its exit code.
fn node_result(unit: &TestUnit, outcome: &RunOutcome) -> UnitResult {
    UnitResult {
        id: unit.id.clone(),
        passed: outcome.success(),
        seconds: outcome.duration_ms as f64 / 1000.0,
    }
}

/// Builds the command that runs the test file of `unit` with Node's own runner.
///
/// `node --test` reads its file arguments as patterns, and `[ ] { } ( ) ! + @ * ?`
/// are pattern syntax there. A file such as `tests/[id].test.mjs` matches
/// nothing: Node 24 then runs 0 tests and exits 0, so phase counted the file as
/// passed (T-406). For such a path `--test` is left out and the command is
/// `node <file>`: Node runs the tests of the file itself and exits 1 when one
/// of them fails.
pub fn build_node_command(project_dir: &str, unit: &TestUnit) -> String {
    let rel = project_relative_path(project_dir, &unit.run.target);
    let mut parts = vec!["node".to_string()];
    if !rel.contains(['[', ']', '{', '}', '(', ')', '!', '+', '@', '*', '?']) {
        parts.push("--test".to_string());
    }
    push_unit_files(&mut parts, project_dir, &[unit]);
    parts.join(" ")
}

/// Builds the command that prints the version of a found runner. bunx must be
/// told not to download it; for npx an environment variable says so.
fn build_version_command(base_cmd: &str) -> String {
    match base_cmd.strip_prefix("bunx ") {
        Some(rest) => format!("bunx --no-install {rest} --version"),
        None => format!("{base_cmd} --version"),
    }
}

/// True when the output of a runner's version command means that `bin` or its
/// package manager is not installed. Any other failure does not say so.
pub fn says_not_installed(bin: &str, outcome: &RunOutcome) -> bool {
    if outcome.success() || outcome.timed_out {
        return false;
    }
    if outcome.command_not_found() {
        return true;
    }
    let output = format!("{}\n{}", outcome.stdout, outcome.stderr).to_ascii_lowercase();
    let messages = [
        // npx, which may not download it
        "npx canceled".to_string(),
        format!("command not found: {bin}"),
        // pnpm and Yarn 1
        format!("command \"{bin}\" not found"),
        // Yarn 2 and later
        format!("couldn't find a script named \"{bin}\""),
        // bunx
        "--no-install was passed".to_string(),
    ];
    let no_package = output.lines().any(|line| {
        ["npm error code ", "npm err! code "]
            .iter()
            .find_map(|start| line.trim().strip_prefix(start))
            .is_some_and(|code| NPM_FETCH_ERRORS.contains(&code.trim()))
    });
    no_package || messages.iter().any(|message| output.contains(message))
}

/// True when `node_modules/.bin` of the project or a folder above it, up to
/// `root`, has the program `bin`.
fn has_local_bin(root: &Path, project_cwd: &Path, bin: &str) -> bool {
    ancestor_dirs(root, project_cwd)
        .iter()
        .any(|dir| has_program(&dir.join("node_modules").join(".bin"), bin))
}

/// True when a folder of `PATH` has the program `name`.
fn is_on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| has_program(&dir, name)))
}

fn has_program(dir: &Path, name: &str) -> bool {
    let endings: &[&str] = if cfg!(windows) {
        &[".cmd", ".exe", ".bat"]
    } else {
        &[""]
    };
    endings
        .iter()
        .any(|ending| dir.join(format!("{name}{ending}")).is_file())
}

/// Builds the command that makes Vitest or Jest print its test files as JSON.
pub fn build_list_command(base_cmd: &str, kind: JsRunnerKind) -> String {
    let args = match kind {
        JsRunnerKind::Vitest => "list --filesOnly --json",
        JsRunnerKind::Jest => "--listTests --json",
    };
    format!("{} {args}", base_cmd.trim())
}

/// The files of a list that Vitest (`[{"file": "<path>"}]`) or Jest
/// (`["<path>"]`) printed, `None` when there is none. A package manager or the
/// config may print lines of its own around it, so the last list counts.
pub fn parse_file_list(stdout: &str) -> Option<Vec<String>> {
    let mut found = None;
    let mut rest = stdout;
    while !rest.is_empty() {
        let line_end = rest.find('\n').map_or(rest.len(), |at| at + 1);
        let mut next = line_end;
        if rest.trim_start_matches([' ', '\t']).starts_with('[') {
            let mut values = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
            if let Some(Ok(Value::Array(entries))) = values.next()
                && let Some(files) = entries.iter().map(listed_file).collect()
            {
                found = Some(files);
                next = next.max(values.byte_offset());
            }
        }
        rest = rest.get(next..).unwrap_or_default();
    }
    found
}

fn listed_file(entry: &Value) -> Option<String> {
    let path = entry.as_str().or_else(|| entry.get("file")?.as_str())?;
    Some(path.to_string())
}

/// Why `command` could not list the test files: the exit code and the line of
/// its output that names the error, else the last line.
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
    let lines = |text: &str| -> Vec<String> {
        text.lines()
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect()
    };
    let (errors, output) = (lines(&outcome.stderr), lines(&outcome.stdout));
    let message = [&errors, &output]
        .into_iter()
        .find_map(|lines| lines.iter().find(|line| names_error(line)))
        .or_else(|| errors.last())
        .or_else(|| output.last());
    let mut reason = format!("`{command}` ended with exit code {}", outcome.exit_code);
    if let Some(message) = message {
        reason.push_str(": ");
        reason.extend(message.chars().take(MAX_REASON_CHARS));
    }
    reason
}

/// True for a line such as `CACError: Unknown option` or `npm error npx
/// canceled`, not for the source line that threw the error.
fn names_error(line: &str) -> bool {
    let first = line.split_whitespace().next().unwrap_or_default();
    let lower = first.to_ascii_lowercase();
    lower.ends_with("error:") || line.starts_with("npm error") || line.starts_with("npm ERR!")
}

/// Turns the paths a runner prints into repository-relative ones.
pub(crate) struct RepoPaths {
    cwd: PathBuf,
    /// The repository root as phase knows it and as the file system does; a
    /// runner may print either.
    roots: Vec<String>,
}

impl RepoPaths {
    pub(crate) fn new(root: &Path, cwd: &Path) -> Self {
        let real_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        Self {
            cwd: cwd.to_path_buf(),
            roots: vec![absolute_text(root), absolute_text(&real_root)],
        }
    }

    /// `file` relative to the repository, with `/`; a file outside of it keeps
    /// its absolute path.
    pub(crate) fn relative(&self, file: &str) -> String {
        let path = self.cwd.join(file);
        let text = absolute_text(&path);
        self.below_root(&text)
            .or_else(|| self.below_root(&absolute_text(&fs::canonicalize(&path).ok()?)))
            .unwrap_or(text)
    }

    fn below_root(&self, path: &str) -> Option<String> {
        self.roots.iter().find_map(|root| {
            let (start, rest) = path.split_at_checked(root.len())?;
            let rest = rest.strip_prefix('/')?;
            path_eq(start, root).then(|| rest.to_string())
        })
    }
}

/// `path` with `/`, without `.` and `..` parts and without the `\\?\` prefix
/// that Windows gives a real path.
fn absolute_text(path: &Path) -> String {
    let text = normalize_path(&path.to_string_lossy());
    let text = text.strip_prefix("//?/").unwrap_or(&text);
    resolve_dots(text.trim_end_matches('/'))
}

/// `path` (with `/`) without its `.` and `..` parts.
pub(crate) fn resolve_dots(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        let is_below = parts.last().is_some_and(|last| !matches!(*last, "" | ".."));
        match part {
            "." => {}
            ".." if is_below => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join("/")
}

/// The results of `units` from the JSON report at `report_path` after a run
/// that ended with `outcome`; a missing or unreadable report fails every unit
/// and says why.
fn report_results(
    project_dir: &str,
    project_cwd: &Path,
    units: &[&TestUnit],
    report_path: &Path,
    outcome: &RunOutcome,
    echo: Echo,
) -> Vec<UnitResult> {
    let wall_seconds = outcome.duration_ms as f64 / 1000.0;
    match fs::read_to_string(report_path) {
        Ok(json) => match parse_js_report(&json) {
            Ok(suites) => {
                evaluate_units(project_dir, project_cwd, units, &suites, outcome.exit_code)
            }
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

/// One test file suite parsed from a Vitest or Jest JSON report.
#[derive(Debug, Clone, PartialEq)]
pub struct JsSuiteResult {
    /// Suite file path as reported by Vitest/Jest.
    pub name: String,
    /// True when the suite's status is `"passed"`.
    pub passed: bool,
    /// Execution duration in seconds.
    pub seconds: f64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawJsReport {
    #[serde(default)]
    test_results: Option<Vec<RawJsSuite>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawJsSuite {
    #[serde(default)]
    name: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    start_time: Option<f64>,
    #[serde(default)]
    end_time: Option<f64>,
    #[serde(default)]
    assertion_results: Vec<RawJsAssertion>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawJsAssertion {
    #[serde(default)]
    duration: Option<f64>,
}

/// Builds the full Vitest or Jest shell command for one project run.
pub fn build_js_command(
    base_cmd: &str,
    kind: JsRunnerKind,
    report_path: &Path,
    project_dir: &str,
    units: &[&TestUnit],
) -> String {
    let mut parts = Vec::with_capacity(units.len() + 5);
    parts.push(base_cmd.trim().to_string());

    let output_arg = format!("--outputFile={}", report_path.to_string_lossy());
    match kind {
        JsRunnerKind::Vitest => {
            parts.push("run".to_string());
            push_unit_files(&mut parts, project_dir, units);
            parts.push("--reporter=json".to_string());
            parts.push(shell_quote(&output_arg));
        }
        JsRunnerKind::Jest => {
            parts.push("--runTestsByPath".to_string());
            push_unit_files(&mut parts, project_dir, units);
            parts.push("--json".to_string());
            parts.push(shell_quote(&output_arg));
        }
    }

    parts.join(" ")
}

fn push_unit_files(parts: &mut Vec<String>, project_dir: &str, units: &[&TestUnit]) {
    for unit in units {
        let rel = project_relative_path(project_dir, &unit.run.target);
        parts.push(shell_quote(rel));
        for arg in &unit.run.args {
            parts.push(shell_quote(arg));
        }
    }
}

/// Parses a Vitest or Jest JSON report into per-file [`JsSuiteResult`] entries.
pub fn parse_js_report(json: &str) -> Result<Vec<JsSuiteResult>, String> {
    let trimmed = json.trim();
    if trimmed.is_empty() {
        return Err("JS/TS JSON report is empty".to_string());
    }
    let raw: RawJsReport =
        serde_json::from_str(trimmed).map_err(|err| format!("invalid JS/TS JSON report: {err}"))?;
    let Some(test_results) = raw.test_results else {
        return Err("JS/TS JSON report is missing `testResults`".to_string());
    };

    let suites = test_results
        .into_iter()
        .map(|suite| {
            let seconds = suite_duration_seconds(&suite);
            let passed = suite.status.eq_ignore_ascii_case("passed");
            JsSuiteResult {
                name: suite.name,
                passed,
                seconds,
            }
        })
        .collect();
    Ok(suites)
}

fn suite_duration_seconds(suite: &RawJsSuite) -> f64 {
    if let (Some(start), Some(end)) = (suite.start_time, suite.end_time) {
        let delta_ms = end - start;
        if delta_ms.is_finite() && delta_ms >= 0.0 {
            return delta_ms / 1000.0;
        }
    }
    let summed_ms: f64 = suite
        .assertion_results
        .iter()
        .filter_map(|a| a.duration)
        .filter(|d| d.is_finite() && *d >= 0.0)
        .sum();
    if summed_ms > 0.0 {
        summed_ms / 1000.0
    } else {
        0.0
    }
}

/// Evaluates each selected unit against the parsed Vitest/Jest suites and
/// process exit code.
pub fn evaluate_units(
    project_dir: &str,
    project_cwd: &Path,
    units: &[&TestUnit],
    suites: &[JsSuiteResult],
    exit_code: i32,
) -> Vec<UnitResult> {
    let matchers: Vec<UnitMatcher> = units
        .iter()
        .map(|unit| UnitMatcher::new(project_dir, project_cwd, unit))
        .collect();

    let mut seen = vec![false; units.len()];
    let mut passed_flags = vec![false; units.len()];
    let mut seconds = vec![0.0_f64; units.len()];
    let mut unmatched_failure = false;

    for suite in suites {
        if let Some(idx) = match_suite_to_unit(&suite.name, &matchers) {
            if !seen[idx] {
                seen[idx] = true;
                passed_flags[idx] = suite.passed;
            } else if !suite.passed {
                passed_flags[idx] = false;
            }
            seconds[idx] += suite.seconds;
        } else if !suite.passed {
            unmatched_failure = true;
        }
    }

    // If the runner exited non-zero and either an unmatched suite failed or no
    // selected unit was marked failed, fail every selected unit so a real
    // failure (such as a global setup error) is never silently ignored.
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

struct UnitMatcher {
    abs_norm: String,
    repo_rel: String,
    proj_rel: String,
    slash_proj_rel: String,
    slash_repo_rel: String,
}

impl UnitMatcher {
    fn new(project_dir: &str, project_cwd: &Path, unit: &TestUnit) -> Self {
        let proj_rel = normalize_rel_path(project_relative_path(project_dir, &unit.run.target));
        let repo_rel = if project_dir.is_empty() {
            proj_rel.clone()
        } else if unit.run.target.starts_with(&format!("{project_dir}/")) {
            normalize_rel_path(&unit.run.target)
        } else {
            // A file outside the project directory starts with `../`.
            resolve_dots(&format!("{project_dir}/{proj_rel}"))
        };
        let abs_norm = resolve_dots(&normalize_path(
            &project_cwd.join(&proj_rel).to_string_lossy(),
        ));
        let slash_proj_rel = format!("/{proj_rel}");
        let slash_repo_rel = format!("/{repo_rel}");
        Self {
            abs_norm,
            repo_rel,
            proj_rel,
            slash_proj_rel,
            slash_repo_rel,
        }
    }
}

fn match_suite_to_unit(suite_name: &str, matchers: &[UnitMatcher]) -> Option<usize> {
    let norm = normalize_path(suite_name);
    if norm.is_empty() {
        return None;
    }

    // 1. Exact match against absolute, repo-relative or project-relative path.
    if let Some(idx) = matchers.iter().position(|m| {
        path_eq(&norm, &m.abs_norm) || path_eq(&norm, &m.repo_rel) || path_eq(&norm, &m.proj_rel)
    }) {
        return Some(idx);
    }

    // 2. Suffix match (`/<repo_rel>` or `/<proj_rel>`), preferring the longest
    //    matching suffix so nested paths with identical basenames stay distinct.
    let mut best: Option<(usize, usize)> = None;
    for (idx, m) in matchers.iter().enumerate() {
        let mut matched_len = 0;
        if path_ends_with(&norm, &m.slash_repo_rel) {
            matched_len = matched_len.max(m.slash_repo_rel.len());
        }
        if path_ends_with(&norm, &m.slash_proj_rel) {
            matched_len = matched_len.max(m.slash_proj_rel.len());
        }
        if matched_len > 0 && best.is_none_or(|(_, best_len)| matched_len > best_len) {
            best = Some((idx, matched_len));
        }
    }
    best.map(|(idx, _)| idx)
}

pub(crate) fn path_eq(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn path_ends_with(haystack: &str, suffix: &str) -> bool {
    if cfg!(windows) {
        haystack
            .to_ascii_lowercase()
            .ends_with(&suffix.to_ascii_lowercase())
    } else {
        haystack.ends_with(suffix)
    }
}

/// Detects the package manager exec prefix from lock files in `project_cwd`
/// (walking up to `root`): `pnpm exec`, `yarn`, `bunx`, else `npx`.
pub fn detect_package_manager_exec(root: &Path, project_cwd: &Path) -> &'static str {
    for dir in ancestor_dirs(root, project_cwd) {
        if dir.join("pnpm-lock.yaml").is_file() {
            return "pnpm exec";
        }
        if dir.join("yarn.lock").is_file() {
            return "yarn";
        }
        if dir.join("bun.lockb").is_file() || dir.join("bun.lock").is_file() {
            return "bunx";
        }
    }
    "npx"
}

/// True when `vitest` appears in `dependencies` or `devDependencies` of
/// `package.json` in `project_cwd` or an enclosing directory up to `root`.
pub fn has_vitest_dependency(root: &Path, project_cwd: &Path) -> bool {
    for dir in ancestor_dirs(root, project_cwd) {
        let pkg_path = dir.join("package.json");
        let Ok(text) = fs::read_to_string(&pkg_path) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let in_deps = val
            .get("dependencies")
            .and_then(Value::as_object)
            .is_some_and(|map| map.contains_key("vitest"));
        let in_dev_deps = val
            .get("devDependencies")
            .and_then(Value::as_object)
            .is_some_and(|map| map.contains_key("vitest"));
        if in_deps || in_dev_deps {
            return true;
        }
    }
    false
}

/// Directories from `project_cwd` up to `root` (inclusive).
fn ancestor_dirs(root: &Path, project_cwd: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut cur = Some(project_cwd);
    while let Some(dir) = cur {
        dirs.push(dir.to_path_buf());
        if dir == root {
            break;
        }
        cur = dir.parent();
        if cur.is_some_and(|p| !p.starts_with(root)) {
            break;
        }
    }
    dirs
}

fn normalize_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    let mut s = replaced.as_str();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    s.to_string()
}

fn normalize_rel_path(path: &str) -> String {
    normalize_path(path)
}

fn project_relative_path<'a>(project_dir: &str, path: &'a str) -> &'a str {
    if project_dir.is_empty() {
        path
    } else {
        path.strip_prefix(project_dir)
            .and_then(|rest| rest.strip_prefix('/'))
            .unwrap_or(path)
    }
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

fn json_report_path(root: &Path) -> PathBuf {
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
        "JS/TS JSON report {} could not be read: {reason}",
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
