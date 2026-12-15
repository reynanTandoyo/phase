//! Prerequisite check (DEC-012): phase runs only in repositories where both
//! `todo` and `dossier` are installed and initialized.
//!
//! Each tool is probed with `<tool> where --json` as a direct child process
//! (no shell), run in the repository directory. A tool is ready only when the
//! probe exits 0 and its JSON has `"ok": true`. On Windows the probe starts
//! with `CREATE_NO_WINDOW` so no console window flashes up.

use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::error::PhaseError;

/// Windows process creation flag that stops a console window from opening.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A tool that phase needs in every repository.
struct Tool {
    /// Program name looked up on `PATH`.
    program: &'static str,
    /// Exact command that initializes the tool in a repository.
    init_fix: &'static str,
}

/// The tools checked, in the order their fixes are reported.
static TOOLS: [Tool; 2] = [
    Tool {
        program: "todo",
        init_fix: "todo init",
    },
    Tool {
        program: "dossier",
        init_fix: "dossier init --code <CODE>",
    },
];

/// Why a tool is not ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Problem {
    /// The tool could not be started, usually because it is not on `PATH`.
    NotInstalled,
    /// The tool runs but does not report itself ready (not initialized, or failed).
    NotInitialized,
}

/// Checks that `todo` and `dossier` are installed and initialized in `repo_dir`.
///
/// Returns `prereq_missing` (exit 2) naming every tool that is not ready: an
/// install hint for a tool that is not on `PATH`, and the init command for a
/// tool that is installed but not initialized.
pub fn check_prerequisites(repo_dir: &Path) -> Result<(), PhaseError> {
    let problems: Vec<(&Tool, Problem)> = TOOLS
        .iter()
        .filter_map(|tool| probe(tool, repo_dir).map(|problem| (tool, problem)))
        .collect();
    if problems.is_empty() {
        return Ok(());
    }
    Err(missing_error(&problems))
}

/// Runs `<tool> where --json` in `repo_dir`. `None` means the tool is ready.
fn probe(tool: &Tool, repo_dir: &Path) -> Option<Problem> {
    let mut command = Command::new(tool.program);
    command
        .args(["where", "--json"])
        .current_dir(repo_dir)
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    match command.output() {
        Ok(output) if is_ready(output.status.success(), &output.stdout) => None,
        Ok(_) => Some(Problem::NotInitialized),
        Err(_) => Some(Problem::NotInstalled),
    }
}

/// Whether a finished `where --json` probe reports its tool as ready: exit 0
/// and a JSON object whose `ok` is the boolean `true`.
fn is_ready(succeeded: bool, stdout: &[u8]) -> bool {
    succeeded
        && serde_json::from_slice::<Value>(stdout)
            .ok()
            .and_then(|value| value.get("ok").and_then(Value::as_bool))
            == Some(true)
}

/// The `prereq_missing` error for the tools that are not ready, in `TOOLS` order.
fn missing_error(problems: &[(&Tool, Problem)]) -> PhaseError {
    let reasons: Vec<String> = problems
        .iter()
        .map(|(tool, problem)| match problem {
            Problem::NotInstalled => {
                format!("{} is not installed or cannot be started", tool.program)
            }
            Problem::NotInitialized => {
                format!("{} is not initialized in this repository", tool.program)
            }
        })
        .collect();
    let install_hints: Vec<String> = problems
        .iter()
        .filter(|(_, problem)| *problem == Problem::NotInstalled)
        .map(|(tool, _)| {
            format!(
                "install {0} and make sure `{0}` runs in a terminal",
                tool.program
            )
        })
        .collect();

    let mut error = PhaseError::prereq_missing(format!(
        "phase needs todo and dossier ready in this repository: {}",
        reasons.join("; ")
    ));
    if !install_hints.is_empty() {
        error = error.with_hint(install_hints.join("; "));
    }
    for (tool, problem) in problems {
        if *problem == Problem::NotInitialized {
            error = error.with_fix(tool.init_fix);
        }
    }
    error
}

#[cfg(test)]
mod tests {
    use super::*;

    fn todo() -> &'static Tool {
        &TOOLS[0]
    }

    fn dossier() -> &'static Tool {
        &TOOLS[1]
    }

    #[test]
    fn ready_needs_exit_zero_and_ok_true() {
        assert!(is_ready(true, br#"{"ok": true, "data": {}}"#));
    }

    #[test]
    fn ok_false_is_not_ready_even_with_exit_zero() {
        assert!(!is_ready(true, br#"{"ok": false}"#));
    }

    #[test]
    fn non_zero_exit_is_not_ready_even_with_ok_true() {
        assert!(!is_ready(false, br#"{"ok": true}"#));
    }

    #[test]
    fn non_json_or_missing_ok_is_not_ready() {
        assert!(!is_ready(true, b"not json"));
        assert!(!is_ready(true, br#"{"data": 1}"#));
    }

    #[test]
    fn ok_must_be_the_boolean_true() {
        assert!(!is_ready(true, br#"{"ok": "true"}"#));
    }

    #[test]
    fn uninitialized_tool_gets_its_init_fix_in_order() {
        let problems = [
            (dossier(), Problem::NotInitialized),
            (todo(), Problem::NotInitialized),
        ];
        let error = missing_error(&problems);
        assert_eq!(error.code(), "prereq_missing");
        assert_eq!(error.exit_code(), 2);
        assert_eq!(error.fixes(), ["dossier init --code <CODE>", "todo init"]);
        assert_eq!(error.hint(), None);
    }

    #[test]
    fn missing_tool_gets_an_install_hint_and_no_init_fix() {
        let error = missing_error(&[(todo(), Problem::NotInstalled)]);
        assert_eq!(error.exit_code(), 2);
        assert!(error.fixes().is_empty());
        assert_eq!(
            error.hint(),
            Some("install todo and make sure `todo` runs in a terminal")
        );
        assert!(error.to_string().contains("todo"), "{error}");
    }

    #[test]
    fn both_missing_hints_name_both_tools() {
        let error = missing_error(&[
            (todo(), Problem::NotInstalled),
            (dossier(), Problem::NotInstalled),
        ]);
        let hint = error.hint().unwrap_or_default();
        assert!(hint.contains("install todo"), "{hint}");
        assert!(hint.contains("install dossier"), "{hint}");
        assert!(error.fixes().is_empty());
    }
}
