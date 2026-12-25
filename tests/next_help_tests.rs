//! Integration tests for `phase::next` and `phase help [topic]` (DEC-015).

use std::path::PathBuf;

use phase::cli::HelpArgs;
use phase::cmd::Ctx;
use phase::cmd::help::{self, ORCHESTRATOR_PLAYBOOK, WORKER_PLAYBOOK};
use phase::config::{CompiledConfig, PhaseConfig};
use phase::error::PhaseError;
use phase::gates::GateBlocker;
use phase::next::{blocker_fixes, next_from_error, next_steps};
use phase::output::{JsonEnvelope, write_err, write_ok};
use phase::state::{CycleState, Deferral, DispatchRecord, PhaseKind, Stamp, StampOutcome};
use phase::todo_cli::TaskInfo;
use serde_json::{Value, json};

fn default_config() -> CompiledConfig {
    let raw = PhaseConfig {
        live_check_cmd: "cargo run -- --help".to_owned(),
        ..PhaseConfig::default()
    };
    CompiledConfig::compile(raw).unwrap()
}

fn task(id: &str, status: &str) -> TaskInfo {
    TaskInfo {
        id: id.to_owned(),
        title: format!("Task {id}"),
        status: status.to_owned(),
        owner: None,
        done_by: None,
        difficulty: Some(2),
        milestone: None,
        waiting_on: Vec::new(),
        ..Default::default()
    }
}

fn stamp(outcome: StampOutcome) -> Stamp {
    Stamp {
        sha: "abcdef1234567890".to_owned(),
        at: "2026-12-15T00:00:00Z".to_owned(),
        command: "cargo test".to_owned(),
        exit_code: if outcome == StampOutcome::Pass { 0 } else { 1 },
        outcome,
    }
}

fn json_next_for(state: &CycleState, blockers: &[GateBlocker], ready: &[TaskInfo]) -> Vec<String> {
    let config = default_config();
    let next = next_steps(state, &config, blockers, ready);
    let mut buf = Vec::new();
    write_ok(
        &mut buf,
        true,
        "status",
        json!({"phase": state.phase}),
        "",
        &next,
    )
    .unwrap();
    let envelope: JsonEnvelope<Value> = serde_json::from_slice(&buf).unwrap();
    assert!(envelope.ok);
    envelope.next
}

#[test]
fn next_field_in_json_for_every_phase() {
    // OFF -> phase start
    let mut state = CycleState::default();
    assert_eq!(json_next_for(&state, &[], &[]), vec!["phase start"]);

    // CODE with ready in-scope tasks -> phase dispatch <id> for each
    state.phase = PhaseKind::Code;
    let ready = vec![task("T-010", "open"), task("T-011", "open")];
    assert_eq!(
        json_next_for(&state, &[], &ready),
        vec!["phase dispatch T-010", "phase dispatch T-011"]
    );

    // CODE skips tasks that already have a DispatchRecord in this cycle
    state.dispatches.push(DispatchRecord {
        task_id: "T-010".to_owned(),
        level: 2,
        runner: "claude".to_owned(),
        model: "claude-sonnet-5-5".to_owned(),
        effort: "high".to_owned(),
        agent_name: "phase-T-010-claude".to_owned(),
        at: "2026-12-15T00:00:00Z".to_owned(),
        fallback_reason: None,
        worktree_path: None,
        branch: None,
    });
    assert_eq!(
        json_next_for(&state, &[], &ready),
        vec!["phase dispatch T-011"]
    );

    // CODE when only already-dispatched tasks remain -> phase status
    state.dispatches.push(DispatchRecord {
        task_id: "T-011".to_owned(),
        level: 2,
        runner: "antigravity".to_owned(),
        model: "gemini-4-neon".to_owned(),
        effort: "low".to_owned(),
        agent_name: "phase-T-011-antigravity".to_owned(),
        at: "2026-12-15T00:00:01Z".to_owned(),
        fallback_reason: None,
        worktree_path: None,
        branch: None,
    });
    assert_eq!(json_next_for(&state, &[], &ready), vec!["phase status"]);
    state.dispatches.clear();

    // CODE with deferred / out-of-scope tasks ignored -> phase advance
    state.scope_only = vec!["T-010".to_owned()];
    state.deferred = vec![Deferral {
        task_id: "T-010".to_owned(),
        reason: "blocked upstream".to_owned(),
        at: "2026-12-15T00:00:00Z".to_owned(),
        by: None,
    }];
    assert_eq!(json_next_for(&state, &[], &ready), vec!["phase advance"]);

    // CODE with no ready tasks left -> phase advance
    state.scope_only.clear();
    state.deferred.clear();
    assert_eq!(json_next_for(&state, &[], &[]), vec!["phase advance"]);

    // TEST without passing stamp -> phase run test, phase advance
    state.phase = PhaseKind::Test;
    assert_eq!(
        json_next_for(&state, &[], &[]),
        vec!["phase run test", "phase advance"]
    );

    // TEST with passing stamp and no blockers -> phase advance
    state.test_stamp = Some(stamp(StampOutcome::Pass));
    assert_eq!(json_next_for(&state, &[], &[]), vec!["phase advance"]);

    // BUILD without passing stamp -> phase run build, phase advance
    state.phase = PhaseKind::Build;
    assert_eq!(
        json_next_for(&state, &[], &[]),
        vec!["phase run build", "phase advance"]
    );

    // BUILD with passing stamp and no blockers -> phase advance
    state.build_stamp = Some(stamp(StampOutcome::Pass));
    assert_eq!(json_next_for(&state, &[], &[]), vec!["phase advance"]);

    // LIVE_TEST without live stamp -> phase run live-check, todo add, dossier found, phase advance
    state.phase = PhaseKind::LiveTest;
    assert_eq!(
        json_next_for(&state, &[], &[]),
        vec![
            "phase run live-check",
            "todo add",
            "dossier found --task <id>",
            "phase advance"
        ]
    );

    // LIVE_TEST with failing live stamp and blocker -> blocker fix, todo add, dossier found, phase advance
    state.live_stamp = Some(stamp(StampOutcome::Fail));
    let live_blocker = GateBlocker::new(
        "live check failed and no new todo task was filed",
        "todo add --title \"<bug>\" --level 2",
    );
    assert_eq!(
        json_next_for(&state, &[live_blocker], &[]),
        vec![
            "todo add --title \"<bug>\" --level 2",
            "todo add",
            "dossier found --task <id>",
            "phase advance"
        ]
    );

    // LIVE_TEST with passing live stamp and no blockers -> phase advance
    state.live_stamp = Some(stamp(StampOutcome::Pass));
    assert_eq!(json_next_for(&state, &[], &[]), vec!["phase advance"]);

    // DONE -> phase start
    state.phase = PhaseKind::Done;
    assert_eq!(json_next_for(&state, &[], &[]), vec!["phase start"]);
}

#[test]
fn code_next_skips_tasks_waiting_on_a_dependency() {
    let state = CycleState {
        phase: PhaseKind::Code,
        ..CycleState::default()
    };
    let mut waiting = task("T-021", "open");
    waiting.waiting_on = vec!["T-020".to_owned()];
    let ready = vec![task("T-020", "open"), waiting.clone()];
    assert_eq!(
        json_next_for(&state, &[], &ready),
        vec!["phase dispatch T-020"]
    );

    // Only the waiting task left: no dispatch hint; the gate fix and advance.
    let blockers = vec![GateBlocker::new(
        "in-scope task T-021 (Task T-021) is still open; it waits for T-020",
        "todo show T-020",
    )];
    assert_eq!(
        json_next_for(&state, &blockers, &[waiting]),
        vec!["todo show T-020", "phase advance"]
    );
}

#[test]
fn gate_refusal_reasons_carry_exact_fix_commands_in_envelope() {
    let blockers = vec![
        GateBlocker::new("unmerged branch feat/x", "git merge feat/x"),
        GateBlocker::new("test stamp missing", "phase run test"),
        GateBlocker::new("task T-012 has no dispatch record", "phase dispatch T-012"),
        GateBlocker::new("journal integrity check failed", "phase repair"),
        // Duplicate fix should be deduplicated
        GateBlocker::new("another test issue", "phase run test"),
    ];

    let fixes = blocker_fixes(&blockers);
    assert_eq!(
        fixes,
        vec![
            "git merge feat/x",
            "phase run test",
            "phase dispatch T-012",
            "phase repair",
        ]
    );

    let mut err = PhaseError::gate_refused("cannot advance from CODE to TEST")
        .with_hint("resolve every unmet condition above and re-run `phase advance`");
    for fix in &fixes {
        err = err.with_fix(fix.clone());
    }

    let next = next_from_error(&err);
    assert_eq!(next, fixes);

    let mut buf = Vec::new();
    write_err(&mut buf, true, "advance", &err, &next).unwrap();
    let envelope: JsonEnvelope<Value> = serde_json::from_slice(&buf).unwrap();
    assert!(!envelope.ok);
    assert_eq!(envelope.next, fixes);
    let payload = envelope.error.unwrap();
    assert_eq!(payload.code, "gate_refused");
    assert_eq!(payload.fixes, fixes);
}

#[test]
fn help_lists_topics_and_commands_and_prints_both_playbooks() {
    let ctx = Ctx {
        json: false,
        dir: PathBuf::from("."),
        quiet: true,
    };

    // `phase help` (no topic) lists topics and commands
    let overview = help::run(&HelpArgs { topic: None }, &ctx).unwrap();
    assert_eq!(overview.command, "help");
    assert!(overview.human.contains("orchestrator"));
    assert!(overview.human.contains("worker"));
    assert!(overview.human.contains("dispatch"));
    assert!(overview.human.contains("advance"));
    assert_eq!(
        overview.next,
        vec!["phase help orchestrator", "phase help worker"]
    );

    // `phase help orchestrator` prints embedded orchestrator playbook
    let orch = help::run(
        &HelpArgs {
            topic: Some("orchestrator".to_owned()),
        },
        &ctx,
    )
    .unwrap();
    assert_eq!(orch.human, ORCHESTRATOR_PLAYBOOK);
    assert_eq!(orch.data["topic"], "orchestrator");
    assert!(ORCHESTRATOR_PLAYBOOK.lines().count() < 90);
    assert!(ORCHESTRATOR_PLAYBOOK.contains("phase dispatch"));
    assert!(ORCHESTRATOR_PLAYBOOK.contains("phase defer"));
    assert!(ORCHESTRATOR_PLAYBOOK.contains("phase repair"));
    assert!(ORCHESTRATOR_PLAYBOOK.contains("dossier found"));
    assert!(ORCHESTRATOR_PLAYBOOK.contains("--defer-verify"));
    assert!(ORCHESTRATOR_PLAYBOOK.contains("todo verify --wave"));
    assert!(ORCHESTRATOR_PLAYBOOK.contains("todo verify --retry-given-back"));
    assert!(ORCHESTRATOR_PLAYBOOK.contains("todo list --given-back"));

    // `phase help worker` prints embedded worker playbook (case-insensitive)
    let worker = help::run(
        &HelpArgs {
            topic: Some("WORKER".to_owned()),
        },
        &ctx,
    )
    .unwrap();
    assert_eq!(worker.human, WORKER_PLAYBOOK);
    assert_eq!(worker.data["topic"], "worker");
    assert!(WORKER_PLAYBOOK.lines().count() < 80);
    assert!(WORKER_PLAYBOOK.contains("phase-<id>-<runner>"));
    assert!(WORKER_PLAYBOOK.contains("LIVE_TEST"));
    assert!(WORKER_PLAYBOOK.contains("dossier found"));
    assert!(WORKER_PLAYBOOK.contains("--defer-verify"));
    assert!(!WORKER_PLAYBOOK.contains("--no-verify --force"));
    assert!(WORKER_PLAYBOOK.contains("todo stuck"));

    // Unknown topic returns InvalidArgs with fix
    let err = help::run(
        &HelpArgs {
            topic: Some("unknown".to_owned()),
        },
        &ctx,
    )
    .unwrap_err();
    assert_eq!(err.code(), "invalid_args");
    assert_eq!(err.fixes(), &["phase help".to_owned()]);
}

#[test]
fn playbooks_tell_agents_how_to_wait_in_the_machine_queue() {
    for text in [ORCHESTRATOR_PLAYBOOK, WORKER_PLAYBOOK] {
        assert!(text.contains("in the background"));
        assert!(text.contains("Waiting for"));
        assert!(text.contains("skip the line"));
        assert!(text.contains("PHASE_QUEUE_DIR"));
        assert!(text.contains("phase advance"));
        assert!(text.contains("phase queue free-screen"));
        assert!(text.contains("DEC-069"));
        assert!(!text.contains("DEC-068"));
    }
    assert!(ORCHESTRATOR_PLAYBOOK.contains("do not start the app or test by hand"));
    assert!(ORCHESTRATOR_PLAYBOOK.contains("without pauses"));
    assert!(ORCHESTRATOR_PLAYBOOK.contains("other projects wait"));
}

#[test]
fn orchestrator_playbook_mentions_phase_history() {
    assert!(ORCHESTRATOR_PLAYBOOK.contains("phase history"));
    assert!(ORCHESTRATOR_PLAYBOOK.contains("how long things take"));
    assert!(ORCHESTRATOR_PLAYBOOK.contains("failed before"));
}
