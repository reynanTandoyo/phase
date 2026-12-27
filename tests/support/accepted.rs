//! Shared helpers of the `accepted_*` tests.

#![allow(dead_code)]

use phase::accepted::{
    OWNER_ACCEPT_COMMAND, accept_for_start, accepted_path, diff_working, write_accepted_bytes,
};
use phase::config::PhaseConfig;
use phase::error::PhaseError;
use phase::git::Repo;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

pub const BASE_TOML: &str = r#"
presets = ["rust"]
target_branch = "main"
test_cmd = "cargo test"
build_cmd = "cargo build"
live_check_cmd = "cargo run -- --help"
blocked_in_code = ["^pytest\\b"]
blocked_in_test = ["^docker\\b"]
block_edits_in_live_test = true
live_edit_allowlist = ["TODO.md", "README.md"]
clean_ignore = ["TODO.md", "DOSSIER/"]

[agents]
enforce = true

[[agents.levels.1]]
runner = "claude"
model = "claude-sonnet-5-5"
effort = "low"
"#;

pub fn init_temp_repo() -> (TempDir, Repo) {
    let dir = TempDir::new().expect("create tempdir");
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .expect("run git init");
    assert!(status.success(), "git init failed");
    let repo = Repo::discover(dir.path()).expect("discover repo");
    (dir, repo)
}

pub fn write_phase_toml(root: &Path, content: &str) {
    fs::write(root.join("phase.toml"), content).expect("write phase.toml");
}

pub fn base_config() -> PhaseConfig {
    PhaseConfig::from_toml(BASE_TOML, "phase.toml").expect("parse base config")
}

/// A first `phase.toml` that weakens the test rule waits for the owner, and
/// nothing is written until then (DEC-079).
pub fn assert_first_file_needs_owner(toml: &str, key: &str) {
    let (_dir, repo) = init_temp_repo();
    write_phase_toml(repo.root(), toml);

    let err = accept_for_start(&repo).expect_err("a weakened first file must refuse");
    assert!(matches!(err, PhaseError::GateRefused { .. }));
    assert!(err.to_string().contains(key), "missing {key}: {err}");
    assert_eq!(err.fixes(), [OWNER_ACCEPT_COMMAND]);
    assert!(!accepted_path(&repo).exists());

    let diff = diff_working(&repo).expect("diff");
    assert!(!diff.has_accepted);
    assert!(diff.has_loosening);
    assert_eq!(diff.changes.len(), 1);
    assert_eq!(diff.changes[0].key, key);

    // What the owner's `phase config accept` writes.
    write_accepted_bytes(&repo, toml.as_bytes()).unwrap();
    accept_for_start(&repo).expect("start after the owner accepted");
}
