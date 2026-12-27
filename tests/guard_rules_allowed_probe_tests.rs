#[path = "support/guard_rules.rs"]
mod support;

use phase::config::PhaseConfig;
use phase::guard::parse::HookAction;
use phase::guard::rules::evaluate;
use phase::state::{CycleState, PhaseKind};
use support::*;

#[test]
fn code_allows_the_exact_allowed_in_code_command_in_both_shells() {
    for tool in ["Bash", "PowerShell"] {
        for command in [
            GENERATOR,
            &format!("  {GENERATOR}  "),
            &format!("{GENERATOR}\n"),
        ] {
            assert!(
                !blocked(&code_decision(tool, command)),
                "CODE should allow `{command}` for {tool}"
            );
        }
    }
}

#[test]
fn code_still_blocks_what_is_not_exactly_an_allowed_in_code_command() {
    for tool in ["Bash", "PowerShell"] {
        for command in [
            "cargo test".to_string(),
            format!("{GENERATOR} --nocapture"),
            format!("cd x && {GENERATOR}"),
            format!("{GENERATOR} && cargo build"),
            format!("{GENERATOR}; cargo build"),
            format!("bash -c '{GENERATOR}'"),
        ] {
            assert!(
                blocked(&code_decision(tool, &command)),
                "CODE should block `{command}` for {tool}"
            );
        }
    }
}

#[test]
fn allowed_in_code_does_not_unblock_todo_verify_or_other_phases() {
    assert!(blocked(&code_decision("Bash", "todo verify T-1")));
    assert!(blocked(&code_decision(
        "Bash",
        "todo done T-1 --commit HEAD"
    )));
    // Without the entry the same command stays blocked.
    assert!(code_blocks(GENERATOR));
}

// ---- Windows: block patterns ignore case (DEC-052) ----

#[cfg(windows)]
#[test]
fn windows_code_blocks_case_variants_of_test_runs_and_builds() {
    let config = rust_config();
    for tool in ["Bash", "PowerShell"] {
        for command in ["CARGO TEST", "Cargo Test", "CARGO BUILD --RELEASE"] {
            let action = HookAction::ShellCommand {
                tool: tool.to_string(),
                command: command.to_string(),
            };
            let decision = evaluate(
                &action,
                PhaseKind::Code,
                &config,
                &CycleState::default(),
                false,
                &root(),
            );
            assert!(
                blocked(&decision),
                "CODE should block `{command}` for {tool}"
            );
        }
    }
}

#[cfg(windows)]
#[test]
fn windows_custom_patterns_ignore_case() {
    let config = compiled(PhaseConfig {
        blocked_in_code: vec![r"\bmake\s+check\b".to_string()],
        blocked_in_test: vec![r"\bmake\s+release\b".to_string()],
        ..base()
    });
    let state = CycleState::default();
    let decide_cmd = |command: &str, phase: PhaseKind| {
        blocked(&evaluate(
            &shell(command),
            phase,
            &config,
            &state,
            false,
            &root(),
        ))
    };
    assert!(decide_cmd("make check", PhaseKind::Code));
    assert!(decide_cmd("MAKE CHECK", PhaseKind::Code));
    assert!(decide_cmd("MAKE RELEASE", PhaseKind::Test));
}

#[cfg(windows)]
#[test]
fn windows_code_blocks_a_case_variant_of_an_allowed_in_code_command() {
    let upper = GENERATOR.to_uppercase();
    for tool in ["Bash", "PowerShell"] {
        assert!(
            blocked(&code_decision(tool, &upper)),
            "CODE should block `{upper}` for {tool}"
        );
    }
}

// ---- phase run probe passes through the guard (DEC-076) ----

#[test]
fn guard_allows_phase_run_probe_including_build_commands_after_double_dash() {
    let state = CycleState::default();
    let config = rust_config();
    let allowed = [
        "phase run probe --reason \"measure release\" -- cargo build --release",
        "phase run probe --reason \"measure debug\" -- cargo build",
        "phase run probe --reason \"measure bin\" -- cargo build --release --bin bench",
        "phase run probe --reason \"measure compound\" -- \"cargo build --release && target/release/bench\"",
        "phase.exe run probe --reason \"measure\" -- cargo build --release",
        "cd crates/app && phase run probe --reason \"measure\" -- cargo build --release",
    ];
    for phase in [PhaseKind::Code, PhaseKind::Test] {
        for tool in ["Bash", "PowerShell"] {
            for command in allowed {
                let action = HookAction::ShellCommand {
                    tool: tool.to_string(),
                    command: command.to_string(),
                };
                let decision = evaluate(&action, phase, &config, &state, false, &root());
                assert!(
                    !blocked(&decision),
                    "{phase} / {tool} should allow `{command}`, got {decision:?}"
                );
            }
        }
    }
}

#[test]
fn guard_still_blocks_direct_or_chained_build_beside_phase_run_probe() {
    let state = CycleState::default();
    let config = rust_config();
    for phase in [PhaseKind::Code, PhaseKind::Test] {
        let chained = shell("phase run probe --reason \"x\" -- echo ok && cargo build --release");
        assert!(
            blocked(&evaluate(&chained, phase, &config, &state, false, &root())),
            "{phase} must block a chained `cargo build --release`"
        );
    }
}
