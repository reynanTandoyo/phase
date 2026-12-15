//! The output every `phase` command prints: a short human report by default,
//! or one JSON envelope with `--json`. Both name the next commands to run.
//!
//! Success goes to stdout. A failure goes to stdout as JSON with `--json`, and
//! to stderr as a human report otherwise, so an agent that asks for JSON reads
//! one stream and gets the exit code from the process.
//!
//! Everything is written as UTF-8 bytes through `io::Write`. Rust's Windows
//! console writer converts to UTF-16 itself, so non-ASCII text shows correctly
//! without changing the console code page, and a closed pipe comes back as an
//! error instead of a panic.

use std::io::{self, Write};

use serde::{Deserialize, Serialize};

use crate::error::PhaseError;

/// The machine-readable answer printed by every command with `--json`.
///
/// Every key is always present, so agents never check for missing fields:
/// `data` is set on success and `null` on failure, and `error` is set on
/// failure and `null` on success.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonEnvelope<T> {
    /// Whether the command succeeded.
    pub ok: bool,
    /// The command that produced this answer, such as `status`.
    pub command: String,
    /// The command's result when `ok` is true; `null` otherwise.
    pub data: Option<T>,
    /// Exact commands to run next, in order; empty when there are none.
    pub next: Vec<String>,
    /// The failure when `ok` is false; `null` otherwise.
    pub error: Option<ErrorPayload>,
}

/// The failure part of a [`JsonEnvelope`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorPayload {
    /// Stable snake_case code, such as `gate_refused`.
    pub code: String,
    /// What went wrong, in one sentence.
    pub message: String,
    /// How to resolve the problem, when a way is known; `null` otherwise.
    pub hint: Option<String>,
    /// Exact commands that fix the problem, in the order to run them.
    pub fixes: Vec<String>,
}

impl ErrorPayload {
    /// The error part of the envelope for a typed error.
    pub fn from_error(error: &PhaseError) -> Self {
        Self {
            code: error.code().to_owned(),
            message: error.to_string(),
            hint: error.hint().map(str::to_owned),
            fixes: error.fixes().to_vec(),
        }
    }
}

impl<T> JsonEnvelope<T> {
    /// A successful answer carrying `data`.
    pub fn success(command: &str, data: T, next: &[String]) -> Self {
        Self {
            ok: true,
            command: command.to_owned(),
            data: Some(data),
            next: next.to_vec(),
            error: None,
        }
    }

    /// A failed answer carrying `error`.
    pub fn failure(command: &str, error: &PhaseError, next: &[String]) -> Self {
        Self {
            ok: false,
            command: command.to_owned(),
            data: None,
            next: next.to_vec(),
            error: Some(ErrorPayload::from_error(error)),
        }
    }
}

/// Writes a successful answer: the JSON envelope when `json` is set, otherwise
/// `human` followed by the next steps as a short list.
pub fn write_ok<W: Write, T: Serialize>(
    out: &mut W,
    json: bool,
    command: &str,
    data: T,
    human: &str,
    next: &[String],
) -> io::Result<()> {
    if json {
        write_envelope(out, &JsonEnvelope::success(command, data, next))
    } else {
        out.write_all(human_text(human, next).as_bytes())
    }
}

/// Writes a failed answer: the JSON envelope when `json` is set, otherwise the
/// error with its hint and fix commands, followed by the next steps.
pub fn write_err<W: Write>(
    out: &mut W,
    json: bool,
    command: &str,
    error: &PhaseError,
    next: &[String],
) -> io::Result<()> {
    if json {
        write_envelope(
            out,
            &JsonEnvelope::<serde_json::Value>::failure(command, error, next),
        )
    } else {
        out.write_all(human_text(&error_report(error), next).as_bytes())
    }
}

/// Prints a successful answer to stdout.
pub fn print_ok<T: Serialize>(
    json: bool,
    command: &str,
    data: T,
    human: &str,
    next: &[String],
) -> io::Result<()> {
    let mut out = io::stdout().lock();
    write_ok(&mut out, json, command, data, human, next)?;
    out.flush()
}

/// Prints a failed answer: the JSON envelope to stdout with `json`, otherwise
/// the human report to stderr.
pub fn print_err(json: bool, command: &str, error: &PhaseError, next: &[String]) -> io::Result<()> {
    if json {
        let mut out = io::stdout().lock();
        write_err(&mut out, true, command, error, next)?;
        out.flush()
    } else {
        let mut out = io::stderr().lock();
        write_err(&mut out, false, command, error, next)?;
        out.flush()
    }
}

/// One compact JSON line followed by a newline.
fn write_envelope<W: Write, T: Serialize>(
    out: &mut W,
    envelope: &JsonEnvelope<T>,
) -> io::Result<()> {
    serde_json::to_writer(&mut *out, envelope)?;
    out.write_all(b"\n")
}

/// The human report: `body` on its own lines, then the next steps as a list
/// after a blank line. Empty parts add nothing.
fn human_text(body: &str, next: &[String]) -> String {
    let mut text = body.to_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if !next.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str("Next:\n");
        for command in next {
            text.push_str("  - ");
            text.push_str(command);
            text.push('\n');
        }
    }
    text
}

/// The human form of a failure, in the same layout the binary prints on stderr.
fn error_report(error: &PhaseError) -> String {
    let mut lines = vec![format!("error[{}]: {error}", error.code())];
    if let Some(hint) = error.hint() {
        lines.push(format!("  hint: {hint}"));
    }
    lines.extend(error.fixes().iter().map(|fix| format!("  fix: {fix}")));
    let mut report = lines.join("\n");
    report.push('\n');
    report
}
