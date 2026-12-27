#[path = "support/guard_parse.rs"]
mod support;

use phase::guard::parse::{EditContent, HookAction};
use serde_json::json;
use support::*;

// ---- file edit tools ----

#[test]
fn claude_edit_is_replace() {
    let action = parse(json!({
        "tool_name": "Edit",
        "tool_input": {
            "file_path": "src/main.rs",
            "old_string": "fn a()",
            "new_string": "fn b()",
            "replace_all": false
        }
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("Edit"),
            path: s("src/main.rs"),
            edit: EditContent::Replace {
                old: s("fn a()"),
                new: s("fn b()")
            }
        }
    );
}

#[test]
fn claude_write_is_write() {
    let action = parse(json!({
        "tool_name": "Write",
        "tool_input": {"file_path": "/repo/phase.toml", "content": "[phase]\n"}
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("Write"),
            path: s("/repo/phase.toml"),
            edit: EditContent::Write {
                content: s("[phase]\n")
            }
        }
    );
}

#[test]
fn claude_multi_edit_joins_fragments_in_order() {
    let action = parse(json!({
        "tool_name": "MultiEdit",
        "tool_input": {
            "file_path": ".claude/settings.json",
            "edits": [
                {"old_string": "one", "new_string": "uno"},
                {"old_string": "two", "new_string": "dos", "replace_all": true}
            ]
        }
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("MultiEdit"),
            path: s(".claude/settings.json"),
            edit: EditContent::Replace {
                old: s("one\ntwo"),
                new: s("uno\ndos")
            }
        }
    );
}

#[test]
fn multi_edit_without_usable_edits_is_unknown() {
    let action = parse(json!({
        "tool_name": "MultiEdit",
        "tool_input": {"file_path": "a.txt", "edits": [1, "x", {}]}
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("MultiEdit"),
            path: s("a.txt"),
            edit: EditContent::Unknown
        }
    );
}

#[test]
fn claude_notebook_edit_uses_notebook_path_and_new_source() {
    let action = parse(json!({
        "tool_name": "NotebookEdit",
        "tool_input": {
            "notebook_path": "/repo/a.ipynb",
            "cell_id": "c1",
            "new_source": "print(1)",
            "edit_mode": "replace"
        }
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("NotebookEdit"),
            path: s("/repo/a.ipynb"),
            edit: EditContent::Write {
                content: s("print(1)")
            }
        }
    );
}

#[test]
fn notebook_delete_without_source_is_unknown_edit() {
    let action = parse(json!({
        "tool_name": "NotebookEdit",
        "tool_input": {"notebook_path": "a.ipynb", "cell_id": "c1", "edit_mode": "delete"}
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("NotebookEdit"),
            path: s("a.ipynb"),
            edit: EditContent::Unknown
        }
    );
}

#[test]
fn antigravity_edit_file_uses_target_file_and_replace_fields() {
    let action = parse(json!({
        "tool_name": "edit_file",
        "tool_input": {
            "TargetFile": "C:\\repo\\.agents\\hooks.json",
            "TargetContent": "old text",
            "ReplacementContent": "new text"
        }
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("edit_file"),
            path: s("C:\\repo\\.agents\\hooks.json"),
            edit: EditContent::Replace {
                old: s("old text"),
                new: s("new text")
            }
        }
    );
}

#[test]
fn antigravity_edit_file_accepts_target_and_replacement() {
    let action = parse(json!({
        "tool_name": "edit_file",
        "tool_input": {
            "TargetFile": "C:\\repo\\src\\lib.rs",
            "Target": "old text",
            "Replacement": "new text"
        }
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("edit_file"),
            path: s("C:\\repo\\src\\lib.rs"),
            edit: EditContent::Replace {
                old: s("old text"),
                new: s("new text")
            }
        }
    );
}

#[test]
fn target_replacement_accept_case_variants_and_keep_target_file_as_path() {
    for (old_key, new_key) in [("target", "replacement"), ("TARGET", "Replacement")] {
        let action = parse(json!({
            "tool_name": "edit_file",
            "tool_input": {"TargetFile": "a.rs", old_key: "x", new_key: "y"}
        }));
        assert_eq!(
            action,
            HookAction::FileEdit {
                tool: s("edit_file"),
                path: s("a.rs"),
                edit: EditContent::Replace {
                    old: s("x"),
                    new: s("y")
                }
            },
            "keys {old_key}/{new_key}"
        );
    }
}

#[test]
fn target_replacement_work_inside_chunks() {
    let action = parse(json!({
        "tool_name": "multi_replace_file_content",
        "tool_input": {
            "TargetFile": "a.rs",
            "ReplacementChunks": [
                {"Target": "a", "Replacement": "b"},
                {"Target": "c", "Replacement": "d"}
            ]
        }
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("multi_replace_file_content"),
            path: s("a.rs"),
            edit: EditContent::Replace {
                old: s("a\nc"),
                new: s("b\nd")
            }
        }
    );
}

#[test]
fn antigravity_edit_file_accepts_snake_case_old_new() {
    let action = parse(json!({
        "tool_name": "edit_file",
        "tool_input": {"path": "a.rs", "old_string": "x", "new_string": "y"}
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("edit_file"),
            path: s("a.rs"),
            edit: EditContent::Replace {
                old: s("x"),
                new: s("y")
            }
        }
    );
}

#[test]
fn antigravity_write_file_uses_path_and_content() {
    let action = parse(json!({
        "tool_name": "write_file",
        "tool_input": {"Path": "src/new.rs", "Content": "fn main() {}"}
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("write_file"),
            path: s("src/new.rs"),
            edit: EditContent::Write {
                content: s("fn main() {}")
            }
        }
    );
}

#[test]
fn antigravity_write_to_file_reads_code_content() {
    let action = parse(json!({
        "tool_name": "write_to_file",
        "tool_input": {"TargetFile": "src/x.rs", "CodeContent": "let a = 1;"}
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("write_to_file"),
            path: s("src/x.rs"),
            edit: EditContent::Write {
                content: s("let a = 1;")
            }
        }
    );
}

#[test]
fn antigravity_multi_replace_reads_replacement_chunks() {
    let action = parse(json!({
        "tool_name": "multi_replace_file_content",
        "tool_input": {
            "TargetFile": "a.rs",
            "ReplacementChunks": [
                {"TargetContent": "a", "ReplacementContent": "b"},
                {"TargetContent": "c", "ReplacementContent": "d"}
            ]
        }
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("multi_replace_file_content"),
            path: s("a.rs"),
            edit: EditContent::Replace {
                old: s("a\nc"),
                new: s("b\nd")
            }
        }
    );
}

#[test]
fn edit_without_path_or_content_is_unknown_with_empty_path() {
    let action = parse(json!({"tool_name": "Write", "tool_input": {}}));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("Write"),
            path: String::new(),
            edit: EditContent::Unknown
        }
    );
}

#[test]
fn edit_with_only_new_string_is_replace_with_empty_old() {
    let action = parse(json!({
        "tool_name": "Edit",
        "tool_input": {"file_path": "a", "new_string": "z"}
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("Edit"),
            path: s("a"),
            edit: EditContent::Replace {
                old: String::new(),
                new: s("z")
            }
        }
    );
}

#[test]
fn file_path_wins_over_path_when_both_present() {
    let action = parse(json!({
        "tool_name": "Write",
        "tool_input": {"path": "second", "file_path": "first", "content": ""}
    }));
    assert_eq!(
        action,
        HookAction::FileEdit {
            tool: s("Write"),
            path: s("first"),
            edit: EditContent::Write {
                content: String::new()
            }
        }
    );
}
