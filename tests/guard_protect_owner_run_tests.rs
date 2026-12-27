#[path = "support/guard_protect.rs"]
mod support;

use phase::guard::parse::HookAction;
use phase::guard::protect::Decision;
use phase::state::PhaseKind;
use support::*;

/// A shell tool call made with the named tool (`Bash`, `PowerShell`, ...).
fn shell_with_tool(tool: &str, command: &str) -> HookAction {
    HookAction::ShellCommand {
        tool: tool.to_string(),
        command: command.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Former owner-only commands are allowed (DEC-094)
// ---------------------------------------------------------------------------

#[test]
fn former_owner_only_commands_are_allowed_in_every_phase() {
    let env = Env::new();
    let commands = [
        // Each former owner-only command.
        "phase off",
        "phase.exe off",
        "phase repair",
        "phase set code --force",
        "phase set --force code",
        "phase set test --force --reason skip",
        "phase config accept",
        "phase config accept --reason \"accept the longer timeout\"",
        "phase baseline accept",
        "phase hooks uninstall",
        "phase hooks uninstall --harness claude",
        "phase queue free-screen",
        "phase --json queue free-screen",
        // Binary spelled with a path.
        "./target/debug/phase off",
        "C:\\tools\\phase.exe off",
        "\"C:\\Program Files\\phase\\phase.exe\" repair",
        "/usr/local/bin/phase repair",
        // Global flags before the subcommand.
        "phase --json off",
        "phase --dir /some/repo off",
        "phase --json --dir . config accept",
        "phase --json --dir . baseline accept",
        // Ordinary phase commands next to them.
        "phase status",
        "phase status --json",
        "phase --json status",
        "phase start",
        "phase set code",
        "phase set test --reason \"retry the build\"",
        "phase config diff",
        "phase config",
        "phase baseline",
        "phase hooks install",
        "phase hooks status --harness claude",
        "phase advance",
        "phase back",
        "phase log --limit 5",
        "phase dispatch T-038",
        "phase queue",
        "phase queue --json",
    ];
    for phase in ALL_PHASES {
        for command in commands {
            let decision = env.eval(phase, &shell(command));
            assert!(decision.is_allow(), "{phase:?} {command:?}: {decision:?}");
        }
    }
}

#[test]
fn former_owner_only_commands_run_directly_or_through_a_wrapper_are_allowed() {
    let env = Env::new();
    let bash_commands = [
        "phase off",
        "phase --json repair",
        "cmd /c \"phase off\"",
        "bash -c 'phase repair'",
        "bash -c 'phase baseline accept'",
        "pwsh -Command \"phase config accept\"",
        "orca terminal send --text \"phase off\\n\"",
        "orca agent send --agent a1 --text \"phase config accept\"",
        "wsl phase repair",
    ];
    let powershell_commands = [
        "Start-Process phase -ArgumentList off",
        "& \"C:\\bin\\phase.exe\" set --force",
    ];
    for phase in ALL_PHASES {
        for command in bash_commands {
            let decision = env.eval(phase, &shell(command));
            assert!(
                decision.is_allow(),
                "{phase:?} Bash {command:?}: {decision:?}"
            );
        }
        for command in powershell_commands {
            let decision = env.eval(phase, &shell_with_tool("PowerShell", command));
            assert!(
                decision.is_allow(),
                "{phase:?} PowerShell {command:?}: {decision:?}"
            );
        }
    }
}

#[test]
fn phase_run_test_all_is_allowed_in_every_phase() {
    let env = Env::new();
    let bash_commands = [
        "phase run test --all",
        "phase.exe run test --all",
        "./target/debug/phase run test --all",
        "C:\\tools\\phase.exe run test --all",
        "phase --json run test --all",
        "phase --dir /some/repo run test --all",
        "cmd /c \"phase run test --all\"",
        "bash -c 'phase run test --all'",
        "pwsh -Command \"phase run test --all\"",
        "wsl phase run test --all",
        "orca terminal send --terminal t1 --text \"phase run test --all\"",
        "orca agent send --agent a1 --text \"phase run test --all\\n\"",
        // Ordinary `run test` and `test-changed` forms.
        "phase run test",
        "phase run test --alone",
        "phase run test --no-wait",
        "phase test-changed --all",
        "phase --json test-changed --all",
    ];
    let powershell_commands = [
        "Start-Process phase -ArgumentList \"run test --all\"",
        "& \"C:\\bin\\phase.exe\" run test --alone --all",
    ];
    for phase in ALL_PHASES {
        for command in bash_commands {
            let decision = env.eval(phase, &shell(command));
            assert!(
                decision.is_allow(),
                "{phase:?} Bash {command:?}: {decision:?}"
            );
        }
        for command in powershell_commands {
            let decision = env.eval(phase, &shell_with_tool("PowerShell", command));
            assert!(
                decision.is_allow(),
                "{phase:?} PowerShell {command:?}: {decision:?}"
            );
        }
    }
}

#[test]
fn a_loosening_phase_toml_edit_names_the_accept_command_with_a_reason() {
    let env = Env::new();
    let decision = env.eval(PhaseKind::Code, &path_edit("phase.toml"));
    let Decision::Block { hint, .. } = &decision else {
        panic!("a phase.toml edit during CODE should be blocked: {decision:?}");
    };
    assert!(
        hint.ends_with("phase config accept --reason \"<why>\""),
        "{hint}"
    );
}
