use std::path::PathBuf;

use phase::config::{CompiledConfig, PhaseConfig, TestScope};
use phase::guard::parse::{EditContent, HookAction};
use phase::guard::rules::{Decision, evaluate, is_inside, is_live_edit_allowed};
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

// ---- is_inside (T-075) ----

#[test]
fn is_inside_accepts_absolute_paths_under_the_root() {
    assert!(is_inside(&inside("src/x.rs"), &root()));
    assert!(is_inside(&inside("TODO.md"), &root()));
    assert!(is_inside(&inside("./src/x.rs"), &root()));
    assert!(is_inside(&root().display().to_string(), &root()));
}

#[test]
fn is_inside_rejects_absolute_paths_outside_the_root() {
    assert!(!is_inside(&outside(), &root()));
    assert!(!is_inside("/elsewhere/notes.md", &root()));
    assert!(!is_inside("C:/elsewhere/notes.md", &root()));
    let parent = root().parent().map(|path| path.display().to_string());
    assert!(!is_inside(&parent.unwrap_or_default(), &root()));
}

#[test]
fn is_inside_rejects_paths_with_parent_segments() {
    assert!(!is_inside(&inside("src/../x.rs"), &root()));
    assert!(!is_inside(&inside("../phase/x.rs"), &root()));
    assert!(!is_inside(&inside("../../elsewhere/x.rs"), &root()));
}

#[test]
fn is_inside_never_accepts_a_relative_or_empty_path() {
    assert!(!is_inside("src/x.rs", &root()));
    assert!(!is_inside("./TODO.md", &root()));
    assert!(!is_inside("", &root()));
    assert!(!is_inside(".", &root()));
}

#[test]
fn is_inside_ignores_case_and_separator_differences_on_windows() {
    if cfg!(windows) {
        assert!(is_inside("c:\\project\\PHASE\\src\\x.rs", &root()));
        assert!(is_inside("C:\\Project\\phase/src\\x.rs", &root()));
        assert!(!is_inside("c:\\project\\phase-other\\x.rs", &root()));
    } else {
        assert!(!is_inside("/project/PHASE/src/x.rs", &root()));
        assert!(!is_inside("/Project\\phase\\src\\x.rs", &root()));
    }
}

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

// ---- patterns match where a command starts (T-054) ----

fn code_blocks(command: &str) -> bool {
    blocked(&decide(
        &shell(command),
        PhaseKind::Code,
        &CycleState::default(),
        false,
    ))
}

#[test]
fn code_still_blocks_test_runs_wherever_a_command_starts() {
    for command in [
        "cargo test",
        "cd x && cargo test",
        "cargo fmt; cargo test --all",
        "FOO=1 cargo test",
        "sudo -u ci cargo test",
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

// ---- short refusals and phase-advance hint (T-309) ----

fn hint(decision: &Decision) -> &str {
    match decision {
        Decision::Block { hint, .. } => hint.as_str(),
        Decision::Allow => "",
    }
}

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

// ---- todo runs that would run a task's verify check (DEC-029) ----

const TODO_CHECK_RUNS: &[&str] = &[
    "todo done T-1 --commit HEAD --agent a",
    "todo.exe done T-1",
    "cd x && todo done T-1",
    "TODO_AGENT=a todo done T-1",
    "todo --agent a done T-1",
    "todo verify T-1",
    "todo verify --wave --agent a",
    "bash -c 'todo done T-1'",
];

const TODO_RUNS_WITHOUT_A_CHECK: &[&str] = &[
    "todo done T-1 --commit HEAD --defer-verify --agent a",
    "todo done T-1 --no-verify --force --agent a",
    "todo add --title \"x\" --verify \"cargo test\"",
    "todo stuck T-1 --note \"todo done failed\"",
    "git commit -m \"todo done later\"",
    "todo show T-1",
];

fn decide_in(command: &str, phase: PhaseKind) -> Decision {
    decide(&shell(command), phase, &CycleState::default(), false)
}

#[test]
fn code_blocks_todo_runs_that_would_run_a_verify_check() {
    for command in TODO_CHECK_RUNS {
        assert!(code_blocks(command), "CODE should block `{command}`");
    }
}

#[test]
fn code_allows_todo_runs_that_defer_or_skip_the_check() {
    for command in TODO_RUNS_WITHOUT_A_CHECK {
        assert!(!code_blocks(command), "CODE should allow `{command}`");
    }
}

/// `todo` runs that only print help (T-141): they run no check.
const TODO_HELP_RUNS: &[&str] = &["todo done --help", "todo done -h", "todo verify --help"];

#[test]
fn code_allows_todo_help_requests() {
    for command in TODO_HELP_RUNS {
        assert!(!code_blocks(command), "CODE should allow `{command}`");
    }
}

#[test]
fn code_still_blocks_todo_checks_without_a_help_flag() {
    for command in ["todo done T-1 --commit HEAD", "todo verify T-1"] {
        assert!(code_blocks(command), "CODE should block `{command}`");
    }
}

#[test]
fn test_and_done_allow_every_todo_run() {
    for phase in [PhaseKind::Test, PhaseKind::Done] {
        for command in TODO_CHECK_RUNS.iter().chain(TODO_RUNS_WITHOUT_A_CHECK) {
            assert!(
                !blocked(&decide_in(command, phase)),
                "{phase} should allow `{command}`"
            );
        }
    }
}

#[test]
fn todo_check_blocks_name_dec_029_and_the_deferred_finish() {
    let Decision::Block { reason, hint } = decide_in("todo done T-1", PhaseKind::Code) else {
        panic!("CODE should block `todo done T-1`");
    };
    assert!(reason.contains("DEC-029"), "{reason}");
    assert!(reason.contains("`todo done T-1`"), "{reason}");
    assert!(hint.contains("--defer-verify"), "{hint}");
    // todo 1.6.0 is required (DEC-038), so the hint no longer names the old form.
    assert!(!hint.contains("--no-verify --force"), "{hint}");

    let Decision::Block { reason, hint } = decide_in("todo verify T-1", PhaseKind::Code) else {
        panic!("CODE should block `todo verify T-1`");
    };
    assert!(reason.contains("DEC-029"), "{reason}");
    assert!(hint.contains("todo verify --wave"), "{hint}");
}

// ---- PowerShell quoting (T-071, DEC-029) ----

/// The Python preset with the default allowlist.
fn python_config() -> CompiledConfig {
    compiled(PhaseConfig {
        presets: vec!["python".to_string()],
        ..base()
    })
}

/// Whether CODE blocks `command` run by the shell tool `tool` under the Python preset.
fn python_code_blocks(tool: &str, command: &str) -> bool {
    let action = HookAction::ShellCommand {
        tool: tool.to_string(),
        command: command.to_string(),
    };
    blocked(&evaluate(
        &action,
        PhaseKind::Code,
        &python_config(),
        &CycleState::default(),
        false,
        &root(),
    ))
}

/// A `todo add` whose summary holds a backtick pair around `uv run pytest`:
/// a substitution in POSIX, an escaped text in PowerShell.
const BACKTICK_PAIR_SUMMARY: &str = "todo add --title \"x\" --summary \"run `uv run pytest` in TEST\" --verify \"uv run pytest -q\"";

#[test]
fn powershell_code_allows_quoted_test_commands_in_todo_arguments() {
    for command in [
        "todo add --title \"x\" --verify \"uv run pytest tests/test_x.py -q\"",
        BACKTICK_PAIR_SUMMARY,
        "todo add --title \"x\" --summary \"first`nsecond\" --verify \"uv run pytest -q\"",
        "@'\nuv run pytest tests/test_x.py -q\n'@ | todo add --from -",
    ] {
        for tool in ["PowerShell", "pwsh", "power_shell"] {
            assert!(
                !python_code_blocks(tool, command),
                "CODE should allow `{command}` from {tool}"
            );
        }
    }
}

#[test]
fn powershell_code_blocks_test_runs_where_a_command_starts() {
    for command in [
        "uv run pytest",
        "cd x; uv run pytest -q",
        "& uv run pytest",
        "pwsh -Command \"uv run pytest\"",
    ] {
        assert!(
            python_code_blocks("PowerShell", command),
            "CODE should block `{command}` from PowerShell"
        );
    }
}

#[test]
fn bash_code_still_reads_a_backtick_pair_as_a_substitution() {
    assert!(python_code_blocks("Bash", BACKTICK_PAIR_SUMMARY));
    assert!(python_code_blocks("run_command", BACKTICK_PAIR_SUMMARY));
}

#[test]
fn powershell_todo_check_runs_are_judged_with_powershell_quoting() {
    assert!(python_code_blocks(
        "PowerShell",
        "todo add --title \"x\" --summary \"a`nb\"; todo done T-1"
    ));
    assert!(!python_code_blocks(
        "PowerShell",
        "todo done T-1 --commit HEAD --no-verify --force --note \"ran `uv run pytest` later\""
    ));
}

// ---- phase test-changed (T-189) ----

#[test]
fn code_blocks_phase_test_changed_unless_it_only_plans() {
    let state = CycleState::default();
    for command in [
        "phase test-changed",
        "phase test-changed --all",
        "phase.exe test-changed --all",
        "phase --json test-changed",
        "phase --dir . test-changed --all",
        "phase --dir=. test-changed",
        "\"C:/Program Files/phase/phase.exe\" test-changed --all",
        "cd sub && phase test-changed",
        "phase test-changed --dry-run && phase test-changed",
        "phase test-changed --dry-run && cargo test",
    ] {
        assert!(
            blocked(&decide(&shell(command), PhaseKind::Code, &state, false)),
            "CODE should block `{command}`"
        );
    }
}

#[test]
fn code_allows_phase_test_changed_when_it_runs_no_test() {
    let state = CycleState::default();
    for command in [
        "phase test-changed --dry-run",
        "phase test-changed --all --dry-run",
        "phase test-changed --explain src/lib.rs",
        "phase test-changed --explain=src/lib.rs",
        "phase test-changed --all --explain src/lib.rs",
        "phase test-changed --help",
        "phase test-changed -h",
        "phase test-changed --version",
        "phase --dir . test-changed --dry-run",
        "phase help test-changed",
        "phase status",
    ] {
        assert!(
            !blocked(&decide(&shell(command), PhaseKind::Code, &state, false)),
            "CODE should allow `{command}`"
        );
    }
}

#[test]
fn test_allows_phase_test_changed_that_selects_without_all_or_runs_nothing() {
    let state = CycleState::default();
    for command in [
        "phase test-changed",
        "phase test-changed --dry-run",
        "phase test-changed --all --dry-run",
        "phase test-changed --explain src/lib.rs",
        "phase test-changed --all --help",
    ] {
        assert!(
            !blocked(&decide(&shell(command), PhaseKind::Test, &state, false)),
            "TEST should allow `{command}`"
        );
    }
}

#[test]
fn test_blocks_phase_test_changed_all_under_test_scope_changed() {
    let state = CycleState::default();
    for command in [
        "phase test-changed --all",
        "phase.exe test-changed --all",
        "phase --json test-changed --all",
        "cd sub && phase test-changed --all",
    ] {
        let decision = decide(&shell(command), PhaseKind::Test, &state, false);
        assert!(
            blocked(&decision),
            "TEST with test_scope = changed should block `{command}`"
        );
        assert!(
            reason(&decision)
                .starts_with("whole-suite test command in TEST (test_scope = changed): "),
            "unexpected reason: {}",
            reason(&decision)
        );
    }
}

#[test]
fn test_blocks_phase_test_changed_all_without_a_preset() {
    let config = compiled(PhaseConfig {
        test_scope: TestScope::Changed,
        ..base()
    });
    let state = CycleState::default();
    let all = evaluate(
        &shell("phase test-changed --all"),
        PhaseKind::Test,
        &config,
        &state,
        false,
        &root(),
    );
    assert!(
        blocked(&all),
        "TEST should block `phase test-changed --all`"
    );
    assert!(
        reason(&all).contains("`phase test-changed --all`"),
        "{}",
        reason(&all)
    );
    let plain = evaluate(
        &shell("phase test-changed"),
        PhaseKind::Test,
        &config,
        &state,
        false,
        &root(),
    );
    assert!(!blocked(&plain), "TEST should allow `phase test-changed`");
}

#[test]
fn test_allows_phase_test_changed_all_under_test_scope_all() {
    let config = compiled(PhaseConfig {
        test_scope: TestScope::All,
        ..base()
    });
    let decision = evaluate(
        &shell("phase test-changed --all"),
        PhaseKind::Test,
        &config,
        &CycleState::default(),
        false,
        &root(),
    );
    assert!(
        !blocked(&decision),
        "TEST with test_scope = all should allow `phase test-changed --all`"
    );
}

// ---- allowed_in_code: exact commands that may run in CODE (DEC-048) ----

const GENERATOR: &str = "cargo test -p zephium-desktop --locked export_typescript_bindings";

fn config_allowing_generator() -> CompiledConfig {
    compiled(PhaseConfig {
        presets: vec!["rust".to_string()],
        allowed_in_code: vec![GENERATOR.to_string()],
        ..base()
    })
}

fn code_decision(tool: &str, command: &str) -> Decision {
    let action = HookAction::ShellCommand {
        tool: tool.to_string(),
        command: command.to_string(),
    };
    evaluate(
        &action,
        PhaseKind::Code,
        &config_allowing_generator(),
        &CycleState::default(),
        false,
        &root(),
    )
}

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
