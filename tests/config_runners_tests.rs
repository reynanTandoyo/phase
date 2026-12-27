#[path = "support/config.rs"]
mod support;

use phase::config::{DEFAULT_LAUNCH_TEMPLATE, LAUNCH_PLACEHOLDERS, PhaseConfig, Runner};
use support::*;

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
