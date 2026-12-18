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

/// A `major.minor.patch` version.
type Version = (u32, u32, u32);

/// The oldest todo phase works with (DEC-038). Older todo lacks `--only` for
/// `todo verify --wave` and `todo block --release` so a deferred task holds no
/// files.
pub const MIN_TODO_VERSION: Version = (1, 8, 0);

/// A tool that phase needs in every repository.
struct Tool {
    /// Program name looked up on `PATH`.
    program: &'static str,
    /// Exact command that initializes the tool in a repository.
    init_fix: &'static str,
    /// Oldest `running_version` the ready probe may report; `None` skips the check.
    min_version: Option<Version>,
}

/// The tools checked, in the order their fixes are reported.
static TOOLS: [Tool; 2] = [
    Tool {
        program: "todo",
        init_fix: "todo init",
        min_version: Some(MIN_TODO_VERSION),
    },
    Tool {
        program: "dossier",
        init_fix: "dossier init --code <CODE>",
        min_version: None,
    },
];

/// Why a tool is not ready.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Problem {
    /// The tool could not be started, usually because it is not on `PATH`.
    NotInstalled,
    /// The tool runs but does not report itself ready (not initialized, or failed).
    NotInitialized,
    /// The tool is ready but reports a version older than its minimum, no version
    /// at all (`found` is `None`), or one that does not parse (`found` is the text).
    TooOld { found: Option<String> },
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
        Ok(output) if is_ready(output.status.success(), &output.stdout) => tool
            .min_version
            .and_then(|minimum| version_problem(minimum, &output.stdout)),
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

/// `Some(TooOld)` when a ready probe's `data.running_version` is missing, does
/// not parse, or is below `minimum`. `None` when the version is new enough.
fn version_problem(minimum: Version, stdout: &[u8]) -> Option<Problem> {
    let found = reported_version(stdout);
    match found.as_deref().and_then(parse_version) {
        Some(version) if version >= minimum => None,
        _ => Some(Problem::TooOld { found }),
    }
}

/// The `data.running_version` text of a `where --json` reply, if it has one.
fn reported_version(stdout: &[u8]) -> Option<String> {
    serde_json::from_slice::<Value>(stdout)
        .ok()
        .and_then(|value| {
            value
                .get("data")?
                .get("running_version")?
                .as_str()
                .map(str::to_owned)
        })
}

/// Parses `major.minor.patch`. Anything after the first `-` or `+` is ignored,
/// so `1.6.0-dev` reads as `1.6.0`. Any other shape gives `None`.
fn parse_version(text: &str) -> Option<Version> {
    let core = text.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// `major.minor.patch` text of a version.
fn version_text((major, minor, patch): Version) -> String {
    format!("{major}.{minor}.{patch}")
}

/// The `prereq_missing` error for the tools that are not ready, in `TOOLS` order.
fn missing_error(problems: &[(&Tool, Problem)]) -> PhaseError {
    let needed = version_text(MIN_TODO_VERSION);
    let reasons: Vec<String> = problems
        .iter()
        .map(|(tool, problem)| match problem {
            Problem::NotInstalled => {
                format!("{} is not installed or cannot be started", tool.program)
            }
            Problem::NotInitialized => {
                format!("{} is not initialized in this repository", tool.program)
            }
            Problem::TooOld { found: Some(found) } => {
                format!("phase needs todo {needed} or newer; the installed todo is {found}")
            }
            Problem::TooOld { found: None } => {
                format!("phase needs todo {needed} or newer; the installed todo reports no version")
            }
        })
        .collect();
    let hints: Vec<String> = problems
        .iter()
        .filter_map(|(tool, problem)| match problem {
            Problem::NotInstalled => Some(format!(
                "install {0} and make sure `{0}` runs in a terminal",
                tool.program
            )),
            Problem::TooOld { .. } => Some("update todo, then run the command again".to_owned()),
            Problem::NotInitialized => None,
        })
        .collect();

    let mut error = PhaseError::prereq_missing(format!(
        "phase needs todo and dossier ready in this repository: {}",
        reasons.join("; ")
    ));
    if !hints.is_empty() {
        error = error.with_hint(hints.join("; "));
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

    /// Whether a todo whose probe reports `version` is refused as too old.
    fn too_old(version: &str) -> bool {
        let reply = format!(r#"{{"ok": true, "data": {{"running_version": "{version}"}}}}"#);
        version_problem(MIN_TODO_VERSION, reply.as_bytes()).is_some()
    }

    #[test]
    fn parse_version_reads_major_minor_patch_and_ignores_a_suffix() {
        assert_eq!(parse_version("1.6.0"), Some((1, 6, 0)));
        assert_eq!(parse_version("1.6.0-dev"), Some((1, 6, 0)));
        assert_eq!(parse_version("1.6.0+build.5"), Some((1, 6, 0)));
        assert_eq!(parse_version("1.5"), None);
        assert_eq!(parse_version("x"), None);
        assert_eq!(parse_version("1.6.0.1"), None);
    }

    #[test]
    fn versions_of_1_8_0_and_newer_pass() {
        for version in ["1.8.0", "1.10.0", "2.0.0", "1.8.0-dev"] {
            assert!(!too_old(version), "{version}");
        }
    }

    #[test]
    fn versions_older_than_1_8_0_or_unparsable_are_refused() {
        for version in ["1.7.9", "1.7.0", "1.6.0", "1.5.9", "1.5", "x"] {
            assert!(too_old(version), "{version}");
        }
    }

    #[test]
    fn missing_running_version_is_refused_with_no_found_text() {
        let problem = version_problem(MIN_TODO_VERSION, br#"{"ok": true, "data": {}}"#);
        assert_eq!(problem, Some(Problem::TooOld { found: None }));
    }

    #[test]
    fn too_old_todo_error_names_both_versions_and_the_update_hint() {
        let error = missing_error(&[(
            todo(),
            Problem::TooOld {
                found: Some("1.7.0".to_owned()),
            },
        )]);
        assert_eq!(error.code(), "prereq_missing");
        assert_eq!(error.exit_code(), 2);
        assert!(error.to_string().contains("1.8.0"), "{error}");
        assert!(error.to_string().contains("1.7.0"), "{error}");
        assert_eq!(
            error.hint(),
            Some("update todo, then run the command again")
        );
        assert!(error.fixes().is_empty());
    }

    #[test]
    fn todo_without_a_version_error_says_it_reports_no_version() {
        let error = missing_error(&[(todo(), Problem::TooOld { found: None })]);
        assert!(error.to_string().contains("reports no version"), "{error}");
        assert!(error.to_string().contains("1.8.0"), "{error}");
    }
}
