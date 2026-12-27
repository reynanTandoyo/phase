//! Integration tests for deterministic transition gate validators in

#[path = "support/gates.rs"]
mod support;

use phase::config::{CompiledConfig, PhaseConfig};
use phase::gates::{
    CustomCommands, GitInspector, check_advance, check_advance_report_with, validate_advance,
};
use phase::git::UnmergedWorktree;
use phase::state::{CycleState, Deferral, LandRecord, PhaseKind};
use std::path::PathBuf;
use support::*;

#[test]
fn code_to_test_skip_leaves_unmerged_cmd_unrun_and_run_executes_it() {
    let mut git = FakeGit::new();
    // The built-in check would fail if consulted: Skip must not consult it either.
    git.unmerged = vec![UnmergedWorktree {
        path: PathBuf::from("/wt/ignored"),
        branch: Some("ignored".to_string()),
        head: "deadbeef12345678".to_string(),
    }];
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });
    let todo = FakeTodo::default();
    // The command creates marker.txt in the repository root, so a run shows on disk.
    let marker_cmd = if cfg!(windows) {
        "type nul > marker.txt"
    } else {
        "touch marker.txt"
    };
    let cfg = CompiledConfig::compile(PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        unmerged_cmd: Some(marker_cmd.to_string()),
        ..claude_only()
    })
    .unwrap();
    let marker = git.root().join("marker.txt");

    let report = check_advance_report_with(
        &state,
        &cfg,
        &git,
        &todo,
        &FakeDossier::default(),
        CustomCommands::Skip,
    )
    .unwrap();
    assert!(!marker.exists(), "Skip must not run unmerged_cmd");
    assert!(
        report
            .blockers
            .iter()
            .all(|b| !b.reason.contains("unmerged_cmd")),
        "Skip must not raise an unmerged_cmd blocker: {:?}",
        report.blockers
    );
    assert_eq!(
        report.notes.len(),
        1,
        "expected one note: {:?}",
        report.notes
    );
    assert!(
        report.notes[0].starts_with("unmerged_cmd: not run"),
        "expected the skipped-command note: {}",
        report.notes[0]
    );

    check_advance(&state, &cfg, &git, &todo, &FakeDossier::default()).unwrap();
    assert!(marker.exists(), "Run must execute unmerged_cmd");
}

#[test]
fn custom_unmerged_cmd_that_exits_0_with_stdout_refuses_and_gives_the_command_as_fix() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });
    let config = CompiledConfig::compile(PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        unmerged_cmd: Some("echo hello".to_string()),
        ..claude_only()
    })
    .unwrap();

    let blockers = check_advance(
        &state,
        &config,
        &git,
        &FakeTodo::default(),
        &FakeDossier::default(),
    )
    .unwrap();
    assert_eq!(blockers.len(), 1, "{blockers:?}");
    assert!(
        blockers[0]
            .reason
            .contains("exited 0 but printed 1 line(s) on stdout"),
        "{blockers:?}"
    );
    assert_eq!(blockers[0].fix, "echo hello");
}

#[test]
fn custom_open_tasks_cmd_that_exits_nonzero_names_the_exit_code_and_gives_the_command_as_fix() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });
    let config = CompiledConfig::compile(PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        open_tasks_cmd: Some("exit 3".to_string()),
        ..claude_only()
    })
    .unwrap();

    let blockers = check_advance(
        &state,
        &config,
        &git,
        &FakeTodo::default(),
        &FakeDossier::default(),
    )
    .unwrap();
    assert_eq!(blockers.len(), 1, "{blockers:?}");
    assert!(
        blockers[0].reason.contains("failed with exit code 3"),
        "{blockers:?}"
    );
    assert_eq!(blockers[0].fix, "exit 3");
}

#[test]
fn custom_unmerged_cmd_that_prints_20_lines_and_exits_1_shows_the_last_lines() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });
    let command = if cfg!(windows) {
        "(for /L %i in (1,1,20) do @echo line%i) & exit 1"
    } else {
        "for i in $(seq 1 20); do echo line$i; done; exit 1"
    };
    let config = CompiledConfig::compile(PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        unmerged_cmd: Some(command.to_string()),
        ..claude_only()
    })
    .unwrap();

    let blockers = check_advance(
        &state,
        &config,
        &git,
        &FakeTodo::default(),
        &FakeDossier::default(),
    )
    .unwrap();
    assert_eq!(blockers.len(), 1, "{blockers:?}");
    assert!(
        blockers[0].reason.contains("failed with exit code 1"),
        "{blockers:?}"
    );
    assert!(blockers[0].reason.contains("line20"), "{blockers:?}");
    assert_eq!(blockers[0].fix, command);
}

#[test]
fn code_to_test_refuses_open_claimed_or_blocked_task_unless_deferred_or_out_of_scope() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        scope_only: vec!["M4".to_string()],
        scope_exclude: vec!["T-020".to_string()],
        deferred: vec![Deferral {
            task_id: "T-019".to_string(),
            reason: "waiting on external API".to_string(),
            at: "2026-12-15T00:00:00Z".to_string(),
            by: Some("orchestrator".to_string()),
        }],
        ..CycleState::default()
    });

    // T-019 is deferred, T-020 is excluded, T-099 is outside M4 -> all ignored!
    let all_ignored = FakeTodo::default()
        .with_task(make_task("T-019", "blocked", None, Some("M4")))
        .with_task(make_task("T-020", "open", None, Some("M4")))
        .with_task(make_task("T-099", "claimed", None, Some("M5")));
    assert_eq!(
        validate_advance(
            &state,
            &base_config(),
            &git,
            &all_ignored,
            &FakeDossier::default()
        )
        .unwrap(),
        PhaseKind::Test
    );

    // Adding an active in-scope task refuses.
    let with_active = all_ignored.with_task(make_task("T-018", "open", None, Some("M4")));
    let err = assert_gate_refused(
        validate_advance(
            &state,
            &base_config(),
            &git,
            &with_active,
            &FakeDossier::default(),
        )
        .unwrap_err(),
    );
    assert!(err.to_string().contains("T-018"), "{err}");
    assert!(!err.to_string().contains("T-019"), "{err}");
    assert!(!err.to_string().contains("T-020"), "{err}");
    assert!(!err.to_string().contains("T-099"), "{err}");
}

#[test]
fn an_open_task_waiting_on_dependencies_points_at_the_first_dependency_not_dispatch() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });

    let mut waiting = make_task("T-041", "open", None, None);
    waiting.waiting_on = vec!["T-040".to_string(), "T-039".to_string()];
    let todo = FakeTodo::default()
        .with_task(make_task("T-040", "claimed", None, None))
        .with_task(make_task("T-039", "open", None, None))
        .with_task(waiting);

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let message = err.to_string();
    assert!(
        message
            .contains("in-scope task T-041 (Task T-041) is still open; it waits for T-040, T-039"),
        "{message}"
    );
    let fixes = err.fixes();
    assert!(fixes.contains(&"todo show T-040".to_string()), "{fixes:?}");
    assert!(
        !fixes.contains(&"phase dispatch T-041".to_string()),
        "{fixes:?}"
    );
    // The dependency without dependencies of its own is still dispatchable.
    assert!(
        fixes.contains(&"phase dispatch T-039".to_string()),
        "{fixes:?}"
    );
    // A claimed in-scope task suggests the deferred finish command (DEC-029).
    assert!(
        fixes.contains(&"todo done T-040 --commit HEAD --defer-verify --agent <agent>".to_string()),
        "{fixes:?}"
    );
}

#[test]
fn an_open_task_its_dispatched_worker_has_not_claimed_points_at_that_worker() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        dispatches: vec![make_dispatch("T-050", "phase-T-050-claude")],
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_task(make_task("T-050", "open", None, None));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );

    let message = err.to_string();
    assert!(
        message.contains(
            "in-scope task T-050 (Task T-050) is still open; it waits for its dispatched worker phase-T-050-claude"
        ),
        "{message}"
    );
    let fixes = err.fixes();
    assert!(fixes.contains(&"todo show T-050".to_string()), "{fixes:?}");
    assert!(
        !fixes.contains(&"phase dispatch T-050".to_string()),
        "{fixes:?}"
    );
}

#[test]
fn an_open_task_whose_dispatched_worker_landed_it_still_points_at_dispatch() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        dispatches: vec![make_dispatch("T-051", "phase-T-051-claude")],
        lands: vec![LandRecord {
            task_id: "T-051".to_string(),
            sha: "0123456789abcdef0123456789abcdef01234567".to_string(),
            at: "2026-12-15T00:00:00Z".to_string(),
            left_at: None,
        }],
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_task(make_task("T-051", "open", None, None));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );

    let message = err.to_string();
    assert!(
        !message.contains("waits for its dispatched worker"),
        "{message}"
    );
    let fixes = err.fixes();
    assert!(
        fixes.contains(&"phase dispatch T-051".to_string()),
        "{fixes:?}"
    );
    assert!(!fixes.contains(&"todo show T-051".to_string()), "{fixes:?}");
}

#[test]
fn code_to_test_refuses_undispatched_and_wrongly_finished_tasks() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        scope_only: vec!["T-016".to_string(), "T-017".to_string()],
        dispatches: vec![make_dispatch("T-016", "phase-T-016-antigravity")],
        ..CycleState::default()
    });

    // T-016 was dispatched to phase-T-016-antigravity, but finished by rogue-agent.
    // T-017 was finished without any DispatchRecord.
    let todo = FakeTodo::default()
        .with_task(make_task("T-016", "done", Some("rogue-agent"), None))
        .with_task(make_task("T-017", "done", Some("rogue-agent"), None));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    let msg = err.to_string();
    assert!(
        msg.contains("T-016") && msg.contains("rogue-agent"),
        "{msg}"
    );
    assert!(
        msg.contains("T-017") && msg.contains("without a phase dispatch record"),
        "{msg}"
    );
    assert_names_already_landed(&err);
    assert!(
        err.fixes()
            .contains(&"phase adopt T-017 --reason \"<why no worker was needed>\"".to_string())
    );

    // Turning agents.enforce off skips dispatch enforcement.
    let mut relaxed = PhaseConfig {
        live_check_cmd: "echo ok".to_string(),
        ..claude_only()
    };
    relaxed.agents.enforce = false;
    let relaxed = CompiledConfig::compile(relaxed).unwrap();
    assert_eq!(
        validate_advance(&state, &relaxed, &git, &todo, &FakeDossier::default()).unwrap(),
        PhaseKind::Test
    );
}

#[test]
fn code_to_test_refuses_undispatched_task_reported_via_finished_this_cycle() {
    let git = FakeGit::new();
    let state = git.persist_state(&CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    });
    let todo = FakeTodo::default().with_finished_this_cycle(make_task(
        "T-030",
        "done",
        Some("manual-agent"),
        None,
    ));

    let err = assert_gate_refused(
        validate_advance(&state, &base_config(), &git, &todo, &FakeDossier::default()).unwrap_err(),
    );
    assert!(err.to_string().contains("T-030"), "{err}");
    assert!(
        err.fixes()
            .contains(&"phase adopt T-030 --reason \"<why no worker was needed>\"".to_string())
    );
}
