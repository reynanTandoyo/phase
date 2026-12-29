#[path = "support/guard_rules.rs"]
mod support;

use phase::config::PhaseConfig;
use phase::guard::rules::evaluate;
use phase::state::{CycleState, PhaseKind};
use support::*;

// ---- phase commands and chained commands ----

#[test]
fn a_bare_phase_command_is_allowed_even_when_a_pattern_matches_it() {
    // The patterns match where the command starts, so they name the program.
    let config = compiled(PhaseConfig {
        blocked_in_code: vec![r"phase\S*\s+run\s+test".to_string()],
        blocked_in_test: vec![r"phase\S*\s+run\s+build".to_string()],
        ..base()
    });
    let state = CycleState::default();
    let check = |command: &str, phase: PhaseKind| {
        blocked(&evaluate(
            &shell(command),
            phase,
            &config,
            &state,
            false,
            &root(),
        ))
    };
    assert!(!check("phase run test", PhaseKind::Code));
    assert!(!check("\"phase\" run test", PhaseKind::Code));
    assert!(!check("phase.exe run test", PhaseKind::Code));
    assert!(!check("phase run build", PhaseKind::Test));
    assert!(!check("phase run test", PhaseKind::Build));
}

#[test]
fn a_phase_path_or_a_lookalike_program_is_not_a_phase_command() {
    // A path-qualified program is also matched by its file name (T-054).
    let config = compiled(PhaseConfig {
        blocked_in_code: vec![r"phase\S*\s+run\s+test".to_string()],
        ..base()
    });
    let state = CycleState::default();
    let check = |command: &str| {
        blocked(&evaluate(
            &shell(command),
            PhaseKind::Code,
            &config,
            &state,
            false,
            &root(),
        ))
    };
    assert!(check("./phase run test"));
    assert!(check("/usr/local/bin/phase run test"));
    assert!(check("\"C:\\tools\\phase.exe\" run test"));
    assert!(check("phase-helper run test"));
}

#[test]
fn a_phase_word_does_not_exempt_a_chained_command() {
    let state = CycleState::default();
    assert!(blocked(&decide(
        &shell("phase run test; cargo test"),
        PhaseKind::Code,
        &state,
        false
    )));
    assert!(blocked(&decide(
        &shell("phase run test && cargo test"),
        PhaseKind::Code,
        &state,
        false
    )));
    assert!(blocked(&decide(
        &shell("phase advance && cargo build --release"),
        PhaseKind::Test,
        &state,
        false
    )));
    assert!(blocked(&decide(
        &shell("phase run test\ncargo test"),
        PhaseKind::Code,
        &state,
        false
    )));
    assert!(blocked(&decide(
        &shell("phase run $(cargo test)"),
        PhaseKind::Code,
        &state,
        false
    )));
}

#[test]
fn code_still_blocks_test_runs_wherever_a_command_starts() {
    for command in [
        "cargo test",
        "cd x && cargo test",
        "cargo fmt; cargo test --all",
        "FOO=1 cargo test",
        "sudo -u ci cargo test",
        "tkr cargo test",
        "rtk cargo test",
        "time cargo build",
        "bash -c 'cargo test'",
        "sh -lc \"cd x && cargo test\"",
        "cmd /c \"cargo test\"",
        "cmd.exe /s /c \"cargo build\"",
        "pwsh -Command \"cargo test\"",
        "powershell -NoProfile -c cargo test",
        "echo \"$(cargo test)\"",
        "echo $(cargo test)",
        "echo \"`cargo test`\"",
        "ls | cargo test",
        "(cargo test)",
        "if cargo test; then echo ok; fi",
        "/usr/bin/cargo test",
        "\"C:\\tools\\cargo.exe\" test",
        "cat <<EOF\n$(cargo test)\nEOF",
    ] {
        assert!(code_blocks(command), "CODE should block `{command}`");
    }
}

#[test]
fn code_blocks_the_whole_text_when_the_command_cannot_be_split() {
    for command in [
        "echo \"unterminated && cargo test",
        "echo 'it is cargo test",
        "(cargo test",
        "echo $(cargo test",
        "echo cargo test )",
    ] {
        assert!(code_blocks(command), "CODE should block `{command}`");
    }
}

#[test]
fn code_allows_test_commands_inside_arguments_of_other_programs() {
    for command in [
        "todo add \"Fix it\" --verify \"cargo test --test x\"",
        "git commit -m \"needs cargo test\"",
        "echo 'cargo test'",
        "echo cargo test",
        "grep -n \"cargo test\" README.md",
        "echo '$(cargo test)'",
        "git commit -m \"$(cat <<'EOF'\nT-054: guard\n\ncargo test runs in TEST; don't run it now\nEOF\n)\"",
        "echo done # cargo test later",
    ] {
        assert!(!code_blocks(command), "CODE should allow `{command}`");
    }
}

#[test]
fn output_shorteners_do_not_block_other_commands_in_code() {
    for command in ["tkr git status", "rtk git status"] {
        assert!(!code_blocks(command), "CODE should allow `{command}`");
    }
}

#[test]
fn code_keeps_allowing_static_checks_in_chains() {
    for command in [
        "cargo check --all-targets",
        "cargo fmt && cargo clippy --all-targets -- -D warnings",
        "cargo check 2>&1 | tee check.log",
    ] {
        assert!(!code_blocks(command), "CODE should allow `{command}`");
    }
}

#[test]
fn block_reason_names_only_the_matched_start_and_the_pattern() {
    let decision = decide(
        &shell("cd x && cargo test"),
        PhaseKind::Code,
        &CycleState::default(),
        false,
    );
    let text = reason(&decision);
    assert!(text.contains("`cargo test`"), "{text}");
    assert!(!text.contains("cd x"), "{text}");
    assert!(text.contains(r"blocked_in_code `\bcargo\s+test"), "{text}");
}
