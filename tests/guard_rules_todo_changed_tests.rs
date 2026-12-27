#[path = "support/guard_rules.rs"]
mod support;

use phase::config::{CompiledConfig, PhaseConfig, TestScope};
use phase::guard::parse::HookAction;
use phase::guard::rules::{Decision, evaluate};
use phase::state::{CycleState, PhaseKind};
use support::*;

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

/// `todo` runs that only print help (T-141): they run no check.
const TODO_HELP_RUNS: &[&str] = &["todo done --help", "todo done -h", "todo verify --help"];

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

// ---- test_cmd = "phase test-changed" (T-409) ----

/// The Rust preset with `test_cmd = "phase test-changed"`, as most projects set it.
fn test_changed_cmd_config() -> CompiledConfig {
    compiled(PhaseConfig {
        presets: vec!["rust".to_string()],
        test_cmd: Some("phase test-changed".to_string()),
        ..base()
    })
}

/// The CODE decision for `command` under [`test_changed_cmd_config`].
fn test_changed_cmd_code_decision(command: &str) -> Decision {
    evaluate(
        &shell(command),
        PhaseKind::Code,
        &test_changed_cmd_config(),
        &CycleState::default(),
        false,
        &root(),
    )
}

#[test]
fn code_allows_phase_test_changed_plans_with_test_cmd_set() {
    for command in [
        "phase test-changed --explain src/lib.rs",
        "phase test-changed --explain src/lib.rs 2>&1",
        "phase test-changed --explain src/lib.rs | head -5",
        "phase test-changed --explain a.rs",
        "phase test-changed --dry-run",
        "phase test-changed --help",
        "phase --json test-changed --dry-run",
    ] {
        assert!(
            !blocked(&test_changed_cmd_code_decision(command)),
            "CODE should allow `{command}` with test_cmd = \"phase test-changed\""
        );
    }
}

#[test]
fn code_still_blocks_test_runs_with_test_cmd_set() {
    for command in [
        "phase test-changed",
        "phase test-changed --all",
        "phase test-changed --dry-run && phase test-changed",
        "phase test-changed --explain src/lib.rs && phase test-changed",
        "phase test-changed --dry-run && cargo test",
        "cargo test",
    ] {
        assert!(
            blocked(&test_changed_cmd_code_decision(command)),
            "CODE should block `{command}` with test_cmd = \"phase test-changed\""
        );
    }
}
