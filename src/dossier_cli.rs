//! Adapter for reading dossier findings from the `dossier` CLI.
//!
//! `phase` never reads `DOSSIER/` directly. Every lookup runs `dossier` as a
//! direct child process (no shell) and deserializes only the fields `phase`
//! needs, ignoring unknown fields so `dossier` can evolve independently.
//!
//! The LIVE_TEST -> DONE gate uses [`DossierCli::findings_for_task`] to check
//! that every task filed during LIVE_TEST has a linked finding (DEC-027).

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, Output};

use serde::Deserialize;

use crate::error::PhaseError;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Client that invokes the `dossier` CLI directly without a shell.
#[derive(Debug, Clone)]
pub struct DossierCli {
    program: OsString,
    cwd: Option<PathBuf>,
}

impl Default for DossierCli {
    fn default() -> Self {
        Self::new("dossier")
    }
}

impl DossierCli {
    /// Creates a `DossierCli` invoking the given executable path or name.
    pub fn new(program: impl Into<OsString>) -> Self {
        Self {
            program: program.into(),
            cwd: None,
        }
    }

    /// Sets the working directory used when spawning `dossier`.
    #[must_use]
    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// Returns the IDs of the dossier findings linked to todo task `id`, in
    /// the order `dossier` lists them.
    ///
    /// Runs `dossier list --kind finding --task <id> --all --json`. `--all`
    /// makes drafts, retired and superseded findings appear too, which the
    /// default listing hides: a finding of any status counts (DEC-027).
    ///
    /// A missing `dossier` program, a non-zero exit, an `ok: false` envelope
    /// or unparsable output is an error, so the gate fails closed.
    pub fn findings_for_task(&self, id: &str) -> Result<Vec<String>, PhaseError> {
        let output = self.run(&["list", "--kind", "finding", "--task", id, "--all", "--json"])?;
        let entries = parse_list_output(&output)?;
        Ok(entries
            .into_iter()
            .filter(|entry| {
                entry
                    .kind
                    .as_deref()
                    .is_none_or(|kind| kind.eq_ignore_ascii_case("finding"))
            })
            .map(|entry| entry.id)
            .filter(|entry_id| !entry_id.trim().is_empty())
            .collect())
    }

    fn run(&self, args: &[&str]) -> Result<Output, PhaseError> {
        let mut cmd = Command::new(&self.program);
        cmd.args(args);
        if let Some(dir) = &self.cwd {
            cmd.current_dir(dir);
        }
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        cmd.output().map_err(|err| {
            PhaseError::command_failed(format!("failed to run dossier ({}): {err}", args.join(" ")))
                .with_hint(
                    "install dossier and run `dossier init --code <CODE>` in this repository",
                )
        })
    }
}

/// Returns the IDs of the dossier findings linked to todo task `id` using
/// `dossier` on `PATH`.
pub fn findings_for_task(id: &str) -> Result<Vec<String>, PhaseError> {
    DossierCli::default().findings_for_task(id)
}

#[derive(Deserialize)]
struct DossierEnvelope {
    ok: bool,
    #[serde(default)]
    data: Option<Vec<RawEntry>>,
    #[serde(default)]
    error: Option<DossierErrorBody>,
}

#[derive(Deserialize)]
struct DossierErrorBody {
    #[serde(default)]
    code: String,
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
struct RawEntry {
    id: String,
    #[serde(default)]
    kind: Option<String>,
}

fn parse_list_output(output: &Output) -> Result<Vec<RawEntry>, PhaseError> {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Err(text_error(output));
    }

    let envelope = match serde_json::from_str::<DossierEnvelope>(trimmed) {
        Ok(envelope) => envelope,
        Err(parse_err) => {
            if !output.status.success() {
                return Err(text_error(output));
            }
            return Err(PhaseError::command_failed(format!(
                "failed to parse dossier JSON output: {parse_err}"
            )));
        }
    };

    if !envelope.ok {
        let body = envelope.error.unwrap_or(DossierErrorBody {
            code: String::new(),
            message: String::new(),
        });
        let message = match (body.code.trim(), body.message.trim()) {
            ("", "") => format!("dossier list failed with status {}", output.status),
            ("", message) => format!("dossier list failed: {message}"),
            (code, "") => format!("dossier list failed with code {code}"),
            (code, message) => format!("dossier list failed ({code}): {message}"),
        };
        return Err(PhaseError::command_failed(message));
    }

    if !output.status.success() {
        return Err(PhaseError::command_failed(format!(
            "dossier list exited with status {} despite ok=true",
            output.status
        )));
    }

    envelope
        .data
        .ok_or_else(|| PhaseError::command_failed("dossier returned ok=true without a data list"))
}

fn text_error(output: &Output) -> PhaseError {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let message = stderr
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .or_else(|| stdout.lines().rev().find(|line| !line.trim().is_empty()))
        .map(|line| format!("dossier list failed: {}", line.trim()))
        .unwrap_or_else(|| format!("dossier list exited with status {}", output.status));
    PhaseError::command_failed(message)
}
