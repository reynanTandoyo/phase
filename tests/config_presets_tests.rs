#[path = "support/config.rs"]
mod support;

use phase::presets::StackPreset;
use support::*;

// ------------------------------------------------------------------ presets

#[test]
fn preset_patterns_are_merged_before_custom_patterns() {
    let text = format!(
        "{MINIMAL}presets = [\"rust\"]\nblocked_in_code = ['\\bmake\\s+check\\b']\nblocked_in_test = ['\\bmake\\s+dist\\b']\n"
    );
    let config = ok(&text);
    let rust = StackPreset::Rust;

    let mut expected_code = rust.blocked_in_code();
    expected_code.push(r"\bmake\s+check\b");
    assert_eq!(patterns(&config.blocked_in_code), expected_code);

    let mut expected_test = rust.blocked_in_test().to_vec();
    expected_test.push(r"\bmake\s+dist\b");
    assert_eq!(patterns(&config.blocked_in_test), expected_test);
}

#[test]
fn merged_patterns_block_tests_and_builds_but_not_static_checks() {
    let config = ok(&format!("{MINIMAL}presets = [\"rust\"]\n"));
    assert!(config.blocked_in_code_match("cargo test --all").is_some());
    assert!(config.blocked_in_code_match("cargo build").is_some());
    assert!(
        config
            .blocked_in_code_match("cargo check --all-targets")
            .is_none()
    );
    assert!(
        config
            .blocked_in_code_match("cargo clippy --all-targets -- -D warnings")
            .is_none()
    );
    assert!(
        config
            .blocked_in_test_match("cargo build --release")
            .is_some()
    );
    assert!(config.blocked_in_test_match("cargo test").is_none());
}

#[test]
fn custom_patterns_work_without_presets() {
    let text = format!("{MINIMAL}blocked_in_code = ['\\bmake\\s+test\\b']\n");
    let config = ok(&text);
    assert_eq!(patterns(&config.blocked_in_code), [r"\bmake\s+test\b"]);
    assert_eq!(
        config.blocked_in_code_match("make test"),
        Some(r"\bmake\s+test\b")
    );
    assert_eq!(config.blocked_in_code_match("make lint"), None);
    assert!(config.blocked_in_test.is_empty());
}

#[test]
fn several_presets_are_combined_without_duplicates() {
    let config = ok(&format!(
        "{MINIMAL}presets = [\"python\", \"node\", \"python\"]\n"
    ));
    let all = patterns(&config.blocked_in_code);
    for preset in [StackPreset::Python, StackPreset::Node] {
        for pattern in preset.blocked_in_code() {
            assert!(all.contains(&pattern), "missing {pattern}");
        }
    }
    let mut unique = all.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), all.len(), "duplicate patterns in {all:?}");
    assert!(config.blocked_in_code_match("pytest -q").is_some());
    assert!(config.blocked_in_code_match("npm test").is_some());
}

#[test]
fn a_custom_pattern_equal_to_a_preset_pattern_is_not_repeated() {
    let preset_pattern = StackPreset::Rust.blocked_in_code()[0];
    let text = format!("{MINIMAL}presets = [\"rust\"]\nblocked_in_code = ['{preset_pattern}']\n");
    let config = ok(&text);
    assert_eq!(
        config.blocked_in_code.len(),
        StackPreset::Rust.blocked_in_code().len()
    );
}

#[test]
fn every_preset_name_is_accepted() {
    for preset in StackPreset::ALL {
        let config = ok(&format!("{MINIMAL}presets = [\"{}\"]\n", preset.name()));
        assert!(!config.blocked_in_code.is_empty(), "{}", preset.name());
    }
}

#[test]
fn unknown_preset_is_a_config_error_naming_the_known_ones() {
    let message = failure(&format!("{MINIMAL}presets = [\"rust\", \"cobol\"]\n"));
    assert!(message.contains("cobol"), "{message}");
    assert!(message.contains("python, rust, flutter, node"), "{message}");
    assert!(message.contains("line 2"), "{message}");
}

#[test]
fn preset_names_are_case_sensitive() {
    let message = failure(&format!("{MINIMAL}presets = [\"Rust\"]\n"));
    assert!(message.contains("Rust"), "{message}");
}

// ------------------------------------------------- configured test and build

#[test]
fn test_cmd_is_blocked_in_code_without_any_preset() {
    let config = ok(&format!(
        "{MINIMAL}presets = []\ntest_cmd = \"cargo test\"\n"
    ));
    assert!(config.blocked_in_code_match("cargo test").is_some());
    assert!(
        config
            .blocked_in_code_match("cargo test --all-targets")
            .is_some()
    );
    assert!(config.blocked_in_code_match("cargo  test").is_some());
    assert!(
        config
            .blocked_in_code_match("cargo check --all-targets")
            .is_none()
    );
    assert!(config.blocked_in_test.is_empty());
    assert!(
        config.blocked_in_test_match("cargo test").is_none(),
        "test runs stay allowed in TEST"
    );
}

#[test]
fn build_cmd_is_blocked_in_code_and_test_without_any_preset() {
    let config = ok(&format!(
        "{MINIMAL}presets = []\nbuild_cmd = \"cargo build --release\"\n"
    ));
    assert!(
        config
            .blocked_in_code_match("cargo build --release")
            .is_some()
    );
    assert!(
        config
            .blocked_in_test_match("cargo build --release")
            .is_some()
    );
    assert!(
        config
            .blocked_in_code_match("cargo check --all-targets")
            .is_none()
    );
    assert!(
        config
            .blocked_in_test_match("cargo check --all-targets")
            .is_none()
    );
    assert!(config.blocked_in_test_match("cargo test").is_none());
}

#[test]
fn configured_commands_match_whole_words_only() {
    let config = ok(&format!("{MINIMAL}test_cmd = \"cargo test\"\n"));
    assert!(config.blocked_in_code_match("cargo testing").is_none());
    assert!(config.blocked_in_code_match("mycargo test").is_none());
}

#[test]
fn configured_command_is_matched_literally() {
    let config = ok(&format!(
        "{MINIMAL}test_cmd = \"./scripts/run.sh --fast (all)\"\n"
    ));
    assert!(
        config
            .blocked_in_code_match("./scripts/run.sh --fast (all)")
            .is_some()
    );
    assert!(
        config
            .blocked_in_code_match("./scripts/runXsh --fast (all)")
            .is_none(),
        "the dot is a literal dot"
    );
    assert!(
        config
            .blocked_in_code_match("./scripts/run.sh --fast all")
            .is_none(),
        "the parentheses are literal parentheses"
    );
}

#[test]
fn configured_commands_follow_the_preset_patterns() {
    let config = ok(&format!(
        "{MINIMAL}presets = [\"rust\"]\ntest_cmd = \"cargo test --workspace\"\nbuild_cmd = \"cargo build --release\"\n"
    ));
    let preset_code = StackPreset::Rust.blocked_in_code();
    let preset_test = StackPreset::Rust.blocked_in_test();
    assert_eq!(
        config.blocked_in_code.len(),
        preset_code.len() + 2,
        "{:?}",
        patterns(&config.blocked_in_code)
    );
    assert_eq!(
        config.blocked_in_test.len(),
        preset_test.len() + 1,
        "{:?}",
        patterns(&config.blocked_in_test)
    );
    assert_eq!(
        patterns(&config.blocked_in_code[..preset_code.len()]),
        preset_code
    );
    assert_eq!(
        patterns(&config.blocked_in_test[..preset_test.len()]),
        preset_test
    );
    assert!(
        config
            .blocked_in_code_match("cargo test --workspace")
            .is_some()
    );
    assert!(
        config
            .blocked_in_code_match("cargo build --release")
            .is_some()
    );
}

#[test]
fn blank_test_and_build_commands_add_no_pattern() {
    let config = ok(&format!("{MINIMAL}test_cmd = \"  \"\nbuild_cmd = \"\"\n"));
    assert!(config.blocked_in_code.is_empty());
    assert!(config.blocked_in_test.is_empty());
    assert!(
        config
            .blocked_in_code_match("cargo check --all-targets")
            .is_none()
    );
}

#[test]
fn live_check_cmd_is_not_blocked() {
    let config = ok("live_check_cmd = \"cargo run -- --help\"\ntest_cmd = \"cargo test\"\n");
    assert!(
        config
            .blocked_in_code_match("cargo run -- --help")
            .is_none()
    );
    assert!(
        config
            .blocked_in_test_match("cargo run -- --help")
            .is_none()
    );
}
