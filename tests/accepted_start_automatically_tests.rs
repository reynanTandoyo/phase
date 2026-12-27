//! Integration tests for frozen accepted `phase.toml` and `phase config accept|diff` (DEC-017).

#[path = "support/accepted.rs"]
mod support;

use phase::accepted::{
    self, ChangeKind, OWNER_ACCEPT_COMMAND, accept_for_start, accepted_path, classify,
    diff_working, load_accepted,
};
use phase::cli::{ConfigAcceptArgs, ConfigAction, ConfigArgs, ConfigDiffArgs};
use phase::cmd::{self, Ctx};

use phase::error::{EXIT_REFUSED, PhaseError};
use std::fs;
use support::*;

#[test]
fn classify_retry_failed_alone_on_loosens_and_off_tightens() {
    let off = base_config();
    let mut on = off.clone();
    on.retry_failed_alone = true;

    for (old, new, kind, summary) in [
        (&off, &on, ChangeKind::Loosening, "turned on"),
        (&on, &off, ChangeKind::Stricter, "turned off"),
    ] {
        let changes = classify(old, new);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].key, "retry_failed_alone");
        assert_eq!(changes[0].kind, kind);
        assert_eq!(changes[0].summary, summary);
    }
    assert!(classify(&on, &on.clone()).is_empty());
}

#[test]
fn first_accept_writes_accepted_copy_and_subsequent_start_is_noop() {
    let (_dir, repo) = init_temp_repo();
    write_phase_toml(repo.root(), BASE_TOML);

    assert!(load_accepted(&repo).expect("load_accepted").is_none());

    let first = accept_for_start(&repo).expect("first accept");
    assert!(first.first_accept);
    assert!(first.updated);
    assert!(first.changes.is_empty());
    assert!(accepted_path(&repo).is_file());

    let loaded = load_accepted(&repo)
        .expect("load_accepted after first")
        .expect("accepted config exists");
    assert_eq!(loaded.target_branch(), "main");

    let second = accept_for_start(&repo).expect("second accept");
    assert!(!second.first_accept);
    assert!(!second.updated);
    assert!(second.changes.is_empty());
}

#[test]
fn stricter_and_neutral_changes_are_accepted_automatically_at_start() {
    let (_dir, repo) = init_temp_repo();
    write_phase_toml(repo.root(), BASE_TOML);
    accept_for_start(&repo).expect("first accept");

    let stricter_toml = BASE_TOML
        .replace("presets = [\"rust\"]", "presets = [\"rust\", \"python\"]")
        .replace("target_branch = \"main\"", "target_branch = \"release\"");
    write_phase_toml(repo.root(), &stricter_toml);

    let outcome = accept_for_start(&repo).expect("auto-accept stricter+neutral");
    assert!(!outcome.first_accept);
    assert!(outcome.updated);
    assert_eq!(outcome.changes.len(), 2);
    assert_eq!(outcome.config.target_branch(), "release");

    let loaded = load_accepted(&repo)
        .expect("load_accepted")
        .expect("accepted config");
    assert_eq!(loaded.target_branch(), "release");
    assert!(loaded.raw.presets.contains(&"python".to_string()));
}

#[test]
fn loosening_change_refuses_start_with_gate_refused_and_preserves_accepted() {
    let (_dir, repo) = init_temp_repo();
    write_phase_toml(repo.root(), BASE_TOML);
    accept_for_start(&repo).expect("first accept");

    let loosened_toml = BASE_TOML
        .replace("test_cmd = \"cargo test\"", "test_cmd = \"true\"")
        .replace(
            "block_edits_in_live_test = true",
            "block_edits_in_live_test = false",
        );
    write_phase_toml(repo.root(), &loosened_toml);

    let err = accept_for_start(&repo).expect_err("loosening must refuse");
    assert!(matches!(err, PhaseError::GateRefused { .. }));
    assert_eq!(err.code(), "gate_refused");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    let msg = err.to_string();
    assert!(msg.contains("test_cmd"), "message missing test_cmd: {msg}");
    assert!(
        msg.contains("block_edits_in_live_test"),
        "message missing block_edits_in_live_test: {msg}"
    );
    assert_eq!(err.hint(), Some(OWNER_ACCEPT_COMMAND));
    assert!(err.fixes().contains(&OWNER_ACCEPT_COMMAND.to_string()));

    // Accepted copy must still have the original rules.
    let loaded = load_accepted(&repo)
        .expect("load_accepted")
        .expect("accepted config");
    assert_eq!(loaded.raw.test_cmd.as_deref(), Some("cargo test"));
    assert!(loaded.block_edits_in_live_test());
}

#[test]
fn editing_or_deleting_working_phase_toml_leaves_accepted_copy_in_force() {
    let (_dir, repo) = init_temp_repo();
    write_phase_toml(repo.root(), BASE_TOML);
    accept_for_start(&repo).expect("first accept");

    // Edit working phase.toml to weaken rules.
    let weakened = BASE_TOML.replace(
        "live_check_cmd = \"cargo run -- --help\"",
        "live_check_cmd = \"true\"",
    );
    write_phase_toml(repo.root(), &weakened);

    let loaded_after_edit = load_accepted(&repo)
        .expect("load_accepted after edit")
        .expect("accepted config");
    assert_eq!(loaded_after_edit.raw.live_check_cmd, "cargo run -- --help");

    // Delete working phase.toml entirely.
    fs::remove_file(repo.root().join("phase.toml")).expect("delete phase.toml");

    let loaded_after_delete = load_accepted(&repo)
        .expect("load_accepted after delete")
        .expect("accepted config");
    assert_eq!(
        loaded_after_delete.raw.live_check_cmd,
        "cargo run -- --help"
    );

    // diff_working reports working missing while accepted remains present.
    let diff = diff_working(&repo).expect("diff_working");
    assert!(diff.has_accepted);
    assert!(!diff.has_working);
    assert!(diff.changes.is_empty());
}

#[test]
fn cmd_config_diff_is_open_to_agents_and_reports_changes_in_json() {
    let (_dir, repo) = init_temp_repo();
    write_phase_toml(repo.root(), BASE_TOML);
    accept_for_start(&repo).expect("first accept");

    let changed = BASE_TOML.replace("test_cmd = \"cargo test\"", "test_cmd = \"echo ok\"");
    write_phase_toml(repo.root(), &changed);

    let ctx = Ctx {
        dir: repo.root().to_path_buf(),
        quiet: true,
        json: true,
    };
    let args = ConfigArgs {
        action: ConfigAction::Diff(ConfigDiffArgs {}),
    };
    let report = cmd::config::run(&args, &ctx).expect("config diff should succeed");
    assert_eq!(report.command, "config diff");
    assert_eq!(report.data["has_accepted"], true);
    assert_eq!(report.data["has_working"], true);
    assert_eq!(report.data["has_loosening"], true);
    assert_eq!(report.data["changes"][0]["key"], "test_cmd");
    assert_eq!(report.data["changes"][0]["kind"], "loosening");
    assert!(report.human.contains("[loosening] test_cmd"));
}

#[test]
fn cmd_config_accept_needs_a_reason_without_a_terminal() {
    let (_dir, repo) = init_temp_repo();
    write_phase_toml(repo.root(), BASE_TOML);
    accept_for_start(&repo).expect("first accept");

    let changed = BASE_TOML.replace("test_cmd = \"cargo test\"", "test_cmd = \"echo ok\"");
    write_phase_toml(repo.root(), &changed);

    let ctx = Ctx {
        dir: repo.root().to_path_buf(),
        quiet: true,
        json: false,
    };
    let args = ConfigArgs {
        action: ConfigAction::Accept(ConfigAcceptArgs { reason: None }),
    };
    let err = cmd::config::run(&args, &ctx).expect_err("accept without terminal must refuse");
    assert!(matches!(err, PhaseError::InvalidArgs { .. }));
    assert_eq!(err.code(), "invalid_args");
    assert_eq!(
        err.fixes(),
        [format!("{OWNER_ACCEPT_COMMAND} --reason \"<why>\"")]
    );

    // Accepted copy must remain untouched.
    let loaded = accepted::load_accepted(&repo)
        .expect("load_accepted")
        .expect("accepted config");
    assert_eq!(loaded.raw.test_cmd.as_deref(), Some("cargo test"));
}

#[test]
fn classify_test_select_ignore_added_loosens_and_removed_tightens() {
    let old = base_config();

    let mut added = old.clone();
    added.test_select.ignore.push("docs/**".to_string());
    let changes = classify(&old, &added);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.ignore");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "added ignore pattern `docs/**`");

    let changes = classify(&added, &old);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.ignore");
    assert_eq!(changes[0].kind, ChangeKind::Stricter);
    assert_eq!(changes[0].summary, "removed ignore pattern `docs/**`");
}

#[test]
fn classify_test_select_shared_files_added_loosens_and_removed_is_neutral() {
    let old = base_config();

    let mut added = old.clone();
    added.test_select.shared_files.push("debug.log".to_string());
    let changes = classify(&old, &added);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.shared_files");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "added shared file pattern `debug.log`");

    let changes = classify(&added, &old);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, ChangeKind::Neutral);
    assert_eq!(
        changes[0].summary,
        "removed shared file pattern `debug.log`"
    );
}

#[test]
fn classify_test_select_global_added_tightens_and_removed_loosens() {
    let old = base_config();

    let mut added = old.clone();
    added.test_select.global.push("schema/**".to_string());
    let changes = classify(&old, &added);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.global");
    assert_eq!(changes[0].kind, ChangeKind::Stricter);

    let changes = classify(&added, &old);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.global");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "removed global pattern `schema/**`");
}
