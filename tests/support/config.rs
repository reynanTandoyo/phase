//! Shared helpers of the `config_*` tests.

#![allow(dead_code)]

use phase::config::{CompiledConfig, TestStage};
use phase::error::{EXIT_USAGE, PhaseError};
use std::fs;
use std::path::Path;

/// The smallest valid configuration: only the required key.
pub const MINIMAL: &str = "live_check_cmd = \"cargo run -- --help\"\n";

pub fn compile(text: &str) -> Result<CompiledConfig, PhaseError> {
    CompiledConfig::from_toml(text, "phase.toml")
}

pub fn ok(text: &str) -> CompiledConfig {
    compile(text).expect("config should be valid")
}

/// The message of the error for an invalid config; also checks it is a
/// configuration error with exit code 2.
pub fn failure(text: &str) -> String {
    let error = compile(text).expect_err("config should be invalid");
    assert_config_error(&error);
    error.to_string()
}

pub fn assert_config_error(error: &PhaseError) {
    assert_eq!(error.code(), "config_error", "{error}");
    assert_eq!(error.exit_code(), EXIT_USAGE, "{error}");
}

pub fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(ToString::to_string).collect()
}

pub fn patterns(regexes: &[regex::Regex]) -> Vec<&str> {
    regexes.iter().map(regex::Regex::as_str).collect()
}

// ------------------------------------------------------------------- agents

pub const AGENTS_TABLES: &str = r#"
live_check_cmd = "x"

[agents]
enforce = false

[[agents.levels.1]]
runner = "claude"
model = "claude-haiku-5-5"
effort = "high"

[[agents.levels.2]]
runner = "claude"
model = "claude-sonnet-5-5"
effort = "medium"

[[agents.levels.2]]
runner = "antigravity"
model = "gemini-4-neon"
effort = "low"

[[agents.levels.4]]
runner = "claude"
model = "claude-fable-5-2"
effort = "max"
"#;

// ------------------------------------------------- effective_clean_cmd_in

/// Writes an empty `Cargo.toml` at `root/relative`, creating its folders.
pub fn manifest(root: &Path, relative: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().expect("a parent folder")).expect("mkdir");
    fs::write(path, "").expect("write Cargo.toml");
}

// ------------------------------------------------------------ test_stages (DEC-064)

/// Two valid `[[test_stages]]` tables after the minimal config.
pub fn with_stages(stages: &str) -> String {
    format!("{MINIMAL}test_cmd = \"cargo test\"\n{stages}")
}

pub const TWO_STAGES: &str = "[[test_stages]]\nname = \"quick\"\ncmd = \"cargo fmt --check\"\n\n[[test_stages]]\nname = \"unit-tests_2\"\ncmd = \"cargo test --lib\"\n";

// ------------------------------------------------------------ test_stages are accepted by the owner (DEC-064)

pub fn stage(name: &str, cmd: &str) -> TestStage {
    TestStage {
        name: name.to_owned(),
        cmd: cmd.to_owned(),
    }
}
