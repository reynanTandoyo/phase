//! Integration tests for frozen accepted `phase.toml` and `phase config accept|diff` (DEC-017).

#[path = "support/accepted.rs"]
mod support;

use phase::accepted::{Change, ChangeKind, classify};
use phase::config::{
    AgentSpec, DeferredChecks, Effort, PhaseConfig, Runner, RunnerConfig, TestScope,
};
use support::*;

fn classify_cache_gb(from: f64, to: f64) -> Vec<Change> {
    let mut old = base_config();
    old.max_build_cache_gb = from;
    let mut new = old.clone();
    new.max_build_cache_gb = to;
    classify(&old, &new)
}

#[test]
fn classify_identifies_no_changes_when_identical() {
    let old = base_config();
    let new = old.clone();
    assert!(classify(&old, &new).is_empty());
}

#[test]
fn classify_stricter_changes() {
    let mut old = base_config();
    old.block_edits_in_live_test = false;
    old.agents.enforce = false;

    let mut new = old.clone();
    new.presets.push("python".to_string());
    new.blocked_in_code.push("^npm\\s+test".to_string());
    new.blocked_in_test.push("^make\\b".to_string());
    new.clean_ignore.retain(|p| p != "DOSSIER/");
    new.live_edit_allowlist.retain(|p| p != "README.md");
    new.block_edits_in_live_test = true;
    new.agents.enforce = true;

    let changes = classify(&old, &new);
    assert_eq!(changes.len(), 7);
    assert!(changes.iter().all(|c| c.kind == ChangeKind::Stricter));

    let keys: Vec<&str> = changes.iter().map(|c| c.key.as_str()).collect();
    assert!(keys.contains(&"presets"));
    assert!(keys.contains(&"blocked_in_code"));
    assert!(keys.contains(&"blocked_in_test"));
    assert!(keys.contains(&"clean_ignore"));
    assert!(keys.contains(&"live_edit_allowlist"));
    assert!(keys.contains(&"block_edits_in_live_test"));
    assert!(keys.contains(&"agents.enforce"));
}

#[test]
fn classify_neutral_changes() {
    let old = base_config();
    let mut new = old.clone();
    new.target_branch = "develop".to_string();
    new.runners.insert(
        "claude".to_string(),
        RunnerConfig {
            launch: "custom-launcher --agent {runner} --model {model}".to_string(),
            installed_check: None,
        },
    );

    let changes = classify(&old, &new);
    assert_eq!(changes.len(), 2);
    assert!(changes.iter().all(|c| c.kind == ChangeKind::Neutral));

    let keys: Vec<&str> = changes.iter().map(|c| c.key.as_str()).collect();
    assert!(keys.contains(&"target_branch"));
    assert!(keys.contains(&"runners.claude.launch"));
}

#[test]
fn classify_loosening_changes() {
    let old = base_config();
    let mut new = old.clone();
    new.presets.clear();
    new.test_cmd = Some("true".to_string());
    new.build_cmd = None;
    new.live_check_cmd = "true".to_string();
    new.open_tasks_cmd = Some("true".to_string());
    new.unmerged_cmd = Some("true".to_string());
    new.blocked_in_code.clear();
    new.blocked_in_test.clear();
    new.block_edits_in_live_test = false;
    new.live_edit_allowlist.push("src/".to_string());
    new.clean_ignore.push("src/".to_string());
    new.agents.enforce = false;
    new.agents.levels.insert(
        "1".to_string(),
        vec![AgentSpec {
            runner: Runner::Antigravity,
            model: "gemini-4-neon".to_string(),
            effort: Some(Effort::Low),
        }],
    );

    let changes = classify(&old, &new);
    assert_eq!(changes.len(), 13);
    assert!(changes.iter().all(|c| c.kind == ChangeKind::Loosening));

    let keys: Vec<&str> = changes.iter().map(|c| c.key.as_str()).collect();
    for expected in [
        "presets",
        "test_cmd",
        "build_cmd",
        "live_check_cmd",
        "open_tasks_cmd",
        "unmerged_cmd",
        "blocked_in_code",
        "blocked_in_test",
        "block_edits_in_live_test",
        "live_edit_allowlist",
        "clean_ignore",
        "agents.enforce",
        "agents.levels.1",
    ] {
        assert!(
            keys.contains(&expected),
            "expected loosening key `{expected}` in {keys:?}"
        );
    }
}

#[test]
fn classify_allowed_in_code_entry_added_is_loosening_removed_is_stricter() {
    let old = base_config();
    let mut added = old.clone();
    added
        .allowed_in_code
        .push("cargo test -p app --locked export_bindings".to_string());

    let changes = classify(&old, &added);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "allowed_in_code");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert!(changes[0].summary.contains("added allowed command"));

    let changes = classify(&added, &old);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "allowed_in_code");
    assert_eq!(changes[0].kind, ChangeKind::Stricter);
    assert!(changes[0].summary.contains("removed allowed command"));
}

#[test]
fn classify_clean_cmd_change_is_loosening() {
    let old = base_config();

    let mut set = old.clone();
    set.clean_cmd = Some("cargo clean".to_string());
    let changes = classify(&old, &set);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "clean_cmd");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "set to `cargo clean`");

    let mut replaced = set.clone();
    replaced.clean_cmd = Some("true".to_string());
    let changes = classify(&set, &replaced);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "clean_cmd");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);

    let mut removed = set.clone();
    removed.clean_cmd = None;
    let changes = classify(&set, &removed);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "clean_cmd");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
}

#[test]
fn classify_land_check_cmd_change_is_loosening() {
    let old = base_config();

    let mut set = old.clone();
    set.land_check_cmd = Some("cargo check --all-targets".to_string());
    let changes = classify(&old, &set);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "land_check_cmd");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "set to `cargo check --all-targets`");

    let mut replaced = set.clone();
    replaced.land_check_cmd = Some("true".to_string());
    let changes = classify(&set, &replaced);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "land_check_cmd");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);

    let mut removed = set.clone();
    removed.land_check_cmd = None;
    let changes = classify(&set, &removed);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "land_check_cmd");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
}

#[test]
fn classify_installed_check_change_is_loosening() {
    let old = base_config();

    let mut added = old.clone();
    added.runners.insert(
        "claude".to_string(),
        RunnerConfig {
            installed_check: Some("claude --version".to_string()),
            ..RunnerConfig::default()
        },
    );
    let changes = classify(&old, &added);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "runners.claude.installed_check");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);

    let mut replaced = added.clone();
    replaced.runners.insert(
        "claude".to_string(),
        RunnerConfig {
            installed_check: Some("true".to_string()),
            ..RunnerConfig::default()
        },
    );
    let changes = classify(&added, &replaced);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "runners.claude.installed_check");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);

    let mut removed = added.clone();
    removed.runners.insert(
        "claude".to_string(),
        RunnerConfig {
            installed_check: None,
            ..RunnerConfig::default()
        },
    );
    let changes = classify(&added, &removed);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "runners.claude.installed_check");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);

    // An unchanged installed_check with a launch change stays Neutral only.
    let mut launch_only = added.clone();
    launch_only.runners.insert(
        "claude".to_string(),
        RunnerConfig {
            launch: "custom-launcher --agent {runner} --model {model}".to_string(),
            installed_check: Some("claude --version".to_string()),
        },
    );
    let changes = classify(&added, &launch_only);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "runners.claude.launch");
    assert_eq!(changes[0].kind, ChangeKind::Neutral);
}

#[test]
fn classify_max_build_cache_gb_raise_is_loosening() {
    let changes = classify_cache_gb(20.0, 30.0);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "max_build_cache_gb");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "changed from 20 GB to 30 GB");
}

#[test]
fn classify_max_build_cache_gb_zero_turns_check_off_as_loosening() {
    let changes = classify_cache_gb(20.0, 0.0);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "max_build_cache_gb");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "changed from 20 GB to off");
}

#[test]
fn classify_max_build_cache_gb_lower_is_stricter() {
    let changes = classify_cache_gb(20.0, 5.0);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "max_build_cache_gb");
    assert_eq!(changes[0].kind, ChangeKind::Stricter);

    // Turning an off check back on is tightening, not loosening.
    let changes = classify_cache_gb(0.0, 5.0);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "max_build_cache_gb");
    assert_eq!(changes[0].kind, ChangeKind::Stricter);
}

#[test]
fn classify_max_build_cache_gb_unchanged_reports_nothing() {
    assert!(classify_cache_gb(20.0, 20.0).is_empty());
    assert!(classify_cache_gb(0.0, 0.0).is_empty());
}

#[test]
fn classify_deferred_checks_all_to_cycle_is_loosening() {
    let all = PhaseConfig::from_toml(
        &format!("deferred_checks = \"all\"\n{BASE_TOML}"),
        "phase.toml",
    )
    .expect("parse config with deferred_checks = all");

    // Set explicitly to cycle.
    let mut explicit_cycle = all.clone();
    explicit_cycle.deferred_checks = DeferredChecks::Cycle;
    let changes = classify(&all, &explicit_cycle);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "deferred_checks");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "changed from `all` to `cycle`");

    // Key removed: cycle is the default, so this is the same loosening.
    let removed = base_config();
    let changes = classify(&all, &removed);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "deferred_checks");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "changed from `all` to `cycle`");
}

#[test]
fn classify_deferred_checks_cycle_to_all_is_stricter() {
    let old = base_config();
    let mut new = old.clone();
    new.deferred_checks = DeferredChecks::All;

    let changes = classify(&old, &new);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "deferred_checks");
    assert_eq!(changes[0].kind, ChangeKind::Stricter);
    assert_eq!(changes[0].summary, "changed from `cycle` to `all`");
}

#[test]
fn classify_deferred_checks_unchanged_reports_nothing() {
    let cycle = base_config();
    assert!(classify(&cycle, &cycle.clone()).is_empty());

    let all = PhaseConfig::from_toml(
        &format!("deferred_checks = \"all\"\n{BASE_TOML}"),
        "phase.toml",
    )
    .expect("parse config with deferred_checks = all");
    assert!(classify(&all, &all.clone()).is_empty());
}

#[test]
fn classify_test_scope_all_to_changed_is_stricter() {
    let all = PhaseConfig::from_toml(&format!("test_scope = \"all\"\n{BASE_TOML}"), "phase.toml")
        .expect("parse config with test_scope = all");

    // Removing the key restores the default `changed`, which is the same stricter change.
    let changes = classify(&all, &base_config());
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_scope");
    assert_eq!(changes[0].kind, ChangeKind::Stricter);
    assert_eq!(changes[0].summary, "changed from `all` to `changed`");
}

#[test]
fn classify_test_scope_changed_to_all_is_loosening() {
    let old = base_config();
    let mut new = old.clone();
    new.test_scope = TestScope::All;

    let changes = classify(&old, &new);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_scope");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "changed from `changed` to `all`");
}

#[test]
fn classify_test_scope_unchanged_reports_nothing() {
    let changed = base_config();
    assert!(classify(&changed, &changed.clone()).is_empty());

    let all = PhaseConfig::from_toml(&format!("test_scope = \"all\"\n{BASE_TOML}"), "phase.toml")
        .expect("parse config with test_scope = all");
    assert!(classify(&all, &all.clone()).is_empty());
}

#[test]
fn classify_max_test_minutes_changes_are_neutral() {
    let old = base_config();
    let mut set = old.clone();
    set.max_test_minutes = Some(30.0);

    let changes = classify(&old, &set);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "max_test_minutes");
    assert_eq!(changes[0].kind, ChangeKind::Neutral);
    assert_eq!(changes[0].summary, "set to `30`");

    let mut longer = set.clone();
    longer.max_test_minutes = Some(45.0);
    let changes = classify(&set, &longer);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, ChangeKind::Neutral);
    assert_eq!(changes[0].summary, "changed from `30` to `45`");

    // Removing the limit only turns the warning off, so it is neutral as well.
    let changes = classify(&longer, &old);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, ChangeKind::Neutral);
    assert_eq!(changes[0].summary, "removed `45`");
}
