//! `phase hooks install|uninstall|status` (DEC-007): wires the phase guard and
//! the session status into the Claude Code and Antigravity hook configs.
//!
//! Both harnesses get the same nested structure (ASM-001 assumes Antigravity
//! reads `.agents/hooks.json` like Claude Code reads `.claude/settings.json`):
//!
//! ```json
//! {"hooks": {
//!   "PreToolUse":   [{"_managed_by": "phase", "matcher": "...",
//!                     "hooks": [{"type": "command", "command": "phase guard"}]}],
//!   "SessionStart": [{"_managed_by": "phase",
//!                     "hooks": [{"type": "command", "command": "phase status"}]}]
//! }}
//! ```
//!
//! Only entries marked `"_managed_by": "phase"` are ever added, replaced or
//! removed. Every other hook (todo, dossier, the user's own) and every other
//! key stays as it was. A file that is not valid JSON, or whose `hooks` shape
//! is not the expected one, is refused instead of overwritten. A file is only
//! rewritten when the merge changes it, and always through an atomic write.
//! The JSON writer sorts object keys alphabetically, so the first change to a
//! file may reorder its keys.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::atomic::write_atomic_str;
use crate::cli::{Harness as HarnessChoice, HarnessArgs, HooksAction, HooksArgs};
use crate::cmd::{Ctx, Report};
use crate::error::PhaseError;
use crate::git::Repo;
use crate::hookcheck::{self, Harness};
use crate::owner;

/// The key that marks an entry as owned by phase.
const MANAGED_KEY: &str = "_managed_by";
/// The value of [`MANAGED_KEY`] for phase entries.
const MANAGED_VALUE: &str = "phase";
/// The hook event that runs the guard before a tool call.
const PRE_TOOL_USE: &str = "PreToolUse";
/// The hook event that runs when a session starts.
const SESSION_START: &str = "SessionStart";

/// Claude Code tools the guard watches: shell, edit and subagent tools.
const CLAUDE_MATCHER: &str = "Bash|PowerShell|Edit|Write|MultiEdit|NotebookEdit|Agent|Task";
/// Antigravity tools the guard watches (ASM-001: names assumed, to be verified
/// live): shell, edit and subagent tools.
const ANTIGRAVITY_MATCHER: &str = "run_command|edit_file|write_file|write_to_file|replace_file_content|multi_replace_file_content|Agent|Task";

/// The hook command that guards tool calls in Claude Code.
const CLAUDE_GUARD_COMMAND: &str = "phase guard";
/// The hook command that guards tool calls in Antigravity.
const ANTIGRAVITY_GUARD_COMMAND: &str = "phase guard --harness antigravity";
/// The hook command that shows the cycle status when a session starts.
const STATUS_COMMAND: &str = "phase status";
/// Timeout (seconds) for the user-level Antigravity guard hook command (DEC-022).
const USER_LEVEL_HOOK_TIMEOUT: u64 = 30;

/// Runs `phase hooks`.
pub fn run(args: &HooksArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    match &args.action {
        HooksAction::Install(harness) => install(harness, ctx),
        HooksAction::Uninstall(harness) => uninstall(harness, ctx),
        HooksAction::Status(harness) => status(harness, ctx),
    }
}

/// The harnesses a `--harness` choice stands for.
fn harnesses(args: &HarnessArgs) -> Vec<Harness> {
    match args.harness {
        HarnessChoice::Claude => vec![Harness::Claude],
        HarnessChoice::Antigravity => vec![Harness::Antigravity],
        HarnessChoice::All => vec![Harness::Claude, Harness::Antigravity],
    }
}

/// The `--harness` value that names `harness` on the command line.
fn flag_value(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => "claude",
        Harness::Antigravity => "antigravity",
    }
}

/// The name shown to people.
fn display_name(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => "Claude Code",
        Harness::Antigravity => "Antigravity",
    }
}

/// The hook config file phase manages for `harness`, relative to the repository root.
fn config_file(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => ".claude/settings.json",
        Harness::Antigravity => ".agents/hooks.json",
    }
}

/// The repository root the config files live under.
fn repo_root(ctx: &Ctx) -> Result<PathBuf, PhaseError> {
    Ok(Repo::discover(&ctx.dir)?.root().to_path_buf())
}

/// Resolves the user-level Antigravity hooks file path or returns a clear config error.
fn antigravity_user_hooks_path() -> Result<PathBuf, PhaseError> {
    hookcheck::antigravity_user_hooks_path().ok_or_else(|| {
        PhaseError::config_error(
            "cannot locate user-level Antigravity hooks file: none of PHASE_ANTIGRAVITY_USER_HOOKS, USERPROFILE, or HOME is set",
        )
        .with_hint(
            "Set USERPROFILE or HOME (or PHASE_ANTIGRAVITY_USER_HOOKS) and run the command again.",
        )
    })
}

/// `phase hooks install`.
fn install(args: &HarnessArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let root = repo_root(ctx)?;
    let mut lines = Vec::new();
    let mut data = Vec::new();
    for harness in harnesses(args) {
        let file = config_file(harness);
        let path = root.join(file);
        let mut config = read_config(&path, file)?;
        let changed = add_managed_entries(&mut config, harness, file)?;
        if changed {
            write_config(&path, &config)?;
        }
        lines.push(format!(
            "{}: {} ({file})",
            display_name(harness),
            if changed {
                "phase hooks installed"
            } else {
                "phase hooks already installed, no change"
            }
        ));
        data.push(json!({
            "harness": flag_value(harness),
            "file": file,
            "changed": changed,
            "installed": true,
        }));

        if harness == Harness::Antigravity {
            let user_path = antigravity_user_hooks_path()?;
            let user_file = user_path.to_string_lossy().into_owned();
            let mut user_config = read_config(&user_path, &user_file)?;
            let user_changed = add_user_level_group(&mut user_config, &user_file)?;
            if user_changed {
                write_config(&user_path, &user_config)?;
            }
            lines.push(format!(
                "{} (user-level): {} ({user_file})",
                display_name(harness),
                if user_changed {
                    "phase hooks installed"
                } else {
                    "phase hooks already installed, no change"
                }
            ));
            data.push(json!({
                "harness": flag_value(harness),
                "file": user_file,
                "changed": user_changed,
                "installed": true,
            }));
        }
    }
    Ok(Report::new(
        "hooks install",
        json!({ "harnesses": data }),
        lines.join("\n"),
    )
    .with_next(vec![args_command("status", args)]))
}

/// `phase hooks uninstall`: owner only, removes the phase entries and nothing else.
fn uninstall(args: &HarnessArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    owner::require_owner("hooks-uninstall", &args_command("uninstall", args))?;
    let root = repo_root(ctx)?;
    let mut lines = Vec::new();
    let mut data = Vec::new();
    for harness in harnesses(args) {
        let file = config_file(harness);
        let path = root.join(file);
        let changed = if path.exists() {
            let mut config = read_config(&path, file)?;
            let removed = remove_managed_entries(&mut config, file)?;
            if removed {
                write_config(&path, &config)?;
            }
            removed
        } else {
            false
        };
        lines.push(format!(
            "{}: {} ({file})",
            display_name(harness),
            if changed {
                "phase hooks removed"
            } else {
                "no phase hooks to remove"
            }
        ));
        data.push(json!({
            "harness": flag_value(harness),
            "file": file,
            "changed": changed,
            "installed": false,
        }));

        if harness == Harness::Antigravity {
            let user_path = antigravity_user_hooks_path()?;
            let user_file = user_path.to_string_lossy().into_owned();
            let user_changed = uninstall_user_level_at(&user_path)?;
            lines.push(format!(
                "{} (user-level): {} ({user_file})",
                display_name(harness),
                if user_changed {
                    "phase hooks removed"
                } else {
                    "no phase hooks to remove"
                }
            ));
            data.push(json!({
                "harness": flag_value(harness),
                "file": user_file,
                "changed": user_changed,
                "installed": false,
            }));
        }
    }
    Ok(Report::new(
        "hooks uninstall",
        json!({ "harnesses": data }),
        lines.join("\n"),
    ))
}

/// `phase hooks status`: whether the guard is installed, and whether the
/// entries phase manages are present in its own file.
fn status(args: &HarnessArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let root = repo_root(ctx)?;
    let mut lines = Vec::new();
    let mut data = Vec::new();
    let mut next = Vec::new();
    for harness in harnesses(args) {
        let file = config_file(harness);
        let installed = hookcheck::is_installed(&root, harness)?;
        let managed = has_managed_entries(&root.join(file), file)?;
        lines.push(format!(
            "{}: guard {} (managed entries {} in {file})",
            display_name(harness),
            if installed {
                "installed"
            } else {
                "not installed"
            },
            if managed { "present" } else { "absent" },
        ));
        let mut needs_install = !installed;
        data.push(json!({
            "harness": flag_value(harness),
            "file": file,
            "installed": installed,
            "managed": managed,
        }));

        if harness == Harness::Antigravity {
            let user_path = antigravity_user_hooks_path()?;
            let user_file = user_path.to_string_lossy().into_owned();
            let user_installed = hookcheck::is_user_level_installed(&user_path)?;
            let user_managed = has_user_level_group(&user_path, &user_file)?;
            lines.push(format!(
                "{} (user-level): guard {} (group `{}` {} in {user_file})",
                display_name(harness),
                if user_installed {
                    "installed"
                } else {
                    "not installed"
                },
                hookcheck::ANTIGRAVITY_USER_GROUP,
                if user_managed { "present" } else { "absent" },
            ));
            if !user_installed {
                needs_install = true;
            }
            data.push(json!({
                "harness": flag_value(harness),
                "file": user_file,
                "installed": user_installed,
                "managed": user_managed,
            }));
        }

        if needs_install {
            next.push(format!(
                "phase hooks install --harness {}",
                flag_value(harness)
            ));
        }
    }
    Ok(Report::new(
        "hooks status",
        json!({ "harnesses": data }),
        lines.join("\n"),
    )
    .with_next(next))
}

/// The command line for a hooks action with the same `--harness` choice.
fn args_command(action: &str, args: &HarnessArgs) -> String {
    let value = match args.harness {
        HarnessChoice::Claude => "claude",
        HarnessChoice::Antigravity => "antigravity",
        HarnessChoice::All => "all",
    };
    format!("phase hooks {action} --harness {value}")
}

/// The config at `path` as JSON; a missing file is an empty object.
///
/// Text that is not a JSON object is a config error, so a hand-written file is
/// never overwritten.
fn read_config(path: &Path, file: &str) -> Result<Value, PhaseError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Value::Object(Map::new()));
        }
        Err(error) => return Err(error.into()),
    };
    if text.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(value @ Value::Object(_)) => Ok(value),
        Ok(_) => Err(shape_error(file, "is not a JSON object")),
        Err(error) => Err(shape_error(file, &format!("is not valid JSON: {error}"))),
    }
}

/// A config error for a file phase refuses to touch.
fn shape_error(file: &str, problem: &str) -> PhaseError {
    PhaseError::config_error(format!("{file} {problem}")).with_hint(format!(
        "Fix {file} by hand, then run the command again; phase does not overwrite it."
    ))
}

/// Writes `config` as pretty JSON with a trailing newline, atomically.
fn write_config(path: &Path, config: &Value) -> Result<(), PhaseError> {
    let mut text = serde_json::to_string_pretty(config).map_err(|error| {
        PhaseError::command_failed(format!("could not serialize the hook config: {error}"))
    })?;
    text.push('\n');
    write_atomic_str(path, &text)
}

/// Does the file at `path` hold any entry marked as managed by phase? A
/// missing file has none; an unreadable shape is a config error.
fn has_managed_entries(path: &Path, file: &str) -> Result<bool, PhaseError> {
    if !path.exists() {
        return Ok(false);
    }
    let config = read_config(path, file)?;
    for event in [PRE_TOOL_USE, SESSION_START] {
        if let Some(entries) = existing_entries(&config, event, file)?
            && entries.iter().any(is_managed)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The two entries phase manages for `harness`, as `(event, entry)`.
fn desired_entries(harness: Harness) -> [(&'static str, Value); 2] {
    let (matcher, guard_command) = match harness {
        Harness::Claude => (CLAUDE_MATCHER, CLAUDE_GUARD_COMMAND),
        Harness::Antigravity => (ANTIGRAVITY_MATCHER, ANTIGRAVITY_GUARD_COMMAND),
    };
    [
        (
            PRE_TOOL_USE,
            json!({
                MANAGED_KEY: MANAGED_VALUE,
                "matcher": matcher,
                "hooks": [{"type": "command", "command": guard_command}],
            }),
        ),
        (
            SESSION_START,
            json!({
                MANAGED_KEY: MANAGED_VALUE,
                "hooks": [{"type": "command", "command": STATUS_COMMAND}],
            }),
        ),
    ]
}

/// Is this hook entry marked as managed by phase?
fn is_managed(entry: &Value) -> bool {
    entry.get(MANAGED_KEY).and_then(Value::as_str) == Some(MANAGED_VALUE)
}

/// The entries of `hooks.<event>` when present. A `hooks` or event value of the
/// wrong type is a config error.
fn existing_entries<'a>(
    config: &'a Value,
    event: &str,
    file: &str,
) -> Result<Option<&'a Vec<Value>>, PhaseError> {
    let Some(hooks) = config.get("hooks") else {
        return Ok(None);
    };
    let Some(hooks) = hooks.as_object() else {
        return Err(shape_error(
            file,
            "has a `hooks` value that is not an object",
        ));
    };
    match hooks.get(event) {
        None => Ok(None),
        Some(Value::Array(entries)) => Ok(Some(entries)),
        Some(_) => Err(shape_error(
            file,
            &format!("has a `hooks.{event}` value that is not a list"),
        )),
    }
}

/// Adds or refreshes the phase entries in `config`. Returns whether anything changed.
///
/// An entry already marked as managed is replaced in place (the first one) and
/// duplicates are dropped; with none, the entry is appended after the existing
/// ones. Entries without the marker are never touched.
fn add_managed_entries(
    config: &mut Value,
    harness: Harness,
    file: &str,
) -> Result<bool, PhaseError> {
    let before = config.clone();
    // Validate the shapes first so a refusal leaves `config` untouched.
    for event in [PRE_TOOL_USE, SESSION_START] {
        existing_entries(config, event, file)?;
    }
    let Some(root) = config.as_object_mut() else {
        return Err(shape_error(file, "is not a JSON object"));
    };
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(hooks) = hooks.as_object_mut() else {
        return Err(shape_error(
            file,
            "has a `hooks` value that is not an object",
        ));
    };
    for (event, entry) in desired_entries(harness) {
        let list = hooks
            .entry(event)
            .or_insert_with(|| Value::Array(Vec::new()));
        let Some(list) = list.as_array_mut() else {
            return Err(shape_error(
                file,
                &format!("has a `hooks.{event}` value that is not a list"),
            ));
        };
        merge_entry(list, entry);
    }
    Ok(*config != before)
}

/// Puts `entry` into `list` in place of the managed entries, or at the end.
fn merge_entry(list: &mut Vec<Value>, entry: Value) {
    let mut placed = false;
    let mut merged = Vec::with_capacity(list.len() + 1);
    for existing in list.drain(..) {
        if is_managed(&existing) {
            if !placed {
                merged.push(entry.clone());
                placed = true;
            }
        } else {
            merged.push(existing);
        }
    }
    if !placed {
        merged.push(entry);
    }
    *list = merged;
}

/// Removes every phase-managed entry from `config`, and the event lists and the
/// `hooks` object that this leaves empty. Returns whether anything was removed.
fn remove_managed_entries(config: &mut Value, file: &str) -> Result<bool, PhaseError> {
    for event in [PRE_TOOL_USE, SESSION_START] {
        existing_entries(config, event, file)?;
    }
    let Some(hooks) = config.get_mut("hooks").and_then(Value::as_object_mut) else {
        return Ok(false);
    };
    let mut removed = false;
    for event in [PRE_TOOL_USE, SESSION_START] {
        let Some(list) = hooks.get_mut(event).and_then(Value::as_array_mut) else {
            continue;
        };
        let before = list.len();
        list.retain(|entry| !is_managed(entry));
        if list.len() != before {
            removed = true;
            if list.is_empty() {
                hooks.remove(event);
            }
        }
    }
    if removed
        && hooks.is_empty()
        && let Some(root) = config.as_object_mut()
    {
        root.remove("hooks");
    }
    Ok(removed)
}

/// The named `"phase"` group phase writes into the user-level Antigravity hooks
/// file (DEC-022): `PreToolUse` only, no `SessionStart`.
fn desired_user_level_group() -> Value {
    json!({
        PRE_TOOL_USE: [{
            "matcher": ANTIGRAVITY_MATCHER,
            "hooks": [{
                "type": "command",
                "command": ANTIGRAVITY_GUARD_COMMAND,
                "timeout": USER_LEVEL_HOOK_TIMEOUT,
            }],
        }],
    })
}

/// Does the user-level Antigravity hooks file at `path` contain the top-level
/// `"phase"` group? A missing file returns `Ok(false)`.
fn has_user_level_group(path: &Path, file: &str) -> Result<bool, PhaseError> {
    if !path.exists() {
        return Ok(false);
    }
    let config = read_config(path, file)?;
    Ok(config
        .as_object()
        .is_some_and(|root| root.contains_key(hookcheck::ANTIGRAVITY_USER_GROUP)))
}

/// Sets the top-level `"phase"` group in the user-level Antigravity hooks
/// object, leaving every other top-level key untouched. Returns whether
/// anything changed.
fn add_user_level_group(config: &mut Value, file: &str) -> Result<bool, PhaseError> {
    let Some(root) = config.as_object_mut() else {
        return Err(shape_error(file, "is not a JSON object"));
    };
    let desired = desired_user_level_group();
    if root.get(hookcheck::ANTIGRAVITY_USER_GROUP) == Some(&desired) {
        return Ok(false);
    }
    root.insert(hookcheck::ANTIGRAVITY_USER_GROUP.to_string(), desired);
    Ok(true)
}

/// Removes only the top-level `"phase"` group from the user-level Antigravity
/// hooks file at `path`, leaving the file on disk (even if it becomes `{}`).
/// Returns `Ok(true)` if the `"phase"` group was present and removed.
pub fn uninstall_user_level_at(path: &Path) -> Result<bool, PhaseError> {
    if !path.exists() {
        return Ok(false);
    }
    let file = path.to_string_lossy().into_owned();
    let mut user_config = read_config(path, &file)?;
    let removed = remove_user_level_group(&mut user_config, &file)?;
    if removed {
        write_config(path, &user_config)?;
    }
    Ok(removed)
}

/// Removes only the top-level `"phase"` group from the user-level Antigravity
/// hooks object, leaving every other key intact. Returns whether it was present.
fn remove_user_level_group(config: &mut Value, file: &str) -> Result<bool, PhaseError> {
    let Some(root) = config.as_object_mut() else {
        return Err(shape_error(file, "is not a JSON object"));
    };
    Ok(root.remove(hookcheck::ANTIGRAVITY_USER_GROUP).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = ".claude/settings.json";

    fn todo_settings() -> Value {
        json!({
            "model": "opus",
            "hooks": {
                "PreToolUse": [
                    {"matcher": "Bash", "hooks": [{"type": "command", "command": "todo guard"}]}
                ],
                "SessionStart": [
                    {"hooks": [{"type": "command", "command": "dossier status"}]}
                ]
            }
        })
    }

    #[test]
    fn install_into_an_empty_object_adds_both_events() {
        let mut config = json!({});
        assert!(add_managed_entries(&mut config, Harness::Claude, FILE).unwrap());
        let pre = &config["hooks"]["PreToolUse"][0];
        assert_eq!(pre["_managed_by"], "phase");
        assert_eq!(pre["matcher"], CLAUDE_MATCHER);
        assert_eq!(pre["hooks"][0]["command"], "phase guard");
        let start = &config["hooks"]["SessionStart"][0];
        assert_eq!(start["_managed_by"], "phase");
        assert_eq!(start["hooks"][0]["command"], "phase status");
    }

    #[test]
    fn install_twice_changes_nothing_the_second_time() {
        let mut config = todo_settings();
        assert!(add_managed_entries(&mut config, Harness::Claude, FILE).unwrap());
        let once = config.clone();
        assert!(!add_managed_entries(&mut config, Harness::Claude, FILE).unwrap());
        assert_eq!(config, once);
    }

    #[test]
    fn install_keeps_existing_hooks_and_other_keys() {
        let mut config = todo_settings();
        add_managed_entries(&mut config, Harness::Claude, FILE).unwrap();
        assert_eq!(config["model"], "opus");
        assert_eq!(
            config["hooks"]["PreToolUse"][0],
            todo_settings()["hooks"]["PreToolUse"][0]
        );
        assert_eq!(config["hooks"]["PreToolUse"].as_array().unwrap().len(), 2);
        assert_eq!(config["hooks"]["SessionStart"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn install_replaces_a_stale_managed_entry_in_place() {
        let mut config = json!({"hooks": {"PreToolUse": [
            {"_managed_by": "phase", "matcher": "Bash", "hooks": []},
            {"matcher": "Edit", "hooks": [{"type": "command", "command": "echo hi"}]},
            {"_managed_by": "phase", "matcher": "Write", "hooks": []}
        ]}});
        assert!(add_managed_entries(&mut config, Harness::Claude, FILE).unwrap());
        let list = config["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["matcher"], CLAUDE_MATCHER);
        assert_eq!(list[1]["hooks"][0]["command"], "echo hi");
    }

    #[test]
    fn antigravity_guard_names_its_harness() {
        let mut config = json!({});
        add_managed_entries(&mut config, Harness::Antigravity, ".agents/hooks.json").unwrap();
        let pre = &config["hooks"]["PreToolUse"][0];
        assert_eq!(
            pre["hooks"][0]["command"],
            "phase guard --harness antigravity"
        );
        assert_eq!(pre["matcher"], ANTIGRAVITY_MATCHER);
    }

    #[test]
    fn wrong_shapes_are_refused_and_leave_the_config_untouched() {
        for bad in [
            json!({"hooks": []}),
            json!({"hooks": {"PreToolUse": {}}}),
            json!({"hooks": {"SessionStart": "x"}}),
        ] {
            let mut config = bad.clone();
            let error = add_managed_entries(&mut config, Harness::Claude, FILE).unwrap_err();
            assert_eq!(error.code(), "config_error");
            assert_eq!(config, bad);
        }
    }

    #[test]
    fn remove_takes_only_managed_entries_and_tidies_empties() {
        let mut config = json!({});
        add_managed_entries(&mut config, Harness::Claude, FILE).unwrap();
        assert!(remove_managed_entries(&mut config, FILE).unwrap());
        assert_eq!(config, json!({}));

        let mut config = todo_settings();
        add_managed_entries(&mut config, Harness::Claude, FILE).unwrap();
        assert!(remove_managed_entries(&mut config, FILE).unwrap());
        assert_eq!(config, todo_settings());
        assert!(!remove_managed_entries(&mut config, FILE).unwrap());
    }

    #[test]
    fn the_installed_entries_satisfy_the_guard_check() {
        let dir = tempfile::tempdir().unwrap();
        for harness in [Harness::Claude, Harness::Antigravity] {
            let file = config_file(harness);
            let mut config = json!({});
            add_managed_entries(&mut config, harness, file).unwrap();
            write_config(&dir.path().join(file), &config).unwrap();
            assert!(hookcheck::is_installed(dir.path(), harness).unwrap());
        }
    }

    #[test]
    fn read_config_refuses_invalid_json_and_non_objects() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, "{ not json").unwrap();
        assert_eq!(read_config(&path, FILE).unwrap_err().code(), "config_error");
        fs::write(&path, "[]").unwrap();
        assert_eq!(read_config(&path, FILE).unwrap_err().code(), "config_error");
        fs::write(&path, "  \n").unwrap();
        assert_eq!(read_config(&path, FILE).unwrap(), json!({}));
        assert_eq!(
            read_config(&dir.path().join("missing.json"), FILE).unwrap(),
            json!({})
        );
    }

    #[test]
    fn user_level_group_install_keeps_other_groups_and_is_idempotent() {
        let orca_status = json!({
            "PostToolUse": [{"matcher": "*", "hooks": [{"type": "command", "command": "orca status"}]}]
        });
        let mut config = json!({ "orca-status": orca_status });
        assert!(add_user_level_group(&mut config, "hooks.json").unwrap());
        assert_eq!(config["orca-status"], orca_status);
        let phase_group = &config["phase"];
        assert!(phase_group.get("SessionStart").is_none());
        let pre = &phase_group["PreToolUse"][0];
        assert_eq!(pre["matcher"], ANTIGRAVITY_MATCHER);
        assert_eq!(
            pre["hooks"][0]["command"],
            "phase guard --harness antigravity"
        );
        assert_eq!(pre["hooks"][0]["timeout"], 30);

        // Idempotent on second call.
        let once = config.clone();
        assert!(!add_user_level_group(&mut config, "hooks.json").unwrap());
        assert_eq!(config, once);

        // Satisfies hookcheck::is_user_level_installed.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hooks.json");
        write_config(&path, &config).unwrap();
        assert!(hookcheck::is_user_level_installed(&path).unwrap());

        // Uninstall removes only "phase", keeping "orca-status".
        assert!(remove_user_level_group(&mut config, "hooks.json").unwrap());
        assert_eq!(config, json!({ "orca-status": orca_status }));
        assert!(!remove_user_level_group(&mut config, "hooks.json").unwrap());
    }

    #[test]
    fn user_level_group_remove_leaves_empty_object() {
        let mut config = json!({});
        assert!(add_user_level_group(&mut config, "hooks.json").unwrap());
        assert!(remove_user_level_group(&mut config, "hooks.json").unwrap());
        assert_eq!(config, json!({}));
    }
}
