//! Integration tests for frozen accepted `phase.toml` and `phase config accept|diff` (DEC-017).

use std::fs;
use std::path::Path;
use std::process::Command;

use phase::accepted::{
    self, Change, ChangeKind, OWNER_ACCEPT_COMMAND, accept_for_start, accepted_path, classify,
    diff_working, load_accepted, write_accepted_bytes,
};
use phase::cli::{ConfigAcceptArgs, ConfigAction, ConfigArgs, ConfigDiffArgs};
use phase::cmd::{self, Ctx};
use phase::config::{
    AgentSpec, DeferredChecks, Effort, PhaseConfig, Runner, RunnerConfig, TestScope,
};
use phase::error::{EXIT_REFUSED, PhaseError};
use phase::git::Repo;
use tempfile::TempDir;

const BASE_TOML: &str = r#"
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

fn init_temp_repo() -> (TempDir, Repo) {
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

fn write_phase_toml(root: &Path, content: &str) {
    fs::write(root.join("phase.toml"), content).expect("write phase.toml");
}

fn base_config() -> PhaseConfig {
    PhaseConfig::from_toml(BASE_TOML, "phase.toml").expect("parse base config")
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

fn classify_cache_gb(from: f64, to: f64) -> Vec<Change> {
    let mut old = base_config();
    old.max_build_cache_gb = from;
    let mut new = old.clone();
    new.max_build_cache_gb = to;
    classify(&old, &new)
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

#[test]
fn classify_max_test_minutes_unchanged_reports_nothing() {
    let unset = base_config();
    assert!(classify(&unset, &unset.clone()).is_empty());

    let mut set = unset.clone();
    set.max_test_minutes = Some(30.0);
    assert!(classify(&set, &set.clone()).is_empty());
}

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
fn turning_retry_failed_alone_on_needs_the_owner_and_off_does_not() {
    let (_dir, repo) = init_temp_repo();
    write_phase_toml(repo.root(), BASE_TOML);
    accept_for_start(&repo).expect("first accept");

    let with_retry = format!("retry_failed_alone = true\n{BASE_TOML}");
    write_phase_toml(repo.root(), &with_retry);
    let err = accept_for_start(&repo).expect_err("turning it on is loosening");
    assert!(err.to_string().contains("retry_failed_alone"), "{err}");
    assert_eq!(err.fixes(), ["phase config accept"]);
    let loaded = load_accepted(&repo).unwrap().unwrap();
    assert!(!loaded.retry_failed_alone());

    write_accepted_bytes(&repo, with_retry.as_bytes()).unwrap();
    write_phase_toml(repo.root(), BASE_TOML);
    let outcome = accept_for_start(&repo).expect("turning it off is stricter");
    assert!(outcome.updated);
    assert!(!outcome.config.retry_failed_alone());
}

#[test]
fn clean_cmd_and_installed_check_changes_refuse_start_until_owner_accepts() {
    let (_dir, repo) = init_temp_repo();
    write_phase_toml(repo.root(), BASE_TOML);
    accept_for_start(&repo).expect("first accept");

    let with_clean_cmd = BASE_TOML.replace(
        "clean_ignore = [\"TODO.md\", \"DOSSIER/\"]",
        "clean_ignore = [\"TODO.md\", \"DOSSIER/\"]\nclean_cmd = \"cargo clean\"",
    );
    write_phase_toml(repo.root(), &with_clean_cmd);
    let err = accept_for_start(&repo).expect_err("clean_cmd change must refuse");
    assert!(matches!(err, PhaseError::GateRefused { .. }));
    assert!(
        err.to_string().contains("clean_cmd"),
        "message missing clean_cmd: {err}"
    );
    let loaded = load_accepted(&repo)
        .expect("load_accepted")
        .expect("accepted config");
    assert!(loaded.raw.clean_cmd.is_none());

    let with_installed_check =
        format!("{BASE_TOML}\n[runners.claude]\ninstalled_check = \"true\"\n");
    write_phase_toml(repo.root(), &with_installed_check);
    let err = accept_for_start(&repo).expect_err("installed_check change must refuse");
    assert!(matches!(err, PhaseError::GateRefused { .. }));
    assert!(
        err.to_string().contains("runners.claude.installed_check"),
        "message missing installed_check key: {err}"
    );
    let loaded = load_accepted(&repo)
        .expect("load_accepted")
        .expect("accepted config");
    assert!(loaded.raw.runners.is_empty());
}

#[test]
fn max_build_cache_gb_raise_refuses_start_and_lower_is_accepted_automatically() {
    let (_dir, repo) = init_temp_repo();
    write_phase_toml(repo.root(), BASE_TOML);
    accept_for_start(&repo).expect("first accept");

    let raised = BASE_TOML.replace(
        "clean_ignore = [\"TODO.md\", \"DOSSIER/\"]",
        "clean_ignore = [\"TODO.md\", \"DOSSIER/\"]\nmax_build_cache_gb = 40.0",
    );
    write_phase_toml(repo.root(), &raised);
    let err = accept_for_start(&repo).expect_err("raising the cache limit must refuse");
    assert!(matches!(err, PhaseError::GateRefused { .. }));
    assert!(
        err.to_string().contains("max_build_cache_gb"),
        "message missing max_build_cache_gb: {err}"
    );

    let lowered = BASE_TOML.replace(
        "clean_ignore = [\"TODO.md\", \"DOSSIER/\"]",
        "clean_ignore = [\"TODO.md\", \"DOSSIER/\"]\nmax_build_cache_gb = 5.0",
    );
    write_phase_toml(repo.root(), &lowered);
    let outcome = accept_for_start(&repo).expect("lowering the cache limit is stricter");
    assert!(outcome.updated);
    assert_eq!(outcome.changes.len(), 1);
    assert_eq!(outcome.changes[0].kind, ChangeKind::Stricter);
    assert_eq!(outcome.config.max_build_cache_gb(), 5.0);
}

#[test]
fn test_scope_all_refuses_start_and_changed_is_accepted_automatically() {
    let (_dir, repo) = init_temp_repo();
    let all = format!("test_scope = \"all\"\n{BASE_TOML}");
    write_phase_toml(repo.root(), &all);
    accept_for_start(&repo).expect("first accept");

    // Back to the default is stricter, so it is accepted without the owner.
    write_phase_toml(repo.root(), BASE_TOML);
    let outcome = accept_for_start(&repo).expect("test_scope = changed is stricter");
    assert!(outcome.updated);
    assert_eq!(outcome.changes.len(), 1);
    assert_eq!(outcome.changes[0].kind, ChangeKind::Stricter);
    assert_eq!(outcome.config.test_scope(), TestScope::Changed);

    // Allowing whole-suite test commands again loosens the guard: the owner must accept it.
    write_phase_toml(repo.root(), &all);
    let err = accept_for_start(&repo).expect_err("test_scope = all must refuse");
    assert!(matches!(err, PhaseError::GateRefused { .. }));
    assert!(
        err.to_string().contains("test_scope"),
        "message missing test_scope: {err}"
    );
    let loaded = load_accepted(&repo)
        .expect("load_accepted")
        .expect("accepted config");
    assert_eq!(loaded.test_scope(), TestScope::Changed);
}

#[test]
fn max_test_minutes_changes_are_accepted_automatically() {
    let (_dir, repo) = init_temp_repo();
    write_phase_toml(repo.root(), BASE_TOML);
    accept_for_start(&repo).expect("first accept");

    let with_minutes = format!("max_test_minutes = 30\n{BASE_TOML}");
    write_phase_toml(repo.root(), &with_minutes);
    let outcome = accept_for_start(&repo).expect("max_test_minutes is neutral");
    assert!(outcome.updated);
    assert_eq!(outcome.changes.len(), 1);
    assert_eq!(outcome.changes[0].kind, ChangeKind::Neutral);
    assert_eq!(outcome.config.max_test_minutes(), Some(30.0));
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
fn cmd_config_accept_requires_owner_terminal() {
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
        action: ConfigAction::Accept(ConfigAcceptArgs {}),
    };
    let err = cmd::config::run(&args, &ctx).expect_err("accept without terminal must refuse");
    assert!(matches!(err, PhaseError::OwnerRequired { .. }));
    assert_eq!(err.code(), "owner_required");
    assert_eq!(err.hint(), Some(OWNER_ACCEPT_COMMAND));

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

#[test]
fn classify_test_select_runner_and_python_roots_changes_are_neutral() {
    let old = base_config();

    let mut runners = old.clone();
    runners.test_select.python_runner = Some("pytest -q".to_string());
    runners.test_select.js_runner = Some("npm test".to_string());
    let changes = classify(&old, &runners);
    assert_eq!(changes.len(), 2);
    assert!(changes.iter().all(|c| c.kind == ChangeKind::Neutral));
    let keys: Vec<&str> = changes.iter().map(|c| c.key.as_str()).collect();
    assert!(keys.contains(&"test_select.python_runner"));
    assert!(keys.contains(&"test_select.js_runner"));

    let mut replaced = runners.clone();
    replaced.test_select.python_runner = Some("uv run pytest".to_string());
    let changes = classify(&runners, &replaced);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.python_runner");
    assert_eq!(changes[0].kind, ChangeKind::Neutral);

    let mut roots = old.clone();
    roots.test_select.python_roots.push("src".to_string());
    let changes = classify(&old, &roots);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.python_roots");
    assert_eq!(changes[0].kind, ChangeKind::Neutral);
    let changes = classify(&roots, &old);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, ChangeKind::Neutral);
}

#[test]
fn classify_test_select_rust_args_loosens_only_when_features_go_away() {
    let kind = |old: &[&str], new: &[&str]| {
        let config = |args: &[&str]| {
            let mut config = base_config();
            config.test_select.rust_args = args.iter().map(ToString::to_string).collect();
            config
        };
        let changes = classify(&config(old), &config(new));
        assert_eq!(changes.len(), 1, "{old:?} -> {new:?}: {changes:?}");
        assert_eq!(changes[0].key, "test_select.rust_args");
        changes[0].kind
    };

    for (old, new) in [
        (&[][..], &["--all-features"][..]),
        (&[], &["--features", "a"]),
        (&["--features", "a"], &["--features=b,a"]),
        (&["--features", "a,b"], &["-F", "b", "-Fa"]),
        (&["--features", "a"], &["--all-features"]),
        (&["--no-default-features"], &[]),
        (&[], &["--locked"]),
        (&["--release"], &[]),
    ] {
        assert_eq!(kind(old, new), ChangeKind::Neutral, "{old:?} -> {new:?}");
    }
    for (old, new) in [
        (&["--all-features"][..], &[][..]),
        (&["--all-features"], &["--features", "a"]),
        (&["--features", "a,b"], &["--features", "a"]),
        (&["-F", "a"], &[]),
        (&[], &["--no-default-features"]),
    ] {
        assert_eq!(kind(old, new), ChangeKind::Loosening, "{old:?} -> {new:?}");
    }
}

#[test]
fn classify_test_select_dart_integration_tests_off_loosens_and_on_tightens() {
    let old = base_config();

    let mut on = old.clone();
    on.test_select.dart_integration_tests = true;
    let changes = classify(&old, &on);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.dart_integration_tests");
    assert_eq!(changes[0].kind, ChangeKind::Stricter);

    let changes = classify(&on, &old);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.dart_integration_tests");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "turned off");
}

#[test]
fn classify_test_select_dart_batch_is_neutral_both_ways() {
    let on = base_config();
    let mut off = on.clone();
    off.test_select.dart_batch = false;
    for (old, new, summary) in [(&on, &off, "true -> false"), (&off, &on, "false -> true")] {
        let changes = classify(old, new);
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(changes[0].key, "test_select.dart_batch");
        assert_eq!(changes[0].kind, ChangeKind::Neutral);
        assert_eq!(changes[0].summary, summary);
    }
}

#[test]
fn classify_test_select_vitest_batch_is_neutral_every_way() {
    let unset = base_config();
    let mut on = unset.clone();
    on.test_select.vitest_batch = Some(true);
    let mut off = unset.clone();
    off.test_select.vitest_batch = Some(false);
    for (old, new, summary) in [
        (&unset, &off, "unset -> false"),
        (&off, &on, "false -> true"),
        (&on, &unset, "true -> unset"),
    ] {
        let changes = classify(old, new);
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(changes[0].key, "test_select.vitest_batch");
        assert_eq!(changes[0].kind, ChangeKind::Neutral);
        assert_eq!(changes[0].summary, summary);
    }
}

#[test]
fn classify_test_select_separate_added_loosens_and_removed_tightens() {
    let old = base_config();

    let mut added = old.clone();
    added.test_select.separate.push("mobile/".to_string());
    let changes = classify(&old, &added);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.separate");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "added separate folder `mobile/`");

    let changes = classify(&added, &old);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.separate");
    assert_eq!(changes[0].kind, ChangeKind::Stricter);
    assert_eq!(changes[0].summary, "removed separate folder `mobile/`");
}

#[test]
fn test_select_separate_addition_refuses_start_until_owner_accepts() {
    let (_dir, repo) = init_temp_repo();
    write_phase_toml(repo.root(), BASE_TOML);
    accept_for_start(&repo).expect("first accept");

    let with_separate = format!("{BASE_TOML}\n[test_select]\nseparate = [\"mobile/\"]\n");
    write_phase_toml(repo.root(), &with_separate);
    let err = accept_for_start(&repo).expect_err("separate addition must refuse");
    assert!(matches!(err, PhaseError::GateRefused { .. }));
    assert!(
        err.to_string().contains("test_select.separate"),
        "message missing test_select.separate key: {err}"
    );
    let loaded = load_accepted(&repo)
        .expect("load_accepted")
        .expect("accepted config");
    assert!(loaded.raw.test_select.separate.is_empty());
}

#[test]
fn classify_test_select_unchanged_reports_nothing() {
    let mut old = base_config();
    old.test_select.separate = vec!["mobile/".to_string()];
    old.test_select.ignore = vec!["docs/**".to_string()];
    old.test_select.python_runner = Some("pytest -q".to_string());
    old.test_select.dart_integration_tests = true;
    let new = old.clone();
    assert!(classify(&old, &new).is_empty());
}

#[test]
fn test_select_ignore_addition_refuses_start_until_owner_accepts() {
    let (_dir, repo) = init_temp_repo();
    write_phase_toml(repo.root(), BASE_TOML);
    accept_for_start(&repo).expect("first accept");

    let with_ignore = format!("{BASE_TOML}\n[test_select]\nignore = [\"docs/**\"]\n");
    write_phase_toml(repo.root(), &with_ignore);
    let err = accept_for_start(&repo).expect_err("ignore addition must refuse");
    assert!(matches!(err, PhaseError::GateRefused { .. }));
    assert!(
        err.to_string().contains("test_select.ignore"),
        "message missing test_select.ignore key: {err}"
    );
    let loaded = load_accepted(&repo)
        .expect("load_accepted")
        .expect("accepted config");
    assert!(loaded.raw.test_select.ignore.is_empty());
}

#[test]
fn test_select_stricter_and_neutral_changes_are_accepted_at_start() {
    let (_dir, repo) = init_temp_repo();
    write_phase_toml(repo.root(), BASE_TOML);
    accept_for_start(&repo).expect("first accept");

    let with_table = format!(
        "{BASE_TOML}\n[test_select]\nglobal = [\"schema/**\"]\npython_runner = \"pytest -q\"\npython_roots = [\"src\"]\n"
    );
    write_phase_toml(repo.root(), &with_table);
    let outcome = accept_for_start(&repo).expect("stricter and neutral changes are accepted");
    assert!(outcome.updated);
    assert!(
        outcome
            .changes
            .iter()
            .all(|c| c.kind != ChangeKind::Loosening)
    );
    let loaded = load_accepted(&repo)
        .expect("load_accepted")
        .expect("accepted config");
    assert_eq!(loaded.raw.test_select.global, vec!["schema/**".to_string()]);
    assert_eq!(
        loaded.raw.test_select.python_runner.as_deref(),
        Some("pytest -q")
    );
}

#[test]
fn classify_probe_minutes_raise_loosens_and_lower_tightens() {
    let old = base_config();

    let mut raised = old.clone();
    raised.probe_minutes = 15.0;
    let changes = classify(&old, &raised);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "probe_minutes");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "changed from 10 min to 15 min");

    let mut lowered = old.clone();
    lowered.probe_minutes = 5.0;
    let changes = classify(&old, &lowered);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "probe_minutes");
    assert_eq!(changes[0].kind, ChangeKind::Stricter);
    assert_eq!(changes[0].summary, "changed from 10 min to 5 min");

    // 0 switches probes off: stricter than any positive limit, and turning back on is loosening.
    let mut off = old.clone();
    off.probe_minutes = 0.0;
    let changes = classify(&old, &off);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "probe_minutes");
    assert_eq!(changes[0].kind, ChangeKind::Stricter);
    assert_eq!(changes[0].summary, "changed from 10 min to off");

    let changes = classify(&off, &old);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "probe_minutes");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "changed from off to 10 min");

    assert!(classify(&old, &old.clone()).is_empty());
    assert!(classify(&off, &off.clone()).is_empty());
}

#[test]
fn classify_probes_per_cycle_raise_loosens_and_lower_tightens() {
    let old = base_config();

    let mut raised = old.clone();
    raised.probes_per_cycle = 8;
    let changes = classify(&old, &raised);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "probes_per_cycle");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
    assert_eq!(changes[0].summary, "changed from 5 to 8");

    let mut lowered = old.clone();
    lowered.probes_per_cycle = 2;
    let changes = classify(&old, &lowered);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "probes_per_cycle");
    assert_eq!(changes[0].kind, ChangeKind::Stricter);
    assert_eq!(changes[0].summary, "changed from 5 to 2");

    let mut zero = old.clone();
    zero.probes_per_cycle = 0;
    let changes = classify(&old, &zero);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, ChangeKind::Stricter);
    let changes = classify(&zero, &old);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, ChangeKind::Loosening);
}

#[test]
fn probe_limit_raise_refuses_start_and_lower_is_accepted_automatically() {
    let (_dir, repo) = init_temp_repo();
    write_phase_toml(repo.root(), BASE_TOML);
    accept_for_start(&repo).expect("first accept");

    let raised = format!("probe_minutes = 20\nprobes_per_cycle = 10\n{BASE_TOML}");
    write_phase_toml(repo.root(), &raised);
    let err = accept_for_start(&repo).expect_err("raising probe limits must refuse");
    assert!(matches!(err, PhaseError::GateRefused { .. }));
    assert!(err.to_string().contains("probe_minutes"), "{err}");
    assert!(err.to_string().contains("probes_per_cycle"), "{err}");
    let still_accepted = load_accepted(&repo).unwrap().unwrap();
    assert_eq!(still_accepted.probe_minutes(), 10.0);
    assert_eq!(still_accepted.probes_per_cycle(), 5);

    let lowered = format!("probe_minutes = 0\nprobes_per_cycle = 2\n{BASE_TOML}");
    write_phase_toml(repo.root(), &lowered);
    let outcome = accept_for_start(&repo).expect("lowering probe limits is stricter");
    assert!(outcome.updated);
    assert_eq!(outcome.config.probe_minutes(), 0.0);
    assert_eq!(outcome.config.probes_per_cycle(), 2);
}

#[test]
fn classify_test_select_enforce_off_loosens_and_on_tightens() {
    let on = base_config();
    let mut off = on.clone();
    off.test_select.enforce = false;
    for (old, new, kind) in [
        (&on, &off, ChangeKind::Loosening),
        (&off, &on, ChangeKind::Stricter),
    ] {
        let changes = classify(old, new);
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(changes[0].key, "test_select.enforce");
        assert_eq!(changes[0].kind, kind);
    }
}

/// The base config with one `[[test_select.exception]]` for Rust.
fn with_exception(reason: &str, until: &str) -> PhaseConfig {
    let text = format!(
        "{BASE_TOML}\n[[test_select.exception]]\nstack = \"rust\"\nreason = \"{reason}\"\nuntil = \"{until}\"\n"
    );
    PhaseConfig::from_toml(&text, "phase.toml").expect("parse exception")
}

#[test]
fn classify_test_select_exception_added_loosens_and_removed_tightens() {
    let none = base_config();
    let one = with_exception("why", "1.9.0");
    for (old, new, kind) in [
        (&none, &one, ChangeKind::Loosening),
        (&one, &none, ChangeKind::Stricter),
    ] {
        let changes = classify(old, new);
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(changes[0].key, "test_select.exception.rust");
        assert_eq!(changes[0].kind, kind);
    }
}

#[test]
fn classify_test_select_exception_end_and_reason() {
    for (old, new, kind) in [
        ("1.9.0", "1.10.0", ChangeKind::Loosening),
        ("1.10.0", "1.9.0", ChangeKind::Stricter),
        ("2027-01-31", "2027-02-01", ChangeKind::Loosening),
        ("2027-02-01", "2027-01-31", ChangeKind::Stricter),
        ("1.9.0", "2027-01-31", ChangeKind::Loosening),
        ("2027-01-31", "1.9.0", ChangeKind::Loosening),
    ] {
        let changes = classify(&with_exception("why", old), &with_exception("why", new));
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(changes[0].key, "test_select.exception.rust");
        assert_eq!(changes[0].kind, kind, "{old} -> {new}");
    }

    let old = with_exception("why", "1.9.0");
    let changes = classify(&old, &with_exception("other", "1.9.0"));
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].kind, ChangeKind::Neutral);

    // A new reason does not hide a later end.
    let changes = classify(&old, &with_exception("other", "2.0.0"));
    let kinds: Vec<ChangeKind> = changes.iter().map(|change| change.kind).collect();
    assert_eq!(kinds, [ChangeKind::Loosening, ChangeKind::Neutral]);
}

/// A first `phase.toml` that weakens the test rule waits for the owner, and
/// nothing is written until then (DEC-079).
fn assert_first_file_needs_owner(toml: &str, key: &str) {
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

#[test]
fn first_file_with_enforce_false_needs_owner() {
    let toml = format!("{BASE_TOML}\n[test_select]\nenforce = false\n");
    assert_first_file_needs_owner(&toml, "test_select.enforce");
}

#[test]
fn first_file_with_exception_needs_owner() {
    let toml = format!(
        "{BASE_TOML}\n[[test_select.exception]]\nstack = \"rust\"\nreason = \"slow\"\nuntil = \"9999-12-31\"\n"
    );
    assert_first_file_needs_owner(&toml, "test_select.exception.rust");
}

#[test]
fn first_file_without_a_weakened_test_rule_is_accepted() {
    let (_dir, repo) = init_temp_repo();
    write_phase_toml(repo.root(), BASE_TOML);
    assert!(!diff_working(&repo).expect("diff").has_loosening);
    let outcome = accept_for_start(&repo).expect("first accept");
    assert!(outcome.first_accept);
    assert!(accepted_path(&repo).exists());
}
