#[path = "support/guard_rules.rs"]
mod support;

use phase::config::PhaseConfig;
use phase::guard::rules::evaluate;
use phase::state::{CycleState, PhaseKind};
use support::*;

#[test]
fn refusal_with_long_heredoc_stays_under_700_chars_and_names_the_pattern() {
    let body = (1..=40)
        .map(|i| format!("line {i}: detailed commit message body that must not be repeated"))
        .collect::<Vec<_>>()
        .join("\n");
    let command = format!("git commit -m \"$(cat <<'EOF'\n{body}\nEOF\n)\" && cargo test --all");
    let decision = decide(
        &shell(&command),
        PhaseKind::Code,
        &CycleState::default(),
        false,
    );
    assert!(blocked(&decision));
    let r = reason(&decision);
    let h = hint(&decision);
    assert!(r.contains("`cargo test --all`"), "{r}");
    assert!(r.contains(r"blocked_in_code `\bcargo\s+test"), "{r}");
    assert!(!r.contains("line 1:"), "{r}");
    assert!(!r.contains('\n'), "{r}");
    assert!(
        r.len() + h.len() < 700,
        "reason+hint too long: {} + {}",
        r.len(),
        h.len()
    );
}

#[test]
fn unsplit_long_command_shows_window_around_match_on_one_line() {
    let body = (1..=40)
        .map(|i| format!("line {i}: some unbalanced text before the blocked command"))
        .collect::<Vec<_>>()
        .join("\n");
    let command = format!("echo \"{body}\n&& cargo test --all\nand more trailing text");
    let decision = decide(
        &shell(&command),
        PhaseKind::Code,
        &CycleState::default(),
        false,
    );
    assert!(blocked(&decision));
    let r = reason(&decision);
    let h = hint(&decision);
    assert!(r.contains("cargo test"), "{r}");
    assert!(r.contains("..."), "{r}");
    assert!(r.contains(r"blocked_in_code `\bcargo\s+test"), "{r}");
    assert!(!r.contains('\n'), "{r}");
    assert!(
        r.len() + h.len() < 700,
        "reason+hint too long: {} + {}",
        r.len(),
        h.len()
    );
}

#[test]
fn multibyte_command_start_and_unsplit_text_are_cut_without_error() {
    let multibyte = "é🦀日本語".repeat(60);
    let split_cmd = format!("cargo test {multibyte}");
    let decision = decide(
        &shell(&split_cmd),
        PhaseKind::Code,
        &CycleState::default(),
        false,
    );
    assert!(blocked(&decision));
    let r = reason(&decision);
    assert!(r.contains("...`"), "{r}");
    assert!(!r.contains('\n'), "{r}");

    let unsplit_cmd = format!("echo \"unterminated {multibyte} cargo test {multibyte}");
    let decision = decide(
        &shell(&unsplit_cmd),
        PhaseKind::Code,
        &CycleState::default(),
        false,
    );
    assert!(blocked(&decision));
    let r = reason(&decision);
    assert!(r.contains("cargo test"), "{r}");
    assert!(r.contains("..."), "{r}");
    assert!(!r.contains('\n'), "{r}");
}

#[test]
fn earlier_phase_advance_gives_run_in_own_command_hint() {
    const PREFIX: &str =
        "run phase advance in its own command first. The command is judged by the phase before it.";
    let state = CycleState::default();
    for (command, phase) in [
        (
            "git commit -m \"done\" && phase advance && cargo test",
            PhaseKind::Code,
        ),
        ("phase advance && todo done T-1", PhaseKind::Code),
        ("phase advance && phase test-changed", PhaseKind::Code),
        ("phase advance && cargo build --release", PhaseKind::Test),
        ("phase advance && cargo test", PhaseKind::Test),
        (
            "phase --json advance && cargo build --release",
            PhaseKind::Build,
        ),
    ] {
        let decision = decide(&shell(command), phase, &state, false);
        assert!(blocked(&decision), "{phase} should block `{command}`");
        assert!(
            hint(&decision).starts_with(PREFIX),
            "{phase} / `{command}`: unexpected hint: {}",
            hint(&decision)
        );
    }

    // `phase advance` after the blocked start or inside an argument must not trigger the hint.
    for command in [
        "cargo test && phase advance",
        "git commit -m \"phase advance\" && cargo test",
    ] {
        let decision = decide(&shell(command), PhaseKind::Code, &state, false);
        assert!(blocked(&decision), "CODE should block `{command}`");
        assert!(
            !hint(&decision).starts_with(PREFIX),
            "`{command}` should not get the phase-advance hint: {}",
            hint(&decision)
        );
    }
}

#[test]
fn test_and_build_match_release_builds_where_a_command_starts() {
    let state = CycleState::default();
    let check =
        |command: &str, phase: PhaseKind| blocked(&decide(&shell(command), phase, &state, false));
    assert!(check("cd x && cargo build --release", PhaseKind::Test));
    assert!(check("bash -c 'cargo build --release'", PhaseKind::Test));
    assert!(!check(
        "git commit -m \"run cargo build --release in BUILD\"",
        PhaseKind::Test
    ));
    assert!(check("cmd /c \"cargo build --release\"", PhaseKind::Build));
    assert!(!check("echo 'cargo build --release'", PhaseKind::Build));
}

#[test]
fn anchored_custom_patterns_match_each_command_start() {
    let config = compiled(PhaseConfig {
        blocked_in_code: vec![r"^make\s+test\b".to_string()],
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
    assert!(check("make test"));
    assert!(check("cd x && make test"));
    assert!(!check("echo make test"));
}

// ---- configuration merging ----

#[test]
fn custom_patterns_apply_on_top_of_the_preset_patterns() {
    let config = compiled(PhaseConfig {
        presets: vec!["rust".to_string()],
        blocked_in_code: vec![r"\bmake\s+check\b".to_string()],
        blocked_in_test: vec![r"\bmake\s+release\b".to_string()],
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
    assert!(check("make check", PhaseKind::Code));
    assert!(!check("make check", PhaseKind::Test));
    assert!(check("make release", PhaseKind::Test));
    assert!(!check("make release", PhaseKind::Code));
    assert!(
        check("cargo test", PhaseKind::Code),
        "preset patterns still apply"
    );
    assert!(
        check("cargo build --release", PhaseKind::Test),
        "preset patterns still apply"
    );
}

// ---- never blocked ----

#[test]
fn subagents_and_other_tools_are_never_blocked() {
    let state = state_with(None);
    for phase in [
        PhaseKind::Off,
        PhaseKind::Code,
        PhaseKind::Test,
        PhaseKind::Build,
        PhaseKind::LiveTest,
        PhaseKind::Done,
    ] {
        assert!(
            !blocked(&decide(&subagent(), phase, &state, false)),
            "{phase}"
        );
        assert!(!blocked(&decide(&other(), phase, &state, false)), "{phase}");
    }
}

#[test]
fn off_and_done_allow_every_action_even_without_a_stamp() {
    let state = CycleState::default();
    for phase in [PhaseKind::Off, PhaseKind::Done] {
        for action in [
            shell("cargo test"),
            shell("cargo build --release"),
            edit(&inside("src/lib.rs")),
        ] {
            assert!(!blocked(&decide(&action, phase, &state, false)), "{phase}");
        }
    }
}
