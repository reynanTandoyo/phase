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

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::error::PhaseError;
use crate::git::Repo;
use crate::runner::{Echo, RunOptions, RunOutcome, run_shell};
use crate::select::rust_run::format_step_line;
use crate::select::trace;
use crate::select::{Project, StackRunner, TestUnit, UnitCommand, UnitResult};

/// Relative path under `<phase_dir>` where Vitest/Jest writes its JSON report.
const REPORT_SUBDIR: &str = "test-select";
const REPORT_FILENAME: &str = "js.json";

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
}

impl JsRunner {
    /// Creates a runner with an optional `[test_select] js_runner` override.
    pub fn new(js_runner: Option<String>) -> Self {
        Self { js_runner }
    }

    /// Resolves the base command and runner kind for `project_cwd` (walking up
    /// to `root` for workspace `package.json` and lock files).
    pub fn resolve_runner(&self, root: &Path, project_cwd: &Path) -> ResolvedJsRunner {
        if let Some(cmd) = self
            .js_runner
            .as_deref()
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty())
        {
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

        let cwd = project_cwd(root, project);
        let report_path = json_report_path(root);
        if let Some(parent) = report_path.parent() {
            fs::create_dir_all(parent)?;
        }
        // Remove any stale report from an earlier run so a failed invocation
        // cannot accidentally reuse old results.
        let _ = fs::remove_file(&report_path);

        let resolved = self.resolve_runner(root, &cwd);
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

        Ok(results)
    }

    /// One Vitest or Jest run for `unit` alone: the same base command as
    /// [`StackRunner::run`], with its own JSON report in `report_dir`.
    fn unit_command(
        &self,
        root: &Path,
        project: &Project,
        unit: &TestUnit,
        report_dir: &Path,
    ) -> Result<Option<UnitCommand>, PhaseError> {
        let cwd = project_cwd(root, project);
        let report = report_dir.join(REPORT_FILENAME);
        let resolved = self.resolve_runner(root, &cwd);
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
            format!("{project_dir}/{proj_rel}")
        };
        let abs_norm = normalize_path(&project_cwd.join(&proj_rel).to_string_lossy());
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

fn path_eq(a: &str, b: &str) -> bool {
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
    if project.dir.is_empty() {
        root.to_path_buf()
    } else {
        root.join(&project.dir)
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
