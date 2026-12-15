//! PreToolUse payload parser (T-020).
//!
//! Turns the JSON a harness writes to a hook's stdin into one [`HookAction`]
//! that the guard rules (T-021) and protection rules (T-038) can match on.
//! Two harnesses are understood:
//!
//! * Claude Code: `tool_name` plus `tool_input.command`, `file_path`,
//!   `notebook_path`, `old_string`, `new_string`, `content`, `edits[]`,
//!   `new_source`, and for `Agent`/`Task` the `prompt`, `description`,
//!   `subagent_type`, `model` and `effort` fields.
//! * Antigravity (documented hook contract): `toolCall.name` plus
//!   `toolCall.args` (`CommandLine`, `Path`, `TargetFile` and the edit content
//!   fields `TargetContent`, `ReplacementContent`, `ReplacementChunks[]`,
//!   `CodeContent`, `Content`), with root `cwd`.
//!
//! Every key is matched ignoring case, underscores and dashes: `CommandLine`,
//! `command_line` and `commandLine` are the same key, and so are `toolCall`,
//! `tool_call` and `ToolCall`.
//!
//! Parsing never fails. Empty input, invalid JSON, a non-object payload or an
//! unknown tool all produce [`HookAction::Other`], so the guard can fail open
//! (DEC-009) without special cases.

use serde_json::{Map, Value};

/// What an edit tool does to the file content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditContent {
    /// Text replacement. A multi-edit joins every old and every new fragment
    /// with `\n`, in order, so substring checks still see all of them.
    Replace { old: String, new: String },
    /// The whole file (or notebook cell source) is replaced by `content`.
    Write { content: String },
    /// The payload carried no recognizable edit content.
    Unknown,
}

/// One tool call, reduced to the parts the guard cares about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookAction {
    /// A shell tool: Bash, PowerShell, run_command and similar.
    ShellCommand { tool: String, command: String },
    /// A file edit tool: Edit, Write, MultiEdit, NotebookEdit, edit_file, ...
    /// `path` is empty when the payload names no file.
    FileEdit {
        tool: String,
        path: String,
        edit: EditContent,
    },
    /// A subagent launch: Agent or Task. Missing text fields are empty.
    SpawnSubagent {
        tool: String,
        prompt: String,
        description: String,
        subagent_type: Option<String>,
        model: Option<String>,
        effort: Option<String>,
    },
    /// Any other tool, or a payload that could not be understood (`tool` is
    /// empty then).
    Other { tool: String },
}

impl HookAction {
    /// The tool name as the harness sent it (empty when unknown).
    #[must_use]
    pub fn tool(&self) -> &str {
        match self {
            Self::ShellCommand { tool, .. }
            | Self::FileEdit { tool, .. }
            | Self::SpawnSubagent { tool, .. }
            | Self::Other { tool } => tool,
        }
    }
}

/// A parsed hook payload: the action plus the working directory the harness
/// reported (`cwd`), which the guard needs to find the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookInput {
    pub action: HookAction,
    pub cwd: Option<String>,
}

// Normalized names (lowercase, no `_` or `-`); see `key_matches`.
const TOOL_CALL_KEYS: &[&str] = &["toolcall"];
const TOOL_CALL_NAME_KEYS: &[&str] = &["name"];
const TOOL_CALL_ARGS_KEYS: &[&str] = &["args"];
const TOOL_NAME_KEYS: &[&str] = &["toolname", "tool"];
const TOOL_INPUT_KEYS: &[&str] = &["toolinput", "input", "toolargs", "arguments"];
const CWD_KEYS: &[&str] = &["cwd", "workingdirectory"];

const SHELL_TOOLS: &[&str] = &[
    "bash",
    "powershell",
    "runcommand",
    "shell",
    "runshellcommand",
    "runterminalcommand",
    "executecommand",
];
const EDIT_TOOLS: &[&str] = &[
    "edit",
    "write",
    "multiedit",
    "notebookedit",
    "editfile",
    "writefile",
    "createfile",
    "writetofile",
    "replacefilecontent",
    "multireplacefilecontent",
    "strreplaceeditor",
];
const SUBAGENT_TOOLS: &[&str] = &["agent", "task"];

const COMMAND_KEYS: &[&str] = &["command", "commandline", "cmd"];
const PATH_KEYS: &[&str] = &[
    "filepath",
    "notebookpath",
    "targetfile",
    "path",
    "absolutepath",
];
const OLD_KEYS: &[&str] = &[
    "oldstring",
    "oldstr",
    "oldtext",
    "oldcontent",
    "targetcontent",
    "target",
];
const NEW_KEYS: &[&str] = &[
    "newstring",
    "newstr",
    "newtext",
    "newcontent",
    "replacementcontent",
    "replacement",
];
const CONTENT_KEYS: &[&str] = &[
    "content",
    "contents",
    "filecontent",
    "codecontent",
    "newsource",
];
const EDIT_LIST_KEYS: &[&str] = &["edits", "replacementchunks", "chunks"];

const PROMPT_KEYS: &[&str] = &["prompt"];
const DESCRIPTION_KEYS: &[&str] = &["description"];
const SUBAGENT_TYPE_KEYS: &[&str] = &["subagenttype"];
const MODEL_KEYS: &[&str] = &["model"];
const EFFORT_KEYS: &[&str] = &["effort", "reasoningeffort"];

/// Parse a PreToolUse payload into a [`HookAction`]. Never fails.
#[must_use]
pub fn parse_hook_action(input: &str) -> HookAction {
    parse_hook_input(input).action
}

/// Parse a PreToolUse payload into a [`HookInput`]. Never fails.
#[must_use]
pub fn parse_hook_input(input: &str) -> HookInput {
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(input) else {
        return HookInput {
            action: HookAction::Other {
                tool: String::new(),
            },
            cwd: None,
        };
    };
    let cwd = get_str(&root, CWD_KEYS);
    let (tool, tool_input) = if let Some(Value::Object(tool_call)) = get(&root, TOOL_CALL_KEYS) {
        let tool = get_str(tool_call, TOOL_CALL_NAME_KEYS).unwrap_or_default();
        let tool_input = parse_input_object(get(tool_call, TOOL_CALL_ARGS_KEYS));
        (tool, tool_input)
    } else {
        let tool = get_str(&root, TOOL_NAME_KEYS).unwrap_or_default();
        // tool_input is normally an object; tolerate a JSON string holding one.
        let tool_input = parse_input_object(get(&root, TOOL_INPUT_KEYS));
        (tool, tool_input)
    };
    HookInput {
        action: classify(tool, &tool_input),
        cwd,
    }
}

fn parse_input_object(value: Option<&Value>) -> Map<String, Value> {
    match value {
        Some(Value::Object(map)) => map.clone(),
        Some(Value::String(text)) => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        },
        _ => Map::new(),
    }
}

fn classify(tool: String, input: &Map<String, Value>) -> HookAction {
    if tool_in(&tool, SHELL_TOOLS) {
        let command = get_str(input, COMMAND_KEYS).unwrap_or_default();
        HookAction::ShellCommand { tool, command }
    } else if tool_in(&tool, EDIT_TOOLS) {
        let path = get_str(input, PATH_KEYS).unwrap_or_default();
        let edit = edit_content(input);
        HookAction::FileEdit { tool, path, edit }
    } else if tool_in(&tool, SUBAGENT_TOOLS) {
        HookAction::SpawnSubagent {
            prompt: get_str(input, PROMPT_KEYS).unwrap_or_default(),
            description: get_str(input, DESCRIPTION_KEYS).unwrap_or_default(),
            subagent_type: get_str(input, SUBAGENT_TYPE_KEYS),
            model: get_str(input, MODEL_KEYS),
            effort: get_str(input, EFFORT_KEYS),
            tool,
        }
    } else {
        HookAction::Other { tool }
    }
}

fn edit_content(input: &Map<String, Value>) -> EditContent {
    // MultiEdit `edits[]` and Antigravity `ReplacementChunks[]`.
    if let Some(Value::Array(items)) = get(input, EDIT_LIST_KEYS) {
        let mut olds = Vec::new();
        let mut news = Vec::new();
        for item in items {
            if let Value::Object(entry) = item {
                let old = get_str(entry, OLD_KEYS);
                let new = get_str(entry, NEW_KEYS);
                if old.is_some() || new.is_some() {
                    olds.push(old.unwrap_or_default());
                    news.push(new.unwrap_or_default());
                }
            }
        }
        if !olds.is_empty() {
            return EditContent::Replace {
                old: olds.join("\n"),
                new: news.join("\n"),
            };
        }
    }
    let old = get_str(input, OLD_KEYS);
    let new = get_str(input, NEW_KEYS);
    if old.is_some() || new.is_some() {
        return EditContent::Replace {
            old: old.unwrap_or_default(),
            new: new.unwrap_or_default(),
        };
    }
    match get_str(input, CONTENT_KEYS) {
        Some(content) => EditContent::Write { content },
        None => EditContent::Unknown,
    }
}

/// Does `key` equal `normalized` once case, `_` and `-` are ignored?
fn key_matches(key: &str, normalized: &str) -> bool {
    key.chars()
        .filter(|c| *c != '_' && *c != '-')
        .flat_map(char::to_lowercase)
        .eq(normalized.chars())
}

fn tool_in(tool: &str, names: &[&str]) -> bool {
    names.iter().any(|name| key_matches(tool, name))
}

/// First value found under any of `names`, trying the names in order.
fn get<'a>(map: &'a Map<String, Value>, names: &[&str]) -> Option<&'a Value> {
    names.iter().find_map(|name| {
        map.iter()
            .find(|(key, _)| key_matches(key, name))
            .map(|(_, value)| value)
    })
}

/// First string value found under any of `names`; non-string values are skipped.
fn get_str(map: &Map<String, Value>, names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        map.iter()
            .find(|(key, value)| key_matches(key, name) && value.is_string())
            .and_then(|(_, value)| value.as_str())
            .map(str::to_owned)
    })
}
