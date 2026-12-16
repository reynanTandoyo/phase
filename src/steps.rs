//! Reads the step results a `test_cmd` reports on its own (T-162).
//!
//! A test command prints one line per step on stdout or stderr:
//!
//! ```text
//! PHASE-STEP <name> <ok|failed|skipped> <seconds>
//! ```
//!
//! The marker must be the first word of the line; leading spaces and a
//! trailing `\r` are allowed. The name has no whitespace and the seconds are a
//! non-negative decimal number such as `3` or `0.25`. Every other line,
//! including a malformed step line, is ignored, so a test command that never
//! prints step lines simply reports no steps.

use serde::{Deserialize, Serialize};

/// The word that starts a step line.
const MARKER: &str = "PHASE-STEP";

/// How one step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    /// The step passed.
    Ok,
    /// The step failed.
    Failed,
    /// The step did not run.
    Skipped,
}

/// The reported result of one named step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepResult {
    /// The step's name as the test command printed it.
    pub name: String,
    /// How the step ended.
    pub status: StepStatus,
    /// How long the step took, in seconds.
    pub seconds: f64,
}

/// Helpers on a list of step results.
pub trait StepList {
    /// The names of the failed steps, in the order they were first reported.
    fn failed_names(&self) -> Vec<String>;

    /// How many steps passed.
    fn ok_count(&self) -> usize;

    /// How many steps failed.
    fn failed_count(&self) -> usize;

    /// How many steps were skipped.
    fn skipped_count(&self) -> usize;
}

impl StepList for [StepResult] {
    fn failed_names(&self) -> Vec<String> {
        self.iter()
            .filter(|step| step.status == StepStatus::Failed)
            .map(|step| step.name.clone())
            .collect()
    }

    fn ok_count(&self) -> usize {
        count_status(self, StepStatus::Ok)
    }

    fn failed_count(&self) -> usize {
        count_status(self, StepStatus::Failed)
    }

    fn skipped_count(&self) -> usize {
        count_status(self, StepStatus::Skipped)
    }
}

fn count_status(steps: &[StepResult], status: StepStatus) -> usize {
    steps.iter().filter(|step| step.status == status).count()
}

/// Collects the step lines of a test run, stdout first and then stderr.
///
/// A name reported more than once keeps its last line, at the position where
/// it was first reported. Results keep first-seen order.
pub fn parse_steps(stdout: &str, stderr: &str) -> Vec<StepResult> {
    let mut steps: Vec<StepResult> = Vec::new();
    for step in stdout.lines().chain(stderr.lines()).filter_map(parse_line) {
        if let Some(known) = steps.iter_mut().find(|known| known.name == step.name) {
            known.status = step.status;
            known.seconds = step.seconds;
        } else {
            steps.push(step);
        }
    }
    steps
}

/// Reads one line as a step result, or `None` if it is not a valid step line.
fn parse_line(line: &str) -> Option<StepResult> {
    // split_whitespace skips leading spaces and the trailing `\r` of a CRLF line.
    let mut fields = line.split_whitespace();
    if fields.next()? != MARKER {
        return None;
    }
    let name = fields.next()?;
    let status = parse_status(fields.next()?)?;
    let seconds = parse_seconds(fields.next()?)?;
    if fields.next().is_some() {
        return None;
    }
    Some(StepResult {
        name: name.to_owned(),
        status,
        seconds,
    })
}

fn parse_status(text: &str) -> Option<StepStatus> {
    match text {
        "ok" => Some(StepStatus::Ok),
        "failed" => Some(StepStatus::Failed),
        "skipped" => Some(StepStatus::Skipped),
        _ => None,
    }
}

/// Reads a non-negative decimal such as `3`, `0.25` or `.5`. Signs, exponents
/// and `inf`/`NaN` are rejected.
fn parse_seconds(text: &str) -> Option<f64> {
    let digits = text.bytes().filter(u8::is_ascii_digit).count();
    let dots = text.bytes().filter(|&byte| byte == b'.').count();
    if digits == 0 || dots > 1 || digits + dots != text.len() {
        return None;
    }
    text.parse::<f64>()
        .ok()
        .filter(|seconds| seconds.is_finite())
}
