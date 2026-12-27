//! Per-phase guard decisions (T-021, T-054, DEC-009, DEC-019).
//!
//! [`evaluate`] decides one tool call for the phase the cycle is in. It does no
//! I/O: the caller reads the cycle state, computes whether the test stamp is
//! fresh with `git::Repo::is_fresh`, and passes the repository root that edit
//! paths are measured from.
//!
//! Rules by phase:
//!
//! * `OFF` and `DONE`: everything is allowed.
//! * `CODE`: a shell command matching `blocked_in_code` (test runners and
//!   builds) is blocked. So is a `todo` run that would run a task's verify
//!   check (DEC-029): `todo verify`, and `todo done` without `--defer-verify`
//!   or `--no-verify`; the deferred checks run in TEST through
//!   `phase run test`. A `todo` run with `-h` or `--help` prints help only and
//!   is allowed. So is a `phase test-changed` run that executes tests (T-189);
//!   `--dry-run`, `--explain` and `-h` or `--help` run no test and are allowed.
//!   A command that equals an `allowed_in_code` entry (after trimming outer
//!   whitespace, case-sensitive) is allowed although it matches
//!   `blocked_in_code` (DEC-048); a command that only contains an entry, such
//!   as `cd x && <entry>`, stays blocked. Edits are allowed.
//! * `TEST`: a shell command matching `blocked_in_test` (release and app
//!   builds) is blocked. Under `test_scope = "changed"` so is a whole-suite
//!   test command, `phase test-changed --all` included (T-189). Test runs and
//!   edits are allowed.
//! * `BUILD`: a build matching `blocked_in_test` is blocked unless the test
//!   stamp is present, passed and fresh.
//! * `LIVE_TEST`: a file edit is blocked unless `block_edits_in_live_test` is
//!   off or the path is in `live_edit_allowlist`. Files outside the repository
//!   and its worktrees are never blocked (T-075): `phase guard` allows an edit
//!   to an absolute path that is inside none of the checkouts (see
//!   [`is_inside`]) before this rule runs, so agents can keep notes and helper
//!   scripts elsewhere while live-testing.
//!
//! The `blocked_in_code` and `blocked_in_test` patterns are matched only where
//! a command starts (T-054): a pattern blocks when it matches one of the texts
//! from [`crate::guard::shell::command_starts`] at its beginning. So
//! `git commit -m "needs cargo test"` or `echo 'cargo test'` is allowed in
//! CODE, while `cd x && cargo test` or `bash -c 'cargo test'` is not. When the
//! command cannot be split, the whole text is matched as before. On Windows the
//! patterns ignore case (DEC-052), so `CARGO TEST` is blocked like `cargo test`.
//!
//! The command is split in the dialect of the shell tool (DEC-029): the
//! PowerShell tool (`PowerShell`, `pwsh`) reads PowerShell quoting, where a
//! backtick escapes the next character; every other shell tool reads POSIX
//! quoting, where a backtick pair is a command substitution.
//!
//! A bare `phase` invocation with no shell operators is always allowed; the
//! owner-only subcommands are refused earlier by `guard::protect` (T-038).
//! `phase test-changed` is not bare: it runs tests, so it is judged like any
//! other command (T-189).
//! Subagent launches and other tools are never blocked here.

use std::path::Path;

use regex::Regex;

use crate::config::{CompiledConfig, TestScope};
use crate::guard::parse::HookAction;
use crate::guard::shell::{self, Dialect};
use crate::guard::whole_suite;
use crate::presets::StackPreset;
use crate::state::{CycleState, PhaseKind, StampOutcome};

/// The guard's answer for one tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// The tool call may run.
    Allow,
    /// The tool call must not run.
    Block {
        /// What matched, in one sentence.
        reason: String,
        /// What to do instead, in one sentence.
        hint: String,
    },
}

/// Decides whether `action` may run while the cycle is in `phase`.
///
/// `state` supplies the test stamp. `test_stamp_fresh` says whether that stamp
/// still matches HEAD and the work tree (DEC-019); the caller computes it with
/// `Repo::is_fresh` and passes `false` when there is no stamp. `repo_root` is
/// the work tree root that edit paths are measured from.
#[must_use]
pub fn evaluate(
    action: &HookAction,
    phase: PhaseKind,
    config: &CompiledConfig,
    state: &CycleState,
    test_stamp_fresh: bool,
    repo_root: &Path,
) -> Decision {
    match phase {
        PhaseKind::Off | PhaseKind::Done => Decision::Allow,
        PhaseKind::Code => code_rule(action, config),
        PhaseKind::Test => test_rule(action, config),
        PhaseKind::Build => build_rule(action, config, state, test_stamp_fresh),
        PhaseKind::LiveTest => live_test_rule(action, config, repo_root),
    }
}

/// True when `path` may still be edited in LIVE_TEST.
///
/// The path is measured from `repo_root`: an absolute path must start with it,
/// and a relative path is taken to be relative to it already. A path with a
/// `..` segment is never allowed, and an empty path is never allowed. A file
/// entry (no trailing `/`) matches that exact file. A directory entry (trailing
/// `/`) matches every file below it. Entries are read the same way as paths.
/// On Windows separators may be `/` or `\` and names are compared without case.
#[must_use]
pub fn is_live_edit_allowed(path: &str, repo_root: &Path, allowlist: &[String]) -> bool {
    let root = repo_root.to_string_lossy();
    let Some(target) = repo_relative(path, &root) else {
        return false;
    };
    if target.is_empty() {
        return false;
    }
    allowlist
        .iter()
        .any(|entry| entry_allows(entry, &root, &target))
}

/// True when the absolute `path` lies under `root` (or is `root` itself).
///
/// Paths are compared the way [`is_live_edit_allowed`] compares them: on
/// Windows separators may be `/` or `\` and names are compared without case,
/// and a path with a `..` segment is never inside. A relative or empty path is
/// never inside here, because it says nothing about where it points.
#[must_use]
pub fn is_inside(path: &str, root: &Path) -> bool {
    is_absolute(path) && repo_relative(path, &root.to_string_lossy()).is_some()
}

fn code_rule(action: &HookAction, config: &CompiledConfig) -> Decision {
    let Some((command, dialect)) = judged_command(action) else {
        return Decision::Allow;
    };
    if let Some(blocked) = todo_check_run(command, dialect) {
        return blocked;
    }
    if let Some(blocked) = test_changed_run(command, dialect) {
        return blocked;
    }
    // DEC-048: an exact entry of `allowed_in_code` runs although it is blocked.
    // Only equality counts (after trimming outer whitespace); a command that
    // merely contains an entry stays judged by `blocked_in_code`.
    if config
        .allowed_in_code()
        .iter()
        .any(|entry| entry.trim() == command.trim())
    {
        return Decision::Allow;
    }
    match first_match(
        &config.blocked_in_code,
        command,
        dialect,
        is_test_changed_plan,
    ) {
        Some(matched) => block(
            format!(
                "CODE blocks test runs and builds: `{}` matches blocked_in_code `{}`",
                matched.snippet, matched.pattern
            ),
            &with_advance_hint(
                "write the tests now but run them in TEST: finish the code, then `phase advance`; \
                 a generator that a test target runs (an exact command) can be listed in \
                 allowed_in_code in phase.toml, which the owner accepts (`phase config accept`)",
                matched.after_phase_advance,
            ),
        ),
        None => Decision::Allow,
    }
}

fn test_rule(action: &HookAction, config: &CompiledConfig) -> Decision {
    let Some((command, dialect)) = judged_command(action) else {
        return Decision::Allow;
    };
    if let Some(matched) = first_match(&config.blocked_in_test, command, dialect, |_| false) {
        return block(
            format!(
                "TEST blocks release and app builds: `{}` matches blocked_in_test `{}`",
                matched.snippet, matched.pattern
            ),
            &with_advance_hint(
                "builds run in BUILD once the tests pass: finish the test fixes, then `phase advance`",
                matched.after_phase_advance,
            ),
        );
    }
    if config.test_scope() == TestScope::Changed {
        // Not gated on the presets: `phase test-changed --all` is whole-suite
        // whatever they are (T-189).
        let presets: Vec<StackPreset> = config
            .raw
            .presets
            .iter()
            .filter_map(|name| StackPreset::from_name(name))
            .collect();
        let starts =
            shell::command_starts_in(command, dialect).unwrap_or_else(|| vec![command.to_string()]);
        if let Some((index, start, reason)) =
            starts.iter().enumerate().find_map(|(index, start)| {
                whole_suite::whole_suite_reason(start, &presets)
                    .map(|reason| (index, start, reason))
            })
        {
            return block(
                format!(
                    "whole-suite test command in TEST (test_scope = changed): `{}` ({reason})",
                    snippet(start)
                ),
                &with_advance_hint(
                    "run the tests of the changed files and of the code that uses them (phase run test gives test_cmd PHASE_CHANGED_FILES); the owner can set test_scope = \"all\"",
                    has_phase_advance(&starts[..index]),
                ),
            );
        }
    }
    Decision::Allow
}

fn build_rule(
    action: &HookAction,
    config: &CompiledConfig,
    state: &CycleState,
    test_stamp_fresh: bool,
) -> Decision {
    let Some((command, dialect)) = judged_command(action) else {
        return Decision::Allow;
    };
    let Some(matched) = first_match(&config.blocked_in_test, command, dialect, |_| false) else {
        return Decision::Allow;
    };
    match test_stamp_problem(state, test_stamp_fresh) {
        None => Decision::Allow,
        Some(problem) => block(
            format!(
                "BUILD needs a passing, fresh test stamp, but {problem}: `{}` matches blocked_in_test `{}`",
                matched.snippet, matched.pattern
            ),
            &with_advance_hint(
                "return to TEST with `phase back`, fix the tests until they pass, then `phase advance` again",
                matched.after_phase_advance,
            ),
        ),
    }
}

fn live_test_rule(action: &HookAction, config: &CompiledConfig, repo_root: &Path) -> Decision {
    let HookAction::FileEdit { path, .. } = action else {
        return Decision::Allow;
    };
    if !config.block_edits_in_live_test()
        || is_live_edit_allowed(path, repo_root, config.live_edit_allowlist())
    {
        return Decision::Allow;
    }
    let reason = if path.is_empty() {
        "LIVE_TEST blocks an edit that names no file".to_string()
    } else {
        format!("LIVE_TEST blocks source edits: `{path}` is not in live_edit_allowlist")
    };
    block(
        reason,
        "do not change code during LIVE_TEST: file a bug with `todo` and fix it in the next cycle",
    )
}

/// Why the test stamp cannot back a build, or `None` when it can: it must exist,
/// have passed and still be fresh.
fn test_stamp_problem(state: &CycleState, test_stamp_fresh: bool) -> Option<&'static str> {
    match &state.test_stamp {
        None => Some("no test run is recorded for this cycle"),
        Some(stamp) if matches!(stamp.outcome, StampOutcome::Fail) => {
            Some("the last test run failed")
        }
        Some(_) if !test_stamp_fresh => {
            Some("the test stamp is stale: HEAD or the work tree changed since the tests passed")
        }
        Some(_) => None,
    }
}

/// The CODE block for a `todo` run that would run a task's verify check
/// (DEC-029), or `None` when `command` starts no such run.
///
/// Every command start of `command`, read in `dialect`, is judged; when the command cannot be split
/// into command starts, the whole text is judged as one start. `todo verify`
/// always runs a check, and `todo done` runs one unless it has
/// `--defer-verify` or `--no-verify`. A run that asks for help (`-h` or
/// `--help`) only prints help and runs no check, so it is never blocked.
fn todo_check_run(command: &str, dialect: Dialect) -> Option<Decision> {
    let starts =
        shell::command_starts_in(command, dialect).unwrap_or_else(|| vec![command.to_string()]);
    starts.iter().enumerate().find_map(|(index, start)| {
        let words: Vec<&str> = start
            .split_whitespace()
            .map(|word| word.trim_matches(['"', '\'']))
            .collect();
        let (program, args) = words.split_first()?;
        if !shell::program_name(program).eq_ignore_ascii_case("todo") {
            return None;
        }
        if args.iter().any(|word| *word == "-h" || *word == "--help") {
            return None;
        }
        let after_phase_advance = has_phase_advance(&starts[..index]);
        match todo_subcommand(args)? {
            "verify" => Some(block(
                format!(
                    "CODE blocks test runs: `{}` runs a task's verify command (DEC-029)",
                    snippet(start)
                ),
                &with_advance_hint(
                    "the deferred task checks run in TEST: `phase run test` runs `todo verify --wave`",
                    after_phase_advance,
                ),
            )),
            "done"
                if !args
                    .iter()
                    .any(|word| *word == "--defer-verify" || *word == "--no-verify") =>
            {
                Some(block(
                    format!(
                        "CODE defers task checks to TEST: `{}` would run the task's verify command (DEC-029)",
                        snippet(start)
                    ),
                    &with_advance_hint(
                        "finish with `todo done <id> --commit HEAD --defer-verify --agent <agent> --note \"<result>\"`; `phase run test` runs the check in TEST",
                        after_phase_advance,
                    ),
                ))
            }
            _ => None,
        }
    })
}

/// The CODE block for a `phase test-changed` run that executes tests (T-189),
/// or `None` when `command` starts no such run. Every command start of
/// `command` is judged, as in [`todo_check_run`].
fn test_changed_run(command: &str, dialect: Dialect) -> Option<Decision> {
    let starts =
        shell::command_starts_in(command, dialect).unwrap_or_else(|| vec![command.to_string()]);
    starts.iter().enumerate().find_map(|(index, start)| {
        let args = whole_suite::test_changed_args(start)?;
        whole_suite::test_changed_runs(&args).then(|| {
            block(
                format!(
                    "CODE blocks test runs: `{}` runs `phase test-changed`, which executes tests",
                    snippet(start)
                ),
                &with_advance_hint(
                    "finish the code, then `phase advance`; `phase test-changed --dry-run` and `--explain` work in every phase",
                    has_phase_advance(&starts[..index]),
                ),
            )
        })
    })
}

/// True when `start` is a `phase test-changed` call that runs no test (T-409):
/// `--dry-run`, `--explain`, `-h`, `--help`, `-V` or `--version`. CODE leaves
/// such a start out of the `blocked_in_code` match, because the test command
/// pattern of `test_cmd = "phase test-changed"` would otherwise block it.
fn is_test_changed_plan(start: &str) -> bool {
    whole_suite::test_changed_args(start).is_some_and(|args| !whole_suite::test_changed_runs(&args))
}

/// The subcommand of a `todo` run: the first word of `args` that does not start
/// with `-`. The value word after `--file`, `--agent` and `--session` is
/// skipped; the `--file=x` form has no separate value.
fn todo_subcommand<'a>(args: &[&'a str]) -> Option<&'a str> {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        if matches!(*word, "--file" | "--agent" | "--session") {
            words.next();
        } else if !word.starts_with('-') {
            return Some(word);
        }
    }
    None
}

/// Maximum length in characters of a command snippet shown in a refusal reason.
const MAX_SNIPPET_CHARS: usize = 200;

/// Hint prefix when an earlier command start in the same shell command is
/// `phase advance`.
const PHASE_ADVANCE_HINT: &str =
    "run phase advance in its own command first. The command is judged by the phase before it.";

/// The command start (or window around the match when unsplit) and pattern
/// returned by [`first_match`].
struct MatchedPattern<'p> {
    snippet: String,
    pattern: &'p str,
    after_phase_advance: bool,
}

/// The first of `patterns` that matches `command` where a command starts: at
/// the beginning of one of its command-start texts, split in `dialect`. When
/// the command cannot be split into command starts, the pattern may match
/// anywhere in the whole text.
///
/// A command start for which `leave_out` returns true is not judged (T-409);
/// the other starts of the same command are judged as before. An unsplit
/// command is always judged whole, whatever `leave_out` says.
fn first_match<'p>(
    patterns: &'p [Regex],
    command: &str,
    dialect: Dialect,
    leave_out: impl Fn(&str) -> bool,
) -> Option<MatchedPattern<'p>> {
    let starts = shell::command_starts_in(command, dialect);
    patterns.iter().find_map(|regex| match &starts {
        Some(starts) => starts.iter().enumerate().find_map(|(index, start)| {
            let trimmed = start.trim();
            if leave_out(trimmed) {
                return None;
            }
            regex
                .find(trimmed)
                .is_some_and(|found| found.start() == 0)
                .then(|| MatchedPattern {
                    snippet: snippet(trimmed),
                    pattern: regex.as_str(),
                    after_phase_advance: has_phase_advance(&starts[..index]),
                })
        }),
        None => regex.find(command).map(|found| MatchedPattern {
            snippet: snippet_around(command, found.start(), found.end()),
            pattern: regex.as_str(),
            after_phase_advance: false,
        }),
    })
}

/// `text` on one line, cut to at most [`MAX_SNIPPET_CHARS`] characters with
/// `...` at the end when longer.
fn snippet(text: &str) -> String {
    let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MAX_SNIPPET_CHARS {
        return line;
    }
    let mut out: String = line
        .chars()
        .take(MAX_SNIPPET_CHARS.saturating_sub(3))
        .collect();
    out.push_str("...");
    out
}

/// `text` on one line, windowed around the byte range `start..end` to at most
/// [`MAX_SNIPPET_CHARS`] characters, with `...` where text was cut.
fn snippet_around(text: &str, start: usize, end: usize) -> String {
    let mut line = String::new();
    let mut in_space = true;
    let mut match_char_start = None;
    let mut match_char_end = None;
    let mut char_count = 0usize;

    for (byte_idx, ch) in text.char_indices() {
        if match_char_start.is_none() && byte_idx >= start {
            match_char_start = Some(char_count);
        }
        if match_char_end.is_none() && byte_idx >= end {
            match_char_end = Some(char_count);
        }
        if ch.is_whitespace() {
            if !in_space {
                line.push(' ');
                char_count += 1;
                in_space = true;
            }
        } else {
            line.push(ch);
            char_count += 1;
            in_space = false;
        }
    }
    if line.ends_with(' ') {
        line.pop();
        char_count = char_count.saturating_sub(1);
    }
    if char_count <= MAX_SNIPPET_CHARS {
        return line;
    }

    let m_start = match_char_start.unwrap_or(char_count).min(char_count);
    let m_end = match_char_end.unwrap_or(char_count).min(char_count);
    let match_len = m_end.saturating_sub(m_start);
    let context_before = MAX_SNIPPET_CHARS.saturating_sub(match_len) / 2;
    let mut win_start = m_start.saturating_sub(context_before);
    let mut win_end = win_start + MAX_SNIPPET_CHARS;
    if win_end > char_count {
        win_end = char_count;
        win_start = char_count.saturating_sub(MAX_SNIPPET_CHARS);
    }

    let cut_left = win_start > 0;
    let cut_right = win_end < char_count;
    let slice_start = win_start + if cut_left { 3 } else { 0 };
    let slice_end = win_end.saturating_sub(if cut_right { 3 } else { 0 });

    let mut out = String::new();
    if cut_left {
        out.push_str("...");
    }
    out.extend(
        line.chars()
            .skip(slice_start)
            .take(slice_end.saturating_sub(slice_start)),
    );
    if cut_right {
        out.push_str("...");
    }
    out
}

/// True when any start in `earlier` runs `phase advance`.
fn has_phase_advance(earlier: &[String]) -> bool {
    earlier.iter().any(|start| is_phase_advance(start))
}

/// True when `start` is a `phase advance` invocation (not `--help`).
fn is_phase_advance(start: &str) -> bool {
    let text = start.trim();
    let (program, rest) = match text.strip_prefix(['"', '\'']) {
        Some(quoted) => match quoted.split_once(['"', '\'']) {
            Some(pair) => pair,
            None => return false,
        },
        None => text.split_once(char::is_whitespace).unwrap_or((text, "")),
    };
    if !shell::program_name(program).eq_ignore_ascii_case("phase") {
        return false;
    }
    let words: Vec<&str> = rest
        .split_whitespace()
        .map(|word| word.trim_matches(['"', '\'']))
        .filter(|word| !word.is_empty())
        .collect();
    let mut words = words.as_slice();
    loop {
        let Some((word, after)) = words.split_first() else {
            return false;
        };
        if *word == "--dir" {
            let Some(next) = after.get(1..) else {
                return false;
            };
            words = next;
        } else if word.starts_with('-') {
            words = after;
        } else {
            return *word == "advance" && !after.iter().any(|arg| matches!(*arg, "-h" | "--help"));
        }
    }
}

/// Prepends [`PHASE_ADVANCE_HINT`] to `hint` when `after_phase_advance` is true.
fn with_advance_hint(hint: &str, after_phase_advance: bool) -> String {
    if after_phase_advance {
        format!("{PHASE_ADVANCE_HINT} {hint}")
    } else {
        hint.to_string()
    }
}

/// The command of a shell tool call that the phase rules judge, with the
/// dialect of its shell tool. `None` for every other action and for a bare
/// `phase` invocation, which is always allowed.
fn judged_command(action: &HookAction) -> Option<(&str, Dialect)> {
    match action {
        HookAction::ShellCommand { tool, command } if !is_phase_command(command) => {
            Some((command.as_str(), tool_dialect(tool)))
        }
        _ => None,
    }
}

/// The dialect a shell tool reads (DEC-029): PowerShell for a tool named
/// `powershell` or `pwsh` once lowercased without `_` and `-`, POSIX for every
/// other tool (`Bash`, `run_command`, ...).
pub(crate) fn tool_dialect(tool: &str) -> Dialect {
    let name: String = tool
        .chars()
        .filter(|c| *c != '_' && *c != '-')
        .flat_map(char::to_lowercase)
        .collect();
    if name == "powershell" || name == "pwsh" {
        Dialect::PowerShell
    } else {
        Dialect::Posix
    }
}

/// True when `command` is one bare `phase` invocation. The program must be
/// `phase` or `phase.exe` with no directory, and nothing may chain a second
/// command after it: a `;`, `&`, `|`, `(`, `)`, `$`, backtick or line break
/// makes the command an ordinary one. A quoted program name ends at its quote.
/// A `phase test-changed` run is never bare: it runs tests (T-189).
fn is_phase_command(command: &str) -> bool {
    let text = command.trim();
    if text.contains([';', '&', '|', '(', ')', '$', '`', '\n', '\r']) {
        return false;
    }
    if whole_suite::test_changed_args(text).is_some() {
        return false;
    }
    let program = match text.strip_prefix(['"', '\'']) {
        Some(rest) => rest.split(['"', '\'']).next().unwrap_or_default(),
        None => text.split_whitespace().next().unwrap_or_default(),
    };
    program.eq_ignore_ascii_case("phase") || program.eq_ignore_ascii_case("phase.exe")
}

fn entry_allows(entry: &str, root: &str, target: &[&str]) -> bool {
    let Some(parts) = repo_relative(entry, root) else {
        return false;
    };
    if entry.ends_with(is_separator) {
        target.len() > parts.len() && starts_with_parts(target, &parts)
    } else {
        target.len() == parts.len() && starts_with_parts(target, &parts)
    }
}

/// The components of `path` relative to `root`, or `None` when the path lies
/// outside `root` or has a `..` segment. A relative path is already relative.
fn repo_relative<'a>(path: &'a str, root: &str) -> Option<Vec<&'a str>> {
    let parts = components(path);
    if parts.contains(&"..") {
        return None;
    }
    if !is_absolute(path) {
        return Some(parts);
    }
    let root_parts = components(root);
    if root_parts.is_empty() {
        return None;
    }
    let head = parts.get(..root_parts.len())?;
    let rest = parts.get(root_parts.len()..)?;
    if !starts_with_parts(head, &root_parts) {
        return None;
    }
    Some(rest.to_vec())
}

/// The non-empty components of `text` other than `.`.
fn components(text: &str) -> Vec<&str> {
    text.split(is_separator)
        .filter(|part| !part.is_empty() && *part != ".")
        .collect()
}

fn starts_with_parts(target: &[&str], prefix: &[&str]) -> bool {
    target.len() >= prefix.len()
        && target
            .iter()
            .zip(prefix)
            .all(|(left, right)| same_name(left, right))
}

fn same_name(left: &str, right: &str) -> bool {
    if cfg!(windows) {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

/// `/` separates components everywhere; `\` also does on Windows.
fn is_separator(c: char) -> bool {
    c == '/' || (cfg!(windows) && c == '\\')
}

/// A path is absolute when it starts with a separator or with a drive letter
/// followed by `:` and a separator.
fn is_absolute(path: &str) -> bool {
    if path.starts_with(is_separator) {
        return true;
    }
    let mut chars = path.chars();
    matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(drive), Some(':'), Some(separator))
            if drive.is_ascii_alphabetic() && is_separator(separator)
    )
}

fn block(reason: String, hint: &str) -> Decision {
    Decision::Block {
        reason,
        hint: hint.to_string(),
    }
}
