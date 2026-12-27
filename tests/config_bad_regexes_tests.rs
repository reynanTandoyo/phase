#[path = "support/config.rs"]
mod support;

use phase::config::{AgentSpec, CompiledConfig, Effort, PhaseConfig, Runner};
use support::*;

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
