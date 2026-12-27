//! Shared helpers of the `guard_parse_*` tests.

#![allow(dead_code)]

use phase::guard::parse::{HookAction, parse_hook_action};

pub fn parse(value: serde_json::Value) -> HookAction {
    parse_hook_action(&value.to_string())
}

pub fn s(text: &str) -> String {
    text.to_owned()
}

pub fn other(tool: &str) -> HookAction {
    HookAction::Other { tool: s(tool) }
}
