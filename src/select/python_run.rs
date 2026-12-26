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

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::config::{DEFAULT_PYTHON_RUNNER, UV_LOCK_FILE_NAME, UV_PYTHON_RUNNER};
use crate::error::PhaseError;
use crate::git::Repo;
use crate::runner::{Echo, RunOptions, RunOutcome, run_shell};
use crate::select::rust_run::format_step_line;
use crate::select::trace;
use crate::select::{Project, StackRunner, TestUnit, UnitCommand, UnitResult};

/// Pytest exit code when no tests were collected.
const PYTEST_EXIT_NO_TESTS: i32 = 5;

/// Relative path under `<phase_dir>` where pytest writes its JUnit XML report.
const REPORT_SUBDIR: &str = "test-select";
const REPORT_FILENAME: &str = "pytest.xml";

/// Runs selected Python test units using pytest and a JUnit xunit1 XML report.
#[derive(Debug, Clone, Default)]
pub struct PythonRunner {
    /// Configured pytest runner from `[test_select] python_runner`.
    pub python_runner: Option<String>,
}

impl PythonRunner {
    /// Creates a runner with an optional `[test_select] python_runner` override.
    pub fn new(python_runner: Option<String>) -> Self {
        Self { python_runner }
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

        let base_cmd = self.resolve_command(&cwd);
        let command = build_pytest_command(&base_cmd, &report_path, &project.dir, units);
        let options = trace::strip_session_env_options(RunOptions::new().cwd(&cwd).echo(echo));
        let outcome = run_shell(&command, &options)?;
        let results = report_results(&project.dir, units, &report_path, &outcome, echo);

        for result in &results {
            emit_step(result, echo);
        }

        Ok(results)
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
        let base_cmd = self.resolve_command(&cwd);
        let command = build_pytest_command(&base_cmd, &report, &project.dir, &[unit]);
        Ok(Some(UnitCommand {
            command,
            cwd,
            report: Some(report),
            env: Vec::new(),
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
        parts.push(shell_quote(rel));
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
    proj_rel: &'a str,
    dotted_suffixes: Vec<String>,
}

impl<'a> UnitMatcher<'a> {
    fn new(project_dir: &str, unit: &'a TestUnit) -> Self {
        let proj_rel = project_relative_path(project_dir, &unit.run.target);
        let dotted = path_to_dotted(proj_rel);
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
            .position(|m| m.proj_rel == norm || m.repo_rel == norm)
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

fn project_relative_path<'a>(project_dir: &str, repo_rel: &'a str) -> &'a str {
    if project_dir.is_empty() {
        repo_rel
    } else {
        repo_rel
            .strip_prefix(project_dir)
            .and_then(|rest| rest.strip_prefix('/'))
            .unwrap_or(repo_rel)
    }
}

fn project_cwd(root: &Path, project: &Project) -> PathBuf {
    if project.dir.is_empty() {
        root.to_path_buf()
    } else {
        root.join(&project.dir)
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
