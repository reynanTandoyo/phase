//! Dart and Flutter test runner for `phase test-changed` (T-188).
//!
//! Untraced, it runs `flutter test --reporter json <files>` (when the package
//! depends on Flutter) or `dart test --reporter json <files>` once per package,
//! in the package directory. The JSON reporter writes one event per line to
//! stdout; [`parse_dart_events`] folds that stream into one result per test
//! file and [`evaluate_units`] maps the files back to the selected units. A
//! `PHASE-STEP` line is printed for every unit.
//!
//! Traced, the test files of a Flutter package share one `flutter test` call
//! ([`StackRunner::shared_commands`], DEC-078): Flutter runs each file in a
//! process of its own, so the trace can be split by file. A single file, an
//! integration test and every file of a `dart test` package (which runs all
//! files in one process) is one run of its own ([`StackRunner::unit_command`],
//! T-206), so the run's whole process tree belongs to that one unit.
//!
//! A list of files that is too long for one command line becomes several calls
//! ([`MAX_COMMAND_CHARS`]).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::error::PhaseError;
use crate::runner::{Echo, RunOptions, RunOutcome, run_shell};
use crate::select::dart::parse_pubspec;
use crate::select::rust_run::format_step_line;
use crate::select::trace::{self, ABS_PREFIX, Observation};
use crate::select::{
    Project, SharedCommand, StackRunner, TestUnit, UnitCommand, UnitResult, in_dir,
};

/// The longest command that runs several files, in UTF-16 units. `cmd.exe`
/// refuses a line above 8,191; the rest is for what is put around the command:
/// the `cmd /d /s /c` of the tracer, and the line in `flutter.bat` that starts
/// Dart with four paths of the Flutter folder.
pub const MAX_COMMAND_CHARS: usize = 6_000;

/// Runs selected Dart and Flutter test files through the JSON reporter.
#[derive(Debug, Clone, Copy)]
pub struct DartRunner {
    /// Whether the traced files of a Flutter package share a call
    /// (`[test_select] dart_batch`).
    share_calls: bool,
}

impl DartRunner {
    /// Creates the runner with the `[test_select] dart_batch` setting.
    pub fn new(share_calls: bool) -> Self {
        Self { share_calls }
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
        // The JSON event stream is parsed, not echoed: it is not meant to be
        // read. Failures and stderr are printed below instead.
        let options =
            trace::strip_session_env_options(RunOptions::new().cwd(&cwd).echo(Echo::Silent));
        let mut results = Vec::with_capacity(units.len());
        for call in split_calls(flutter, &project.dir, units) {
            let command = build_dart_command(flutter, &project.dir, &call);
            let outcome = run_shell(&command, &options)?;
            let (call_results, _) = fold_outcome(&project.dir, &cwd, &call, &outcome, echo);
            for result in &call_results {
                emit_line(echo, &format_step_line(result));
            }
            results.extend(call_results);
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
        Ok(Some(json_command(flutter, &project.dir, cwd, &[unit])))
    }

    /// Folds the JSON event stream of `unit`'s run into its [`UnitResult`].
    fn unit_result(
        &self,
        unit: &TestUnit,
        command: &UnitCommand,
        outcome: &RunOutcome,
        echo: Echo,
    ) -> UnitResult {
        let (mut results, _) =
            fold_outcome(&unit.project_dir, &command.cwd, &[unit], outcome, echo);
        results.pop().unwrap_or_else(|| UnitResult {
            id: unit.id.clone(),
            passed: false,
            seconds: outcome.duration_ms as f64 / 1000.0,
        })
    }

    /// `flutter test` calls for the files of a Flutter package, unless
    /// `[test_select] dart_batch` is off. An integration test runs in the app
    /// on a device, not in a process the trace can match to its file, so it
    /// stays alone.
    fn shared_commands<'a>(
        &self,
        root: &Path,
        project: &Project,
        units: &[&'a TestUnit],
    ) -> Result<Vec<SharedCommand<'a>>, PhaseError> {
        let cwd = project_cwd(root, project);
        if !self.share_calls || units.len() < 2 || !package_uses_flutter(&cwd, &project.dir) {
            return Ok(Vec::new());
        }
        let units: Vec<&TestUnit> = units
            .iter()
            .copied()
            .filter(|unit| !is_integration_test(&project.dir, unit))
            .collect();
        Ok(split_calls(true, &project.dir, &units)
            .into_iter()
            .filter(|call| call.len() > 1)
            .map(|call| SharedCommand {
                command: json_command(true, &project.dir, cwd.clone(), &call),
                units: call,
            })
            .collect())
    }

    /// Folds the JSON event stream of a shared call into one [`UnitResult`]
    /// per file.
    fn shared_results(
        &self,
        units: &[&TestUnit],
        command: &UnitCommand,
        outcome: &RunOutcome,
        echo: Echo,
    ) -> Option<Vec<UnitResult>> {
        let project_dir = &units.first()?.project_dir;
        let (results, call_failed) = fold_outcome(project_dir, &command.cwd, units, outcome, echo);
        (!call_failed).then_some(results)
    }
}

/// The command that runs `units` in `cwd` with the JSON reporter.
fn json_command(
    flutter: bool,
    project_dir: &str,
    cwd: PathBuf,
    units: &[&TestUnit],
) -> UnitCommand {
    UnitCommand {
        command: build_dart_command(flutter, project_dir, units),
        cwd,
        report: None,
        env: Vec::new(),
    }
}

/// Splits `units` (all of one package) into calls of at most
/// [`MAX_COMMAND_CHARS`]. Files with different run arguments do not share a
/// call, and neither do integration tests and other tests, which `flutter
/// test` refuses to run together. A file whose command is too long on its own
/// is one call.
fn split_calls<'a>(
    flutter: bool,
    project_dir: &str,
    units: &[&'a TestUnit],
) -> Vec<Vec<&'a TestUnit>> {
    let may_share = |a: &TestUnit, b: &TestUnit| {
        a.run.args == b.run.args
            && (!flutter
                || is_integration_test(project_dir, a) == is_integration_test(project_dir, b))
    };
    let mut groups: Vec<Vec<&TestUnit>> = Vec::new();
    for &unit in units {
        match groups
            .iter_mut()
            .find(|group| group.first().is_some_and(|first| may_share(first, unit)))
        {
            Some(group) => group.push(unit),
            None => groups.push(vec![unit]),
        }
    }

    let mut calls = Vec::new();
    for group in groups {
        let mut call: Vec<&TestUnit> = Vec::new();
        for unit in group {
            call.push(unit);
            let command = build_dart_command(flutter, project_dir, &call);
            if call.len() > 1 && command.encode_utf16().count() > MAX_COMMAND_CHARS {
                call.pop();
                calls.push(std::mem::replace(&mut call, vec![unit]));
            }
        }
        calls.push(call);
    }
    calls
}

/// True when `unit` lies under `integration_test/` of its package.
fn is_integration_test(project_dir: &str, unit: &TestUnit) -> bool {
    in_dir(
        project_relative_path(project_dir, &unit.run.target),
        "integration_test",
    )
}

/// Folds the JSON event stream in `outcome.stdout` into one [`UnitResult`] per
/// unit in `units`, and says whether the call failed as a whole, which fails
/// every unit: the stream has no `done` event, or [`file_results`] says so.
/// Prints failure details when any unit failed.
fn fold_outcome(
    project_dir: &str,
    cwd: &Path,
    units: &[&TestUnit],
    outcome: &RunOutcome,
    echo: Echo,
) -> (Vec<UnitResult>, bool) {
    let wall_seconds = outcome.duration_ms as f64 / 1000.0;
    let report = parse_dart_events(&outcome.stdout);
    let (mut results, call_failed) =
        file_results(project_dir, cwd, units, &report, outcome.exit_code);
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
    (results, call_failed || report.done.is_none())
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
    /// When the suite's first test started and its last one ended (loading
    /// included), in seconds of the run; `None` when no test ended.
    pub span: Option<(f64, f64)>,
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
                    span: None,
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
                let start = test.start_ms / 1000.0;
                let end = (event_time(&event) / 1000.0).max(start);
                match suite_index.get(&test.suite) {
                    Some(&idx) => {
                        if let Some(suite) = suites.get_mut(idx) {
                            suite.seconds += end - start;
                            suite.span = join_spans(suite.span, Some((start, end)));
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

/// The span from the earlier start to the later end of `a` and `b`.
fn join_spans(a: Option<(f64, f64)>, b: Option<(f64, f64)>) -> Option<(f64, f64)> {
    match (a, b) {
        (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
        (a, b) => a.or(b),
    }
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
///
/// The tests of several files overlap in one call, so a file then takes from
/// its first test start to its last test end; a file that ran alone takes the
/// sum of its tests.
pub fn evaluate_units(
    project_dir: &str,
    project_cwd: &Path,
    units: &[&TestUnit],
    report: &DartReport,
    exit_code: i32,
) -> Vec<UnitResult> {
    file_results(project_dir, project_cwd, units, report, exit_code).0
}

/// The results of [`evaluate_units`], and whether every unit failed only
/// because of a failure that belongs to none of them.
fn file_results(
    project_dir: &str,
    project_cwd: &Path,
    units: &[&TestUnit],
    report: &DartReport,
    exit_code: i32,
) -> (Vec<UnitResult>, bool) {
    let matchers: Vec<UnitMatcher> = units
        .iter()
        .map(|unit| UnitMatcher::new(project_dir, project_cwd, unit))
        .collect();

    let mut seen = vec![false; units.len()];
    let mut passed_flags = vec![true; units.len()];
    let mut seconds = vec![0.0_f64; units.len()];
    let mut spans = vec![None; units.len()];
    let mut unmatched_failure = report.orphan_failure;

    for suite in &report.suites {
        if let Some(idx) = match_suite_to_unit(&suite.path, &matchers) {
            seen[idx] = true;
            if !suite.passed {
                passed_flags[idx] = false;
            }
            seconds[idx] += suite.seconds;
            spans[idx] = join_spans(spans[idx], suite.span);
        } else if !suite.passed {
            unmatched_failure = true;
        }
    }

    for (flag, seen) in passed_flags.iter_mut().zip(&seen) {
        if !seen {
            *flag = false;
        }
    }

    if units.len() > 1 {
        for (seconds, span) in seconds.iter_mut().zip(&spans) {
            *seconds = span.map_or(0.0, |(start, end)| end - start);
        }
    }

    let any_unit_failed = passed_flags.iter().any(|&p| !p);
    let call_failed = unmatched_failure || (exit_code != 0 && !any_unit_failed);
    if call_failed {
        passed_flags.fill(false);
    }

    let results = units
        .iter()
        .enumerate()
        .map(|(idx, unit)| UnitResult {
            id: unit.id.clone(),
            passed: passed_flags[idx],
            seconds: seconds[idx],
        })
        .collect();
    (results, call_failed)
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

/// Removes from the observations of the shared part of a Flutter call what only
/// the flutter tool itself looks at outside the tests (GitHub #79): every
/// observation of the package's `android/local.properties`, and a listing or
/// search of the `home` folder or of a folder above it. Paths are compared
/// without regard to case. `project_dir` is repository-relative.
pub fn without_tool_inputs(
    shared: &mut BTreeSet<Observation>,
    project_dir: &str,
    home: Option<&Path>,
) {
    let fold = |path: &str| {
        let path = path.strip_prefix(ABS_PREFIX).unwrap_or(path);
        normalize_path(path).trim_end_matches('/').to_lowercase()
    };
    let properties = fold("android/local.properties");
    let properties = if project_dir.is_empty() {
        properties
    } else {
        format!("{}/{properties}", fold(project_dir))
    };
    let home = home
        .map(|home| fold(&home.to_string_lossy()))
        .filter(|home| !home.is_empty());
    shared.retain(|observation| {
        let path = observation.path();
        if fold(path) == properties {
            return false;
        }
        let is_folder_look = matches!(
            observation,
            Observation::Listed(_) | Observation::Searched { .. }
        );
        let (Some(home), true, true) = (&home, is_folder_look, path.starts_with(ABS_PREFIX)) else {
            return true;
        };
        let folder = fold(path);
        *home != folder && !home.starts_with(&format!("{folder}/"))
    });
}

/// Returns the `Read(<project_dir>/pubspec.yaml)` observation when the shared
/// part of a split Flutter call read the package's own `pubspec.yaml` and the
/// unit's own processes did not (GitHub #79). Only the package's own
/// `pubspec.yaml` matches: path dependencies and `pubspec.lock` stay as they
/// are. `project_dir` is repository-relative.
pub fn shared_only_pubspec(
    shared: &BTreeSet<Observation>,
    own: Option<&BTreeSet<Observation>>,
    project_dir: &str,
) -> Option<Observation> {
    let expected = project_pubspec_path(project_dir);
    let matches = |path: &str| {
        !path.starts_with(ABS_PREFIX) && same_repo_path(&normalize_path(path), &expected)
    };
    let read = shared
        .iter()
        .find(|obs| matches!(obs, Observation::Read(path) if matches(path)))?;
    if own.is_some_and(|own| own.iter().any(|obs| matches(obs.path()))) {
        return None;
    }
    Some(read.clone())
}

fn project_pubspec_path(project_dir: &str) -> String {
    let dir = normalize_path(project_dir);
    let dir = dir.trim_end_matches('/');
    if dir.is_empty() {
        "pubspec.yaml".to_string()
    } else {
        format!("{dir}/pubspec.yaml")
    }
}

fn same_repo_path(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a == b || a.to_lowercase() == b.to_lowercase()
    } else {
        a == b
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_only_pubspec_matches_only_the_projects_own_pubspec_when_not_in_own() {
        let read = |path: &str| Observation::Read(path.to_string());
        let shared = BTreeSet::from([
            read("app/pubspec.yaml"),
            read("app/pubspec.lock"),
            read("packages/core/pubspec.yaml"),
            read("pubspec.yaml"),
            read(&format!("{ABS_PREFIX}C:\\outside\\pubspec.yaml")),
        ]);

        assert_eq!(
            shared_only_pubspec(&shared, None, "app"),
            Some(read("app/pubspec.yaml"))
        );
        assert_eq!(
            shared_only_pubspec(
                &shared,
                Some(&BTreeSet::from([read("app/test/a.json")])),
                "app"
            ),
            Some(read("app/pubspec.yaml"))
        );
        assert_eq!(
            shared_only_pubspec(
                &shared,
                Some(&BTreeSet::from([read("packages/core/pubspec.yaml")])),
                "app"
            ),
            Some(read("app/pubspec.yaml"))
        );
        assert_eq!(
            shared_only_pubspec(
                &shared,
                Some(&BTreeSet::from([read("app/pubspec.yaml")])),
                "app"
            ),
            None
        );
        assert_eq!(
            shared_only_pubspec(
                &shared,
                Some(&BTreeSet::from([Observation::Written(
                    "app/pubspec.yaml".to_string()
                )])),
                "app"
            ),
            None
        );
        assert_eq!(
            shared_only_pubspec(&shared, None, ""),
            Some(read("pubspec.yaml"))
        );
        assert_eq!(shared_only_pubspec(&shared, None, "other"), None);

        let only_written = BTreeSet::from([Observation::Written("app/pubspec.yaml".to_string())]);
        assert_eq!(shared_only_pubspec(&only_written, None, "app"), None);
    }
}
