//! `phase agents install|check` (DEC-007): keeps the phase block in AGENTS.md.
//!
//! The block is every line from a `<!-- phase:begin -->` line through the next
//! `<!-- phase:end -->` line. `install` creates AGENTS.md when it is missing,
//! appends the block when the file has none, and replaces the block in place
//! when it is out of date. Every other line, including the todo and dossier
//! blocks, is kept byte for byte. A file whose markers are unpaired or repeated
//! is refused instead of edited. `check` never writes: it fails with exit 1
//! when the block is missing or out of date.
//!
//! The file lives at the repository root and uses the line endings it already
//! has, so a CRLF file keeps CRLF throughout.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::atomic::write_atomic_str;
use crate::cli::{AgentsAction, AgentsArgs};
use crate::cmd::{Ctx, Report};
use crate::error::PhaseError;
use crate::git::Repo;

/// The file phase manages, relative to the repository root.
pub const FILE_NAME: &str = "AGENTS.md";
/// The line that opens the phase block.
pub const BEGIN_MARKER: &str = "<!-- phase:begin -->";
/// The line that closes the phase block.
pub const END_MARKER: &str = "<!-- phase:end -->";

/// The block as written to AGENTS.md, with LF line endings.
const BLOCK: &str = "\
<!-- phase:begin -->
## Delivery cycle (phase)

phase enforces this repository's delivery cycle: CODE -> TEST -> BUILD -> LIVE_TEST -> DONE.

- Orchestrator: run `phase help orchestrator` and follow it.
- Worker: run `phase help worker` and follow it.
- While a cycle runs (from `phase start` until `phase finish`), task workers start only through `phase dispatch <task-id>`, which sets the model and effort for the task's level. Never start a task worker any other way.
- Tests are chosen by `phase test-changed`. Never write your own selection and never set a whole-suite `test_cmd`.
- Before you write, change or plan tests, run `phase help tests` and follow it. This holds with no cycle running too.
- With no cycle running (`phase status` shows OFF or DONE), the other rules do not apply: work normally, edit, commit and push directly, without dispatching workers.
<!-- phase:end -->
";

/// Where the block sits in the file after `install` would run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placement {
    /// AGENTS.md is missing or blank, so the block becomes the whole file.
    Created,
    /// AGENTS.md has no phase block, so the block is added after its text.
    Appended,
    /// AGENTS.md has a phase block that differs from the current one.
    Replaced,
    /// AGENTS.md already holds the current block.
    Current,
}

impl Placement {
    /// The machine-readable name in the JSON answer.
    fn label(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Appended => "appended",
            Self::Replaced => "replaced",
            Self::Current => "current",
        }
    }

    /// The human phrase that follows `AGENTS.md: phase block`.
    fn phrase(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Appended => "appended",
            Self::Replaced => "updated",
            Self::Current => "already current, no change",
        }
    }
}

/// Runs `phase agents`.
pub fn run(args: &AgentsArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    match &args.action {
        AgentsAction::Install(_) => install(ctx),
        AgentsAction::Check(_) => check(ctx),
    }
}

/// `phase agents install`: writes the block and reports what it did.
fn install(ctx: &Ctx) -> Result<Report, PhaseError> {
    let path = agents_path(ctx)?;
    let existing = read_existing(&path)?;
    let (placement, text) = plan(existing.as_deref())?;
    let changed = placement != Placement::Current;
    if changed {
        write_atomic_str(&path, &text)?;
    }
    Ok(Report::new(
        "agents install",
        json!({
            "file": FILE_NAME,
            "placement": placement.label(),
            "changed": changed,
            "current": true,
        }),
        format!("{FILE_NAME}: phase block {}", placement.phrase()),
    )
    .with_next(vec!["phase agents check".to_owned()]))
}

/// `phase agents check`: succeeds only when the block is current, and never writes.
fn check(ctx: &Ctx) -> Result<Report, PhaseError> {
    let path = agents_path(ctx)?;
    let existing = read_existing(&path)?;
    let (placement, _) = plan(existing.as_deref())?;
    let message = match (placement, existing.is_some()) {
        (Placement::Current, _) => {
            return Ok(Report::new(
                "agents check",
                json!({ "file": FILE_NAME, "current": true }),
                format!("{FILE_NAME}: phase block is current"),
            ));
        }
        (Placement::Replaced, _) => "the phase block in AGENTS.md is out of date",
        (Placement::Created, false) => "AGENTS.md does not exist",
        (Placement::Created | Placement::Appended, _) => "AGENTS.md has no phase block",
    };
    Err(PhaseError::gate_refused(message).with_fix("phase agents install"))
}

/// The path of AGENTS.md at the root of the checkout that contains `ctx.dir`.
fn agents_path(ctx: &Ctx) -> Result<PathBuf, PhaseError> {
    Ok(Repo::discover(&ctx.dir)?.root().join(FILE_NAME))
}

/// The file text, or `None` when the file does not exist.
fn read_existing(path: &Path) -> Result<Option<String>, PhaseError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// The placement and the complete new text for AGENTS.md, given its current text.
fn plan(existing: Option<&str>) -> Result<(Placement, String), PhaseError> {
    let Some(text) = existing.filter(|text| !text.trim().is_empty()) else {
        return Ok((Placement::Created, block_with(LF)));
    };
    let newline = if text.contains(CRLF) { CRLF } else { LF };
    let block = block_with(newline);
    match locate(text)? {
        Some(span) => {
            let merged = splice(text, span, &block);
            let placement = if merged == text {
                Placement::Current
            } else {
                Placement::Replaced
            };
            Ok((placement, merged))
        }
        None => Ok((Placement::Appended, append(text, newline, &block))),
    }
}

/// LF, the line ending of the built-in block.
const LF: &str = "\n";
/// CRLF, used when the existing file already uses it.
const CRLF: &str = "\r\n";

/// The block with every line ended by `newline`.
fn block_with(newline: &str) -> String {
    BLOCK.replace(LF, newline)
}

/// The indexes of the first and last line of the phase block (both
/// inclusive), or `None` when the text has no markers at all. A begin marker
/// without a later end marker, or repeated markers, is a config error.
fn locate(text: &str) -> Result<Option<(usize, usize)>, PhaseError> {
    let lines: Vec<&str> = text.split_inclusive(LF).collect();
    let begins = marker_lines(&lines, BEGIN_MARKER);
    let ends = marker_lines(&lines, END_MARKER);
    match (begins.as_slice(), ends.as_slice()) {
        ([], []) => Ok(None),
        ([begin], [end]) if begin < end => Ok(Some((*begin, *end))),
        _ => Err(unpaired_markers()),
    }
}

/// The indexes of the lines whose trimmed text is exactly `marker`.
fn marker_lines(lines: &[&str], marker: &str) -> Vec<usize> {
    lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.trim() == marker)
        .map(|(index, _)| index)
        .collect()
}

/// The config error for a file whose phase markers are not one begin then one end.
fn unpaired_markers() -> PhaseError {
    PhaseError::config_error(format!(
        "{FILE_NAME} has an unpaired or repeated phase marker"
    ))
    .with_hint(format!(
        "Keep one {BEGIN_MARKER} line before one {END_MARKER} line, or remove both, then run the command again; phase does not overwrite the file."
    ))
}

/// The text with the lines `first..=last` replaced by `block`.
fn splice(text: &str, (first, last): (usize, usize), block: &str) -> String {
    let lines: Vec<&str> = text.split_inclusive(LF).collect();
    let mut out = String::with_capacity(text.len() + block.len());
    out.extend(lines[..first].iter().copied());
    out.push_str(block);
    out.extend(lines[last + 1..].iter().copied());
    out
}

/// The text followed by a blank line and `block`.
fn append(text: &str, newline: &str, block: &str) -> String {
    let mut out = String::with_capacity(text.len() + newline.len() * 2 + block.len());
    out.push_str(text);
    if !text.ends_with(LF) {
        out.push_str(newline);
    }
    out.push_str(newline);
    out.push_str(block);
    out
}
