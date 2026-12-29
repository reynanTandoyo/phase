#[path = "support/guard_protect.rs"]
mod support;

use phase::guard::protect::Decision;
use phase::state::{Deferral, DispatchRecord, LandRecord, PhaseKind};
use support::*;

/// Asserts a direct worker launch of `id` is refused: the reason says what was
/// refused without repeating the command, and the hint is exactly the dispatch
/// command. The guard renders these as `... Instead: {hint}`.
fn assert_direct_launch(decision: &Decision, id: &str) {
    let Decision::Block { reason, hint } = decision else {
        panic!("a direct launch of {id} should be blocked: {decision:?}");
    };
    assert!(!reason.contains("use:"), "{reason}");
    assert!(reason.contains(id), "{reason}");
    assert_eq!(hint, &format!("phase dispatch {id}"));
}

// ---------------------------------------------------------------------------
// Direct worker launches
// ---------------------------------------------------------------------------

/// The prompt of GitHub #39: `T-1` is the name of a form.
const FORM_PROMPT: &str =
    "Read the instructions of the statistics office for the schedules P-1.1, P-1.2, T-1";

#[test]
fn a_work_order_for_a_cycle_task_is_denied_with_the_dispatch_command() {
    let env = Env::new();
    let denied = [
        ("Implement T-123 in the worktree", ""),
        ("", "Work on T-12"),
        ("Please do it. Task: t-038", ""),
        ("claim (T-7) and finish T-7", ""),
        ("Fix the bug of T-123", ""),
        ("Finish **T-123**.", ""),
        ("Implement T-100, T-101, T-102, T-103 and T-123", ""),
        ("Run `todo claim T-123 --agent a1` first", ""),
        ("todo claim --agent a1 T-123", ""),
        ("todo.exe brief T-123", ""),
        ("At the end: todo done T-123 --commit HEAD", ""),
        ("phase land T-123 --note ok", ""),
        ("phase --json leave T-123", ""),
        ("Follow C:\\repo\\.git\\phase\\briefs\\T-123.md", ""),
        ("Follow /repo/.git/phase/briefs/T-123.md", ""),
        // The first ID is only named, the second one is ordered.
        ("See T-38, then implement T-123", ""),
        // A task created during the cycle.
        ("Solve T-201", ""),
    ];
    for (prompt, description) in denied {
        for phase in ACTIVE_PHASES {
            let decision = env.eval(phase, &agent(prompt, description));
            assert!(decision.is_block(), "{phase:?} {prompt:?} {description:?}");
        }
        for phase in [PhaseKind::Off, PhaseKind::Done] {
            let decision = env.eval(phase, &agent(prompt, description));
            assert!(decision.is_allow(), "{phase:?} {prompt:?} {description:?}");
        }
    }
    let decision = env.eval(
        PhaseKind::Code,
        &agent("See T-38, then implement T-123", ""),
    );
    assert_direct_launch(&decision, "T-123");
    let decision = env.eval(PhaseKind::Code, &agent("", "work on t-12"));
    assert_direct_launch(&decision, "T-012");
}

#[test]
fn naming_a_cycle_task_without_a_work_order_is_allowed() {
    let mut env = Env::new();
    // Even when the form of GitHub #39 has the number of an open task.
    env.state.open_at_start.push("T-001".to_string());
    let allowed = [
        "see T-123",
        "review T-123",
        "Check the finding of T-123",
        "T-123",
        "Fix the typo, see T-123",
        "Do a review of T-123",
        "Review the fix for T-123",
        "Do not touch the files of T-123",
        "Don’t implement T-123",
        "Write a long report about the state of T-123",
        "Read the phase land code and compare T-123",
        "Search docs/T-123-notes.md",
        FORM_PROMPT,
    ];
    for phase in ALL_PHASES {
        for prompt in allowed {
            let decision = env.eval(phase, &agent(prompt, "research"));
            assert!(decision.is_allow(), "{phase:?} {prompt:?}: {decision:?}");
        }
    }
}

#[test]
fn only_tasks_the_cycle_still_has_to_do_count() {
    let mut env = Env::new();
    let check = |env: &Env, id: &str, blocked: bool| {
        let order = agent(&format!("Implement {id}"), "");
        let launch = shell(&format!("orca agent launch --prompt \"do {id}\""));
        for action in [order, launch] {
            let decision = env.eval(PhaseKind::Code, &action);
            assert_eq!(decision.is_block(), blocked, "{action:?}: {decision:?}");
        }
    };
    // Closed before the cycle.
    check(&env, "T-100", false);
    check(&env, "T-1", false);
    // The spelling of the number does not matter.
    env.state.open_at_start.push("T-001".to_string());
    check(&env, "T-1", true);
    check(&env, "T-001", true);
    check(&env, "T-10", false);

    // In the cycle through its scope or a dispatch record.
    env.state.scope_only.push("T-050".to_string());
    check(&env, "T-50", true);
    env.state.dispatches.push(DispatchRecord {
        task_id: "T-060".to_string(),
        level: 3,
        runner: "claude".to_string(),
        model: "m".to_string(),
        effort: "low".to_string(),
        agent_name: "phase-T-060-claude".to_string(),
        at: "2026-12-26T08:00:00Z".to_string(),
        fallback_reason: None,
        worktree_path: None,
        branch: None,
        unconfirmed: false,
    });
    check(&env, "T-060", true);

    // Landed, deferred and excluded tasks no longer count.
    env.state.lands.push(LandRecord {
        task_id: "T-060".to_string(),
        sha: "abc".to_string(),
        at: "2026-12-26T09:00:00Z".to_string(),
        left_at: None,
    });
    check(&env, "T-060", false);
    env.state.deferred.push(Deferral {
        task_id: "T-123".to_string(),
        reason: "blocked".to_string(),
        at: "2026-12-26T09:00:00Z".to_string(),
        by: None,
    });
    check(&env, "T-123", false);
    check(&env, "T-205", true);
    env.state.scope_exclude.push("T-205".to_string());
    check(&env, "T-205", false);
}

#[test]
fn subagent_without_a_task_id_is_allowed() {
    let env = Env::new();
    let allowed = [
        ("Search the repo for uses of PhaseKind", "Explore"),
        ("", ""),
        ("Review the diff for bugs", "code review"),
        ("Check the SPLIT-5 handling and HEAT-3 sensor", ""),
        ("Print a T-shirt size table", ""),
        ("Fix the x-1 offset", ""),
        ("Use task_3b63519a3804 as the id", ""),
    ];
    for phase in ALL_PHASES {
        for (prompt, description) in allowed {
            let decision = env.eval(phase, &agent(prompt, description));
            assert!(decision.is_allow(), "{phase:?} {prompt:?}: {decision:?}");
        }
    }
}

#[test]
fn orca_worker_launches_naming_a_task_id_are_denied() {
    let env = Env::new();
    let cases: &[(&str, bool)] = &[
        // Direct launches that name a task.
        (
            "orca orchestration worker-start --from s1 --spec \"Implement T-038\" --agent claude",
            true,
        ),
        (
            "orca orchestration worker-start --spec-file brief-T-038.md --agent antigravity",
            true,
        ),
        // The task ID is in a later part of a quoted text.
        (
            "orca orchestration worker-start --spec \"step one; then T-038\" --agent claude",
            true,
        ),
        // Without --agent the launch still starts a worker with a default runner.
        (
            "orca orchestration worker-start --spec \"finish T-9\"",
            true,
        ),
        (
            "orca agent launch --agent claude --prompt \"do T-038\"",
            true,
        ),
        ("orca agent launch --prompt \"do t-038\"", true),
        ("orca worktree create --agent=claude --name t-038", true),
        ("orca worktree create --name t-038 --agent codex", true),
        (
            "orca.exe orchestration worker-start --agent=claude T-7",
            true,
        ),
        (
            "cd repo && orca orchestration worker-start --agent claude --spec T-2",
            true,
        ),
        (
            "orca terminal send --terminal t1 --text \"orca orchestration worker-start --agent claude --spec T-038\"",
            true,
        ),
        // A closed task, alone and before a task of the cycle.
        ("orca agent launch --prompt \"do T-100\"", false),
        ("orca agent launch --prompt \"after T-100 do T-038\"", true),
        // No task ID.
        (
            "orca orchestration worker-start --spec \"Review the diff\" --agent claude",
            false,
        ),
        (
            "orca agent launch --agent claude --prompt \"summarize\"",
            false,
        ),
        ("orca worktree create --name scratch --agent claude", false),
        // A plain worktree is not a worker, even when it is named after a task.
        ("orca worktree create --name t-038", false),
        ("orca worktree create --path ../T-038 --base main", false),
        // Other orca commands that mention a task.
        (
            "orca orchestration send --to s1 --body \"T-038 is done\"",
            false,
        ),
        ("orca orchestration check --task-id T-038", false),
        (
            "orca terminal send --terminal t1 --text \"status T-038\"",
            false,
        ),
        ("orca worktree list", false),
        // Task commands and phase dispatch itself.
        ("todo claim T-038 --agent phase-T-038-claude", false),
        ("phase dispatch T-038", false),
        ("phase dispatch T-038 --runner claude", false),
        ("git commit -m \"T-038: add protect rules\"", false),
    ];
    check_shell_table_in(&env, &ACTIVE_PHASES, cases);
    let none_refused: Vec<(&str, bool)> = cases.iter().map(|(text, _)| (*text, false)).collect();
    check_shell_table_in(&env, &[PhaseKind::Off, PhaseKind::Done], &none_refused);
}

#[test]
fn orca_worker_launch_reason_points_to_phase_dispatch() {
    let env = Env::new();
    let decision = env.eval(
        PhaseKind::Test,
        &shell("orca orchestration worker-start --spec \"Implement T-038\" --agent claude"),
    );
    assert_direct_launch(&decision, "T-038");
}
