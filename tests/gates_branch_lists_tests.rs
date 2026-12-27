//! Integration tests for deterministic transition gate validators in

#[path = "support/gates.rs"]
mod support;

use phase::config::{AgentSpec, CompiledConfig, Effort, PhaseConfig, Runner};
use phase::gates::{check_advance, check_advance_report, validate_advance};
use phase::git::UnmergedWorktree;
use phase::hookcheck::ANTIGRAVITY_USER_HOOKS_ENV;
use phase::state::{CycleState, PhaseKind, StampOutcome};
use serde_json::json;
use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use support::*;
use tempfile::TempDir;

fn config_with_antigravity() -> CompiledConfig {
    let mut raw = PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        ..claude_only()
    };
    raw.agents.levels.insert(
        "3".to_string(),
        vec![
            AgentSpec {
                runner: Runner::Claude,
                model: "claude-opus-5-5".to_string(),
                effort: Some(Effort::High),
            },
            AgentSpec {
                runner: Runner::Antigravity,
                model: "gemini-4-neon".to_string(),
                effort: Some(Effort::Medium),
            },
        ],
    );
    CompiledConfig::compile(raw).unwrap()
}

/// Serializes tests that override `PHASE_ANTIGRAVITY_USER_HOOKS` in-process and
/// restores the previous value on drop so no test ever reads the real home file.
struct UserHooksEnvGuard {
    _lock: MutexGuard<'static, ()>,
    _tmp: TempDir,
    path: PathBuf,
    previous: Option<OsString>,
}

impl UserHooksEnvGuard {
    fn new() -> Self {
        static LOCK: Mutex<()> = Mutex::new(());
        let lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("hooks.json");
        let previous = std::env::var_os(ANTIGRAVITY_USER_HOOKS_ENV);
        // SAFETY: Serialized by `LOCK`; only Antigravity gate tests in this binary read this env var.
        unsafe {
            std::env::set_var(ANTIGRAVITY_USER_HOOKS_ENV, &path);
        }
        Self {
            _lock: lock,
            _tmp: tmp,
            path,
            previous,
        }
    }

    fn install_user_level_hook(&self) {
        let content = json!({
            "orca-status": {},
            "phase": {
                "PreToolUse": [{
                    "matcher": "*",
                    "hooks": [{"type": "command", "command": "phase guard --harness antigravity", "timeout": 30}]
                }]
            }
        });
        fs::write(&self.path, content.to_string()).unwrap();
    }
}

impl Drop for UserHooksEnvGuard {
    fn drop(&mut self) {
        // SAFETY: Serialized by `LOCK` (still held until after `drop`).
        unsafe {
            match &self.previous {
                Some(val) => std::env::set_var(ANTIGRAVITY_USER_HOOKS_ENV, val),
                None => std::env::remove_var(ANTIGRAVITY_USER_HOOKS_ENV),
            }
        }
    }
}

#[test]
fn missing_antigravity_hook_refuses_only_when_agents_lists_antigravity() {
    let user_hooks = UserHooksEnvGuard::new();
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Test,
        test_stamp: Some(make_stamp(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            StampOutcome::Pass,
        )),
        ..CycleState::default()
    });

    // Without antigravity in [agents], Claude hook alone is enough.
    assert_eq!(
        validate_advance(
            &state,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default()
        )
        .unwrap(),
        PhaseKind::Build
    );

    // With antigravity in [agents], missing .agents/hooks.json and user-level hooks refuses.
    let ag_config = config_with_antigravity();
    let err = assert_gate_refused(
        validate_advance(
            &state,
            &ag_config,
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("Antigravity"), "{err}");
    assert!(err.fixes().contains(&"phase hooks install".to_string()));

    // Installing only the workspace hook still refuses until the user-level hook is installed.
    git.install_antigravity_hook();
    let err = assert_gate_refused(
        validate_advance(
            &state,
            &ag_config,
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(
        err.to_string().contains(
            "phase guard hook is not installed for Antigravity (user-level ~/.gemini/config/hooks.json)"
        ),
        "{err}"
    );
    assert!(err.fixes().contains(&"phase hooks install".to_string()));

    // Installing the user-level Antigravity hook makes the gate pass.
    user_hooks.install_user_level_hook();
    assert_eq!(
        validate_advance(
            &state,
            &ag_config,
            &git,
            &FakeTodo::default(),
            &FakeDossier::default()
        )
        .unwrap(),
        PhaseKind::Build
    );
}

// ---------------------------------------------------------------------------
// CODE -> TEST refusal reasons
// ---------------------------------------------------------------------------

#[test]
fn code_to_test_refuses_wrong_branch_and_detached_head() {
    let mut git = FakeGit::new();
    git.branch = Some("feature/x".to_string());
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });

    let err = assert_gate_refused(
        validate_advance(
            &state,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("feature/x"), "{err}");
    assert!(err.fixes().contains(&"git checkout main".to_string()));

    git.branch = None;
    let err = assert_gate_refused(
        validate_advance(
            &state,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("detached"), "{err}");
    assert!(err.fixes().contains(&"git checkout main".to_string()));
}

#[test]
fn code_to_test_refuses_dirty_tree_outside_clean_ignore() {
    let mut git = FakeGit::new();
    git.dirty = vec!["TODO.md".to_string(), "src/gates.rs".to_string()];
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });

    let err = assert_gate_refused(
        validate_advance(
            &state,
            &base_config(),
            &git,
            &FakeTodo::default(),
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("src/gates.rs"), "{err}");
    assert!(!err.to_string().contains("TODO.md"), "{err}");
}

#[test]
fn code_to_test_refuses_unmerged_worktree_branch() {
    let mut git = FakeGit::new();
    let wt_path = if cfg!(windows) {
        r"C:\wt\t-016"
    } else {
        "/wt/t-016"
    };
    let recorded_path = if cfg!(windows) {
        // Different casing and separator to verify case-insensitive matching on Windows.
        r"c:/WT/T-016"
    } else {
        "/wt/t-016"
    };
    git.unmerged = vec![UnmergedWorktree {
        path: PathBuf::from(wt_path),
        branch: Some("reynan/t-016".to_string()),
        head: "deadbeef12345678".to_string(),
    }];
    let mut dispatch = make_dispatch("T-016", "phase-T-016-antigravity");
    dispatch.worktree_path = Some(recorded_path.to_string());
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        dispatches: vec![dispatch],
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_task(make_task(
        "T-016",
        "done",
        Some("phase-T-016-antigravity"),
        None,
    ));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    assert!(err.to_string().contains("reynan/t-016"), "{err}");
    assert!(err.fixes().contains(&"git merge reynan/t-016".to_string()));
}

#[test]
fn code_to_test_ignores_unmerged_worktree_not_in_dispatch_records_and_lists_note() {
    let mut git = FakeGit::new();
    git.unmerged = vec![UnmergedWorktree {
        path: PathBuf::from("/wt/owner-side-work"),
        branch: Some("owner/unrelated".to_string()),
        head: "deadbeef12345678".to_string(),
    }];
    // Also include a dispatch record without worktree_path: it must not match or guess.
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        dispatches: vec![make_dispatch("T-016", "phase-T-016-antigravity")],
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_task(make_task(
        "T-016",
        "done",
        Some("phase-T-016-antigravity"),
        None,
    ));

    let report =
        check_advance_report(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap();
    assert!(
        report.blockers.is_empty(),
        "expected no blockers for unrecorded worktree, got {:?}",
        report.blockers
    );
    assert_eq!(
        report.notes.len(),
        1,
        "expected one note: {:?}",
        report.notes
    );
    assert!(
        report.notes[0].contains("owner/unrelated"),
        "expected note to mention branch: {}",
        report.notes[0]
    );
    assert_eq!(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );
}

#[test]
fn code_to_test_honors_custom_unmerged_cmd_and_open_tasks_cmd() {
    let mut git = FakeGit::new();
    // Built-in checks would fail if consulted, proving custom commands override them.
    git.unmerged = vec![UnmergedWorktree {
        path: PathBuf::from("/wt/ignored"),
        branch: Some("ignored".to_string()),
        head: "deadbeef12345678".to_string(),
    }];
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_task(make_task("T-099", "open", None, None));

    let passing_cfg = CompiledConfig::compile(PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        unmerged_cmd: Some("exit 0".to_string()),
        open_tasks_cmd: Some("exit 0".to_string()),
        ..claude_only()
    })
    .unwrap();
    assert_eq!(
        validate_advance(&state, &passing_cfg, &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );

    let failing_cfg = CompiledConfig::compile(PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        unmerged_cmd: Some("echo feature/unmerged".to_string()),
        open_tasks_cmd: Some("exit 1".to_string()),
        ..claude_only()
    })
    .unwrap();
    let blockers =
        check_advance(&state, &failing_cfg, &git, &todo, &FakeDossier::default()).unwrap();
    assert_eq!(
        blockers.len(),
        2,
        "expected both custom cmds to fail: {blockers:?}"
    );
    assert!(blockers.iter().any(|b| b.reason.contains("unmerged_cmd")));
    assert!(blockers.iter().any(|b| b.reason.contains("open_tasks_cmd")));
}
