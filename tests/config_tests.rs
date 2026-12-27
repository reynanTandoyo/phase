use std::fs;
use std::path::Path;
use std::time::Duration;

use phase::accepted::{
    ChangeKind, OWNER_ACCEPT_COMMAND, accept_for_start, classify, load_accepted,
};
use phase::cmd::init::render_config;
use phase::config::{
    AgentSpec, CompiledConfig, DEFAULT_CLEAN_IGNORE, DEFAULT_LAUNCH_TEMPLATE,
    DEFAULT_PROBE_MINUTES, DEFAULT_PROBES_PER_CYCLE, DEFAULT_PYTHON_RUNNER, DeferredChecks, Effort,
    LAUNCH_PLACEHOLDERS, PhaseConfig, Runner, TestScope, TestSelectConfig, TestStage, TracerMode,
    UV_LOCK_FILE_NAME, UV_PYTHON_RUNNER, default_test_jobs, discover_config, is_shared_file,
    is_valid_stage_name, load_config, load_discovered,
};
use phase::error::{EXIT_USAGE, PhaseError};
use phase::git::Repo;
use phase::presets::{LIVE_TEST_EDIT_ALLOWLIST, StackPreset};
use phase::select::Stack;

/// The smallest valid configuration: only the required key.
const MINIMAL: &str = "live_check_cmd = \"cargo run -- --help\"\n";

fn compile(text: &str) -> Result<CompiledConfig, PhaseError> {
    CompiledConfig::from_toml(text, "phase.toml")
}

fn ok(text: &str) -> CompiledConfig {
    compile(text).expect("config should be valid")
}

/// The message of the error for an invalid config; also checks it is a
/// configuration error with exit code 2.
fn failure(text: &str) -> String {
    let error = compile(text).expect_err("config should be invalid");
    assert_config_error(&error);
    error.to_string()
}

fn assert_config_error(error: &PhaseError) {
    assert_eq!(error.code(), "config_error", "{error}");
    assert_eq!(error.exit_code(), EXIT_USAGE, "{error}");
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(ToString::to_string).collect()
}

fn patterns(regexes: &[regex::Regex]) -> Vec<&str> {
    regexes.iter().map(regex::Regex::as_str).collect()
}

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

// ------------------------------------------------------------- bad regexes

#[test]
fn bad_regex_in_blocked_in_code_names_the_pattern_and_line() {
    let text = "live_check_cmd = \"x\"\nblocked_in_code = [\n  \"ok\",\n  '(unclosed',\n]\n";
    let message = failure(text);
    assert!(message.contains("blocked_in_code"), "{message}");
    assert!(message.contains("(unclosed"), "{message}");
    assert!(message.contains("line 4"), "{message}");
    assert!(message.contains("not a valid regex"), "{message}");
}

#[test]
fn bad_regex_in_blocked_in_test_names_the_pattern_and_line() {
    let text = "live_check_cmd = \"x\"\nblocked_in_code = ['fine']\nblocked_in_test = ['[a-']\n";
    let message = failure(text);
    assert!(message.contains("blocked_in_test"), "{message}");
    assert!(message.contains("[a-"), "{message}");
    assert!(message.contains("line 3"), "{message}");
}

#[test]
fn bad_regex_in_a_basic_string_is_still_located() {
    let text = "live_check_cmd = \"x\"\nblocked_in_code = [\"\\\\b(foo\"]\n";
    let message = failure(text);
    assert!(message.contains("line 2"), "{message}");
}

#[test]
fn empty_pattern_is_rejected_because_it_matches_everything() {
    let message = failure(&format!("{MINIMAL}blocked_in_code = [\"\"]\n"));
    assert!(message.contains("empty pattern"), "{message}");
    let message = failure(&format!("{MINIMAL}blocked_in_test = [\"  \"]\n"));
    assert!(message.contains("blocked_in_test"), "{message}");
}

#[test]
fn compile_of_a_hand_built_config_reports_bad_regex_without_a_line() {
    let config = PhaseConfig {
        live_check_cmd: "x".to_string(),
        blocked_in_code: strings(&["("]),
        ..PhaseConfig::default()
    };
    let error = CompiledConfig::compile(config).expect_err("invalid");
    assert_config_error(&error);
    assert!(error.to_string().starts_with("phase.toml: "), "{error}");
}

#[test]
fn compile_of_a_hand_built_config_validates_it() {
    let error = CompiledConfig::compile(PhaseConfig::default()).expect_err("no live check");
    assert_config_error(&error);
    assert!(error.to_string().contains("live_check_cmd"), "{error}");
}

// ------------------------------------------------------------------- agents

const AGENTS_TABLES: &str = r#"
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

#[test]
fn agents_tables_are_parsed_per_level() {
    let config = ok(AGENTS_TABLES);
    assert!(!config.raw.agents.enforce);
    assert!(!config.agents_enforced());
    assert_eq!(
        config.agent_levels.keys().copied().collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
    assert_eq!(
        config.agents_for_level(1),
        [AgentSpec {
            runner: Runner::Claude,
            model: "claude-haiku-5-5".to_string(),
            effort: Some(Effort::High),
        }]
    );
    let level_two = config.agents_for_level(2);
    assert_eq!(level_two.len(), 2);
    assert_eq!(level_two[0].runner, Runner::Claude);
    assert_eq!(level_two[1].runner, Runner::Antigravity);
    assert_eq!(level_two[1].model, "gemini-4-neon");
    assert_eq!(level_two[1].effort, Some(Effort::Low));
    assert_eq!(config.agents_for_level(4)[0].effort, Some(Effort::Max));
}

#[test]
fn levels_without_entries_use_the_built_in_list() {
    let config = ok(AGENTS_TABLES);
    assert_eq!(config.agents_for_level(3), phase::levels::builtin(3));
    assert!(config.agents_for_level(5).is_empty());
    assert!(config.agents_for_level(0).is_empty());
}

#[test]
fn agents_can_be_written_inline() {
    let text = r#"
live_check_cmd = "x"

[agents.levels]
"3" = [
  { runner = "claude", model = "claude-opus-5-6", effort = "high" },
  { runner = "antigravity", model = "gemini-4-neon", effort = "medium" },
]
"#;
    let config = ok(text);
    assert!(config.agents_enforced(), "enforce defaults to true");
    let level = config.agents_for_level(3);
    assert_eq!(level.len(), 2);
    assert_eq!(level[1].effort, Some(Effort::Medium));
}

#[test]
fn every_effort_and_runner_name_is_accepted() {
    for effort in Effort::ALL {
        for runner in Runner::ALL {
            let text = format!(
                "{MINIMAL}[[agents.levels.1]]\nrunner = \"{runner}\"\nmodel = \"m\"\neffort = \"{effort}\"\n"
            );
            let config = ok(&text);
            let spec = &config.agents_for_level(1)[0];
            assert_eq!((spec.runner, spec.effort), (runner, Some(effort)));
        }
    }
    assert_eq!(
        Effort::ALL.map(Effort::as_str),
        ["low", "medium", "high", "xhigh", "max"]
    );
    assert_eq!(Runner::ALL.map(Runner::as_str), ["claude", "antigravity"]);
}

#[test]
fn unknown_runner_is_a_config_error_with_its_line() {
    let text = format!(
        "{MINIMAL}[[agents.levels.1]]\nrunner = \"codex\"\nmodel = \"m\"\neffort = \"high\"\n"
    );
    let message = failure(&text);
    assert!(message.contains("codex"), "{message}");
    assert!(message.contains("line 3"), "{message}");
}

#[test]
fn unknown_effort_is_a_config_error_with_its_line() {
    let text = format!(
        "{MINIMAL}[[agents.levels.1]]\nrunner = \"claude\"\nmodel = \"m\"\neffort = \"extreme\"\n"
    );
    let message = failure(&text);
    assert!(message.contains("extreme"), "{message}");
    assert!(message.contains("line 5"), "{message}");
}

#[test]
fn effort_and_runner_names_are_lowercase_only() {
    let text = format!(
        "{MINIMAL}[[agents.levels.1]]\nrunner = \"Claude\"\nmodel = \"m\"\neffort = \"high\"\n"
    );
    failure(&text);
    let text = format!(
        "{MINIMAL}[[agents.levels.1]]\nrunner = \"claude\"\nmodel = \"m\"\neffort = \"High\"\n"
    );
    failure(&text);
}

#[test]
fn level_outside_one_to_four_is_a_config_error() {
    for level in ["0", "5", "6", "10"] {
        let text = format!(
            "{MINIMAL}[[agents.levels.{level}]]\nrunner = \"claude\"\nmodel = \"m\"\neffort = \"high\"\n"
        );
        let message = failure(&text);
        assert!(message.contains(&format!("`{level}`")), "{message}");
        assert!(message.contains("1 to 4"), "{message}");
        assert!(message.contains("line 2"), "{message}");
    }
}

#[test]
fn level_that_is_not_a_number_is_a_config_error() {
    for level in ["\"one\"", "\"1.5\"", "\"01\"", "\"-1\"", "\"\""] {
        let text = format!(
            "{MINIMAL}[agents.levels]\n{level} = [{{ runner = \"claude\", model = \"m\", effort = \"high\" }}]\n"
        );
        let message = failure(&text);
        assert!(message.contains("1 to 4"), "{message}");
    }
}

#[test]
fn level_outside_range_is_rejected_even_with_no_entries() {
    let message = failure(&format!("{MINIMAL}[agents.levels]\n\"5\" = []\n"));
    assert!(message.contains("1 to 4"), "{message}");
}

#[test]
fn empty_model_is_a_config_error() {
    let text = format!(
        "{MINIMAL}[[agents.levels.2]]\nrunner = \"claude\"\nmodel = \" \"\neffort = \"high\"\n"
    );
    let message = failure(&text);
    assert!(message.contains("empty model"), "{message}");
}

#[test]
fn agent_entry_needs_runner_and_model() {
    for missing in ["runner", "model"] {
        let mut lines = vec!["runner = \"claude\"", "model = \"m\"", "effort = \"high\""];
        lines.retain(|line| !line.starts_with(missing));
        let text = format!("{MINIMAL}[[agents.levels.1]]\n{}\n", lines.join("\n"));
        let message = failure(&text);
        assert!(message.contains(missing), "{message}");
    }
}

#[test]
fn agent_entry_may_omit_effort() {
    let text = format!(
        "{MINIMAL}[[agents.levels.4]]\nrunner = \"antigravity\"\nmodel = \"gemini-4-neon-xhigh\"\n"
    );
    let config = ok(&text);
    assert_eq!(
        config.agents_for_level(4),
        [AgentSpec {
            runner: Runner::Antigravity,
            model: "gemini-4-neon-xhigh".to_string(),
            effort: None,
        }]
    );

    let empty_model =
        format!("{MINIMAL}[[agents.levels.4]]\nrunner = \"antigravity\"\nmodel = \"\"\n");
    let message = failure(&empty_model);
    assert!(message.contains("empty model"), "{message}");
}

#[test]
fn unknown_field_in_an_agent_entry_is_rejected() {
    let text = format!(
        "{MINIMAL}[[agents.levels.1]]\nrunner = \"claude\"\nmodel = \"m\"\neffort = \"high\"\nspeed = 3\n"
    );
    let message = failure(&text);
    assert!(message.contains("speed"), "{message}");
}

#[test]
fn enforce_must_be_a_boolean() {
    failure(&format!("{MINIMAL}[agents]\nenforce = \"yes\"\n"));
}

// ------------------------------------------------------------------ runners

#[test]
fn launch_template_defaults_to_the_dec_016_worker_start_command() {
    assert_eq!(
        DEFAULT_LAUNCH_TEMPLATE,
        "orca orchestration worker-start --agent {runner} --model {model} --effort {effort} --spec-file {brief} --task-title \"{id}: {title}\" --worktree new-child --repo path:{repo} --name {id_lower} --json"
    );
    let config = ok(MINIMAL);
    for runner in Runner::ALL {
        assert_eq!(config.launch_template(runner), DEFAULT_LAUNCH_TEMPLATE);
    }
}

#[test]
fn launch_template_can_be_overridden_per_runner() {
    let text = format!(
        "{MINIMAL}[runners.antigravity]\nlaunch = \"my-launcher {{runner}} {{model}} {{effort}} {{brief}}\"\n"
    );
    let config = ok(&text);
    assert_eq!(
        config.launch_template(Runner::Antigravity),
        "my-launcher {runner} {model} {effort} {brief}"
    );
    assert_eq!(
        config.launch_template(Runner::Claude),
        DEFAULT_LAUNCH_TEMPLATE,
        "the other runner keeps the default"
    );
}

#[test]
fn launch_template_can_use_the_repo_placeholder() {
    let text = format!(
        "{MINIMAL}[runners.antigravity]\nlaunch = \"my-launcher --repo path:{{repo}} {{brief}}\"\n"
    );
    let config = ok(&text);
    assert_eq!(
        config.launch_template(Runner::Antigravity),
        "my-launcher --repo path:{repo} {brief}"
    );
    assert!(
        LAUNCH_PLACEHOLDERS.contains(&"repo"),
        "{LAUNCH_PLACEHOLDERS:?}"
    );
}

#[test]
fn runner_table_without_launch_keeps_the_default() {
    let config = ok(&format!("{MINIMAL}[runners.claude]\n"));
    assert_eq!(
        config.launch_template(Runner::Claude),
        DEFAULT_LAUNCH_TEMPLATE
    );
}

#[test]
fn default_template_only_uses_known_placeholders() {
    let text = format!("{MINIMAL}[runners.claude]\nlaunch = '{DEFAULT_LAUNCH_TEMPLATE}'\n");
    ok(&text);
    for name in LAUNCH_PLACEHOLDERS {
        assert!(
            DEFAULT_LAUNCH_TEMPLATE.contains(&format!("{{{name}}}")),
            "default template does not use {{{name}}}"
        );
    }
}

#[test]
fn unknown_runner_table_is_a_config_error() {
    let message = failure(&format!("{MINIMAL}[runners.codex]\nlaunch = \"x\"\n"));
    assert!(message.contains("codex"), "{message}");
    assert!(message.contains("claude, antigravity"), "{message}");
    assert!(message.contains("line 2"), "{message}");
}

#[test]
fn launch_template_with_an_unknown_placeholder_is_rejected() {
    let message = failure(&format!(
        "{MINIMAL}[runners.claude]\nlaunch = \"run {{agent}}\"\n"
    ));
    assert!(message.contains("{agent}"), "{message}");
}

#[test]
fn launch_template_with_an_unclosed_brace_is_rejected() {
    let message = failure(&format!(
        "{MINIMAL}[runners.claude]\nlaunch = \"run {{model\"\n"
    ));
    assert!(message.contains("never closed"), "{message}");
}

#[test]
fn empty_launch_template_is_rejected() {
    let message = failure(&format!("{MINIMAL}[runners.claude]\nlaunch = \"\"\n"));
    assert!(message.contains("launch"), "{message}");
}

#[test]
fn runner_installed_check_parses_and_defaults_to_none() {
    let minimal = ok(MINIMAL);
    for runner in Runner::ALL {
        assert_eq!(minimal.installed_check(runner), None);
        assert!(minimal.uses_default_launcher(runner));
    }

    let text = format!(
        "{MINIMAL}[runners.claude]\nlaunch = \"my-claude --model {{model}} {{brief}}\"\ninstalled_check = \"my-claude --version\"\n"
    );
    let config = ok(&text);
    assert_eq!(
        config.installed_check(Runner::Claude),
        Some("my-claude --version")
    );
    assert!(!config.uses_default_launcher(Runner::Claude));
    assert_eq!(config.installed_check(Runner::Antigravity), None);
    assert!(config.uses_default_launcher(Runner::Antigravity));
}

#[test]
fn empty_runner_installed_check_is_rejected() {
    let message = failure(&format!(
        "{MINIMAL}[runners.claude]\nlaunch = \"my-launcher {{brief}}\"\ninstalled_check = \"  \"\n"
    ));
    assert!(message.contains("installed_check"), "{message}");
}

// ------------------------------------------------------- raw config compare

#[test]
fn raw_config_compares_equal_when_parsed_from_the_same_text() {
    let first = PhaseConfig::from_toml(AGENTS_TABLES, "phase.toml").expect("valid");
    let second = PhaseConfig::from_toml(AGENTS_TABLES, "phase.toml").expect("valid");
    assert_eq!(first, second);
}

#[test]
fn raw_config_differs_when_a_value_differs() {
    let old = PhaseConfig::from_toml(MINIMAL, "phase.toml").expect("valid");
    let new = PhaseConfig::from_toml(&format!("{MINIMAL}target_branch = \"dev\"\n"), "phase.toml")
        .expect("valid");
    assert_ne!(old, new);
    let tightened =
        PhaseConfig::from_toml(&format!("{MINIMAL}blocked_in_code = ['x']\n"), "phase.toml")
            .expect("valid");
    assert_ne!(old, tightened);
}

#[test]
fn explicit_defaults_equal_omitted_values() {
    let explicit = format!(
        "{MINIMAL}target_branch = \"main\"\nblock_edits_in_live_test = true\nclean_ignore = [\"TODO.md\", \"TODO-archive.md\", \"DOSSIER/\"]\n[agents]\nenforce = true\n"
    );
    assert_eq!(
        PhaseConfig::from_toml(&explicit, "phase.toml").expect("valid"),
        PhaseConfig::from_toml(MINIMAL, "phase.toml").expect("valid"),
    );
}

#[test]
fn raw_config_round_trips_through_serde() {
    let raw = PhaseConfig::from_toml(AGENTS_TABLES, "phase.toml").expect("valid");
    let json = serde_json::to_string(&raw).expect("serializes");
    let back: PhaseConfig = serde_json::from_str(&json).expect("deserializes");
    assert_eq!(raw, back);
}

#[test]
fn phase_config_validate_accepts_a_good_config_and_refuses_a_bad_one() {
    let good = PhaseConfig {
        live_check_cmd: "x".to_string(),
        ..PhaseConfig::default()
    };
    good.validate().expect("valid");
    let error = PhaseConfig::default().validate().expect_err("invalid");
    assert_config_error(&error);
}

#[test]
fn edit_tools_cover_both_harnesses() {
    let config = ok(MINIMAL);
    for tool in [
        "Edit",
        "Write",
        "MultiEdit",
        "NotebookEdit",
        "edit_file",
        "write_file",
    ] {
        assert!(config.is_edit_tool(tool), "{tool}");
    }
    for tool in ["Read", "Bash", "run_command", "edit"] {
        assert!(!config.is_edit_tool(tool), "{tool}");
    }
}

// ---------------------------------------------------------------- discovery

fn write_config(dir: &Path) {
    fs::write(dir.join("phase.toml"), MINIMAL).expect("write phase.toml");
}

#[test]
fn discover_finds_the_file_in_the_start_directory() {
    let repo = tempfile::tempdir().expect("tempdir");
    fs::create_dir(repo.path().join(".git")).expect("mkdir .git");
    write_config(repo.path());
    let found = discover_config(repo.path()).expect("discover");
    assert_eq!(found, Some(repo.path().join("phase.toml")));
}

#[test]
fn discover_walks_up_from_a_subdirectory_to_the_git_root() {
    let repo = tempfile::tempdir().expect("tempdir");
    fs::create_dir(repo.path().join(".git")).expect("mkdir .git");
    write_config(repo.path());
    let deep = repo.path().join("src").join("deep").join("er");
    fs::create_dir_all(&deep).expect("mkdir");
    let found = discover_config(&deep).expect("discover");
    assert_eq!(found, Some(repo.path().join("phase.toml")));
}

#[test]
fn discover_returns_none_when_there_is_no_file() {
    let repo = tempfile::tempdir().expect("tempdir");
    fs::create_dir(repo.path().join(".git")).expect("mkdir .git");
    fs::create_dir(repo.path().join("src")).expect("mkdir");
    assert_eq!(discover_config(repo.path()).expect("discover"), None);
    assert_eq!(
        discover_config(&repo.path().join("src")).expect("discover"),
        None
    );
}

#[test]
fn discover_does_not_look_above_the_git_root() {
    let outer = tempfile::tempdir().expect("tempdir");
    write_config(outer.path());
    let repo = outer.path().join("repo");
    fs::create_dir_all(repo.join(".git")).expect("mkdir .git");
    fs::create_dir(repo.join("src")).expect("mkdir");
    assert_eq!(discover_config(&repo.join("src")).expect("discover"), None);
    assert_eq!(discover_config(&repo).expect("discover"), None);
}

#[test]
fn discover_prefers_the_nearest_file() {
    let repo = tempfile::tempdir().expect("tempdir");
    fs::create_dir(repo.path().join(".git")).expect("mkdir .git");
    write_config(repo.path());
    let sub = repo.path().join("sub");
    fs::create_dir(&sub).expect("mkdir");
    write_config(&sub);
    assert_eq!(
        discover_config(&sub).expect("discover"),
        Some(sub.join("phase.toml"))
    );
}

#[test]
fn discover_treats_a_git_file_as_the_root_of_a_linked_worktree() {
    let outer = tempfile::tempdir().expect("tempdir");
    write_config(outer.path());
    let worktree = outer.path().join("wt");
    fs::create_dir(&worktree).expect("mkdir");
    fs::write(
        worktree.join(".git"),
        "gitdir: /somewhere/.git/worktrees/wt\n",
    )
    .expect("write");
    assert_eq!(discover_config(&worktree).expect("discover"), None);
    write_config(&worktree);
    assert_eq!(
        discover_config(&worktree).expect("discover"),
        Some(worktree.join("phase.toml"))
    );
}

#[test]
fn discover_ignores_a_directory_named_phase_toml() {
    let repo = tempfile::tempdir().expect("tempdir");
    fs::create_dir(repo.path().join(".git")).expect("mkdir .git");
    fs::create_dir(repo.path().join("phase.toml")).expect("mkdir");
    assert_eq!(discover_config(repo.path()).expect("discover"), None);
}

#[test]
fn discover_without_a_git_root_still_checks_the_start_directory() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_config(dir.path());
    assert_eq!(
        discover_config(dir.path()).expect("discover"),
        Some(dir.path().join("phase.toml"))
    );
}

#[test]
fn load_config_reads_and_compiles_the_file() {
    let repo = tempfile::tempdir().expect("tempdir");
    let path = repo.path().join("phase.toml");
    fs::write(&path, format!("{MINIMAL}presets = [\"rust\"]\n")).expect("write");
    let config = load_config(&path).expect("load");
    assert_eq!(config.raw.presets, strings(&["rust"]));
    assert!(config.blocked_in_code_match("cargo test").is_some());
}

#[test]
fn load_config_errors_name_the_file() {
    let repo = tempfile::tempdir().expect("tempdir");
    let path = repo.path().join("phase.toml");
    fs::write(&path, "target_branch = \"main\"\n").expect("write");
    let error = load_config(&path).expect_err("missing live_check_cmd");
    assert_config_error(&error);
    assert!(error.to_string().contains("phase.toml"), "{error}");
    assert!(error.to_string().contains("live_check_cmd"), "{error}");
}

#[test]
fn load_config_of_a_missing_file_is_a_config_error() {
    let repo = tempfile::tempdir().expect("tempdir");
    let error = load_config(&repo.path().join("phase.toml")).expect_err("missing");
    assert_config_error(&error);
    assert!(error.to_string().contains("cannot read"), "{error}");
}

#[test]
fn load_discovered_is_none_without_a_file_and_some_with_one() {
    let repo = tempfile::tempdir().expect("tempdir");
    fs::create_dir(repo.path().join(".git")).expect("mkdir .git");
    assert!(load_discovered(repo.path()).expect("load").is_none());
    write_config(repo.path());
    let config = load_discovered(repo.path()).expect("load").expect("some");
    assert_eq!(config.target_branch(), "main");
}

#[test]
fn load_discovered_reports_an_invalid_file() {
    let repo = tempfile::tempdir().expect("tempdir");
    fs::create_dir(repo.path().join(".git")).expect("mkdir .git");
    fs::write(repo.path().join("phase.toml"), "live_check_cmd = \n").expect("write");
    let error = load_discovered(repo.path()).expect_err("invalid");
    assert_config_error(&error);
}

// ------------------------------------------------------------ clean_cmd

#[test]
fn clean_cmd_defaults_to_none_and_is_read_when_set() {
    assert_eq!(ok(MINIMAL).raw.clean_cmd, None);
    let config = ok("live_check_cmd = \"x\"\nclean_cmd = \"make clean\"\n");
    assert_eq!(config.raw.clean_cmd.as_deref(), Some("make clean"));
}

#[test]
fn explicit_clean_cmd_wins_over_the_preset_default() {
    let config = ok("presets = [\"rust\"]\nclean_cmd = \"make clean\"\nlive_check_cmd = \"x\"\n");
    assert_eq!(config.effective_clean_cmd(), Some("make clean"));
}

#[test]
fn rust_preset_cleans_the_dev_profile_only() {
    let config = ok("presets = [\"rust\"]\nlive_check_cmd = \"x\"\n");
    assert_eq!(
        config.effective_clean_cmd(),
        Some("cargo clean --profile dev")
    );
    assert_eq!(
        StackPreset::Rust.default_clean_cmd(),
        Some("cargo clean --profile dev")
    );
}

#[test]
fn flutter_preset_default_is_flutter_clean() {
    let config = ok("presets = [\"flutter\"]\nlive_check_cmd = \"x\"\n");
    assert_eq!(config.effective_clean_cmd(), Some("flutter clean"));
}

#[test]
fn python_and_node_presets_have_no_clean_default() {
    assert_eq!(StackPreset::Python.default_clean_cmd(), None);
    assert_eq!(StackPreset::Node.default_clean_cmd(), None);
    let config = ok("presets = [\"python\", \"node\"]\nlive_check_cmd = \"x\"\n");
    assert_eq!(config.effective_clean_cmd(), None);
}

#[test]
fn first_preset_with_a_clean_default_is_used() {
    let config = ok("presets = [\"python\", \"flutter\", \"rust\"]\nlive_check_cmd = \"x\"\n");
    assert_eq!(config.effective_clean_cmd(), Some("flutter clean"));
}

#[test]
fn no_preset_and_no_clean_cmd_gives_none() {
    assert_eq!(ok(MINIMAL).effective_clean_cmd(), None);
}

#[test]
fn empty_clean_cmd_falls_back_to_the_preset_default() {
    let config = ok("presets = [\"rust\"]\nclean_cmd = \"  \"\nlive_check_cmd = \"x\"\n");
    assert_eq!(
        config.effective_clean_cmd(),
        Some("cargo clean --profile dev")
    );
    let bare = ok("clean_cmd = \"\"\nlive_check_cmd = \"x\"\n");
    assert_eq!(bare.effective_clean_cmd(), None);
}

// ------------------------------------------------- effective_clean_cmd_in

/// Writes an empty `Cargo.toml` at `root/relative`, creating its folders.
fn manifest(root: &Path, relative: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().expect("a parent folder")).expect("mkdir");
    fs::write(path, "").expect("write Cargo.toml");
}

fn rust_config() -> CompiledConfig {
    ok(&format!("{MINIMAL}presets = [\"rust\"]\n"))
}

#[test]
fn clean_in_a_root_workspace_is_the_preset_default() {
    let root = tempfile::tempdir().expect("tempdir");
    manifest(root.path(), "Cargo.toml");
    manifest(root.path(), "crates/Cargo.toml");
    assert_eq!(
        rust_config().effective_clean_cmd_in(root.path()),
        Some("cargo clean --profile dev".to_string())
    );
}

#[test]
fn clean_in_sub_folder_workspaces_uses_manifest_paths() {
    let root = tempfile::tempdir().expect("tempdir");
    manifest(root.path(), "crates/Cargo.toml");
    manifest(root.path(), "crates/sub/Cargo.toml");
    manifest(root.path(), "tools/x/Cargo.toml");
    assert_eq!(
        rust_config().effective_clean_cmd_in(root.path()),
        Some(
            "cargo clean --profile dev --manifest-path crates/Cargo.toml && cargo clean --profile dev --manifest-path tools/x/Cargo.toml"
                .to_string()
        )
    );
}

#[test]
fn clean_ignores_target_node_modules_and_hidden_folders() {
    let root = tempfile::tempdir().expect("tempdir");
    manifest(root.path(), "target/Cargo.toml");
    manifest(root.path(), "node_modules/pkg/Cargo.toml");
    manifest(root.path(), ".cache/Cargo.toml");
    manifest(root.path(), "app/.hidden/Cargo.toml");
    assert_eq!(rust_config().effective_clean_cmd_in(root.path()), None);
}

#[test]
fn clean_does_not_look_three_folders_deep() {
    let root = tempfile::tempdir().expect("tempdir");
    manifest(root.path(), "a/b/c/Cargo.toml");
    assert_eq!(rust_config().effective_clean_cmd_in(root.path()), None);
}

#[test]
fn clean_without_any_cargo_manifest_is_none_for_a_rust_only_config() {
    let root = tempfile::tempdir().expect("tempdir");
    fs::create_dir(root.path().join("src")).expect("mkdir");
    fs::write(root.path().join("src").join("main.rs"), "").expect("write");
    assert_eq!(rust_config().effective_clean_cmd_in(root.path()), None);
}

#[test]
fn a_manifest_path_with_spaces_is_quoted() {
    let root = tempfile::tempdir().expect("tempdir");
    manifest(root.path(), "my crates/Cargo.toml");
    assert_eq!(
        rust_config().effective_clean_cmd_in(root.path()),
        Some("cargo clean --profile dev --manifest-path \"my crates/Cargo.toml\"".to_string())
    );
}

#[test]
fn a_later_preset_gives_the_clean_when_rust_finds_no_workspace() {
    let root = tempfile::tempdir().expect("tempdir");
    let config = ok(&format!("{MINIMAL}presets = [\"rust\", \"flutter\"]\n"));
    assert_eq!(
        config.effective_clean_cmd_in(root.path()),
        Some("flutter clean".to_string())
    );
}

#[test]
fn a_set_clean_cmd_always_wins_over_the_folder_search() {
    let root = tempfile::tempdir().expect("tempdir");
    manifest(root.path(), "Cargo.toml");
    manifest(root.path(), "crates/Cargo.toml");
    let config = ok(&format!(
        "{MINIMAL}presets = [\"rust\"]\nclean_cmd = \"make clean\"\n"
    ));
    assert_eq!(
        config.effective_clean_cmd_in(root.path()),
        Some("make clean".to_string())
    );
    let empty = tempfile::tempdir().expect("tempdir");
    assert_eq!(
        config.effective_clean_cmd_in(empty.path()),
        Some("make clean".to_string())
    );
}

// ------------------------------------------------------------ land_check_cmd

#[test]
fn land_check_cmd_defaults_to_none_and_is_read_when_set() {
    assert_eq!(ok(MINIMAL).raw.land_check_cmd, None);
    let config = ok("live_check_cmd = \"x\"\nland_check_cmd = \"make check\"\n");
    assert_eq!(config.raw.land_check_cmd.as_deref(), Some("make check"));
}

#[test]
fn empty_land_check_cmd_is_rejected_with_its_line() {
    let message = failure(&format!(
        "{MINIMAL}presets = [\"rust\"]\nland_check_cmd = \"  \"\n"
    ));
    assert!(message.contains("land_check_cmd"), "{message}");
    assert!(message.contains("line 3"), "{message}");
}

#[test]
fn explicit_land_check_cmd_wins_over_the_preset_default() {
    let config =
        ok("presets = [\"rust\"]\nland_check_cmd = \"make check\"\nlive_check_cmd = \"x\"\n");
    assert_eq!(config.effective_land_check_cmd(), Some("make check"));
}

#[test]
fn rust_preset_lands_with_cargo_check_all_targets() {
    let config = ok("presets = [\"rust\"]\nlive_check_cmd = \"x\"\n");
    assert_eq!(
        config.effective_land_check_cmd(),
        Some("cargo check --all-targets")
    );
    assert_eq!(
        StackPreset::Rust.default_land_check_cmd(),
        Some("cargo check --all-targets")
    );
}

#[test]
fn flutter_preset_lands_with_flutter_analyze() {
    let config = ok("presets = [\"flutter\"]\nlive_check_cmd = \"x\"\n");
    assert_eq!(config.effective_land_check_cmd(), Some("flutter analyze"));
}

#[test]
fn python_preset_has_no_land_check_default() {
    assert_eq!(StackPreset::Python.default_land_check_cmd(), None);
    assert_eq!(StackPreset::Node.default_land_check_cmd(), None);
    let python = ok("presets = [\"python\"]\nlive_check_cmd = \"x\"\n");
    assert_eq!(python.effective_land_check_cmd(), None);
    assert_eq!(ok(MINIMAL).effective_land_check_cmd(), None);
}

// ------------------------------------------------------------ deferred_checks

#[test]
fn deferred_checks_defaults_to_cycle_when_the_key_is_missing() {
    assert_eq!(ok(MINIMAL).raw.deferred_checks, DeferredChecks::Cycle);
    assert_eq!(ok(MINIMAL).deferred_checks(), DeferredChecks::Cycle);
    assert_eq!(
        PhaseConfig::default().deferred_checks,
        DeferredChecks::Cycle
    );
}

#[test]
fn deferred_checks_all_is_read_when_set() {
    let config = ok("live_check_cmd = \"x\"\ndeferred_checks = \"all\"\n");
    assert_eq!(config.raw.deferred_checks, DeferredChecks::All);
    assert_eq!(config.deferred_checks(), DeferredChecks::All);
}

#[test]
fn unknown_deferred_checks_value_names_both_allowed_values() {
    let message = failure("live_check_cmd = \"x\"\ndeferred_checks = \"some\"\n");
    assert!(message.contains("some"), "{message}");
    assert!(message.contains("cycle"), "{message}");
    assert!(message.contains("all"), "{message}");
}

// ------------------------------------------------ test_scope, max_test_minutes

#[test]
fn test_scope_defaults_to_changed_when_the_key_is_missing() {
    assert_eq!(ok(MINIMAL).raw.test_scope, TestScope::Changed);
    assert_eq!(ok(MINIMAL).test_scope(), TestScope::Changed);
    assert_eq!(PhaseConfig::default().test_scope, TestScope::Changed);
}

#[test]
fn test_scope_all_and_changed_are_read_when_set() {
    let all = ok("live_check_cmd = \"x\"\ntest_scope = \"all\"\n");
    assert_eq!(all.raw.test_scope, TestScope::All);
    assert_eq!(all.test_scope(), TestScope::All);

    let changed = ok("live_check_cmd = \"x\"\ntest_scope = \"changed\"\n");
    assert_eq!(changed.test_scope(), TestScope::Changed);
}

#[test]
fn unknown_test_scope_value_names_both_allowed_values() {
    let message = failure("live_check_cmd = \"x\"\ntest_scope = \"some\"\n");
    assert!(message.contains("some"), "{message}");
    assert!(message.contains("changed"), "{message}");
    assert!(message.contains("all"), "{message}");
}

#[test]
fn max_test_minutes_is_unset_by_default() {
    assert_eq!(ok(MINIMAL).raw.max_test_minutes, None);
    assert_eq!(ok(MINIMAL).max_test_minutes(), None);
    assert_eq!(PhaseConfig::default().max_test_minutes, None);
}

#[test]
fn max_test_minutes_is_read_when_set() {
    let whole = ok("live_check_cmd = \"x\"\nmax_test_minutes = 30\n");
    assert_eq!(whole.raw.max_test_minutes, Some(30.0));
    assert_eq!(whole.max_test_minutes(), Some(30.0));

    let fractional = ok("live_check_cmd = \"x\"\nmax_test_minutes = 2.5\n");
    assert_eq!(fractional.max_test_minutes(), Some(2.5));
}

#[test]
fn max_test_minutes_zero_or_less_is_a_config_error_on_its_line() {
    for value in ["0", "-5", "0.0"] {
        let message = failure(&format!(
            "live_check_cmd = \"x\"\nmax_test_minutes = {value}\n"
        ));
        assert!(message.contains("max_test_minutes"), "{message}");
        assert!(message.contains("line 2"), "{message}");
        assert!(message.contains("positive"), "{message}");
    }
}

#[test]
fn max_test_minutes_nan_or_infinite_is_a_config_error() {
    for value in ["nan", "inf"] {
        let message = failure(&format!(
            "live_check_cmd = \"x\"\nmax_test_minutes = {value}\n"
        ));
        assert!(message.contains("max_test_minutes"), "{message}");
    }
}

#[test]
fn max_test_minutes_that_is_not_a_number_is_a_config_error() {
    assert!(!failure("live_check_cmd = \"x\"\nmax_test_minutes = \"30\"\n").is_empty());
}

#[test]
fn retry_failed_alone_is_off_by_default_and_takes_only_true_or_false() {
    assert!(!ok(MINIMAL).retry_failed_alone());
    assert!(!PhaseConfig::default().retry_failed_alone);
    for value in [true, false] {
        let config = ok(&format!(
            "live_check_cmd = \"x\"\nretry_failed_alone = {value}\n"
        ));
        assert_eq!(config.raw.retry_failed_alone, value);
        assert_eq!(config.retry_failed_alone(), value);
    }
    let message = failure("live_check_cmd = \"x\"\nretry_failed_alone = \"yes\"\n");
    assert!(message.contains("line 2"), "{message}");
}

// --------------------------------------------------------------- test_select

#[test]
fn test_select_defaults_when_the_table_is_missing() {
    let config = ok(MINIMAL);
    assert_eq!(config.raw.test_select, TestSelectConfig::default());
    assert_eq!(
        PhaseConfig::default().test_select,
        TestSelectConfig::default()
    );
    assert!(config.test_select_enforced());
    assert!(config.raw.test_select.exception.is_empty());
    assert!(config.test_select_ignore().is_empty());
    assert!(config.test_select_global().is_empty());
    assert_eq!(config.js_runner(), None);
    assert!(!config.dart_integration_tests());
    assert!(config.dart_batch());
    assert!(config.vitest_batch());
    assert!(config.python_roots().is_empty());
    assert!(config.test_select_separate().is_empty());
    let expected_jobs = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1);
    assert_eq!(default_test_jobs(), expected_jobs);
    assert_eq!(config.tracer_mode(), TracerMode::Auto);
    assert_eq!(config.test_jobs(), expected_jobs);
    assert_eq!(config.raw.test_select.tracer, TracerMode::Auto);
    assert_eq!(config.raw.test_select.jobs, expected_jobs);
}

/// One `[[test_select.exception]]` table with the values as TOML text.
fn exception(stack: &str, reason: &str, until: &str) -> String {
    format!("[[test_select.exception]]\nstack = {stack}\nreason = {reason}\nuntil = {until}\n")
}

#[test]
fn test_select_enforce_and_exceptions_are_read() {
    let config = ok(&format!("{MINIMAL}[test_select]\nenforce = false\n"));
    assert!(!config.test_select_enforced());

    let text = format!(
        "{MINIMAL}{}{}{}{}",
        exception("\"rust\"", "\"a\"", "\"1.9.0\""),
        exception("\"python\"", "\"b\"", "\"2027-01-31\""),
        exception("\"js\"", "\"c\"", "\"2.0.10\""),
        exception("\"dart\"", "\"d\"", "\"2028-02-29\""),
    );
    let config = ok(&text);
    assert!(config.test_select_enforced());
    for (stack, reason, until) in [
        (Stack::Rust, "a", "1.9.0"),
        (Stack::Python, "b", "2027-01-31"),
        (Stack::Js, "c", "2.0.10"),
        (Stack::Dart, "d", "2028-02-29"),
    ] {
        let found = config.test_select_exception(stack).expect("exception");
        assert_eq!(found.reason, reason);
        assert_eq!(found.until.to_string(), until);
    }
    assert!(ok(MINIMAL).test_select_exception(Stack::Rust).is_none());

    let written = serde_json::to_string(&config.raw).expect("serialize");
    let read: PhaseConfig = serde_json::from_str(&written).expect("read back");
    assert_eq!(read, config.raw);
}

#[test]
fn test_select_exception_needs_all_three_valid_keys() {
    for missing in ["stack", "reason", "until"] {
        let table: String = exception("\"rust\"", "\"why\"", "\"1.9.0\"")
            .lines()
            .filter(|line| !line.starts_with(missing))
            .map(|line| format!("{line}\n"))
            .collect();
        let message = failure(&format!("{MINIMAL}{table}"));
        assert!(message.contains(missing), "{missing}: {message}");
    }

    let message = failure(&format!(
        "{MINIMAL}{}",
        exception("\"go\"", "\"why\"", "\"1.9.0\"")
    ));
    assert!(message.contains("go"), "{message}");

    let message = failure(&format!(
        "{MINIMAL}{}",
        exception("\"rust\"", "\"  \"", "\"1.9.0\"")
    ));
    assert!(message.contains("empty reason"), "{message}");
    assert!(message.contains("line 2"), "{message}");

    for until in [
        "",
        "soon",
        "1.9",
        "1.9.0.1",
        "v1.9.0",
        "1.9.0-dev",
        "1..0",
        "+1.9.0",
        "2027-13-01",
        "2027-02-29",
        "27-01-31",
        "2027-1-31",
        "2027-001-1",
        "2027/01/31",
    ] {
        let message = failure(&format!(
            "{MINIMAL}{}",
            exception("\"rust\"", "\"why\"", &format!("\"{until}\""))
        ));
        assert!(
            message.contains("must be a phase version"),
            "{until}: {message}"
        );
    }
}

#[test]
fn test_select_refuses_a_second_exception_for_one_stack() {
    let message = failure(&format!(
        "{MINIMAL}{}{}",
        exception("\"js\"", "\"one\"", "\"1.9.0\""),
        exception("\"js\"", "\"two\"", "\"2027-01-31\""),
    ));
    assert!(message.contains("`js` is set more than once"), "{message}");
    assert!(message.contains("line 6"), "{message}");
}

#[test]
fn test_select_exception_expires_from_its_version_or_day_on() {
    let day = |text: &str| text.parse::<chrono::NaiveDate>().expect("date");
    let config = ok(&format!(
        "{MINIMAL}{}{}",
        exception("\"rust\"", "\"a\"", "\"1.10.0\""),
        exception("\"js\"", "\"b\"", "\"2027-01-31\""),
    ));

    let by_version = config.test_select_exception(Stack::Rust).expect("rust");
    for (version, expired) in [
        ("1.9.0", false),
        ("1.9.99", false),
        ("1.10.0-dev", true),
        ("1.10.0", true),
        ("1.10.1", true),
        ("2.0.0", true),
        ("unknown", true),
    ] {
        let found = by_version.is_expired(version, day("2099-01-01"));
        assert_eq!(found, expired, "{version}");
    }

    let by_date = config.test_select_exception(Stack::Js).expect("js");
    for (today, expired) in [
        ("2026-12-31", false),
        ("2027-01-30", false),
        ("2027-01-31", true),
        ("2027-02-01", true),
    ] {
        assert_eq!(by_date.is_expired("99.0.0", day(today)), expired, "{today}");
    }
}

#[test]
fn test_select_tracer_and_jobs_are_read() {
    let config = ok(&format!(
        "{MINIMAL}[test_select]\ntracer = \"off\"\njobs = 4\n"
    ));
    assert_eq!(config.tracer_mode(), TracerMode::Off);
    assert_eq!(config.test_jobs(), 4);

    let serial = ok(&format!("{MINIMAL}[test_select]\njobs = 1\n"));
    assert_eq!(serial.test_jobs(), 1);

    let config = ok(&format!("{MINIMAL}[test_select]\ntracer = \"auto\"\n"));
    assert_eq!(config.tracer_mode(), TracerMode::Auto);
    assert_eq!(config.test_jobs(), default_test_jobs());
}

#[test]
fn test_select_tracer_rejects_an_unknown_mode() {
    for value in ["\"on\"", "\"Auto\"", "true", "1"] {
        let message = failure(&format!("{MINIMAL}[test_select]\ntracer = {value}\n"));
        assert!(message.contains("tracer"), "{value}: {message}");
    }
}

#[test]
fn test_select_jobs_must_be_at_least_one() {
    let message = failure(&format!("{MINIMAL}[test_select]\njobs = 0\n"));
    assert!(message.contains("test_select.jobs"), "{message}");
    assert!(message.contains("at least 1"), "{message}");
    let line = format!("{MINIMAL}[test_select]\n").lines().count() + 1;
    assert!(message.contains(&format!("line {line}")), "{message}");

    for value in ["-1", "\"2\"", "1.5"] {
        let message = failure(&format!("{MINIMAL}[test_select]\njobs = {value}\n"));
        assert!(message.contains("jobs"), "{value}: {message}");
    }
}

#[test]
fn test_select_table_is_read_field_by_field() {
    let text = format!(
        "{MINIMAL}[test_select]\n\
         ignore = [\"docs/**\", \"*.md\"]\n\
         global = [\"Cargo.lock\"]\n\
         python_runner = \"pytest -q\"\n\
         js_runner = \"npm test --\"\n\
         dart_integration_tests = true\n\
         dart_batch = false\n\
         vitest_batch = true\n\
         python_roots = [\"backend/src\"]\n\
         separate = [\"mobile/\", \"native/ffi\"]\n"
    );
    let config = ok(&text);
    let select = &config.raw.test_select;
    assert_eq!(select.ignore, strings(&["docs/**", "*.md"]));
    assert_eq!(select.global, strings(&["Cargo.lock"]));
    assert_eq!(select.python_runner.as_deref(), Some("pytest -q"));
    assert_eq!(select.js_runner.as_deref(), Some("npm test --"));
    assert!(select.dart_integration_tests);
    assert_eq!(select.python_roots, strings(&["backend/src"]));
    assert_eq!(select.separate, strings(&["mobile/", "native/ffi"]));

    assert_eq!(config.test_select_ignore(), strings(&["docs/**", "*.md"]));
    assert_eq!(config.test_select_global(), strings(&["Cargo.lock"]));
    assert_eq!(config.js_runner(), Some("npm test --"));
    assert!(config.dart_integration_tests());
    assert!(!config.dart_batch());
    assert!(config.vitest_batch());
    assert_eq!(config.python_roots(), strings(&["backend/src"]));
    assert_eq!(
        config.test_select_separate(),
        strings(&["mobile/", "native/ffi"])
    );
}

#[test]
fn vitest_batch_is_off_with_js_runner_unless_set() {
    let read = |keys: &str| ok(&format!("{MINIMAL}[test_select]\n{keys}")).vitest_batch();
    assert!(read(""));
    assert!(!read("vitest_batch = false\n"));
    assert!(!read("js_runner = \"npm test\"\n"));
    assert!(read("js_runner = \"npm test\"\nvitest_batch = true\n"));
    assert!(!read("js_runner = \"npm test\"\nvitest_batch = false\n"));
    // A blank js_runner counts as not set.
    assert!(read("js_runner = \"  \"\n"));
}

#[test]
fn test_select_shared_files_defaults_to_empty_and_is_read() {
    assert!(ok(MINIMAL).test_select_shared_files().is_empty());
    let config = ok(&format!(
        "{MINIMAL}[test_select]\nshared_files = [\"debug.log\", \"%TEMP%/x/**\"]\n"
    ));
    assert_eq!(
        config.test_select_shared_files(),
        strings(&["debug.log", "%TEMP%/x/**"])
    );
}

#[test]
fn shared_files_patterns_match_repository_and_absolute_paths() {
    let relative = strings(&["debug.log", "out/*.bin"]);
    assert!(is_shared_file("a/debug.log", &relative));
    assert!(is_shared_file("out\\x.bin", &relative));
    assert!(!is_shared_file("a/out/x.bin", &relative));
    assert!(!is_shared_file("C:/a/debug.log", &relative));

    let drive = strings(&["C:\\ProgramData\\Vendor\\**"]);
    assert!(is_shared_file("c:/programdata/VENDOR/Drs/a.bin", &drive));
    assert!(!is_shared_file("D:/ProgramData/Vendor/a.bin", &drive));
    assert!(!is_shared_file("ProgramData/Vendor/a.bin", &drive));

    // Cargo sets CARGO_MANIFEST_DIR for the test process.
    let variable = strings(&["%CARGO_MANIFEST_DIR%/logs/*"]);
    let inside = format!("{}/LOGS/a.log", env!("CARGO_MANIFEST_DIR"));
    assert!(is_shared_file(&inside, &variable));
    let unset = strings(&["%PHASE_NO_SUCH_VARIABLE%/logs/*"]);
    assert!(!is_shared_file(&inside, &unset));
}

#[test]
fn python_runner_defaults_to_uv_only_when_the_project_has_a_uv_lock() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let config = ok(MINIMAL);
    assert_eq!(config.python_runner_in(dir.path()), DEFAULT_PYTHON_RUNNER);
    assert_eq!(DEFAULT_PYTHON_RUNNER, "python -m pytest");

    fs::write(dir.path().join(UV_LOCK_FILE_NAME), "").expect("write uv.lock");
    assert_eq!(config.python_runner_in(dir.path()), UV_PYTHON_RUNNER);
    assert_eq!(UV_PYTHON_RUNNER, "uv run pytest");
}

#[test]
fn configured_runners_win_over_the_defaults_and_are_trimmed() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    fs::write(dir.path().join(UV_LOCK_FILE_NAME), "").expect("write uv.lock");
    let config = ok(&format!(
        "{MINIMAL}[test_select]\npython_runner = \"  pytest -q  \"\njs_runner = \" npm test \"\n"
    ));
    assert_eq!(config.python_runner_in(dir.path()), "pytest -q");
    assert_eq!(config.js_runner(), Some("npm test"));
}

#[test]
fn test_select_rejects_an_empty_entry_with_its_line() {
    for (key, value) in [
        ("ignore", "[\"docs/\", \" \"]"),
        ("shared_files", "[\"debug.log\", \" \"]"),
        ("global", "[\"\"]"),
        ("python_roots", "[\" \"]"),
        ("separate", "[\"mobile/\", \"\"]"),
    ] {
        let message = failure(&format!("{MINIMAL}[test_select]\n{key} = {value}\n"));
        assert!(message.contains(&format!("test_select.{key}")), "{message}");
        assert!(message.contains("line 3"), "{message}");
    }
}

#[test]
fn test_select_separate_rejects_absolute_and_root_entries_with_the_line() {
    for value in [
        r#""/mobile/""#,
        r#""\\mobile""#,
        r#""C:/work/mobile""#,
        r#"".""#,
        r#""./""#,
    ] {
        let message = failure(&format!("{MINIMAL}[test_select]\nseparate = [{value}]\n"));
        assert!(
            message.contains("test_select.separate entry"),
            "{value}: {message}"
        );
        assert!(message.contains("line 3"), "{value}: {message}");
    }
}

#[test]
fn test_select_runner_set_but_empty_is_a_config_error_with_its_line() {
    for key in ["python_runner", "js_runner"] {
        let message = failure(&format!("{MINIMAL}[test_select]\n{key} = \"  \"\n"));
        assert!(
            message.contains(&format!("test_select.{key} is set but empty")),
            "{message}"
        );
        assert!(message.contains("line 3"), "{message}");
    }
}

#[test]
fn test_select_rust_args_are_empty_by_default_and_kept_as_written() {
    assert!(ok(MINIMAL).rust_args().is_empty());
    for args in [
        &["--all-features"][..],
        &["--features", "a,b", "--locked"],
        &["--features=a,b", "--no-default-features"],
        &["-F", "a b", "-j", "2", "-vv"],
        &["-Fa", "-j2", "--release", "--profile", "ci"],
        &["--target", "x86_64-pc-windows-msvc", "--offline"],
    ] {
        let config = ok(&format!(
            "{MINIMAL}[test_select]\nrust_args = {}\n",
            serde_json::to_string(args).unwrap()
        ));
        assert_eq!(config.rust_args(), strings(args));
    }
}

#[test]
fn test_select_rust_args_refuse_what_changes_the_tests_or_the_output() {
    let refused = |args: &[&str], reason: &str| {
        let message = failure(&format!(
            "{MINIMAL}[test_select]\nrust_args = {}\n",
            serde_json::to_string(args).unwrap()
        ));
        assert!(message.contains("test_select.rust_args"), "{message}");
        assert!(message.contains(reason), "{args:?}: {message}");
        assert!(message.contains("line 3"), "{args:?}: {message}");
    };

    for entry in [
        "--",
        "-p",
        "-pdemo",
        "--package",
        "--package=demo",
        "--workspace",
        "--all",
        "--exclude",
        "--lib",
        "--bin",
        "--bin=x",
        "--bins",
        "--test",
        "--test=x",
        "--tests",
        "--example",
        "--examples",
        "--bench",
        "--benches",
        "--all-targets",
        "--doc",
        "--no-run",
        "--help",
        "some_test",
    ] {
        refused(&[entry], "change which tests run");
        refused(&["--all-features", entry], "change which tests run");
    }
    for entry in [
        "--message-format",
        "--message-format=json",
        "--manifest-path",
        "--manifest-path=x/Cargo.toml",
        "--target-dir",
        "--target-dir=out",
    ] {
        refused(&[entry], "where phase finds the project or its output");
    }
    refused(&["--all-features", " "], "empty entry");
    // Only the value of the option before it may lack the dash.
    refused(&["--all-features", "a"], "is not an option");
    refused(&["--features", "a", "b"], "is not an option");
    refused(&["--features=a", "b"], "is not an option");
    refused(&["--features"], "needs a value");
    refused(&["--features", "--lib"], "needs a value");
    // A cluster of short options could hide a package.
    refused(&["-vpdemo"], "use the long form");
}

#[test]
fn test_select_unknown_key_and_wrong_type_are_config_errors() {
    let message = failure(&format!("{MINIMAL}[test_select]\nignore_files = []\n"));
    assert!(message.contains("ignore_files"), "{message}");
    let message = failure(&format!(
        "{MINIMAL}[test_select]\ndart_integration_tests = \"yes\"\n"
    ));
    assert!(message.contains("line 3"), "{message}");
}

// ------------------------------------------------------------ test_stages (DEC-064)

/// Two valid `[[test_stages]]` tables after the minimal config.
fn with_stages(stages: &str) -> String {
    format!("{MINIMAL}test_cmd = \"cargo test\"\n{stages}")
}

const TWO_STAGES: &str = "[[test_stages]]\nname = \"quick\"\ncmd = \"cargo fmt --check\"\n\n[[test_stages]]\nname = \"unit-tests_2\"\ncmd = \"cargo test --lib\"\n";

#[test]
fn test_stages_default_to_empty() {
    let config = ok(MINIMAL);
    assert!(config.raw.test_stages.is_empty());
    assert!(config.test_stages().is_empty());
}

#[test]
fn test_stages_parse_in_the_written_order() {
    let config = ok(&with_stages(TWO_STAGES));
    assert_eq!(
        config.test_stages(),
        [
            TestStage {
                name: "quick".to_owned(),
                cmd: "cargo fmt --check".to_owned(),
            },
            TestStage {
                name: "unit-tests_2".to_owned(),
                cmd: "cargo test --lib".to_owned(),
            },
        ]
    );
    assert_eq!(config.raw.test_cmd.as_deref(), Some("cargo test"));
}

#[test]
fn test_stage_name_rules() {
    for name in ["quick", "Unit_2", "a-b", "9"] {
        assert!(is_valid_stage_name(name), "{name}");
    }
    for name in ["", "two words", "a.b", "a/b", "é", "quick!"] {
        assert!(!is_valid_stage_name(name), "{name}");
    }
}

#[test]
fn test_stage_with_a_bad_name_is_a_config_error_with_its_line() {
    let message = failure(&with_stages(
        "[[test_stages]]\nname = \"quick\"\ncmd = \"x\"\n\n[[test_stages]]\nname = \"two words\"\ncmd = \"y\"\n",
    ));
    assert!(message.contains("`two words`"), "{message}");
    assert!(message.contains("letters, digits"), "{message}");
    assert!(message.contains("line 7"), "{message}");
}

#[test]
fn test_stage_with_an_empty_name_is_a_config_error() {
    for name in ["\"\"", "\"  \""] {
        let message = failure(&with_stages(&format!(
            "[[test_stages]]\nname = {name}\ncmd = \"x\"\n"
        )));
        assert!(message.contains("empty name"), "{message}");
        assert!(message.contains("line 3"), "{message}");
    }
}

#[test]
fn duplicate_test_stage_names_are_a_config_error() {
    let message = failure(&with_stages(
        "[[test_stages]]\nname = \"quick\"\ncmd = \"x\"\n\n[[test_stages]]\nname = \"quick\"\ncmd = \"y\"\n",
    ));
    assert!(message.contains("`quick`"), "{message}");
    assert!(message.contains("more than once"), "{message}");
    assert!(message.contains("line 7"), "{message}");
}

#[test]
fn test_stage_with_an_empty_cmd_is_a_config_error() {
    for cmd in ["\"\"", "\"   \""] {
        let message = failure(&with_stages(&format!(
            "[[test_stages]]\nname = \"quick\"\ncmd = {cmd}\n"
        )));
        assert!(message.contains("`quick` has an empty cmd"), "{message}");
    }
}

#[test]
fn test_stage_needs_both_keys_and_no_others() {
    let message = failure(&with_stages("[[test_stages]]\nname = \"quick\"\n"));
    assert!(message.contains("cmd"), "{message}");
    let message = failure(&with_stages(
        "[[test_stages]]\nname = \"quick\"\ncmd = \"x\"\nparallel = true\n",
    ));
    assert!(message.contains("parallel"), "{message}");
}

#[test]
fn test_stage_cmd_is_not_blocked_in_code_by_itself() {
    // Only test_cmd and build_cmd add a CODE pattern; a quick stage such as
    // `cargo clippy` must stay runnable in CODE.
    let config = ok(&with_stages(
        "[[test_stages]]\nname = \"lint\"\ncmd = \"cargo clippy --all-targets\"\n",
    ));
    assert!(
        config
            .blocked_in_code_match("cargo clippy --all-targets")
            .is_none()
    );
}

// ------------------------------------------------------------ test_stages are accepted by the owner (DEC-064)

fn stage(name: &str, cmd: &str) -> TestStage {
    TestStage {
        name: name.to_owned(),
        cmd: cmd.to_owned(),
    }
}

fn stages_config(stages: &[TestStage]) -> PhaseConfig {
    let mut config = ok(&with_stages("")).raw;
    config.test_stages = stages.to_vec();
    config
}

/// The keys and kinds of the changes from `old` to `new` stages.
fn stage_changes(old: &[TestStage], new: &[TestStage]) -> Vec<(String, ChangeKind)> {
    classify(&stages_config(old), &stages_config(new))
        .into_iter()
        .map(|change| (change.key, change.kind))
        .collect()
}

#[test]
fn unchanged_test_stages_are_no_change() {
    let stages = [stage("quick", "cargo fmt --check")];
    assert!(stage_changes(&stages, &stages).is_empty());
}

#[test]
fn every_test_stages_change_is_loosening() {
    let quick = stage("quick", "cargo fmt --check");
    let unit = stage("unit", "cargo test --lib");

    // Added.
    assert_eq!(
        stage_changes(std::slice::from_ref(&quick), &[quick.clone(), unit.clone()]),
        [("test_stages.unit".to_owned(), ChangeKind::Loosening)]
    );
    // Removed.
    assert_eq!(
        stage_changes(&[quick.clone(), unit.clone()], std::slice::from_ref(&quick)),
        [("test_stages.unit".to_owned(), ChangeKind::Loosening)]
    );
    // Command changed.
    assert_eq!(
        stage_changes(std::slice::from_ref(&quick), &[stage("quick", "cargo fmt")]),
        [("test_stages.quick".to_owned(), ChangeKind::Loosening)]
    );
    // Renamed: the old name is removed and the new one added.
    assert_eq!(
        stage_changes(
            std::slice::from_ref(&quick),
            &[stage("fast", "cargo fmt --check")]
        ),
        [
            ("test_stages.fast".to_owned(), ChangeKind::Loosening),
            ("test_stages.quick".to_owned(), ChangeKind::Loosening),
        ]
    );
    // Reordered.
    assert_eq!(
        stage_changes(&[quick.clone(), unit.clone()], &[unit, quick]),
        [("test_stages".to_owned(), ChangeKind::Loosening)]
    );
}

#[test]
fn a_test_stages_change_refuses_phase_start_until_the_owner_accepts() {
    let dir = tempfile::tempdir().expect("tempdir");
    let status = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .expect("run git init");
    assert!(status.success(), "git init failed");
    let repo = Repo::discover(dir.path()).expect("discover repo");

    let base = with_stages("");
    fs::write(dir.path().join("phase.toml"), &base).expect("write phase.toml");
    accept_for_start(&repo).expect("first accept");

    fs::write(dir.path().join("phase.toml"), with_stages(TWO_STAGES)).expect("write phase.toml");
    let error = accept_for_start(&repo).expect_err("a new stage must wait for the owner");
    assert_eq!(error.code(), "gate_refused", "{error}");
    let message = error.to_string();
    assert!(message.contains("test_stages.quick"), "{message}");
    assert!(message.contains("test_stages.unit-tests_2"), "{message}");
    assert!(error.fixes().iter().any(|fix| fix == OWNER_ACCEPT_COMMAND));
    let accepted = load_accepted(&repo)
        .expect("load accepted")
        .expect("accepted config");
    assert!(
        accepted.test_stages().is_empty(),
        "the accepted copy keeps the old stages"
    );
}

// ------------------------------------------------------------ probe settings (DEC-076)

#[test]
fn probe_settings_default_to_ten_minutes_and_five_per_cycle() {
    let config = ok(MINIMAL);
    assert_eq!(config.raw.probe_minutes, DEFAULT_PROBE_MINUTES);
    assert_eq!(config.probe_minutes(), 10.0);
    assert_eq!(config.probe_time_limit(), Some(Duration::from_secs(600)));
    assert_eq!(config.raw.probes_per_cycle, DEFAULT_PROBES_PER_CYCLE);
    assert_eq!(config.probes_per_cycle(), 5);
}

#[test]
fn probe_settings_parse_zero_and_custom_values() {
    let off = ok(&format!(
        "{MINIMAL}probe_minutes = 0\nprobes_per_cycle = 0\n"
    ));
    assert_eq!(off.probe_minutes(), 0.0);
    assert_eq!(off.probe_time_limit(), None);
    assert_eq!(off.probes_per_cycle(), 0);

    let custom = ok(&format!(
        "{MINIMAL}probe_minutes = 2.5\nprobes_per_cycle = 12\n"
    ));
    assert_eq!(custom.probe_minutes(), 2.5);
    assert_eq!(custom.probe_time_limit(), Some(Duration::from_secs(150)));
    assert_eq!(custom.probes_per_cycle(), 12);
}

#[test]
fn probe_settings_reject_invalid_values() {
    for value in ["-1", "-0.5", "nan", "inf", "1e300"] {
        let message = failure(&format!("{MINIMAL}probe_minutes = {value}\n"));
        assert!(message.contains("probe_minutes"), "{value}: {message}");
        assert!(message.contains("line 2"), "{value}: {message}");
    }
    assert!(!failure(&format!("{MINIMAL}probe_minutes = \"10\"\n")).is_empty());
    assert!(!failure(&format!("{MINIMAL}probes_per_cycle = -1\n")).is_empty());
    assert!(!failure(&format!("{MINIMAL}probes_per_cycle = \"5\"\n")).is_empty());
}

#[test]
fn init_template_documents_probe_keys_above_agents_and_parses_when_uncommented() {
    let text = render_config(&[StackPreset::Rust]);
    assert!(text.contains("# probe_minutes = 10"), "{text}");
    assert!(text.contains("# probes_per_cycle = 5"), "{text}");
    let agents = text.find("\n[agents]\n").expect("agents header");
    assert!(
        text.find("# probe_minutes = 10").expect("probe_minutes") < agents,
        "probe_minutes must sit above [agents]"
    );
    let uncommented = text
        .replace("live_check_cmd = \"\"", "live_check_cmd = \"echo ok\"")
        .replace("# probe_minutes = 10", "probe_minutes = 7")
        .replace("# probes_per_cycle = 5", "probes_per_cycle = 3");
    let config = ok(&uncommented);
    assert_eq!(config.probe_minutes(), 7.0);
    assert_eq!(config.probes_per_cycle(), 3);
}

#[test]
fn preset_test_runners_match_test_commands_and_allow_builds() {
    let config = ok(&format!(
        "{MINIMAL}presets = [\"python\", \"rust\", \"flutter\", \"node\"]\n"
    ));
    for refused in [
        "pytest",
        "pytest -q tests/",
        "uv run pytest -x",
        "unittest discover",
        "cargo test",
        "cargo test --test probe_tests",
        "cargo +nightly test",
        "cargo nextest run",
        "flutter test",
        "dart test",
        "npm test",
        "npm run test",
        "npm run test:unit",
        "pnpm test",
        "yarn test",
        "bun test",
        "pnpm vitest run",
        "vitest run",
        "jest --watch",
        "mocha",
        "playwright test",
    ] {
        assert!(
            config.test_runner_match(refused).is_some(),
            "expected test_runner_match to refuse `{refused}`"
        );
    }

    for allowed in [
        "cargo build",
        "cargo build --release --bin bench",
        "cargo check --all-targets",
        "flutter build apk",
        "npm run build",
        "python -m build",
        "echo \"cargo test\"",
        "mycargo test",
    ] {
        assert!(
            config.test_runner_match(allowed).is_none(),
            "expected test_runner_match to allow `{allowed}`"
        );
    }
}

// ------------------------------------------------- build_cache_dirs_in (T-323)

fn cargo_folder(root: &Path, folder: &str) {
    let dir = root.join(folder);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
}

fn cache_dirs(presets: &str, root: &Path) -> Vec<std::path::PathBuf> {
    ok(&format!("presets = [{presets}]\n{MINIMAL}")).build_cache_dirs_in(root)
}

#[test]
fn build_cache_dirs_in_adds_the_target_of_every_cargo_folder() {
    let root = tempfile::tempdir().unwrap();
    cargo_folder(root.path(), "crates");
    cargo_folder(root.path(), "app/src-tauri");
    let expected = [
        Path::new("target").to_path_buf(),
        Path::new("app/src-tauri/target").to_path_buf(),
        Path::new("crates/target").to_path_buf(),
    ];
    assert_eq!(cache_dirs("\"rust\"", root.path()), expected);

    // A Cargo.toml at the root changes nothing.
    cargo_folder(root.path(), "");
    assert_eq!(cache_dirs("\"rust\"", root.path()), expected);
}

#[test]
fn build_cache_dirs_in_lists_no_folder_inside_another() {
    let root = tempfile::tempdir().unwrap();
    cargo_folder(root.path(), "build");
    assert_eq!(
        cache_dirs("\"flutter\", \"rust\"", root.path()),
        ["build", ".dart_tool", "target"].map(std::path::PathBuf::from)
    );
}

#[test]
fn build_cache_dirs_in_is_empty_for_python_and_node() {
    let root = tempfile::tempdir().unwrap();
    cargo_folder(root.path(), "crates");
    assert!(cache_dirs("\"python\", \"node\"", root.path()).is_empty());
}
