//! Dart and Flutter test runner for `phase test-changed` (T-188).
//!
//! Untraced, it runs `flutter test --reporter json <files>` (when the package
//! depends on Flutter) or `dart test --reporter json <files>` once per package,
//! in the package directory. The JSON reporter writes one event per line to
//! stdout; [`parse_dart_events`] folds that stream into one result per test
//! file and [`evaluate_units`] maps the files back to the selected units. A
//! `PHASE-STEP` line is printed for every unit.
//!
//! Traced (M25, T-206), every test file is one `flutter test` or `dart test`
//! run of its own ([`StackRunner::unit_command`]), so the run's whole process
//! tree belongs to that one unit, and [`StackRunner::unit_result`] folds that
//! file's JSON event stream.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::error::PhaseError;
use crate::runner::{Echo, RunOptions, RunOutcome, run_shell};
use crate::select::dart::parse_pubspec;
use crate::select::rust_run::format_step_line;
use crate::select::{Project, StackRunner, TestUnit, UnitCommand, UnitResult};

/// Runs selected Dart and Flutter test files through the JSON reporter.
#[derive(Debug, Clone, Copy, Default)]
pub struct DartRunner;

impl DartRunner {
    /// Creates the runner.
    pub fn new() -> Self {
        Self
    }
}

impl StackRunner for DartRunner {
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
        let flutter = package_uses_flutter(&cwd, &project.dir);
        let command = build_dart_command(flutter, &project.dir, units);

        // The JSON event stream is parsed, not echoed: it is not meant to be
        // read. Failures and stderr are printed below instead.
        let options = RunOptions::new().cwd(&cwd).echo(Echo::Silent);
        let outcome = run_shell(&command, &options)?;
        let results = fold_outcome(&project.dir, &cwd, units, &outcome, echo);
        for result in &results {
            emit_line(echo, &format_step_line(result));
        }

        Ok(results)
    }

    /// One `flutter test` or `dart test` run for `unit` alone, in the package
    /// directory, using the JSON reporter.
    fn unit_command(
        &self,
        root: &Path,
        project: &Project,
        unit: &TestUnit,
        _report_dir: &Path,
    ) -> Result<Option<UnitCommand>, PhaseError> {
        let cwd = project_cwd(root, project);
        let flutter = package_uses_flutter(&cwd, &project.dir);
        let command = build_dart_command(flutter, &project.dir, &[unit]);
        Ok(Some(UnitCommand {
            command,
            cwd,
            report: None,
            env: Vec::new(),
        }))
    }

    /// Folds the JSON event stream of `unit`'s run into its [`UnitResult`].
    fn unit_result(
        &self,
        unit: &TestUnit,
        command: &UnitCommand,
        outcome: &RunOutcome,
        echo: Echo,
    ) -> UnitResult {
        let mut results = fold_outcome(&unit.project_dir, &command.cwd, &[unit], outcome, echo);
        results.pop().unwrap_or_else(|| UnitResult {
            id: unit.id.clone(),
            passed: false,
            seconds: outcome.duration_ms as f64 / 1000.0,
        })
    }
}

/// Folds the JSON event stream in `outcome.stdout` into one [`UnitResult`] per
/// unit in `units`, failing every unit when the stream has no `done` event and
/// printing failure details when any unit failed.
fn fold_outcome(
    project_dir: &str,
    cwd: &Path,
    units: &[&TestUnit],
    outcome: &RunOutcome,
    echo: Echo,
) -> Vec<UnitResult> {
    let wall_seconds = outcome.duration_ms as f64 / 1000.0;
    let report = parse_dart_events(&outcome.stdout);
    let mut results = evaluate_units(project_dir, cwd, units, &report, outcome.exit_code);
    if report.done.is_none() {
        // No `done` event: the run died or never started, so nothing in
        // the stream can be trusted to be complete.
        for result in &mut results {
            result.passed = false;
            if result.seconds <= 0.0 {
                result.seconds = wall_seconds;
            }
        }
    }

    if results.iter().any(|r| !r.passed) {
        emit_failure_details(echo, &report, &outcome.stderr, outcome.stdout.is_empty());
    }
    results
}

/// One test file (suite) folded from the JSON event stream.
#[derive(Debug, Clone, PartialEq)]
pub struct DartSuiteResult {
    /// The suite path as the test runner reported it.
    pub path: String,
    /// True when every test passed or was skipped and none was left unfinished.
    pub passed: bool,
    /// The summed duration of the suite's tests (loading included), in seconds.
    pub seconds: f64,
    /// One line per failed test: its name and the first line of its error.
    pub failures: Vec<String>,
}

/// The folded JSON event stream of one `dart test` or `flutter test` run.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DartReport {
    /// Every suite in the order its `suite` event arrived.
    pub suites: Vec<DartSuiteResult>,
    /// The `success` flag of the `done` event; `None` when the stream has no
    /// `done` event.
    pub done: Option<bool>,
    /// True when a test that belongs to no known suite failed or never finished.
    pub orphan_failure: bool,
}

struct TestAcc {
    suite: i64,
    name: String,
    start_ms: f64,
    error: Option<String>,
    done: bool,
}

/// Folds the JSON reporter's event stream (one JSON object per line) into
/// per-file results. Lines that are not JSON objects (tool banners, warnings)
/// are skipped. A test file passes when all its tests passed or were skipped;
/// a load error fails the file, because the loading step is a test of the
/// suite that ends in `error`.
pub fn parse_dart_events(output: &str) -> DartReport {
    let mut suites: Vec<DartSuiteResult> = Vec::new();
    let mut suite_index: BTreeMap<i64, usize> = BTreeMap::new();
    let mut tests: BTreeMap<i64, TestAcc> = BTreeMap::new();
    let mut done: Option<bool> = None;
    let mut orphan_failure = false;

    for line in output.lines() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if !line.starts_with('{') {
            continue;
        }
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(kind) = event.get("type").and_then(Value::as_str) else {
            continue;
        };
        match kind {
            "suite" => {
                let suite = event.get("suite");
                let Some(id) = suite.and_then(|s| s.get("id")).and_then(Value::as_i64) else {
                    continue;
                };
                let path = suite
                    .and_then(|s| s.get("path"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                suite_index.insert(id, suites.len());
                suites.push(DartSuiteResult {
                    path,
                    passed: true,
                    seconds: 0.0,
                    failures: Vec::new(),
                });
            }
            "testStart" => {
                let test = event.get("test");
                let Some(id) = test.and_then(|t| t.get("id")).and_then(Value::as_i64) else {
                    continue;
                };
                tests.insert(
                    id,
                    TestAcc {
                        suite: test
                            .and_then(|t| t.get("suiteID"))
                            .and_then(Value::as_i64)
                            .unwrap_or(-1),
                        name: test
                            .and_then(|t| t.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        start_ms: event_time(&event),
                        error: None,
                        done: false,
                    },
                );
            }
            "error" => {
                let Some(id) = event.get("testID").and_then(Value::as_i64) else {
                    continue;
                };
                if let Some(test) = tests.get_mut(&id) {
                    let text = event
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("error");
                    let first = text.lines().next().unwrap_or(text).trim().to_string();
                    if test.error.is_none() {
                        test.error = Some(first);
                    }
                }
            }
            "testDone" => {
                let Some(id) = event.get("testID").and_then(Value::as_i64) else {
                    continue;
                };
                let Some(test) = tests.get_mut(&id) else {
                    continue;
                };
                test.done = true;
                let result = event.get("result").and_then(Value::as_str).unwrap_or("");
                let skipped = event
                    .get("skipped")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let ok = test.error.is_none() && (skipped || result == "success");
                let elapsed = (event_time(&event) - test.start_ms).max(0.0) / 1000.0;
                match suite_index.get(&test.suite) {
                    Some(&idx) => {
                        if let Some(suite) = suites.get_mut(idx) {
                            suite.seconds += elapsed;
                            if !ok {
                                suite.passed = false;
                                suite.failures.push(failure_line(
                                    &test.name,
                                    test.error.as_deref(),
                                    result,
                                ));
                            }
                        }
                    }
                    None => {
                        if !ok {
                            orphan_failure = true;
                        }
                    }
                }
            }
            "done" => {
                done = Some(
                    event
                        .get("success")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                );
            }
            _ => {}
        }
    }

    // A test that started and never finished means the run was cut short.
    for test in tests.values().filter(|t| !t.done) {
        match suite_index.get(&test.suite) {
            Some(&idx) => {
                if let Some(suite) = suites.get_mut(idx) {
                    suite.passed = false;
                    suite
                        .failures
                        .push(format!("{}: did not finish", test.name));
                }
            }
            None => orphan_failure = true,
        }
    }

    DartReport {
        suites,
        done,
        orphan_failure,
    }
}

fn event_time(event: &Value) -> f64 {
    event.get("time").and_then(Value::as_f64).unwrap_or(0.0)
}

fn failure_line(name: &str, error: Option<&str>, result: &str) -> String {
    match error {
        Some(error) if !error.is_empty() => format!("{name}: {error}"),
        _ if result.is_empty() => format!("{name}: failed"),
        _ => format!("{name}: {result}"),
    }
}

/// Builds the shell command that runs `units` (all from one package).
pub fn build_dart_command(flutter: bool, project_dir: &str, units: &[&TestUnit]) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(units.len() + 4);
    parts.push(if flutter { "flutter" } else { "dart" }.to_string());
    parts.push("test".to_string());
    parts.push("--reporter".to_string());
    parts.push("json".to_string());

    let mut seen_args: Vec<&str> = Vec::new();
    for unit in units {
        for arg in &unit.run.args {
            if !seen_args.contains(&arg.as_str()) {
                seen_args.push(arg.as_str());
                parts.push(shell_quote(arg));
            }
        }
    }
    for unit in units {
        parts.push(shell_quote(project_relative_path(
            project_dir,
            &unit.run.target,
        )));
    }
    parts.join(" ")
}

/// Maps the folded report back to the selected units. A unit passes only when
/// its file was reported and passed; a file missing from the report fails. When
/// the process exited non-zero and no unit failed, or a test outside every
/// selected file failed, every unit fails so a real failure (such as a broken
/// setup) is never ignored.
pub fn evaluate_units(
    project_dir: &str,
    project_cwd: &Path,
    units: &[&TestUnit],
    report: &DartReport,
    exit_code: i32,
) -> Vec<UnitResult> {
    let matchers: Vec<UnitMatcher> = units
        .iter()
        .map(|unit| UnitMatcher::new(project_dir, project_cwd, unit))
        .collect();

    let mut seen = vec![false; units.len()];
    let mut passed_flags = vec![true; units.len()];
    let mut seconds = vec![0.0_f64; units.len()];
    let mut unmatched_failure = report.orphan_failure;

    for suite in &report.suites {
        if let Some(idx) = match_suite_to_unit(&suite.path, &matchers) {
            seen[idx] = true;
            if !suite.passed {
                passed_flags[idx] = false;
            }
            seconds[idx] += suite.seconds;
        } else if !suite.passed {
            unmatched_failure = true;
        }
    }

    for (flag, seen) in passed_flags.iter_mut().zip(&seen) {
        if !seen {
            *flag = false;
        }
    }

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
        let proj_rel = normalize_path(project_relative_path(project_dir, &unit.run.target));
        let repo_rel = if project_dir.is_empty() {
            proj_rel.clone()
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

fn match_suite_to_unit(suite_path: &str, matchers: &[UnitMatcher]) -> Option<usize> {
    let norm = normalize_suite_path(suite_path);
    if norm.is_empty() {
        return None;
    }

    if let Some(idx) = matchers.iter().position(|m| {
        path_eq(&norm, &m.abs_norm) || path_eq(&norm, &m.repo_rel) || path_eq(&norm, &m.proj_rel)
    }) {
        return Some(idx);
    }

    // Suffix match, longest first, so nested paths with one basename stay apart.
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

/// Normalizes a suite path: `/` separators, no `./` prefix, and no `file://`
/// scheme (a `file:///C:/x` URI becomes `C:/x`).
fn normalize_suite_path(path: &str) -> String {
    let norm = normalize_path(path);
    if let Some(rest) = norm.strip_prefix("file://") {
        let rest = rest.strip_prefix('/').unwrap_or(rest);
        // `file:///C:/x` -> `C:/x`; `file:///home/x` -> `home/x` needs its root back.
        let has_drive = rest.as_bytes().get(1) == Some(&b':');
        return if has_drive {
            rest.to_string()
        } else {
            format!("/{rest}")
        };
    }
    norm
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

fn normalize_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    let mut s = replaced.as_str();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    s.to_string()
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

/// True when the package's `pubspec.yaml` depends on `flutter` or
/// `flutter_test`. A pubspec that cannot be read means a plain Dart package.
fn package_uses_flutter(project_cwd: &Path, project_dir: &str) -> bool {
    let Ok(content) = fs::read_to_string(project_cwd.join("pubspec.yaml")) else {
        return false;
    };
    parse_pubspec(&content, project_dir).is_flutter
}

fn emit_failure_details(echo: Echo, report: &DartReport, stderr: &str, stdout_empty: bool) {
    for suite in report.suites.iter().filter(|s| !s.passed) {
        emit_line(echo, &format!("FAILED {}", suite.path));
        for failure in &suite.failures {
            emit_line(echo, &format!("  {failure}"));
        }
    }
    if (report.done.is_none() || stdout_empty) && !stderr.trim().is_empty() {
        for line in stderr.lines() {
            emit_line(echo, line);
        }
    }
}

fn emit_line(echo: Echo, line: &str) {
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
