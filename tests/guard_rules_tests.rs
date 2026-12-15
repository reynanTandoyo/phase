use std::path::PathBuf;

use phase::config::{CompiledConfig, PhaseConfig};
use phase::guard::parse::{EditContent, HookAction};
use phase::guard::rules::{Decision, evaluate, is_live_edit_allowed};
use phase::state::{CycleState, PhaseKind, Stamp, StampOutcome};

// ---- fixtures ----

/// The repository root the tests measure edit paths from.
fn root() -> PathBuf {
    PathBuf::from(if cfg!(windows) {
        "C:/Project/phase"
    } else {
        "/Project/phase"
    })
}

/// A path inside the test repository, written with forward slashes.
fn inside(relative: &str) -> String {
    format!("{}/{relative}", root().display())
}

/// A sibling directory of the repository: outside it, though the text starts alike.
fn outside() -> String {
    format!("{}-other/TODO.md", root().display())
}

fn base() -> PhaseConfig {
    PhaseConfig {
        live_check_cmd: "cargo run -- --help".to_string(),
        ..PhaseConfig::default()
    }
}

/// The Rust preset with the default allowlist.
fn rust_config() -> CompiledConfig {
    compiled(PhaseConfig {
        presets: vec!["rust".to_string()],
        ..base()
    })
}

fn compiled(raw: PhaseConfig) -> CompiledConfig {
    CompiledConfig::compile(raw).expect("test configuration compiles")
}

fn stamp(outcome: StampOutcome) -> Stamp {
    Stamp {
        sha: "0123456789abcdef0123456789abcdef01234567".to_string(),
        at: "2026-12-15T10:00:00+00:00".to_string(),
        command: "cargo test".to_string(),
        exit_code: match outcome {
            StampOutcome::Pass => 0,
            StampOutcome::Fail => 1,
        },
        outcome,
    }
}

fn state_with(test_stamp: Option<Stamp>) -> CycleState {
    CycleState {
        test_stamp,
        ..CycleState::default()
    }
}

fn shell(command: &str) -> HookAction {
    HookAction::ShellCommand {
        tool: "Bash".to_string(),
        command: command.to_string(),
    }
}

fn edit(path: &str) -> HookAction {
    HookAction::FileEdit {
        tool: "Edit".to_string(),
        path: path.to_string(),
        edit: EditContent::Unknown,
    }
}

fn subagent() -> HookAction {
    HookAction::SpawnSubagent {
        tool: "Agent".to_string(),
        prompt: "write the tests".to_string(),
        description: "tests".to_string(),
        subagent_type: None,
        model: None,
        effort: None,
    }
}

fn other() -> HookAction {
    HookAction::Other {
        tool: "Read".to_string(),
    }
}

fn decide(action: &HookAction, phase: PhaseKind, state: &CycleState, fresh: bool) -> Decision {
    evaluate(action, phase, &rust_config(), state, fresh, &root())
}

fn blocked(decision: &Decision) -> bool {
    matches!(decision, Decision::Block { .. })
}

fn reason(decision: &Decision) -> &str {
    match decision {
        Decision::Block { reason, .. } => reason.as_str(),
        Decision::Allow => "",
    }
}

fn live_edit_blocked(path: &str) -> bool {
    blocked(&decide(
        &edit(path),
        PhaseKind::LiveTest,
        &CycleState::default(),
        false,
    ))
}

fn allowlisted(path: &str, allowlist: &[&str]) -> bool {
    let list: Vec<String> = allowlist.iter().map(ToString::to_string).collect();
    is_live_edit_allowed(path, &root(), &list)
}

// ---- phase x action matrix ----

#[test]
fn matrix_covers_every_phase_and_action() {
    // BUILD is judged with a passing, fresh test stamp here. The other stamp
    // states have their own tests below.
    let state = state_with(Some(stamp(StampOutcome::Pass)));
    let actions: [(&str, HookAction); 9] = [
        ("test run", shell("cargo test")),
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

// ---- TEST ----

#[test]
fn test_allows_test_runs_debug_builds_and_edits() {
    let state = CycleState::default();
    for command in [
        "cargo test",
        "cargo nextest run",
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
fn test_blocks_release_and_app_builds() {
    let state = CycleState::default();
    for command in ["cargo build --release", "cargo build -r"] {
        let decision = decide(&shell(command), PhaseKind::Test, &state, false);
        assert!(blocked(&decision), "TEST should block `{command}`");
    }
}

// ---- BUILD and the test stamp (DEC-019) ----

#[test]
fn build_blocks_release_builds_without_a_test_stamp() {
    let decision = decide(
        &shell("cargo build --release"),
        PhaseKind::Build,
        &state_with(None),
        false,
    );
    assert!(blocked(&decision));
    assert!(
        reason(&decision).contains("no test run"),
        "{}",
        reason(&decision)
    );
}

#[test]
fn build_blocks_release_builds_when_the_last_test_run_failed() {
    let state = state_with(Some(stamp(StampOutcome::Fail)));
    let decision = decide(
        &shell("cargo build --release"),
        PhaseKind::Build,
        &state,
        true,
    );
    assert!(blocked(&decision));
    assert!(
        reason(&decision).contains("failed"),
        "{}",
        reason(&decision)
    );
}

#[test]
fn build_blocks_release_builds_when_the_test_stamp_is_stale() {
    let state = state_with(Some(stamp(StampOutcome::Pass)));
    let decision = decide(
        &shell("cargo build --release"),
        PhaseKind::Build,
        &state,
        false,
    );
    assert!(blocked(&decision));
    assert!(reason(&decision).contains("stale"), "{}", reason(&decision));
}

#[test]
fn build_allows_release_builds_only_with_a_fresh_passing_stamp() {
    let state = state_with(Some(stamp(StampOutcome::Pass)));
    assert!(!blocked(&decide(
        &shell("cargo build --release"),
        PhaseKind::Build,
        &state,
        true
    )));
}

#[test]
fn build_never_blocks_tests_debug_builds_or_edits() {
    // Without any stamp, only release and app builds are held back in BUILD.
    let state = state_with(None);
    for command in ["cargo test", "cargo build", "cargo fmt"] {
        assert!(
            !blocked(&decide(&shell(command), PhaseKind::Build, &state, false)),
            "BUILD should allow `{command}` without a stamp"
        );
    }
    assert!(!blocked(&decide(
        &edit(&inside("src/lib.rs")),
        PhaseKind::Build,
        &state,
        false
    )));
}

// ---- LIVE_TEST (live_edit_allowlist) ----

#[test]
fn live_test_allows_edits_to_the_allowlisted_files() {
    assert!(!live_edit_blocked(&inside("TODO.md")));
    assert!(!live_edit_blocked(&inside("TODO-archive.md")));
    assert!(!live_edit_blocked(&inside("DOSSIER/decisions/DEC-020.md")));
    assert!(!live_edit_blocked("TODO.md"));
    assert!(!live_edit_blocked("./DOSSIER/assumptions/ASM-001.md"));
}

#[test]
fn live_test_blocks_edits_to_source_and_config_files() {
    assert!(live_edit_blocked(&inside("src/guard/rules.rs")));
    assert!(live_edit_blocked(&inside("Cargo.toml")));
    assert!(live_edit_blocked("Cargo.lock"));
    assert!(live_edit_blocked(&inside("DOSSIER-old/note.md")));
    assert!(live_edit_blocked(&inside("TODO.md.rs")));
}

#[test]
fn live_test_blocks_paths_with_parent_segments() {
    assert!(live_edit_blocked("DOSSIER/../src/lib.rs"));
    assert!(live_edit_blocked(&inside("DOSSIER/../src/lib.rs")));
    assert!(live_edit_blocked("../phase/TODO.md"));
    assert!(live_edit_blocked(&inside("DOSSIER/../../phase/TODO.md")));
    assert!(live_edit_blocked("DOSSIER\\..\\src\\lib.rs"));
}

#[test]
fn live_test_blocks_files_outside_the_repository() {
    assert!(live_edit_blocked(&outside()));
    assert!(live_edit_blocked("/elsewhere/TODO.md"));
    assert!(live_edit_blocked("C:/elsewhere/DOSSIER/x.md"));
}

#[test]
fn live_test_blocks_an_edit_that_names_no_file() {
    let decision = decide(
        &edit(""),
        PhaseKind::LiveTest,
        &CycleState::default(),
        false,
    );
    assert!(blocked(&decision));
    assert!(
        reason(&decision).contains("names no file"),
        "{}",
        reason(&decision)
    );
}

#[test]
fn live_test_allows_every_edit_when_block_edits_in_live_test_is_off() {
    let config = compiled(PhaseConfig {
        block_edits_in_live_test: false,
        ..base()
    });
    let decision = evaluate(
        &edit(&inside("src/guard/rules.rs")),
        PhaseKind::LiveTest,
        &config,
        &CycleState::default(),
        false,
        &root(),
    );
    assert!(!blocked(&decision));
}

#[test]
fn live_test_uses_a_custom_allowlist_in_place_of_the_default() {
    let config = compiled(PhaseConfig {
        live_edit_allowlist: vec!["docs/notes.md".to_string(), "logs/".to_string()],
        ..base()
    });
    let check = |path: &str| {
        blocked(&evaluate(
            &edit(path),
            PhaseKind::LiveTest,
            &config,
            &CycleState::default(),
            false,
            &root(),
        ))
    };
    assert!(!check(&inside("docs/notes.md")));
    assert!(!check(&inside("logs/run.log")));
    assert!(check(&inside("TODO.md")), "default entries are replaced");
    assert!(check(&inside("src/lib.rs")));
}

// ---- allowlist matching ----

#[test]
fn file_entries_match_only_that_file() {
    assert!(allowlisted("TODO.md", &["TODO.md"]));
    assert!(!allowlisted("TODO.md.bak", &["TODO.md"]));
    assert!(!allowlisted("docs/TODO.md", &["TODO.md"]));
    assert!(!allowlisted("TODO", &["TODO.md"]));
}

#[test]
fn directory_entries_match_files_below_them_only() {
    assert!(allowlisted("DOSSIER/decisions/DEC-001.md", &["DOSSIER/"]));
    assert!(!allowlisted("DOSSIER", &["DOSSIER/"]));
    assert!(!allowlisted("DOSSIER-old/x.md", &["DOSSIER/"]));
    assert!(!allowlisted("DOSSIERX", &["DOSSIER/"]));
}

#[test]
fn dot_segments_are_ignored_in_entries_and_paths() {
    assert!(allowlisted("TODO.md", &["./TODO.md"]));
    assert!(allowlisted("./TODO.md", &["TODO.md"]));
    assert!(allowlisted("./DOSSIER/x.md", &["./DOSSIER/"]));
}

#[test]
fn entries_with_parent_segments_never_match() {
    assert!(!allowlisted("TODO.md", &["../TODO.md"]));
    assert!(!allowlisted("src/lib.rs", &["DOSSIER/../src/"]));
    assert!(!allowlisted("DOSSIER/../src/lib.rs", &["DOSSIER/../src/"]));
}

#[test]
fn empty_and_dot_paths_are_never_allowed() {
    assert!(!allowlisted("", &["./"]));
    assert!(!allowlisted(".", &["./"]));
    assert!(!allowlisted("", &[""]));
}

#[test]
fn absolute_paths_are_measured_from_the_repository_root() {
    let list = ["TODO.md", "DOSSIER/"];
    assert!(allowlisted(&inside("TODO.md"), &list));
    assert!(allowlisted(&inside("DOSSIER/x.md"), &list));
    assert!(!allowlisted(&inside("src/lib.rs"), &list));
    assert!(!allowlisted(&outside(), &list));
}

#[test]
fn absolute_entries_inside_the_repository_match_too() {
    assert!(allowlisted("TODO.md", &[inside("TODO.md").as_str()]));
    assert!(!allowlisted(&outside(), &[inside("TODO.md").as_str()]));
}

#[test]
fn windows_paths_accept_either_separator_and_ignore_case() {
    if cfg!(windows) {
        assert!(allowlisted("dossier\\decisions\\x.md", &["DOSSIER/"]));
        assert!(allowlisted("todo.md", &["TODO.md"]));
        assert!(allowlisted("c:\\Project\\phase\\TODO.md", &["TODO.md"]));
        assert!(!allowlisted(
            "c:\\Project\\phase\\src\\lib.rs",
            &["DOSSIER/"]
        ));
    } else {
        // Off Windows a backslash is an ordinary file-name character.
        assert!(!allowlisted("DOSSIER\\x.md", &["DOSSIER/"]));
    }
}

// ---- phase commands and chained commands ----

#[test]
fn a_bare_phase_command_is_allowed_even_when_a_pattern_matches_it() {
    let config = compiled(PhaseConfig {
        blocked_in_code: vec![r"run\s+test".to_string()],
        blocked_in_test: vec![r"run\s+build".to_string()],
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
    let config = compiled(PhaseConfig {
        blocked_in_code: vec![r"run\s+test".to_string()],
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
