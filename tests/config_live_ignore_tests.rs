#[path = "support/config.rs"]
mod support;

use phase::config::{CompiledConfig, DEFAULT_CLEAN_IGNORE, PhaseConfig};
use phase::presets::LIVE_TEST_EDIT_ALLOWLIST;
use support::*;

// ---------------------------------------------------------------- defaults

#[test]
fn minimal_config_gets_every_default() {
    let config = ok(MINIMAL);
    let raw = &config.raw;
    assert!(raw.presets.is_empty());
    assert_eq!(raw.target_branch, "main");
    assert_eq!(raw.test_cmd, None);
    assert_eq!(raw.build_cmd, None);
    assert_eq!(raw.live_check_cmd, "cargo run -- --help");
    assert_eq!(raw.open_tasks_cmd, None);
    assert_eq!(raw.unmerged_cmd, None);
    assert!(raw.blocked_in_code.is_empty());
    assert!(raw.blocked_in_test.is_empty());
    assert!(raw.block_edits_in_live_test);
    assert_eq!(
        raw.live_edit_allowlist,
        strings(&["TODO.md", "TODO-archive.md", "DOSSIER/"])
    );
    assert_eq!(
        raw.clean_ignore,
        strings(&["TODO.md", "TODO-archive.md", "DOSSIER/"])
    );
    assert!(raw.agents.enforce);
    assert!(raw.agents.levels.is_empty());
    assert!(raw.runners.is_empty());
    assert!(config.blocked_in_code.is_empty());
    assert!(config.blocked_in_test.is_empty());
    for level in phase::levels::DISPATCH_LEVELS {
        assert_eq!(
            config.agents_for_level(level),
            phase::levels::builtin(level)
        );
    }
}

#[test]
fn accessors_report_the_defaults() {
    let config = ok(MINIMAL);
    assert_eq!(config.target_branch(), "main");
    assert!(config.block_edits_in_live_test());
    assert!(config.agents_enforced());
    assert_eq!(config.clean_ignore(), strings(DEFAULT_CLEAN_IGNORE));
    assert_eq!(
        config.live_edit_allowlist(),
        strings(LIVE_TEST_EDIT_ALLOWLIST)
    );
}

#[test]
fn default_config_is_the_same_as_an_empty_file_plus_live_check() {
    let parsed = PhaseConfig::from_toml(MINIMAL, "phase.toml").expect("valid");
    let expected = PhaseConfig {
        live_check_cmd: "cargo run -- --help".to_string(),
        ..PhaseConfig::default()
    };
    assert_eq!(parsed, expected);
}

#[test]
fn full_config_is_read_field_by_field() {
    let text = r#"
presets = ["rust"]
target_branch = "develop"
test_cmd = "cargo test"
build_cmd = "cargo build --release"
live_check_cmd = "cargo run -- status"
open_tasks_cmd = "todo list --open"
unmerged_cmd = "git branch --no-merged develop"
blocked_in_code = ["\\bmake\\s+test\\b"]
blocked_in_test = ["\\bmake\\s+release\\b"]
block_edits_in_live_test = false
live_edit_allowlist = ["TODO.md", "notes/"]
clean_ignore = ["CHANGELOG.md"]
"#;
    let raw = ok(text).raw;
    assert_eq!(raw.presets, strings(&["rust"]));
    assert_eq!(raw.target_branch, "develop");
    assert_eq!(raw.test_cmd.as_deref(), Some("cargo test"));
    assert_eq!(raw.build_cmd.as_deref(), Some("cargo build --release"));
    assert_eq!(raw.live_check_cmd, "cargo run -- status");
    assert_eq!(raw.open_tasks_cmd.as_deref(), Some("todo list --open"));
    assert_eq!(
        raw.unmerged_cmd.as_deref(),
        Some("git branch --no-merged develop")
    );
    assert_eq!(raw.blocked_in_code, strings(&[r"\bmake\s+test\b"]));
    assert_eq!(raw.blocked_in_test, strings(&[r"\bmake\s+release\b"]));
    assert!(!raw.block_edits_in_live_test);
    assert_eq!(raw.live_edit_allowlist, strings(&["TODO.md", "notes/"]));
    assert_eq!(raw.clean_ignore, strings(&["CHANGELOG.md"]));
}

#[test]
fn byte_order_mark_is_ignored() {
    let text = format!("\u{feff}{MINIMAL}");
    assert_eq!(ok(&text).raw.live_check_cmd, "cargo run -- --help");
}

// ------------------------------------------------------------ clean_ignore

#[test]
fn clean_ignore_default_matches_dec_019_and_the_live_allowlist() {
    assert_eq!(
        DEFAULT_CLEAN_IGNORE,
        &["TODO.md", "TODO-archive.md", "DOSSIER/"]
    );
    assert_eq!(DEFAULT_CLEAN_IGNORE, LIVE_TEST_EDIT_ALLOWLIST);
}

#[test]
fn clean_ignore_override_replaces_the_default() {
    let text = format!("{MINIMAL}clean_ignore = [\"docs/\"]\n");
    let config = ok(&text);
    assert_eq!(config.clean_ignore(), ["docs/".to_string()]);
}

#[test]
fn clean_ignore_can_be_emptied() {
    let text = format!("{MINIMAL}clean_ignore = []\n");
    assert!(ok(&text).clean_ignore().is_empty());
}

#[test]
fn clean_ignore_rejects_an_empty_entry() {
    let message = failure(&format!("{MINIMAL}clean_ignore = [\"TODO.md\", \" \"]\n"));
    assert!(message.contains("clean_ignore"), "{message}");
    assert!(message.contains("line 2"), "{message}");
}

#[test]
fn live_edit_allowlist_rejects_an_empty_entry() {
    let message = failure(&format!("{MINIMAL}live_edit_allowlist = [\"\"]\n"));
    assert!(message.contains("live_edit_allowlist"), "{message}");
}

// ---------------------------------------------------------- allowed_in_code

#[test]
fn allowed_in_code_defaults_to_empty_and_parses() {
    assert!(ok(MINIMAL).allowed_in_code().is_empty());
    let text = format!(
        "{MINIMAL}allowed_in_code = [\"cargo test -p app --locked export_bindings\", \"make gen\"]\n"
    );
    let config = ok(&text);
    assert_eq!(
        config.allowed_in_code(),
        strings(&["cargo test -p app --locked export_bindings", "make gen"])
    );
    assert_eq!(config.raw.allowed_in_code, config.allowed_in_code());
}

#[test]
fn allowed_in_code_rejects_an_empty_entry() {
    for entry in ["\"\"", "\"  \""] {
        let message = failure(&format!("{MINIMAL}allowed_in_code = [{entry}]\n"));
        assert!(message.contains("allowed_in_code"), "{message}");
        assert!(message.contains("empty"), "{message}");
    }
}

// ------------------------------------------------------- required and empty

#[test]
fn missing_live_check_cmd_is_a_config_error() {
    let message = failure("target_branch = \"main\"\n");
    assert!(message.contains("live_check_cmd"), "{message}");
    assert!(message.contains("required"), "{message}");
}

#[test]
fn empty_file_is_missing_live_check_cmd() {
    let message = failure("");
    assert!(message.contains("live_check_cmd"), "{message}");
}

#[test]
fn empty_live_check_cmd_is_a_config_error_with_its_line() {
    let message = failure("target_branch = \"main\"\nlive_check_cmd = \"\"\n");
    assert!(message.contains("live_check_cmd"), "{message}");
    assert!(message.contains("line 2"), "{message}");
}

#[test]
fn blank_live_check_cmd_is_a_config_error() {
    let message = failure("live_check_cmd = \"   \"\n");
    assert!(message.contains("must not be empty"), "{message}");
}

#[test]
fn missing_live_check_cmd_carries_a_hint() {
    let error = compile("").expect_err("invalid");
    assert!(
        error
            .hint()
            .is_some_and(|hint| hint.contains("live_check_cmd"))
    );
}

#[test]
fn empty_target_branch_is_rejected() {
    let message = failure(&format!("{MINIMAL}target_branch = \"\"\n"));
    assert!(message.contains("target_branch"), "{message}");
}

#[test]
fn empty_open_tasks_and_unmerged_commands_are_rejected() {
    let message = failure(&format!("{MINIMAL}open_tasks_cmd = \"\"\n"));
    assert!(message.contains("open_tasks_cmd"), "{message}");
    let message = failure(&format!("{MINIMAL}unmerged_cmd = \"  \"\n"));
    assert!(message.contains("unmerged_cmd"), "{message}");
}

#[test]
fn open_tasks_and_unmerged_overrides_are_optional() {
    let text = format!("{MINIMAL}open_tasks_cmd = \"echo none\"\nunmerged_cmd = \"echo none\"\n");
    let raw = ok(&text).raw;
    assert_eq!(raw.open_tasks_cmd.as_deref(), Some("echo none"));
    assert_eq!(raw.unmerged_cmd.as_deref(), Some("echo none"));
}

// ------------------------------------------------------------- invalid TOML

#[test]
fn invalid_toml_reports_the_line() {
    let message = failure("live_check_cmd = \"x\"\nthis is not toml\n");
    assert!(message.contains("phase.toml"), "{message}");
    assert!(message.contains("line 2"), "{message}");
}

#[test]
fn unterminated_string_reports_the_line() {
    let message = failure("target_branch = \"main\nlive_check_cmd = \"x\"\n");
    assert!(message.contains("line 1"), "{message}");
}

#[test]
fn wrong_value_type_is_a_config_error() {
    let message = failure("live_check_cmd = \"x\"\nblock_edits_in_live_test = \"yes\"\n");
    assert!(message.contains("line 2"), "{message}");
    let message = failure("live_check_cmd = 5\n");
    assert!(message.contains("line 1"), "{message}");
}

#[test]
fn unknown_top_level_field_is_rejected_with_its_line() {
    let message = failure("live_check_cmd = \"x\"\nbogus_key = 1\n");
    assert!(message.contains("bogus_key"), "{message}");
    assert!(message.contains("line 2"), "{message}");
}

#[test]
fn misspelled_key_is_not_silently_ignored() {
    let message = failure("live_check_cmd = \"x\"\nblocked_in_cod = [\"a\"]\n");
    assert!(message.contains("blocked_in_cod"), "{message}");
}

#[test]
fn unknown_field_in_agents_and_runners_is_rejected() {
    let message = failure(&format!("{MINIMAL}[agents]\nstrict = true\n"));
    assert!(message.contains("strict"), "{message}");
    let message = failure(&format!(
        "{MINIMAL}[runners.claude]\nlaunch = \"x\"\nextra = 1\n"
    ));
    assert!(message.contains("extra"), "{message}");
}

#[test]
fn parse_errors_name_the_given_origin() {
    let error =
        CompiledConfig::from_toml("not toml", "repo/phase.toml").expect_err("should be invalid");
    assert_config_error(&error);
    assert!(error.to_string().contains("repo/phase.toml"), "{error}");
}
