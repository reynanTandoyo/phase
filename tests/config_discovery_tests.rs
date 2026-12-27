#[path = "support/config.rs"]
mod support;

use phase::config::{discover_config, load_config, load_discovered};
use phase::presets::StackPreset;
use std::fs;
use std::path::Path;
use support::*;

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
