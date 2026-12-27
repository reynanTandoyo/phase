#[path = "support/guard_protect.rs"]
mod support;

use phase::guard::parse::HookAction;
use phase::guard::protect::Decision;
use phase::state::PhaseKind;
use support::*;

/// Checks a table of `(input, blocked)` shell commands in every phase.
fn check_shell_table(env: &Env, cases: &[(&str, bool)]) {
    check_shell_table_in(env, &ALL_PHASES, cases);
}

/// A shell tool call made with the named tool (`Bash`, `PowerShell`, ...).
fn shell_with_tool(tool: &str, command: &str) -> HookAction {
    HookAction::ShellCommand {
        tool: tool.to_string(),
        command: command.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Owner-only commands
// ---------------------------------------------------------------------------

#[test]
fn owner_only_commands_are_denied_in_every_phase() {
    let env = Env::new();
    let cases: &[(&str, bool)] = &[
        // Each owner-only command.
        ("phase off", true),
        ("phase.exe off", true),
        ("phase repair", true),
        ("phase set code --force", true),
        ("phase set --force code", true),
        ("phase set test --force --reason skip", true),
        ("phase config accept", true),
        ("phase baseline accept", true),
        ("phase hooks uninstall", true),
        ("phase hooks uninstall --harness claude", true),
        ("phase queue free-screen", true),
        ("phase --json queue free-screen", true),
        (
            "orca terminal send --terminal t1 --text \"phase queue free-screen\"",
            true,
        ),
        ("phase queue", false),
        ("phase queue --json", false),
        // Binary spelled with a path.
        ("./target/debug/phase off", true),
        ("C:\\tools\\phase.exe off", true),
        ("\"C:\\Program Files\\phase\\phase.exe\" repair", true),
        ("/usr/local/bin/phase repair", true),
        // Global flags before the subcommand.
        ("phase --json off", true),
        ("phase --dir /some/repo off", true),
        ("phase --json --dir . config accept", true),
        ("phase --json --dir . baseline accept", true),
        // Inside a longer command line.
        ("cd repo && phase off", true),
        ("echo y | phase repair", true),
        ("(phase off)", true),
        ("phase off; echo done", true),
        ("phase status && phase set code --force", true),
        // Typed into another terminal or agent.
        (
            "orca terminal send --terminal t1 --text \"phase off\"",
            true,
        ),
        (
            "orca terminal send --terminal t1 --text 'phase repair\\n'",
            true,
        ),
        (
            "orca agent send --agent a1 --text \"phase config accept\"",
            true,
        ),
        (
            "orca agent send --agent a1 --text \"phase baseline accept\"",
            true,
        ),
        (
            "orca terminal send --terminal t1 --text \"phase status\\nphase off\\n\"",
            true,
        ),
        // Look-alikes that must stay allowed.
        ("phase status", false),
        ("phase status --json", false),
        ("phase --json status", false),
        ("phase start", false),
        ("phase set code", false),
        ("phase set test --reason \"retry the build\"", false),
        ("phase config diff", false),
        ("phase config", false),
        ("phase baseline", false),
        ("phase --json baseline", false),
        ("phase hooks install", false),
        ("phase hooks status --harness claude", false),
        ("phase advance", false),
        ("phase back", false),
        ("phase log --limit 5", false),
        ("phase dispatch T-038", false),
        ("phase offline", false),
        ("phase repairs", false),
        ("echo phase", false),
        ("cat docs/phase/off.md", false),
        ("ls src/phase", false),
        ("git commit -m \"phase offers a status command\"", false),
        ("cargo test --force", false),
        (
            "orca terminal send --terminal t1 --text \"phase status\"",
            false,
        ),
        // Agent mail is a message, not a command (DEC-036).
        (
            "orca orchestration send --to dispatch:ctx_1 --subject s --body \"ask the owner to run phase off\"",
            false,
        ),
        (
            "orca orchestration reply --id m1 --body \"the owner runs phase repair\"",
            false,
        ),
        (
            "orca worktree create --name t-1 --comment \"after phase config accept\"",
            false,
        ),
        // Options before the group still type into a terminal.
        (
            "orca --json terminal send --terminal t1 --text \"phase off\"",
            true,
        ),
    ];
    check_shell_table(&env, cases);
}

#[test]
fn owner_only_reason_tells_the_agent_to_hand_it_to_the_owner() {
    let env = Env::new();
    let cases = [
        ("phase off", "phase off"),
        ("phase set code --force", "phase set --force"),
        ("phase repair", "phase repair"),
        ("phase config accept", "phase config accept"),
        ("phase baseline accept", "phase baseline accept"),
        ("phase hooks uninstall", "phase hooks uninstall"),
        ("phase queue free-screen", "phase queue free-screen"),
    ];
    for (command, label) in cases {
        let decision = env.eval(PhaseKind::Code, &shell(command));
        let Decision::Block { reason, hint } = decision else {
            panic!("{command} should be blocked");
        };
        assert!(reason.contains("owner-only"), "{reason}");
        assert!(reason.contains(label), "{reason}");
        assert!(hint.contains("owner"), "{hint}");
        assert!(hint.contains(label), "{hint}");
    }
}

#[test]
fn owner_only_text_in_another_programs_arguments_is_allowed() {
    // The owner-only command is only text: an argument of a program that does
    // not run it (DEC-036).
    let env = Env::new();
    let bash_cases = [
        "todo add --title x --field \"description=the owner keeps live_check_cmd (phase config accept).\"",
        "git commit -m \"docs: phase off is owner-only\"",
        "dossier found \"phase repair failed\"",
    ];
    let powershell_cases = ["todo add --title x --field 'description=run phase off'"];
    for phase in ALL_PHASES {
        for command in bash_cases {
            let decision = env.eval(phase, &shell(command));
            assert!(
                decision.is_allow(),
                "{phase:?} Bash {command:?}: {decision:?}"
            );
        }
        for command in powershell_cases {
            let decision = env.eval(phase, &shell_with_tool("PowerShell", command));
            assert!(
                decision.is_allow(),
                "{phase:?} PowerShell {command:?}: {decision:?}"
            );
        }
    }
}

#[test]
fn owner_only_commands_run_directly_or_through_a_wrapper_are_denied() {
    let env = Env::new();
    let bash_cases = [
        "phase off",
        "phase --json repair",
        "cmd /c \"phase off\"",
        "bash -c 'phase repair'",
        "bash -c 'phase baseline accept'",
        "pwsh -Command \"phase config accept\"",
        "orca terminal send --text \"phase off\\n\"",
        "cd x && phase hooks uninstall",
        "wsl phase repair",
    ];
    let powershell_cases = [
        "Start-Process phase -ArgumentList off",
        "& \"C:\\bin\\phase.exe\" set --force",
    ];
    for phase in ALL_PHASES {
        for command in bash_cases {
            let decision = env.eval(phase, &shell(command));
            assert!(
                decision.is_block(),
                "{phase:?} Bash {command:?}: {decision:?}"
            );
        }
        for command in powershell_cases {
            let decision = env.eval(phase, &shell_with_tool("PowerShell", command));
            assert!(
                decision.is_block(),
                "{phase:?} PowerShell {command:?}: {decision:?}"
            );
        }
    }
}

#[test]
fn phase_run_test_all_is_denied_only_while_a_cycle_runs() {
    let env = Env::new();
    let bash_denied = [
        "phase run test --all",
        "phase.exe run test --all",
        "./target/debug/phase run test --all",
        "C:\\tools\\phase.exe run test --all",
        "phase run test --alone --all",
        "phase run test --all --alone",
        "phase run test --json --all",
        "phase --json run test --all",
        "phase --dir /some/repo run test --all",
        "phase --json --dir . run --no-wait test --alone --all",
        "phase run --dir /some/repo test --all",
        "phase run --no-wait test --all",
        "cd repo && phase run test --all",
        "(phase run test --all)",
        "cmd /c \"phase run test --all\"",
        "bash -c 'phase run test --all'",
        "pwsh -Command \"phase run test --all\"",
        "wsl phase run test --all",
        "orca terminal send --terminal t1 --text \"phase run test --all\"",
        "orca agent send --agent a1 --text \"phase run test --all\\n\"",
    ];
    let powershell_denied = [
        "Start-Process phase -ArgumentList \"run test --all\"",
        "& \"C:\\bin\\phase.exe\" run test --alone --all",
    ];
    for phase in ACTIVE_PHASES {
        for command in bash_denied {
            let decision = env.eval(phase, &shell(command));
            let Decision::Block { reason, hint } = decision else {
                panic!("{phase:?} Bash {command:?} should be blocked");
            };
            assert!(
                reason.contains("owner-only"),
                "{phase:?} {command}: {reason}"
            );
            assert!(
                reason.contains("phase run test --all"),
                "{phase:?} {command}: {reason}"
            );
            assert!(hint.contains("owner"), "{phase:?} {command}: {hint}");
            assert!(
                hint.contains("phase run test --all"),
                "{phase:?} {command}: {hint}"
            );
        }
        for command in powershell_denied {
            let decision = env.eval(phase, &shell_with_tool("PowerShell", command));
            assert!(
                decision.is_block(),
                "{phase:?} PowerShell {command:?}: {decision:?}"
            );
        }
    }
    for phase in [PhaseKind::Off, PhaseKind::Done] {
        for command in bash_denied {
            let decision = env.eval(phase, &shell(command));
            assert!(
                decision.is_allow(),
                "{phase:?} Bash {command:?}: {decision:?}"
            );
        }
        for command in powershell_denied {
            let decision = env.eval(phase, &shell_with_tool("PowerShell", command));
            assert!(
                decision.is_allow(),
                "{phase:?} PowerShell {command:?}: {decision:?}"
            );
        }
    }

    // Look-alikes and `phase test-changed --all` must not be caught here.
    let allowed = [
        "phase run test",
        "phase run test --alone",
        "phase run test --no-wait",
        "phase test-changed --all",
        "phase --json test-changed --all",
        "phase run probe --reason \"run test --all\" -- echo --all",
        "todo add --title \"run phase run test --all\"",
        "git commit -m \"docs: phase run test --all\"",
        "orca orchestration send --to dispatch:ctx_1 --subject s --body \"ask the owner to run phase run test --all\"",
    ];
    for phase in ALL_PHASES {
        for command in allowed {
            let decision = env.eval(phase, &shell(command));
            assert!(decision.is_allow(), "{phase:?} {command:?}: {decision:?}");
        }
    }
}
