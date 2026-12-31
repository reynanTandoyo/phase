//! Frozen accepted `phase.toml` per cycle and change classification (DEC-017).
//!
//! At `phase start`, the repository's `phase.toml` is copied as raw bytes to
//! `<git-common-dir>/phase/config.accepted.toml`. Every command and the guard
//! read only this accepted copy during a cycle, so editing, deleting, or
//! branch-switching `phase.toml` cannot weaken the rules mid-cycle.
//!
//! Between cycles, `accept_for_start` compares the accepted copy against the
//! working `phase.toml` and classifies every difference as `Stricter`,
//! `Neutral`, or `Loosening`. Stricter and neutral changes are accepted
//! automatically; any loosening change refuses with `GateRefused` until the
//! `phase config accept` accepts them. Without an
//! accepted copy, only a weakened test rule needs that command (DEC-079).

use std::collections::BTreeSet;
use std::fmt::Display;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::atomic;
use crate::config::{
    self, CompiledConfig, DEFAULT_LAUNCH_TEMPLATE, DeferredChecks, ExceptionEnd, PhaseConfig,
    TestScope, TestSelectException, TestStage, TracerMode,
};
use crate::error::PhaseError;
use crate::git::Repo;
use crate::levels;
use crate::select::rust::CargoFeatures;

/// File name of the frozen accepted configuration inside `<git-common-dir>/phase/`.
pub const ACCEPTED_CONFIG_FILE: &str = "config.accepted.toml";

/// Command printed when loosening changes require acceptance.
pub const ACCEPT_COMMAND: &str = "phase config accept --reason \"<why>\"";

/// Classification of a single configuration change under DEC-017.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    /// Tightens enforcement; accepted automatically at the next `phase start`.
    Stricter,
    /// Does not weaken enforcement; accepted automatically at the next `phase start`.
    Neutral,
    /// Weakens or alters a gate or agent rule; requires `phase config accept`.
    Loosening,
}

impl ChangeKind {
    /// Lowercase label for human-readable output.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stricter => "stricter",
            Self::Neutral => "neutral",
            Self::Loosening => "loosening",
        }
    }
}

/// One classified difference between an accepted and a working `phase.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    /// Configuration key that changed (for example `presets`, `test_cmd`, `agents.levels.2`).
    pub key: String,
    /// Whether the change is stricter, neutral, or loosening.
    pub kind: ChangeKind,
    /// Short human-readable description of the change.
    pub summary: String,
}

/// Result of accepting `phase.toml` (at `phase start` or `phase config accept`).
#[derive(Debug, Clone)]
pub struct AcceptOutcome {
    /// True when no accepted copy existed before this call.
    pub first_accept: bool,
    /// True when `config.accepted.toml` was written or updated.
    pub updated: bool,
    /// Classified changes between the previous accepted copy and the new one.
    pub changes: Vec<Change>,
    /// The compiled accepted configuration now in force.
    pub config: CompiledConfig,
}

/// Result of comparing the working `phase.toml` against `config.accepted.toml`.
#[derive(Debug, Clone, Serialize)]
pub struct DiffReport {
    /// True when `config.accepted.toml` exists.
    pub has_accepted: bool,
    /// True when a working `phase.toml` was found in the repository.
    pub has_working: bool,
    /// True when any classified change is `Loosening`.
    pub has_loosening: bool,
    /// Classified changes from accepted to working. Without an accepted copy,
    /// what must be accepted in the working file ([`weakened_test_rule`]).
    pub changes: Vec<Change>,
}

/// Path to `<git-common-dir>/phase/config.accepted.toml`.
pub fn accepted_path(repo: &Repo) -> PathBuf {
    repo.phase_dir().join(ACCEPTED_CONFIG_FILE)
}

/// Loads and compiles `<git-common-dir>/phase/config.accepted.toml`, or returns
/// `Ok(None)` when no accepted copy exists yet.
pub fn load_accepted(repo: &Repo) -> Result<Option<CompiledConfig>, PhaseError> {
    let path = accepted_path(repo);
    if !path.is_file() {
        return Ok(None);
    }
    config::load_config(&path).map(Some)
}

/// Reads the working `phase.toml` as raw bytes and compiles it.
pub fn load_working_bytes(repo: &Repo) -> Result<(Vec<u8>, CompiledConfig), PhaseError> {
    let Some(path) = config::discover_config(repo.root())? else {
        return Err(
            PhaseError::config_error("no phase.toml found in repository")
                .with_hint("run `phase init` to create phase.toml"),
        );
    };
    let bytes = fs::read(&path).map_err(|error| {
        PhaseError::config_error(format!("cannot read {}: {error}", path.display()))
    })?;
    let text = std::str::from_utf8(&bytes).map_err(|error| {
        PhaseError::config_error(format!("{} is not valid UTF-8: {error}", path.display()))
    })?;
    let compiled = CompiledConfig::from_toml(text, &path.display().to_string())?;
    Ok((bytes, compiled))
}

/// Atomically writes `bytes` to `<git-common-dir>/phase/config.accepted.toml`.
pub fn write_accepted_bytes(repo: &Repo, bytes: &[u8]) -> Result<(), PhaseError> {
    atomic::write_atomic(accepted_path(repo), bytes)
}

/// Classifies every difference between `old` (accepted) and `new` (working)
/// according to DEC-017.
pub fn classify(old: &PhaseConfig, new: &PhaseConfig) -> Vec<Change> {
    let mut changes = Vec::new();

    // Presets: added = Stricter, removed = Loosening.
    classify_set_diff(
        &mut changes,
        "presets",
        &old.presets,
        &new.presets,
        ChangeKind::Stricter,
        ChangeKind::Loosening,
        "added preset",
        "removed preset",
    );

    // target_branch: Neutral.
    if old.target_branch != new.target_branch {
        changes.push(Change {
            key: "target_branch".to_string(),
            kind: ChangeKind::Neutral,
            summary: format!(
                "changed from `{}` to `{}`",
                old.target_branch, new.target_branch
            ),
        });
    }

    // Commands: any change to test_cmd, build_cmd, live_check_cmd,
    // open_tasks_cmd, unmerged_cmd, clean_cmd, or land_check_cmd is Loosening.
    if old.test_cmd != new.test_cmd {
        changes.push(Change {
            key: "test_cmd".to_string(),
            kind: ChangeKind::Loosening,
            summary: format_opt_change(&old.test_cmd, &new.test_cmd),
        });
    }
    // test_stages run before test_cmd and can stop the run (DEC-064), so any
    // change (added, removed, renamed, command changed, reordered) is Loosening.
    classify_test_stages(&mut changes, &old.test_stages, &new.test_stages);
    if old.build_cmd != new.build_cmd {
        changes.push(Change {
            key: "build_cmd".to_string(),
            kind: ChangeKind::Loosening,
            summary: format_opt_change(&old.build_cmd, &new.build_cmd),
        });
    }
    if old.live_check_cmd != new.live_check_cmd {
        changes.push(Change {
            key: "live_check_cmd".to_string(),
            kind: ChangeKind::Loosening,
            summary: format!(
                "changed from `{}` to `{}`",
                old.live_check_cmd, new.live_check_cmd
            ),
        });
    }
    if old.open_tasks_cmd != new.open_tasks_cmd {
        changes.push(Change {
            key: "open_tasks_cmd".to_string(),
            kind: ChangeKind::Loosening,
            summary: format_opt_change(&old.open_tasks_cmd, &new.open_tasks_cmd),
        });
    }
    if old.unmerged_cmd != new.unmerged_cmd {
        changes.push(Change {
            key: "unmerged_cmd".to_string(),
            kind: ChangeKind::Loosening,
            summary: format_opt_change(&old.unmerged_cmd, &new.unmerged_cmd),
        });
    }
    // clean_cmd runs in DONE and OFF (DEC-024), so any change is Loosening.
    if old.clean_cmd != new.clean_cmd {
        changes.push(Change {
            key: "clean_cmd".to_string(),
            kind: ChangeKind::Loosening,
            summary: format_opt_change(&old.clean_cmd, &new.clean_cmd),
        });
    }
    // land_check_cmd runs in the worker's worktree before `phase land` fast-forwards
    // the target (DEC-037), so any change is Loosening.
    if old.land_check_cmd != new.land_check_cmd {
        changes.push(Change {
            key: "land_check_cmd".to_string(),
            kind: ChangeKind::Loosening,
            summary: format_opt_change(&old.land_check_cmd, &new.land_check_cmd),
        });
    }

    // max_build_cache_gb (DEC-024): 0 turns the check off, so it is treated as
    // no limit. A higher effective limit is Loosening, a lower one is Stricter.
    let old_cache_limit = cache_limit_gb(old.max_build_cache_gb);
    let new_cache_limit = cache_limit_gb(new.max_build_cache_gb);
    if new_cache_limit > old_cache_limit {
        changes.push(Change {
            key: "max_build_cache_gb".to_string(),
            kind: ChangeKind::Loosening,
            summary: format!(
                "changed from {} to {}",
                format_cache_limit(old.max_build_cache_gb),
                format_cache_limit(new.max_build_cache_gb)
            ),
        });
    } else if new_cache_limit < old_cache_limit {
        changes.push(Change {
            key: "max_build_cache_gb".to_string(),
            kind: ChangeKind::Stricter,
            summary: format!(
                "changed from {} to {}",
                format_cache_limit(old.max_build_cache_gb),
                format_cache_limit(new.max_build_cache_gb)
            ),
        });
    }

    // deferred_checks (DEC-038): `all` checks the whole wave, `cycle` (the
    // default, also when the key is removed) only the cycle's tasks. Moving
    // from `all` to `cycle` is Loosening, moving back to `all` is Stricter.
    if old.deferred_checks != new.deferred_checks {
        let (kind, summary) = match new.deferred_checks {
            DeferredChecks::Cycle => (ChangeKind::Loosening, "changed from `all` to `cycle`"),
            DeferredChecks::All => (ChangeKind::Stricter, "changed from `cycle` to `all`"),
        };
        changes.push(Change {
            key: "deferred_checks".to_string(),
            kind,
            summary: summary.to_string(),
        });
    }

    // test_scope (DEC-041): `changed` (the default, also when the key is removed)
    // refuses whole-suite test commands in TEST, `all` allows them. Moving from
    // `all` to `changed` is Stricter, moving back to `all` is Loosening.
    if old.test_scope != new.test_scope {
        let (kind, summary) = match new.test_scope {
            TestScope::Changed => (ChangeKind::Stricter, "changed from `all` to `changed`"),
            TestScope::All => (ChangeKind::Loosening, "changed from `changed` to `all`"),
        };
        changes.push(Change {
            key: "test_scope".to_string(),
            kind,
            summary: summary.to_string(),
        });
    }

    // max_test_minutes (DEC-040) only makes `phase run test` warn, so any change is Neutral.
    if old.max_test_minutes != new.max_test_minutes {
        changes.push(Change {
            key: "max_test_minutes".to_string(),
            kind: ChangeKind::Neutral,
            summary: format_opt_change(&old.max_test_minutes, &new.max_test_minutes),
        });
    }

    // retry_failed_alone (DEC-101): a step that failed can count as passed after a
    // second run, so turning it on is Loosening and turning it off is Stricter.
    if old.retry_failed_alone != new.retry_failed_alone {
        let (kind, summary) = if new.retry_failed_alone {
            (ChangeKind::Loosening, "turned on")
        } else {
            (ChangeKind::Stricter, "turned off")
        };
        changes.push(Change {
            key: "retry_failed_alone".to_string(),
            kind,
            summary: summary.to_string(),
        });
    }

    // probe_minutes (DEC-076): 0 switches probes off (the strictest value).
    // Raising the limit loosens the rules and needs the owner; lowering it is stricter.
    if new.probe_minutes > old.probe_minutes {
        changes.push(Change {
            key: "probe_minutes".to_string(),
            kind: ChangeKind::Loosening,
            summary: format!(
                "changed from {} to {}",
                format_probe_minutes(old.probe_minutes),
                format_probe_minutes(new.probe_minutes)
            ),
        });
    } else if new.probe_minutes < old.probe_minutes {
        changes.push(Change {
            key: "probe_minutes".to_string(),
            kind: ChangeKind::Stricter,
            summary: format!(
                "changed from {} to {}",
                format_probe_minutes(old.probe_minutes),
                format_probe_minutes(new.probe_minutes)
            ),
        });
    }

    // probes_per_cycle (DEC-076): raising the limit allows more probes (Loosening);
    // lowering it is Stricter.
    if new.probes_per_cycle > old.probes_per_cycle {
        changes.push(Change {
            key: "probes_per_cycle".to_string(),
            kind: ChangeKind::Loosening,
            summary: format!(
                "changed from {} to {}",
                old.probes_per_cycle, new.probes_per_cycle
            ),
        });
    } else if new.probes_per_cycle < old.probes_per_cycle {
        changes.push(Change {
            key: "probes_per_cycle".to_string(),
            kind: ChangeKind::Stricter,
            summary: format!(
                "changed from {} to {}",
                old.probes_per_cycle, new.probes_per_cycle
            ),
        });
    }

    // Blocked patterns: added = Stricter, removed = Loosening.
    classify_set_diff(
        &mut changes,
        "blocked_in_code",
        &old.blocked_in_code,
        &new.blocked_in_code,
        ChangeKind::Stricter,
        ChangeKind::Loosening,
        "added pattern",
        "removed pattern",
    );
    classify_set_diff(
        &mut changes,
        "blocked_in_test",
        &old.blocked_in_test,
        &new.blocked_in_test,
        ChangeKind::Stricter,
        ChangeKind::Loosening,
        "added pattern",
        "removed pattern",
    );

    // allowed_in_code (DEC-048): added = Loosening, removed = Stricter.
    classify_set_diff(
        &mut changes,
        "allowed_in_code",
        &old.allowed_in_code,
        &new.allowed_in_code,
        ChangeKind::Loosening,
        ChangeKind::Stricter,
        "added allowed command",
        "removed allowed command",
    );

    // block_edits_in_live_test: turned on = Stricter, turned off = Loosening.
    if old.block_edits_in_live_test != new.block_edits_in_live_test {
        let (kind, summary) = if new.block_edits_in_live_test {
            (ChangeKind::Stricter, "turned on".to_string())
        } else {
            (ChangeKind::Loosening, "turned off".to_string())
        };
        changes.push(Change {
            key: "block_edits_in_live_test".to_string(),
            kind,
            summary,
        });
    }

    // Allowlist and clean_ignore: removed = Stricter, added = Loosening.
    classify_set_diff(
        &mut changes,
        "live_edit_allowlist",
        &old.live_edit_allowlist,
        &new.live_edit_allowlist,
        ChangeKind::Loosening,
        ChangeKind::Stricter,
        "added allowlist entry",
        "removed allowlist entry",
    );
    classify_set_diff(
        &mut changes,
        "clean_ignore",
        &old.clean_ignore,
        &new.clean_ignore,
        ChangeKind::Loosening,
        ChangeKind::Stricter,
        "added ignore entry",
        "removed ignore entry",
    );

    // [agents]: enforce turned on = Stricter, turned off = Loosening;
    // a change of the workers in force for a level = Loosening. Dropping the
    // defaults an older `phase init` wrote changes nothing in force = Neutral (DEC-067).
    if old.agents.enforce != new.agents.enforce {
        let (kind, summary) = if new.agents.enforce {
            (ChangeKind::Stricter, "turned on".to_string())
        } else {
            (ChangeKind::Loosening, "turned off".to_string())
        };
        changes.push(Change {
            key: "agents.enforce".to_string(),
            kind,
            summary,
        });
    }
    let level_keys: BTreeSet<&str> = old
        .agents
        .levels
        .keys()
        .chain(new.agents.levels.keys())
        .map(String::as_str)
        .collect();
    let old_effective = levels::effective(&old.agents.levels);
    let new_effective = levels::effective(&new.agents.levels);
    for level in level_keys {
        if old.agents.levels.get(level) == new.agents.levels.get(level) {
            continue;
        }
        let same_workers = level
            .parse::<u8>()
            .is_ok_and(|number| old_effective.get(&number) == new_effective.get(&number));
        let (kind, summary) = if same_workers {
            (
                ChangeKind::Neutral,
                format!("same agents in force for level {level}"),
            )
        } else {
            (
                ChangeKind::Loosening,
                format!("changed allowed agents for level {level}"),
            )
        };
        changes.push(Change {
            key: format!("agents.levels.{level}"),
            kind,
            summary,
        });
    }

    // [runners.<name>].launch: Neutral. [runners.<name>].installed_check:
    // any change is Loosening, since it decides whether a runner counts as installed.
    let runner_names: BTreeSet<&str> = old
        .runners
        .keys()
        .chain(new.runners.keys())
        .map(String::as_str)
        .collect();
    for name in runner_names {
        let old_launch = old
            .runners
            .get(name)
            .map_or(DEFAULT_LAUNCH_TEMPLATE, |r| r.launch.as_str());
        let new_launch = new
            .runners
            .get(name)
            .map_or(DEFAULT_LAUNCH_TEMPLATE, |r| r.launch.as_str());
        if old_launch != new_launch {
            changes.push(Change {
                key: format!("runners.{name}.launch"),
                kind: ChangeKind::Neutral,
                summary: format!("changed launch template for `{name}`"),
            });
        }

        let old_check = old
            .runners
            .get(name)
            .and_then(|r| r.installed_check.clone());
        let new_check = new
            .runners
            .get(name)
            .and_then(|r| r.installed_check.clone());
        if old_check != new_check {
            changes.push(Change {
                key: format!("runners.{name}.installed_check"),
                kind: ChangeKind::Loosening,
                summary: format_opt_change(&old_check, &new_check),
            });
        }
    }

    // Without enforce a cycle may skip `phase test-changed` (DEC-079).
    if old.test_select.enforce != new.test_select.enforce {
        let (kind, summary) = if new.test_select.enforce {
            (ChangeKind::Stricter, "turned on".to_string())
        } else {
            (ChangeKind::Loosening, "turned off".to_string())
        };
        changes.push(Change {
            key: "test_select.enforce".to_string(),
            kind,
            summary,
        });
    }
    classify_exceptions(
        &mut changes,
        &old.test_select.exception,
        &new.test_select.exception,
    );

    // [test_select] (M23): an added ignore pattern or a removed global pattern
    // loosens test selection; the opposite tightens it.
    classify_set_diff(
        &mut changes,
        "test_select.ignore",
        &old.test_select.ignore,
        &new.test_select.ignore,
        ChangeKind::Loosening,
        ChangeKind::Stricter,
        "added ignore pattern",
        "removed ignore pattern",
    );
    // A shared file no longer keeps the tests that write it apart.
    classify_set_diff(
        &mut changes,
        "test_select.shared_files",
        &old.test_select.shared_files,
        &new.test_select.shared_files,
        ChangeKind::Loosening,
        ChangeKind::Neutral,
        "added shared file pattern",
        "removed shared file pattern",
    );
    // An ignored variable no longer triggers tests and is stripped from test runs (DEC-102).
    classify_set_diff(
        &mut changes,
        "test_select.ignore_env",
        &old.test_select.ignore_env,
        &new.test_select.ignore_env,
        ChangeKind::Loosening,
        ChangeKind::Neutral,
        "added ignored variable",
        "removed ignored variable",
    );
    classify_set_diff(
        &mut changes,
        "test_select.global",
        &old.test_select.global,
        &new.test_select.global,
        ChangeKind::Stricter,
        ChangeKind::Loosening,
        "added global pattern",
        "removed global pattern",
    );
    // A separate folder removes files from the inputs of the projects on the
    // other side, so adding one selects fewer tests (Loosening, owner).
    classify_set_diff(
        &mut changes,
        "test_select.separate",
        &old.test_select.separate,
        &new.test_select.separate,
        ChangeKind::Loosening,
        ChangeKind::Stricter,
        "added separate folder",
        "removed separate folder",
    );
    // Runners and Python import roots only say how tests run and where imports
    // resolve, so any change is Neutral.
    for (key, old_cmd, new_cmd) in [
        (
            "test_select.python_runner",
            &old.test_select.python_runner,
            &new.test_select.python_runner,
        ),
        (
            "test_select.js_runner",
            &old.test_select.js_runner,
            &new.test_select.js_runner,
        ),
    ] {
        if old_cmd != new_cmd {
            changes.push(Change {
                key: key.to_string(),
                kind: ChangeKind::Neutral,
                summary: format_opt_change(old_cmd, new_cmd),
            });
        }
    }
    if old.test_select.rust_args != new.test_select.rust_args {
        changes.push(classify_rust_args(
            &old.test_select.rust_args,
            &new.test_select.rust_args,
        ));
    }
    classify_set_diff(
        &mut changes,
        "test_select.python_roots",
        &old.test_select.python_roots,
        &new.test_select.python_roots,
        ChangeKind::Neutral,
        ChangeKind::Neutral,
        "added Python root",
        "removed Python root",
    );
    // Turning the Dart integration tests on runs more tests (Stricter); turning
    // them off selects fewer (Loosening).
    if old.test_select.dart_integration_tests != new.test_select.dart_integration_tests {
        let (kind, summary) = if new.test_select.dart_integration_tests {
            (ChangeKind::Stricter, "turned on".to_string())
        } else {
            (ChangeKind::Loosening, "turned off".to_string())
        };
        changes.push(Change {
            key: "test_select.dart_integration_tests".to_string(),
            kind,
            summary,
        });
    }
    // Shared Flutter calls run the same tests, only faster (Neutral).
    if old.test_select.dart_batch != new.test_select.dart_batch {
        changes.push(Change {
            key: "test_select.dart_batch".to_string(),
            kind: ChangeKind::Neutral,
            summary: format!(
                "{} -> {}",
                old.test_select.dart_batch, new.test_select.dart_batch
            ),
        });
    }

    // Shared Vitest calls, as shared Flutter calls (Neutral).
    if old.test_select.vitest_batch != new.test_select.vitest_batch {
        let value = |set: Option<bool>| set.map_or("unset".to_string(), |on| on.to_string());
        changes.push(Change {
            key: "test_select.vitest_batch".to_string(),
            kind: ChangeKind::Neutral,
            summary: format!(
                "{} -> {}",
                value(old.test_select.vitest_batch),
                value(new.test_select.vitest_batch)
            ),
        });
    }

    // The tracer: "off" runs every unit (Stricter); back to "auto" selects by
    // the trace again (Loosening). The job count only changes speed (Neutral).
    if old.test_select.tracer != new.test_select.tracer {
        let (kind, summary) = if new.test_select.tracer == TracerMode::Off {
            (ChangeKind::Stricter, "tracer turned off".to_string())
        } else {
            (ChangeKind::Loosening, "tracer turned on".to_string())
        };
        changes.push(Change {
            key: "test_select.tracer".to_string(),
            kind,
            summary,
        });
    }
    if old.test_select.jobs != new.test_select.jobs {
        changes.push(Change {
            key: "test_select.jobs".to_string(),
            kind: ChangeKind::Neutral,
            summary: format!("{} -> {}", old.test_select.jobs, new.test_select.jobs),
        });
    }

    changes
}

/// What a first `phase.toml`, with no accepted copy to compare against, holds
/// that need `phase config accept` (DEC-079): `[test_select] enforce = false` and
/// every `[[test_select.exception]]`. All of them are `Loosening`.
pub fn weakened_test_rule(config: &PhaseConfig) -> Vec<Change> {
    let mut changes = Vec::new();
    if !config.test_select.enforce {
        changes.push(Change {
            key: "test_select.enforce".to_string(),
            kind: ChangeKind::Loosening,
            summary: "turned off".to_string(),
        });
    }
    classify_exceptions(&mut changes, &[], &config.test_select.exception);
    changes
}

/// The refusal of `phase start` for the `Loosening` changes among `changes`.
fn refuse_loosening(changes: &[Change]) -> Result<(), PhaseError> {
    let loosening_keys: Vec<&str> = changes
        .iter()
        .filter(|c| c.kind == ChangeKind::Loosening)
        .map(|c| c.key.as_str())
        .collect();
    if loosening_keys.is_empty() {
        return Ok(());
    }
    Err(PhaseError::gate_refused(format!(
        "phase.toml has loosening changes that require acceptance: {}",
        loosening_keys.join(", ")
    ))
    .with_hint(ACCEPT_COMMAND)
    .with_fix(ACCEPT_COMMAND))
}

/// Accepts `phase.toml` at `phase start` time:
/// - No accepted copy yet: writes it and reports `first_accept = true`, unless
///   it weakens the test rule ([`weakened_test_rule`]), which refuses.
/// - Only `Stricter` or `Neutral` changes: writes it and reports them.
/// - Any `Loosening` change: refuses with `GateRefused` listing each loosening
///   key and pointing to `phase config accept`.
pub fn accept_for_start(repo: &Repo) -> Result<AcceptOutcome, PhaseError> {
    let (bytes, working) = load_working_bytes(repo)?;
    let Some(accepted) = load_accepted(repo)? else {
        refuse_loosening(&weakened_test_rule(&working.raw))?;
        write_accepted_bytes(repo, &bytes)?;
        return Ok(AcceptOutcome {
            first_accept: true,
            updated: true,
            changes: Vec::new(),
            config: working,
        });
    };

    let changes = classify(&accepted.raw, &working.raw);
    if changes.is_empty() {
        return Ok(AcceptOutcome {
            first_accept: false,
            updated: false,
            changes,
            config: accepted,
        });
    }

    refuse_loosening(&changes)?;

    write_accepted_bytes(repo, &bytes)?;
    Ok(AcceptOutcome {
        first_accept: false,
        updated: true,
        changes,
        config: working,
    })
}

/// Compares the working `phase.toml` against `<git-common-dir>/phase/config.accepted.toml`.
pub fn diff_working(repo: &Repo) -> Result<DiffReport, PhaseError> {
    let accepted = load_accepted(repo)?;
    let working = config::load_discovered(repo.root())?;

    let has_accepted = accepted.is_some();
    let has_working = working.is_some();
    let changes = match (accepted, working) {
        (Some(acc), Some(work)) => classify(&acc.raw, &work.raw),
        (None, Some(work)) => weakened_test_rule(&work.raw),
        _ => Vec::new(),
    };
    let has_loosening = changes.iter().any(|c| c.kind == ChangeKind::Loosening);

    Ok(DiffReport {
        has_accepted,
        has_working,
        has_loosening,
        changes,
    })
}

#[allow(clippy::too_many_arguments)]
fn classify_set_diff(
    out: &mut Vec<Change>,
    key: &str,
    old: &[String],
    new: &[String],
    added_kind: ChangeKind,
    removed_kind: ChangeKind,
    added_verb: &str,
    removed_verb: &str,
) {
    let old_set: BTreeSet<&str> = old.iter().map(String::as_str).collect();
    let new_set: BTreeSet<&str> = new.iter().map(String::as_str).collect();

    for item in new_set.difference(&old_set) {
        out.push(Change {
            key: key.to_string(),
            kind: added_kind,
            summary: format!("{added_verb} `{item}`"),
        });
    }
    for item in old_set.difference(&new_set) {
        out.push(Change {
            key: key.to_string(),
            kind: removed_kind,
            summary: format!("{removed_verb} `{item}`"),
        });
    }
}

/// Classifies a changed `[test_select] rust_args`. Fewer features mean fewer
/// tests, so dropping `--all-features` or a feature, or adding
/// `--no-default-features`, is Loosening unless `--all-features` still turns
/// every feature on. Every other option only says how the tests run (Neutral).
fn classify_rust_args(old: &[String], new: &[String]) -> Change {
    let (before, after) = (CargoFeatures::of(old), CargoFeatures::of(new));
    let fewer = !after.all
        && (before.all
            || !before.named.is_subset(&after.named)
            || (after.no_default && !before.no_default));
    Change {
        key: "test_select.rust_args".to_string(),
        kind: if fewer {
            ChangeKind::Loosening
        } else {
            ChangeKind::Neutral
        },
        summary: format!(
            "changed from [{}] to [{}]{}",
            old.join(" "),
            new.join(" "),
            if fewer {
                ": fewer features, so fewer tests"
            } else {
                ""
            }
        ),
    }
}

/// Classifies the `[[test_select.exception]]` differences (DEC-079), keyed
/// `test_select.exception.<stack>`. An added exception, a later end and a
/// change between version and date are Loosening; a removed exception and an
/// earlier end are Stricter; a new reason is Neutral. The order means nothing.
fn classify_exceptions(
    out: &mut Vec<Change>,
    old: &[TestSelectException],
    new: &[TestSelectException],
) {
    let mut push = |exception: &TestSelectException, kind, summary| {
        out.push(Change {
            key: format!("test_select.exception.{}", exception.stack),
            kind,
            summary,
        });
    };
    for exception in new {
        let Some(known) = old.iter().find(|known| known.stack == exception.stack) else {
            push(
                exception,
                ChangeKind::Loosening,
                format!(
                    "added exception until {}: {}",
                    exception.until, exception.reason
                ),
            );
            continue;
        };
        if known.until != exception.until {
            let earlier = match (known.until, exception.until) {
                (ExceptionEnd::Version(a, b, c), ExceptionEnd::Version(x, y, z)) => {
                    (x, y, z) < (a, b, c)
                }
                (ExceptionEnd::Date(before), ExceptionEnd::Date(after)) => after < before,
                _ => false,
            };
            push(
                exception,
                if earlier {
                    ChangeKind::Stricter
                } else {
                    ChangeKind::Loosening
                },
                format!("until changed from {} to {}", known.until, exception.until),
            );
        }
        if known.reason != exception.reason {
            push(
                exception,
                ChangeKind::Neutral,
                format!(
                    "reason changed from `{}` to `{}`",
                    known.reason, exception.reason
                ),
            );
        }
    }
    for exception in old {
        if !new.iter().any(|kept| kept.stack == exception.stack) {
            push(
                exception,
                ChangeKind::Stricter,
                format!("removed exception until {}", exception.until),
            );
        }
    }
}

/// Classifies the `[[test_stages]]` differences (DEC-064): every added, removed
/// or changed stage is one Loosening change keyed `test_stages.<name>`; a rename
/// shows as a removed and an added stage. When the same stages only changed
/// order, one Loosening `test_stages` change says so.
fn classify_test_stages(out: &mut Vec<Change>, old: &[TestStage], new: &[TestStage]) {
    if old == new {
        return;
    }
    let before = out.len();
    for stage in new {
        match old.iter().find(|known| known.name == stage.name) {
            None => out.push(Change {
                key: format!("test_stages.{}", stage.name),
                kind: ChangeKind::Loosening,
                summary: format!("added stage `{}` running `{}`", stage.name, stage.cmd),
            }),
            Some(known) if known.cmd != stage.cmd => out.push(Change {
                key: format!("test_stages.{}", stage.name),
                kind: ChangeKind::Loosening,
                summary: format!("changed from `{}` to `{}`", known.cmd, stage.cmd),
            }),
            Some(_) => {}
        }
    }
    for stage in old {
        if !new.iter().any(|kept| kept.name == stage.name) {
            out.push(Change {
                key: format!("test_stages.{}", stage.name),
                kind: ChangeKind::Loosening,
                summary: format!("removed stage `{}` running `{}`", stage.name, stage.cmd),
            });
        }
    }
    if out.len() == before {
        let names = |stages: &[TestStage]| {
            stages
                .iter()
                .map(|stage| stage.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        out.push(Change {
            key: "test_stages".to_string(),
            kind: ChangeKind::Loosening,
            summary: format!("reordered from [{}] to [{}]", names(old), names(new)),
        });
    }
}

fn format_opt_change<T: Display>(old: &Option<T>, new: &Option<T>) -> String {
    match (old, new) {
        (None, Some(n)) => format!("set to `{n}`"),
        (Some(o), None) => format!("removed `{o}`"),
        (Some(o), Some(n)) => format!("changed from `{o}` to `{n}`"),
        (None, None) => "unchanged".to_string(),
    }
}

/// The build-cache limit used for comparisons: `0` turns the check off, which
/// is no limit, so it compares as infinitely large (DEC-024).
fn cache_limit_gb(gb: f64) -> f64 {
    if gb > 0.0 { gb } else { f64::INFINITY }
}

/// Human-readable build-cache limit: `off` for `0`, else the number of GB.
fn format_cache_limit(gb: f64) -> String {
    if gb > 0.0 {
        format!("{gb} GB")
    } else {
        "off".to_string()
    }
}

/// Human-readable probe time limit: `off` for `0`, else the number of minutes.
fn format_probe_minutes(minutes: f64) -> String {
    if minutes > 0.0 {
        format!("{minutes} min")
    } else {
        "off".to_string()
    }
}
