#[path = "support/guard_rules.rs"]
mod support;

use phase::config::{PhaseConfig, TestScope};
use phase::guard::parse::HookAction;
use phase::guard::rules::{Decision, evaluate};
use phase::state::{CycleState, PhaseKind, StampOutcome};
use support::*;

// ---- phase x action matrix ----

#[test]
fn matrix_covers_every_phase_and_action() {
    // BUILD is judged with a passing, fresh test stamp here. The other stamp
    // states have their own tests below.
    let state = state_with(Some(stamp(StampOutcome::Pass)));
    let actions: [(&str, HookAction); 9] = [
        ("test run", shell("cargo test --test foo")),
        ("release build", shell("cargo build --release")),
        ("debug build", shell("cargo build")),
        (
            "static check",
            shell("cargo clippy --all-targets -- -D warnings"),
        ),
        ("phase command", shell("phase run test")),
        ("allowlisted edit", edit(&inside("TODO.md"))),
        ("source edit", edit(&inside("src/guard/rules.rs"))),
        ("subagent", subagent()),
        ("other tool", other()),
    ];
    // For each phase, whether each action in `actions` is blocked, in the same order.
    let expected: [(PhaseKind, [bool; 9]); 6] = [
        (
            PhaseKind::Off,
            [
                false, false, false, false, false, false, false, false, false,
            ],
        ),
        (
            PhaseKind::Code,
            [true, true, true, false, false, false, false, false, false],
        ),
        (
            PhaseKind::Test,
            [false, true, false, false, false, false, false, false, false],
        ),
        (
            PhaseKind::Build,
            [
                false, false, false, false, false, false, false, false, false,
            ],
        ),
        (
            PhaseKind::LiveTest,
            [false, false, false, false, false, false, true, false, false],
        ),
        (
            PhaseKind::Done,
            [
                false, false, false, false, false, false, false, false, false,
            ],
        ),
    ];
    for (phase, blocks) in expected {
        for ((name, action), should_block) in actions.iter().zip(blocks) {
            let decision = decide(action, phase, &state, true);
            assert_eq!(
                blocked(&decision),
                should_block,
                "{phase} / {name}: got {decision:?}"
            );
        }
    }
}

#[test]
fn every_block_carries_a_reason_and_a_hint() {
    let cases = [
        (shell("cargo test"), PhaseKind::Code, CycleState::default()),
        (
            shell("cargo build --release"),
            PhaseKind::Test,
            CycleState::default(),
        ),
        (
            shell("cargo build --release"),
            PhaseKind::Build,
            CycleState::default(),
        ),
        (
            edit(&inside("src/lib.rs")),
            PhaseKind::LiveTest,
            CycleState::default(),
        ),
    ];
    for (action, phase, state) in cases {
        match decide(&action, phase, &state, false) {
            Decision::Block { reason, hint } => {
                assert!(!reason.is_empty(), "{phase}: empty reason");
                assert!(!hint.is_empty(), "{phase}: empty hint");
            }
            Decision::Allow => panic!("{phase}: expected a block"),
        }
    }
}

// ---- CODE ----

#[test]
fn code_blocks_test_runs_and_builds_from_the_preset() {
    let state = CycleState::default();
    for command in [
        "cargo test",
        "cargo nextest run",
        "cargo build",
        "cargo build --release",
    ] {
        assert!(
            blocked(&decide(&shell(command), PhaseKind::Code, &state, false)),
            "CODE should block `{command}`"
        );
    }
}

#[test]
fn code_allows_edits_and_static_checks() {
    let state = CycleState::default();
    assert!(!blocked(&decide(
        &edit(&inside("src/lib.rs")),
        PhaseKind::Code,
        &state,
        false
    )));
    for command in [
        "cargo check --all-targets",
        "cargo clippy --all-targets -- -D warnings",
        "cargo fmt",
    ] {
        assert!(
            !blocked(&decide(&shell(command), PhaseKind::Code, &state, false)),
            "CODE should allow the static check `{command}`"
        );
    }
}

#[test]
fn block_reason_names_the_matched_pattern() {
    let decision = decide(
        &shell("cargo test"),
        PhaseKind::Code,
        &CycleState::default(),
        false,
    );
    assert!(blocked(&decision));
    assert!(reason(&decision).contains("cargo"), "{}", reason(&decision));
    assert!(reason(&decision).contains("blocked_in_code"));
}

#[test]
fn code_block_hint_names_allowed_in_code_for_generators() {
    let decision = decide(
        &shell("cargo test"),
        PhaseKind::Code,
        &CycleState::default(),
        false,
    );
    match decision {
        Decision::Block { hint, .. } => {
            assert!(hint.contains("allowed_in_code"), "{hint}");
            assert!(hint.contains("generator"), "{hint}");
            assert!(hint.contains("phase.toml"), "{hint}");
        }
        Decision::Allow => panic!("CODE should block `cargo test`"),
    }
}

// ---- TEST ----

#[test]
fn test_allows_test_runs_debug_builds_and_edits() {
    let state = CycleState::default();
    for command in [
        "cargo test --test foo",
        "cargo nextest run -p x",
        "cargo build",
        "cargo check --all-targets",
    ] {
        assert!(
            !blocked(&decide(&shell(command), PhaseKind::Test, &state, false)),
            "TEST should allow `{command}`"
        );
    }
    assert!(!blocked(&decide(
        &edit(&inside("src/lib.rs")),
        PhaseKind::Test,
        &state,
        false
    )));
}

#[test]
fn test_blocks_whole_suite_commands_under_test_scope_changed() {
    let state = CycleState::default();
    let decision = decide(&shell("cargo test"), PhaseKind::Test, &state, false);
    match decision {
        Decision::Block { reason, hint } => {
            assert!(
                reason.starts_with("whole-suite test command in TEST (test_scope = changed): "),
                "unexpected reason: {reason}"
            );
            assert_eq!(
                hint,
                "run the tests of the changed files and of the code that uses them (phase run test gives test_cmd PHASE_CHANGED_FILES); the owner can set test_scope = \"all\""
            );
        }
        Decision::Allow => {
            panic!("TEST should block whole-suite `cargo test` under test_scope = changed")
        }
    }
    assert!(
        !blocked(&decide(
            &shell("phase run test"),
            PhaseKind::Test,
            &state,
            false
        )),
        "`phase run test` is never refused"
    );
}

#[test]
fn test_allows_whole_suite_commands_under_test_scope_all() {
    let config = compiled(PhaseConfig {
        presets: vec!["rust".to_string()],
        test_scope: TestScope::All,
        ..base()
    });
    let state = CycleState::default();
    for command in ["cargo test", "cargo test --workspace", "cargo nextest run"] {
        let decision = evaluate(
            &shell(command),
            PhaseKind::Test,
            &config,
            &state,
            false,
            &root(),
        );
        assert!(
            !blocked(&decision),
            "TEST with test_scope = all should allow `{command}`"
        );
    }
}

#[test]
fn test_blocks_release_and_app_builds() {
    let state = CycleState::default();
    for command in ["cargo build --release", "cargo build -r"] {
        let decision = decide(&shell(command), PhaseKind::Test, &state, false);
        assert!(blocked(&decision), "TEST should block `{command}`");
    }
}
