//! Detects whether the phase guard hook is installed, and whether an edit to a
//! harness config file would remove it (DEC-017).
//!
//! Every gate refuses unless the guard hook is installed, so the gates call
//! [`is_installed`]. The guard calls [`removes_guard`] before it allows an edit,
//! so an agent cannot delete the hook that is checking it.
//!
//! Hook shapes understood. The Claude Code shape is the one we know; the
//! Antigravity shape is an open assumption (ASM-001), so both harnesses accept
//! the same two forms:
//!
//! * Nested, as Claude Code writes it:
//!   `{"hooks": {"PreToolUse": [{"matcher": "...", "hooks": [{"type": "command", "command": "phase guard"}]}]}}`
//! * Flat, one command per entry:
//!   `{"hooks": {"PreToolUse": [{"matcher": "...", "command": "phase guard"}]}}`
//!
//! The `PreToolUse` list is read only under `hooks`. A top-level `PreToolUse`
//! key is not read, so it can never count as an installed guard.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::error::PhaseError;
use crate::guard::parse::EditContent;

/// Environment variable that overrides the user-level Antigravity hooks file path.
pub const ANTIGRAVITY_USER_HOOKS_ENV: &str = "PHASE_ANTIGRAVITY_USER_HOOKS";
/// Top-level named group key phase writes in the user-level Antigravity hooks file (DEC-022).
pub const ANTIGRAVITY_USER_GROUP: &str = "phase";

/// Claude Code config files that can hold hooks, relative to the repository root.
const CLAUDE_FILES: &[&str] = &[".claude/settings.json", ".claude/settings.local.json"];
/// Antigravity hook config file, relative to the repository root (ASM-001).
const ANTIGRAVITY_FILES: &[&str] = &[".agents/hooks.json"];

/// The harness whose hook configuration is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Harness {
    /// Claude Code: `.claude/settings.json` and `.claude/settings.local.json`.
    Claude,
    /// Antigravity: `.agents/hooks.json`.
    Antigravity,
}

impl Harness {
    /// The config files that can hold this harness's hooks.
    fn config_files(self) -> &'static [&'static str] {
        match self {
            Self::Claude => CLAUDE_FILES,
            Self::Antigravity => ANTIGRAVITY_FILES,
        }
    }
}

/// Is the phase guard hook installed for `harness` in the repository at `repo_root`?
///
/// Returns `Ok(true)` when any of the harness's config files has a `PreToolUse`
/// hook whose command runs `phase guard`. A missing file counts as not installed.
/// A file that is not valid JSON cannot be read, so it does not count either: when
/// no other file shows the guard, the parse error is returned as a `ConfigError`
/// that says why the hook could not be confirmed. Other read failures return an
/// `Io` error.
pub fn is_installed(repo_root: &Path, harness: Harness) -> Result<bool, PhaseError> {
    let mut parse_failure: Option<PhaseError> = None;
    for file in harness.config_files() {
        let text = match fs::read_to_string(repo_root.join(file)) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(root) => {
                if pre_tool_use_commands(&root)
                    .into_iter()
                    .any(runs_phase_guard)
                {
                    return Ok(true);
                }
            }
            Err(error) => {
                parse_failure.get_or_insert_with(|| {
                    PhaseError::config_error(format!("{file} is not valid JSON: {error}"))
                        .with_hint(
                            "Fix the JSON syntax in the file so the phase guard hook can be read.",
                        )
                });
            }
        }
    }
    match parse_failure {
        Some(error) => Err(error),
        None => Ok(false),
    }
}

/// Returns the user-level Antigravity hooks file path (DEC-022).
///
/// Uses `PHASE_ANTIGRAVITY_USER_HOOKS` when set and non-empty (as a full file
/// path), otherwise `USERPROFILE` (then `HOME`) joined with
/// `.gemini/config/hooks.json`, or `None` if none of those variables are set.
#[must_use]
pub fn antigravity_user_hooks_path() -> Option<PathBuf> {
    resolve_antigravity_user_hooks_path(
        std::env::var_os(ANTIGRAVITY_USER_HOOKS_ENV).as_deref(),
        std::env::var_os("USERPROFILE").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

/// Resolves the user-level Antigravity hooks file path from explicit
/// environment values (`PHASE_ANTIGRAVITY_USER_HOOKS`, `USERPROFILE`, `HOME`).
#[must_use]
pub fn resolve_antigravity_user_hooks_path(
    override_env: Option<&OsStr>,
    userprofile: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(path) = non_empty_os(override_env) {
        return Some(PathBuf::from(path));
    }
    let home_dir = non_empty_os(userprofile).or_else(|| non_empty_os(home))?;
    Some(
        PathBuf::from(home_dir)
            .join(".gemini")
            .join("config")
            .join("hooks.json"),
    )
}

fn non_empty_os(value: Option<&OsStr>) -> Option<&OsStr> {
    value.filter(|v| !v.is_empty() && v.to_str().is_none_or(|s| !s.trim().is_empty()))
}

/// Is the phase guard hook installed in the user-level Antigravity hooks file
/// at `path` (DEC-022)?
///
/// Antigravity reads every top-level key of that file as a named hook group
/// (for example, Orca keeps `"orca-status"` there). Returns `Ok(true)` when
/// `path` is a JSON object whose top-level key `"phase"` holds
/// `{"PreToolUse": [...]}` with an entry (nested `hooks[]` or flat `command`)
/// that runs `phase guard`. A missing file returns `Ok(false)`. Invalid JSON
/// returns a `ConfigError`.
pub fn is_user_level_installed(path: &Path) -> Result<bool, PhaseError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let root = serde_json::from_str::<Value>(&text).map_err(|error| {
        PhaseError::config_error(format!("{} is not valid JSON: {error}", path.display()))
            .with_hint("Fix the JSON syntax in the file so the phase guard hook can be read.")
    })?;
    Ok(has_user_level_guard(&root))
}

/// Does `root` hold a top-level `"phase"` group with a `PreToolUse` entry
/// running `phase guard`?
fn has_user_level_guard(root: &Value) -> bool {
    let entries = root
        .as_object()
        .and_then(|obj| obj.get(ANTIGRAVITY_USER_GROUP))
        .and_then(|group| group.get("PreToolUse"))
        .and_then(Value::as_array);
    pre_tool_use_commands_from_array(entries)
        .into_iter()
        .any(runs_phase_guard)
}

/// Would this edit remove the `"phase"` group or its `phase guard` command from
/// the user-level Antigravity hooks file (DEC-022)?
///
/// Returns `false` when `current_text` does not currently have the user-level
/// guard. Fails closed (`true`) on an empty or missing `Replace::old`, on
/// `EditContent::Unknown`, or when the edited text is no longer valid JSON
/// containing the `"phase"` group with a `phase guard` `PreToolUse` entry.
#[must_use]
pub fn removes_user_level_guard(current_text: &str, edit: &EditContent) -> bool {
    let currently_installed = match serde_json::from_str::<Value>(current_text) {
        Ok(root) => has_user_level_guard(&root),
        Err(_) => text_mentions_phase_guard(current_text),
    };
    if !currently_installed {
        return false;
    }
    match edit {
        EditContent::Replace { old, new } => {
            if old.is_empty() || !current_text.contains(old.as_str()) {
                return true;
            }
            let first_only = current_text.replacen(old.as_str(), new, 1);
            let every = current_text.replace(old.as_str(), new);
            !text_has_user_level_guard(&first_only) || !text_has_user_level_guard(&every)
        }
        EditContent::Write { content } => !text_has_user_level_guard(content),
        EditContent::Unknown => true,
    }
}

fn text_has_user_level_guard(text: &str) -> bool {
    serde_json::from_str::<Value>(text)
        .map(|root| has_user_level_guard(&root))
        .unwrap_or(false)
}

/// Would this edit remove the phase guard from a harness config file?
///
/// `path` is the file the edit targets, as the harness reports it; both `/` and
/// `\` separators are accepted, and the match ignores case. The result is `true`
/// only when `path` is one of the hook config files, `current_text` runs
/// `phase guard`, and the edit leaves no guard behind. Where the answer cannot be
/// worked out from the edit, the result is `true` too (fail closed):
///
/// * a `Replace` whose `old` text is empty or not found in `current_text`;
/// * an edit with no recognizable content (`EditContent::Unknown`).
///
/// A `Replace` counts as removing the guard if it does so when only the first
/// occurrence is replaced, or when every occurrence is replaced, because the
/// harness may do either.
#[must_use]
pub fn removes_guard(path: &str, current_text: &str, edit: &EditContent) -> bool {
    if !is_config_file(path) || !text_mentions_phase_guard(current_text) {
        return false;
    }
    match edit {
        EditContent::Replace { old, new } => {
            if old.is_empty() || !current_text.contains(old.as_str()) {
                return true;
            }
            let first_only = current_text.replacen(old.as_str(), new, 1);
            let every = current_text.replace(old.as_str(), new);
            !text_mentions_phase_guard(&first_only) || !text_mentions_phase_guard(&every)
        }
        EditContent::Write { content } => !text_mentions_phase_guard(content),
        EditContent::Unknown => true,
    }
}

/// Is `path` one of the harness hook config files? Ignores case and treats `\`
/// as `/`. Only whole path segments match, so `x.claude/settings.json` does not.
fn is_config_file(path: &str) -> bool {
    let normalized = path.replace('\\', "/").to_ascii_lowercase();
    CLAUDE_FILES.iter().chain(ANTIGRAVITY_FILES).any(|file| {
        normalized
            .strip_suffix(*file)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
    })
}

/// Every command of every `PreToolUse` hook, in both the nested and flat shapes.
fn pre_tool_use_commands(root: &Value) -> Vec<&str> {
    let entries = root
        .get("hooks")
        .and_then(|hooks| hooks.get("PreToolUse"))
        .and_then(Value::as_array);
    pre_tool_use_commands_from_array(entries)
}

/// Extracts every command from a `PreToolUse` array, accepting both nested
/// `hooks[]` and flat `command` entries.
fn pre_tool_use_commands_from_array(entries: Option<&Vec<Value>>) -> Vec<&str> {
    let mut commands = Vec::new();
    for entry in entries.into_iter().flatten() {
        if let Some(command) = entry.get("command").and_then(Value::as_str) {
            commands.push(command);
        }
        let nested = entry.get("hooks").and_then(Value::as_array);
        for hook in nested.into_iter().flatten() {
            if let Some(command) = hook.get("command").and_then(Value::as_str) {
                commands.push(command);
            }
        }
    }
    commands
}

/// Does this hook command run `phase guard`? The command is split at shell
/// separators (`&&`, `||`, `;`, `|`, `&`, `(`), and a segment counts when it
/// starts with the phase binary followed by the word `guard`. The binary may be
/// a bare name, a path, or a quoted path with spaces. So `phase guard`,
/// `cd repo && phase guard` and `"C:\Program Files\phase.exe" guard` count,
/// while `echo phase guard` does not.
fn runs_phase_guard(command: &str) -> bool {
    command
        .split(['&', '|', ';', '('])
        .any(segment_runs_phase_guard)
}

/// [`runs_phase_guard`] for one segment between shell separators.
fn segment_runs_phase_guard(segment: &str) -> bool {
    let segment = segment.trim_start();
    let (binary, rest) = match segment.strip_prefix('"') {
        Some(quoted) => match quoted.split_once('"') {
            Some(parts) => parts,
            None => return false,
        },
        None => match segment.split_once(char::is_whitespace) {
            Some(parts) => parts,
            None => return false,
        },
    };
    is_phase_binary(binary) && rest.split_whitespace().next().is_some_and(is_guard_word)
}

/// Does config text mention `phase guard` anywhere? This is looser than
/// [`runs_phase_guard`] on purpose: it works on raw JSON text, and a false
/// positive only makes [`removes_guard`] refuse an edit, which fails closed.
fn text_mentions_phase_guard(text: &str) -> bool {
    let tokens = tokenize(text);
    tokens.windows(2).any(|pair| match pair {
        [binary, word] => is_phase_binary(binary) && is_guard_word(word),
        _ => false,
    })
}

/// Words of `text`, split on whitespace and quotes.
fn tokenize(text: &str) -> Vec<&str> {
    text.split(|c: char| c.is_whitespace() || c == '"' || c == '\'')
        .filter(|token| !token.is_empty())
        .collect()
}

/// Is `token` the phase binary, bare or at a path, with or without `.exe`?
fn is_phase_binary(token: &str) -> bool {
    let name = token
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(token)
        .to_ascii_lowercase();
    name.strip_suffix(".exe").unwrap_or(name.as_str()) == "phase"
}

/// Is `token` the word `guard`? Trailing `;`, `&`, `|` or `)` are ignored.
fn is_guard_word(token: &str) -> bool {
    token.trim_end_matches([';', '&', '|', ')']) == "guard"
}
