//! Shared helpers of the `guard_rules_*` tests.

#![allow(dead_code)]

use phase::config::{CompiledConfig, PhaseConfig};
use phase::guard::parse::{EditContent, HookAction};
use phase::guard::rules::{Decision, evaluate, is_live_edit_allowed};
use phase::state::{CycleState, PhaseKind, Stamp, StampOutcome};
use std::path::PathBuf;

// ---- fixtures ----

/// The repository root the tests measure edit paths from.
pub fn root() -> PathBuf {
    PathBuf::from(if cfg!(windows) {
        "C:/Project/phase"
    } else {
        "/Project/phase"
    })
}

/// A path inside the test repository, written with forward slashes.
pub fn inside(relative: &str) -> String {
    format!("{}/{relative}", root().display())
}

/// A sibling directory of the repository: outside it, though the text starts alike.
pub fn outside() -> String {
    format!("{}-other/TODO.md", root().display())
}

pub fn base() -> PhaseConfig {
    PhaseConfig {
        live_check_cmd: "cargo run -- --help".to_string(),
        ..PhaseConfig::default()
    }
}

/// The Rust preset with the default allowlist.
pub fn rust_config() -> CompiledConfig {
    compiled(PhaseConfig {
        presets: vec!["rust".to_string()],
        ..base()
    })
}

pub fn compiled(raw: PhaseConfig) -> CompiledConfig {
    CompiledConfig::compile(raw).expect("test configuration compiles")
}

pub fn stamp(outcome: StampOutcome) -> Stamp {
    Stamp {
        sha: "0123456789abcdef0123456789abcdef01234567".to_string(),
        at: "2026-12-15T10:00:00+00:00".to_string(),
        command: "cargo test".to_string(),
        exit_code: match outcome {
            StampOutcome::Pass => 0,
            StampOutcome::Fail => 1,
        },
        outcome,
    }
}

pub fn state_with(test_stamp: Option<Stamp>) -> CycleState {
    CycleState {
        test_stamp,
        ..CycleState::default()
    }
}

pub fn shell(command: &str) -> HookAction {
    HookAction::ShellCommand {
        tool: "Bash".to_string(),
        command: command.to_string(),
    }
}

pub fn edit(path: &str) -> HookAction {
    HookAction::FileEdit {
        tool: "Edit".to_string(),
        path: path.to_string(),
        edit: EditContent::Unknown,
    }
}

pub fn subagent() -> HookAction {
    HookAction::SpawnSubagent {
        tool: "Agent".to_string(),
        prompt: "write the tests".to_string(),
        description: "tests".to_string(),
        subagent_type: None,
        model: None,
        effort: None,
    }
}

pub fn other() -> HookAction {
    HookAction::Other {
        tool: "Read".to_string(),
    }
}

pub fn decide(action: &HookAction, phase: PhaseKind, state: &CycleState, fresh: bool) -> Decision {
    evaluate(action, phase, &rust_config(), state, fresh, &root())
}

pub fn blocked(decision: &Decision) -> bool {
    matches!(decision, Decision::Block { .. })
}

pub fn reason(decision: &Decision) -> &str {
    match decision {
        Decision::Block { reason, .. } => reason.as_str(),
        Decision::Allow => "",
    }
}

pub fn allowlisted(path: &str, allowlist: &[&str]) -> bool {
    let list: Vec<String> = allowlist.iter().map(ToString::to_string).collect();
    is_live_edit_allowed(path, &root(), &list)
}

// ---- patterns match where a command starts (T-054) ----

pub fn code_blocks(command: &str) -> bool {
    blocked(&decide(
        &shell(command),
        PhaseKind::Code,
        &CycleState::default(),
        false,
    ))
}

// ---- short refusals and phase-advance hint (T-309) ----

pub fn hint(decision: &Decision) -> &str {
    match decision {
        Decision::Block { hint, .. } => hint.as_str(),
        Decision::Allow => "",
    }
}

// ---- allowed_in_code: exact commands that may run in CODE (DEC-048) ----

pub const GENERATOR: &str = "cargo test -p zephium-desktop --locked export_typescript_bindings";

pub fn config_allowing_generator() -> CompiledConfig {
    compiled(PhaseConfig {
        presets: vec!["rust".to_string()],
        allowed_in_code: vec![GENERATOR.to_string()],
        ..base()
    })
}

pub fn code_decision(tool: &str, command: &str) -> Decision {
    let action = HookAction::ShellCommand {
        tool: tool.to_string(),
        command: command.to_string(),
    };
    evaluate(
        &action,
        PhaseKind::Code,
        &config_allowing_generator(),
        &CycleState::default(),
        false,
        &root(),
    )
}
