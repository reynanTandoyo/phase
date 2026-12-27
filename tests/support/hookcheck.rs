//! Shared helpers of the `hookcheck_*` tests.

#![allow(dead_code)]

use phase::guard::parse::EditContent;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

/// Settings whose only hook is the guard, written as nested entries.
pub fn nested_guard() -> Value {
    json!({"hooks": {"PreToolUse": [{
        "matcher": "Bash|Edit|Write",
        "hooks": [{"type": "command", "command": "phase guard"}]
    }]}})
}

/// Settings whose only hook is the guard, written as a flat entry.
pub fn flat_guard() -> Value {
    json!({"hooks": {"PreToolUse": [{"matcher": "*", "command": "phase guard"}]}})
}

/// Settings with a PreToolUse hook that is not the guard.
pub fn other_hook() -> Value {
    json!({"hooks": {"PreToolUse": [{
        "matcher": "Bash",
        "hooks": [{"type": "command", "command": "echo logged"}]
    }]}})
}

pub fn write_file(repo: &Path, rel: &str, text: &str) {
    let path = repo.join(rel);
    let parent = path.parent().expect("file path has a parent");
    fs::create_dir_all(parent).expect("create config directory");
    fs::write(path, text).expect("write config file");
}

pub fn write_json(repo: &Path, rel: &str, value: &Value) {
    write_file(repo, rel, &value.to_string());
}

pub fn replace(old: &str, new: &str) -> EditContent {
    EditContent::Replace {
        old: old.to_owned(),
        new: new.to_owned(),
    }
}

pub fn write(content: &str) -> EditContent {
    EditContent::Write {
        content: content.to_owned(),
    }
}
