#[path = "support/guard_protect.rs"]
mod support;

use phase::state::PhaseKind;
use support::*;

// ---------------------------------------------------------------------------
// Ordering and plain commands
// ---------------------------------------------------------------------------

#[test]
fn ordinary_commands_and_edits_are_allowed_in_every_phase() {
    let env = Env::new();
    let commands = [
        "cargo check --all-targets",
        "git status",
        "git log --oneline -5",
        "todo brief T-038 --agent phase-T-038-claude",
        "ls -la",
        "cat TODO.md",
        "rg \"phase\" src",
    ];
    for phase in ALL_PHASES {
        for command in commands {
            let decision = env.eval(phase, &shell(command));
            assert!(decision.is_allow(), "{phase:?} {command}: {decision:?}");
        }
        for path in ["src/lib.rs", "tests/x.rs", "TODO.md", "DOSSIER/a.md"] {
            let decision = env.eval(phase, &path_edit(path));
            assert!(decision.is_allow(), "{phase:?} {path}: {decision:?}");
        }
    }
}

#[test]
fn a_former_owner_command_is_allowed_but_the_state_folder_is_still_refused() {
    let env = Env::new();
    assert!(env.eval(PhaseKind::Code, &shell("phase repair")).is_allow());
    let both = shell("phase repair && cat .git/phase/state.json");
    let reason = reason_of(&env.eval(PhaseKind::Code, &both));
    assert!(reason.contains("state folder"), "{reason}");
    let launch_and_state = shell(
        "orca orchestration worker-start --agent claude --spec T-038 && cat .git/phase/state.json",
    );
    let reason = reason_of(&env.eval(PhaseKind::Code, &launch_and_state));
    assert!(reason.contains("phase dispatch"), "{reason}");
}

// ---------------------------------------------------------------------------
// Machine queue variables
// ---------------------------------------------------------------------------

#[test]
fn setting_a_queue_variable_is_denied_only_while_a_cycle_runs() {
    let env = Env::new();
    let denied = [
        "PHASE_QUEUE_DIR=/tmp/q phase run test",
        "export PHASE_QUEUE_TOKEN=abc",
        "env PHASE_QUEUE_DIR=q phase run build",
        "bash -c \"PHASE_QUEUE_DIR=q phase run test\"",
        "set PHASE_QUEUE_DIR=C:\\q && phase run test",
        "cmd /c \"set \"PHASE_QUEUE_TOKEN=abc\" && phase run test\"",
        "setx PHASE_QUEUE_DIR C:\\q",
        "$env:PHASE_QUEUE_DIR = 'C:\\q'; phase run test",
        "$Env:phase_queue_token='abc'",
        "Set-Item env:PHASE_QUEUE_DIR C:\\q",
        "[Environment]::SetEnvironmentVariable('PHASE_QUEUE_DIR', 'q')",
    ];
    let allowed = [
        "echo $PHASE_QUEUE_DIR",
        "echo %PHASE_QUEUE_TOKEN%",
        "Get-Item env:PHASE_QUEUE_DIR",
        "if ($env:PHASE_QUEUE_DIR -eq 'q') { 1 }",
        "rg PHASE_QUEUE_DIR src",
        "MY_PHASE_QUEUE_DIR=q true",
    ];
    for command in denied {
        for phase in ACTIVE_PHASES {
            let decision = env.eval(phase, &shell(command));
            assert!(decision.is_block(), "{phase:?} {command:?}");
        }
        for phase in [PhaseKind::Off, PhaseKind::Done] {
            let decision = env.eval(phase, &shell(command));
            assert!(decision.is_allow(), "{phase:?} {command:?}");
        }
    }
    for command in allowed {
        for phase in ALL_PHASES {
            let decision = env.eval(phase, &shell(command));
            assert!(decision.is_allow(), "{phase:?} {command:?}: {decision:?}");
        }
    }
}
