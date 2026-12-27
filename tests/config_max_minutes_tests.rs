#[path = "support/config.rs"]
mod support;

use phase::config::{CompiledConfig, DeferredChecks, PhaseConfig, TestScope};
use phase::presets::StackPreset;
use std::fs;
use support::*;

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
