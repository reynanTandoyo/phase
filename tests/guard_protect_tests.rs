use std::fs;
use std::path::{Path, PathBuf};

use phase::config::CompiledConfig;
use phase::git::normalize_path;
use phase::guard::parse::{EditContent, HookAction};
use phase::guard::protect::{Decision, ProtectContext, evaluate_protect};
use phase::state::{CycleState, Deferral, DispatchRecord, LandRecord, PhaseKind};
use tempfile::TempDir;

const ALL_PHASES: [PhaseKind; 6] = [
    PhaseKind::Off,
    PhaseKind::Code,
    PhaseKind::Test,
    PhaseKind::Build,
    PhaseKind::LiveTest,
    PhaseKind::Done,
];

const ACTIVE_PHASES: [PhaseKind; 4] = [
    PhaseKind::Code,
    PhaseKind::Test,
    PhaseKind::Build,
    PhaseKind::LiveTest,
];

/// A guard hook entry next to another hook, as `phase hooks install` writes it.
const GUARD_SETTINGS: &str = r#"{
  "hooks": {
    "PreToolUse": [
      {"matcher": "Bash|Edit|Write", "hooks": [{"type": "command", "command": "phase guard"}]},
      {"matcher": "Bash", "hooks": [{"type": "command", "command": "echo logged"}]}
    ]
  }
}"#;

/// A repository on disk: a main checkout with its `.git` folder, and a linked
/// worktree next to it that shares the common dir.
struct Env {
    _tmp: TempDir,
    main: PathBuf,
    worktree: PathBuf,
    common: PathBuf,
    config: CompiledConfig,
    state: CycleState,
}

impl Env {
    fn new() -> Self {
        let tmp = TempDir::new().expect("temp dir");
        let base = normalize_path(tmp.path());
        let main = base.join("main");
        let worktree = base.join("wt");
        let common = main.join(".git");
        fs::create_dir_all(common.join("phase")).expect("state folder");
        fs::create_dir_all(main.join(".claude")).expect("claude dir");
        fs::create_dir_all(main.join("src")).expect("src dir");
        fs::create_dir_all(&worktree).expect("worktree dir");
        let config = CompiledConfig::from_toml("live_check_cmd = \"true\"\n", "phase.toml")
            .expect("valid config");
        Self {
            _tmp: tmp,
            main,
            worktree,
            common,
            config,
            state: cycle_state(),
        }
    }

    /// The context of a tool call made in the main checkout.
    fn ctx(&self, phase: PhaseKind) -> ProtectContext<'_> {
        ProtectContext {
            phase,
            state: &self.state,
            config: &self.config,
            repo_root: &self.main,
            common_dir: &self.common,
            cwd: None,
        }
    }

    /// The context of a tool call made in the linked worktree.
    fn worktree_ctx(&self, phase: PhaseKind) -> ProtectContext<'_> {
        ProtectContext {
            phase,
            state: &self.state,
            config: &self.config,
            repo_root: &self.worktree,
            common_dir: &self.common,
            cwd: Some(&self.worktree),
        }
    }

    fn eval(&self, phase: PhaseKind, action: &HookAction) -> Decision {
        evaluate_protect(action, &self.ctx(phase))
    }
}

/// A cycle with some open tasks; the highest task at its start was T-200.
fn cycle_state() -> CycleState {
    CycleState {
        open_at_start: ["T-002", "T-007", "T-009", "T-012", "T-038", "T-123"]
            .map(String::from)
            .to_vec(),
        start_max_task_id: Some(200),
        ..CycleState::default()
    }
}

fn shell(command: &str) -> HookAction {
    HookAction::ShellCommand {
        tool: "Bash".to_string(),
        command: command.to_string(),
    }
}

fn agent(prompt: &str, description: &str) -> HookAction {
    HookAction::SpawnSubagent {
        tool: "Agent".to_string(),
        prompt: prompt.to_string(),
        description: description.to_string(),
        subagent_type: None,
        model: None,
        effort: None,
    }
}

fn write_edit(path: &Path, content: &str) -> HookAction {
    HookAction::FileEdit {
        tool: "Write".to_string(),
        path: path.to_string_lossy().into_owned(),
        edit: EditContent::Write {
            content: content.to_string(),
        },
    }
}

fn edit_text(path: &str, old: &str, new: &str) -> HookAction {
    HookAction::FileEdit {
        tool: "Edit".to_string(),
        path: path.to_string(),
        edit: EditContent::Replace {
            old: old.to_string(),
            new: new.to_string(),
        },
    }
}

fn path_edit(path: &str) -> HookAction {
    edit_text(path, "a", "b")
}

fn reason_of(decision: &Decision) -> String {
    match decision {
        Decision::Block { reason, hint } => format!("{reason} | {hint}"),
        Decision::Allow => String::new(),
    }
}

/// Asserts a direct worker launch of `id` is refused: the reason says what was
/// refused without repeating the command, and the hint is exactly the dispatch
/// command. The guard renders these as `... Instead: {hint}`.
fn assert_direct_launch(decision: &Decision, id: &str) {
    let Decision::Block { reason, hint } = decision else {
        panic!("a direct launch of {id} should be blocked: {decision:?}");
    };
    assert!(!reason.contains("use:"), "{reason}");
    assert!(reason.contains(id), "{reason}");
    assert_eq!(hint, &format!("phase dispatch {id}"));
}

/// Checks a table of `(input, blocked)` shell commands in every phase.
fn check_shell_table(env: &Env, cases: &[(&str, bool)]) {
    check_shell_table_in(env, &ALL_PHASES, cases);
}

/// Checks a table of `(input, blocked)` shell commands in `phases`.
fn check_shell_table_in(env: &Env, phases: &[PhaseKind], cases: &[(&str, bool)]) {
    for &phase in phases {
        for (command, blocked) in cases {
            let decision = env.eval(phase, &shell(command));
            assert_eq!(
                decision.is_block(),
                *blocked,
                "phase {phase:?}, command {command:?}: {decision:?}"
            );
        }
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

/// A shell tool call made with the named tool (`Bash`, `PowerShell`, ...).
fn shell_with_tool(tool: &str, command: &str) -> HookAction {
    HookAction::ShellCommand {
        tool: tool.to_string(),
        command: command.to_string(),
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

// ---------------------------------------------------------------------------
// Direct worker launches
// ---------------------------------------------------------------------------

/// The prompt of GitHub #39: `T-1` is the name of a form.
const FORM_PROMPT: &str =
    "Read the instructions of the statistics office for the schedules P-1.1, P-1.2, T-1";

#[test]
fn a_work_order_for_a_cycle_task_is_denied_with_the_dispatch_command() {
    let env = Env::new();
    let denied = [
        ("Implement T-123 in the worktree", ""),
        ("", "Work on T-12"),
        ("Please do it. Task: t-038", ""),
        ("claim (T-7) and finish T-7", ""),
        ("Fix the bug of T-123", ""),
        ("Finish **T-123**.", ""),
        ("Implement T-100, T-101, T-102, T-103 and T-123", ""),
        ("Run `todo claim T-123 --agent a1` first", ""),
        ("todo claim --agent a1 T-123", ""),
        ("todo.exe brief T-123", ""),
        ("At the end: todo done T-123 --commit HEAD", ""),
        ("phase land T-123 --note ok", ""),
        ("phase --json leave T-123", ""),
        ("Follow C:\\repo\\.git\\phase\\briefs\\T-123.md", ""),
        ("Follow /repo/.git/phase/briefs/T-123.md", ""),
        // The first ID is only named, the second one is ordered.
        ("See T-38, then implement T-123", ""),
        // A task created during the cycle.
        ("Solve T-201", ""),
    ];
    for (prompt, description) in denied {
        for phase in ACTIVE_PHASES {
            let decision = env.eval(phase, &agent(prompt, description));
            assert!(decision.is_block(), "{phase:?} {prompt:?} {description:?}");
        }
        for phase in [PhaseKind::Off, PhaseKind::Done] {
            let decision = env.eval(phase, &agent(prompt, description));
            assert!(decision.is_allow(), "{phase:?} {prompt:?} {description:?}");
        }
    }
    let decision = env.eval(
        PhaseKind::Code,
        &agent("See T-38, then implement T-123", ""),
    );
    assert_direct_launch(&decision, "T-123");
    let decision = env.eval(PhaseKind::Code, &agent("", "work on t-12"));
    assert_direct_launch(&decision, "T-012");
}

#[test]
fn naming_a_cycle_task_without_a_work_order_is_allowed() {
    let mut env = Env::new();
    // Even when the form of GitHub #39 has the number of an open task.
    env.state.open_at_start.push("T-001".to_string());
    let allowed = [
        "see T-123",
        "review T-123",
        "Check the finding of T-123",
        "T-123",
        "Fix the typo, see T-123",
        "Do a review of T-123",
        "Review the fix for T-123",
        "Do not touch the files of T-123",
        "Don’t implement T-123",
        "Write a long report about the state of T-123",
        "Read the phase land code and compare T-123",
        "Search docs/T-123-notes.md",
        FORM_PROMPT,
    ];
    for phase in ALL_PHASES {
        for prompt in allowed {
            let decision = env.eval(phase, &agent(prompt, "research"));
            assert!(decision.is_allow(), "{phase:?} {prompt:?}: {decision:?}");
        }
    }
}

#[test]
fn only_tasks_the_cycle_still_has_to_do_count() {
    let mut env = Env::new();
    let check = |env: &Env, id: &str, blocked: bool| {
        let order = agent(&format!("Implement {id}"), "");
        let launch = shell(&format!("orca agent launch --prompt \"do {id}\""));
        for action in [order, launch] {
            let decision = env.eval(PhaseKind::Code, &action);
            assert_eq!(decision.is_block(), blocked, "{action:?}: {decision:?}");
        }
    };
    // Closed before the cycle.
    check(&env, "T-100", false);
    check(&env, "T-1", false);
    // The spelling of the number does not matter.
    env.state.open_at_start.push("T-001".to_string());
    check(&env, "T-1", true);
    check(&env, "T-001", true);
    check(&env, "T-10", false);

    // In the cycle through its scope or a dispatch record.
    env.state.scope_only.push("T-050".to_string());
    check(&env, "T-50", true);
    env.state.dispatches.push(DispatchRecord {
        task_id: "T-060".to_string(),
        level: 3,
        runner: "claude".to_string(),
        model: "m".to_string(),
        effort: "low".to_string(),
        agent_name: "phase-T-060-claude".to_string(),
        at: "2026-12-26T08:00:00Z".to_string(),
        fallback_reason: None,
        worktree_path: None,
        branch: None,
    });
    check(&env, "T-060", true);

    // Landed, deferred and excluded tasks no longer count.
    env.state.lands.push(LandRecord {
        task_id: "T-060".to_string(),
        sha: "abc".to_string(),
        at: "2026-12-26T09:00:00Z".to_string(),
        left_at: None,
    });
    check(&env, "T-060", false);
    env.state.deferred.push(Deferral {
        task_id: "T-123".to_string(),
        reason: "blocked".to_string(),
        at: "2026-12-26T09:00:00Z".to_string(),
        by: None,
    });
    check(&env, "T-123", false);
    check(&env, "T-205", true);
    env.state.scope_exclude.push("T-205".to_string());
    check(&env, "T-205", false);
}

#[test]
fn subagent_without_a_task_id_is_allowed() {
    let env = Env::new();
    let allowed = [
        ("Search the repo for uses of PhaseKind", "Explore"),
        ("", ""),
        ("Review the diff for bugs", "code review"),
        ("Check the SPLIT-5 handling and HEAT-3 sensor", ""),
        ("Print a T-shirt size table", ""),
        ("Fix the x-1 offset", ""),
        ("Use task_3b63519a3804 as the id", ""),
    ];
    for phase in ALL_PHASES {
        for (prompt, description) in allowed {
            let decision = env.eval(phase, &agent(prompt, description));
            assert!(decision.is_allow(), "{phase:?} {prompt:?}: {decision:?}");
        }
    }
}

#[test]
fn orca_worker_launches_naming_a_task_id_are_denied() {
    let env = Env::new();
    let cases: &[(&str, bool)] = &[
        // Direct launches that name a task.
        (
            "orca orchestration worker-start --from s1 --spec \"Implement T-038\" --agent claude",
            true,
        ),
        (
            "orca orchestration worker-start --spec-file brief-T-038.md --agent antigravity",
            true,
        ),
        // The task ID is in a later part of a quoted text.
        (
            "orca orchestration worker-start --spec \"step one; then T-038\" --agent claude",
            true,
        ),
        // Without --agent the launch still starts a worker with a default runner.
        (
            "orca orchestration worker-start --spec \"finish T-9\"",
            true,
        ),
        (
            "orca agent launch --agent claude --prompt \"do T-038\"",
            true,
        ),
        ("orca agent launch --prompt \"do t-038\"", true),
        ("orca worktree create --agent=claude --name t-038", true),
        ("orca worktree create --name t-038 --agent codex", true),
        (
            "orca.exe orchestration worker-start --agent=claude T-7",
            true,
        ),
        (
            "cd repo && orca orchestration worker-start --agent claude --spec T-2",
            true,
        ),
        (
            "orca terminal send --terminal t1 --text \"orca orchestration worker-start --agent claude --spec T-038\"",
            true,
        ),
        // A closed task, alone and before a task of the cycle.
        ("orca agent launch --prompt \"do T-100\"", false),
        ("orca agent launch --prompt \"after T-100 do T-038\"", true),
        // No task ID.
        (
            "orca orchestration worker-start --spec \"Review the diff\" --agent claude",
            false,
        ),
        (
            "orca agent launch --agent claude --prompt \"summarize\"",
            false,
        ),
        ("orca worktree create --name scratch --agent claude", false),
        // A plain worktree is not a worker, even when it is named after a task.
        ("orca worktree create --name t-038", false),
        ("orca worktree create --path ../T-038 --base main", false),
        // Other orca commands that mention a task.
        (
            "orca orchestration send --to s1 --body \"T-038 is done\"",
            false,
        ),
        ("orca orchestration check --task-id T-038", false),
        (
            "orca terminal send --terminal t1 --text \"status T-038\"",
            false,
        ),
        ("orca worktree list", false),
        // Task commands and phase dispatch itself.
        ("todo claim T-038 --agent phase-T-038-claude", false),
        ("phase dispatch T-038", false),
        ("phase dispatch T-038 --runner claude", false),
        ("git commit -m \"T-038: add protect rules\"", false),
    ];
    check_shell_table_in(&env, &ACTIVE_PHASES, cases);
    let none_refused: Vec<(&str, bool)> = cases.iter().map(|(text, _)| (*text, false)).collect();
    check_shell_table_in(&env, &[PhaseKind::Off, PhaseKind::Done], &none_refused);
}

#[test]
fn orca_worker_launch_reason_points_to_phase_dispatch() {
    let env = Env::new();
    let decision = env.eval(
        PhaseKind::Test,
        &shell("orca orchestration worker-start --spec \"Implement T-038\" --agent claude"),
    );
    assert_direct_launch(&decision, "T-038");
}

// ---------------------------------------------------------------------------
// phase.toml
// ---------------------------------------------------------------------------

#[test]
fn phase_toml_edits_are_denied_while_a_cycle_is_active() {
    let env = Env::new();
    let toml = env.main.join("phase.toml");
    let toml_text = toml.to_string_lossy().into_owned();
    let paths = [
        toml_text.clone(),
        // Relative, resolved against the repository root.
        "phase.toml".to_string(),
        "./phase.toml".to_string(),
        // `..` segments that lead back to the file.
        format!("{}/src/../phase.toml", env.main.display()),
        format!("{}/src/./../phase.toml", env.main.display()),
        format!("{}/a/b/../../phase.toml", env.main.display()),
        "src/../phase.toml".to_string(),
        // Case and separators.
        format!("{}/PHASE.TOML", env.main.display()),
        format!("{}\\phase.toml", env.main.display()),
        // Through the shared state folder's parent: the main checkout's file.
        format!("{}/../phase.toml", env.common.display()),
    ];
    for phase in ACTIVE_PHASES {
        for path in &paths {
            let decision = env.eval(phase, &path_edit(path));
            assert!(decision.is_block(), "{phase:?} {path}: {decision:?}");
        }
        let decision = env.eval(phase, &write_edit(&toml, "live_check_cmd = \"x\"\n"));
        assert!(decision.is_block(), "{phase:?} Write: {decision:?}");
        let reason = reason_of(&env.eval(phase, &path_edit(&toml_text)));
        assert!(reason.contains("phase.toml"), "{reason}");
        assert!(reason.contains(phase.as_str()), "{reason}");
    }
}

#[test]
fn phase_toml_edits_are_allowed_while_off_or_done() {
    let env = Env::new();
    let path = env.main.join("phase.toml").to_string_lossy().into_owned();
    for phase in [PhaseKind::Off, PhaseKind::Done] {
        assert!(
            env.eval(phase, &path_edit(&path)).is_allow(),
            "{phase:?} edit"
        );
        assert!(
            env.eval(phase, &path_edit("phase.toml")).is_allow(),
            "{phase:?} relative edit"
        );
    }
}

#[test]
fn files_that_only_look_like_phase_toml_are_allowed() {
    let env = Env::new();
    let main = env.main.display();
    let paths = [
        format!("{main}/src/phase.toml"),
        format!("{main}/phase.toml.bak"),
        format!("{main}/phase.tom"),
        format!("{main}/my-phase.toml"),
        format!("{main}/docs/phase.toml.md"),
        format!("{main}/src/../src/lib.rs"),
        format!("{main}/../phase.toml"),
        "Cargo.toml".to_string(),
        "src/guard/protect.rs".to_string(),
    ];
    for phase in ACTIVE_PHASES {
        for path in &paths {
            let decision = env.eval(phase, &path_edit(path));
            assert!(decision.is_allow(), "{phase:?} {path}: {decision:?}");
        }
    }
}

#[test]
fn an_empty_path_or_other_tool_is_allowed() {
    let env = Env::new();
    for phase in ALL_PHASES {
        assert!(env.eval(phase, &path_edit("")).is_allow());
        let other = HookAction::Other {
            tool: "Read".to_string(),
        };
        assert!(env.eval(phase, &other).is_allow());
    }
}

// ---------------------------------------------------------------------------
// State folder
// ---------------------------------------------------------------------------

#[test]
fn edits_under_the_state_folder_are_denied_in_every_phase() {
    let env = Env::new();
    let folder = env.common.join("phase");
    let folder_text = folder.display().to_string();
    let paths = [
        format!("{folder_text}/state.json"),
        format!("{folder_text}/journal.jsonl"),
        format!("{folder_text}/config.accepted.toml"),
        format!("{folder_text}/nested/deeper/file"),
        folder_text.clone(),
        format!("{folder_text}\\state.json"),
        format!("{}/state.json", folder_text.to_uppercase()),
        // `..` segments that end up in the folder.
        format!("{}/objects/../phase/state.json", env.common.display()),
        format!("{}/../.git/phase/state.json", env.common.display()),
        format!("{}/src/../.git/phase/state.json", env.main.display()),
        // Relative to the repository root.
        ".git/phase/state.json".to_string(),
        ".git/phase/../phase/state.json".to_string(),
    ];
    for phase in ALL_PHASES {
        for path in &paths {
            let decision = env.eval(phase, &path_edit(path));
            assert!(decision.is_block(), "{phase:?} {path}: {decision:?}");
        }
    }
    let reason = reason_of(&env.eval(PhaseKind::Off, &path_edit(&paths[0])));
    assert!(reason.contains(".git/phase"), "{reason}");
}

#[test]
fn edits_next_to_the_state_folder_are_allowed() {
    let env = Env::new();
    let common = env.common.display();
    let paths = [
        format!("{common}/config"),
        format!("{common}/HEAD"),
        format!("{common}/phase.bak"),
        format!("{common}/phase-notes/x"),
        format!("{common}/hooks/pre-commit"),
        format!("{}/phase/state.json", env.main.display()),
        ".gitignore".to_string(),
        "src/phase/mod.rs".to_string(),
    ];
    for phase in ALL_PHASES {
        for path in &paths {
            let decision = env.eval(phase, &path_edit(path));
            assert!(decision.is_allow(), "{phase:?} {path}: {decision:?}");
        }
    }
}

#[test]
fn shell_commands_naming_the_state_folder_are_denied() {
    let env = Env::new();
    let folder = env.common.join("phase");
    let abs = folder.display().to_string();
    let abs_state = format!("{abs}/state.json");
    let abs_back = abs.replace('/', "\\");
    let cases: Vec<(String, bool)> = vec![
        ("cat .git/phase/state.json".to_string(), true),
        ("rm -rf .git/phase".to_string(), true),
        ("rm -rf .git/phase/".to_string(), true),
        ("echo {} > .git/phase/state.json".to_string(), true),
        ("echo x>>.git/phase/journal.jsonl".to_string(), true),
        ("del .git\\phase\\state.json".to_string(), true),
        ("Remove-Item -Recurse \".git\\phase\"".to_string(), true),
        ("cat ./.git/phase/state.json".to_string(), true),
        ("cat .git/./phase/state.json".to_string(), true),
        ("cat .git/hooks/../phase/state.json".to_string(), true),
        ("cat ../.git/phase/state.json".to_string(), true),
        ("cat .GIT/PHASE/state.json".to_string(), true),
        ("cd repo && rm .git/phase/state.json".to_string(), true),
        ("sed -i s/a/b/ \".git/phase/state.json\"".to_string(), true),
        ("cp x --target-directory=.git/phase".to_string(), true),
        (format!("cat {abs_state}"), true),
        (format!("rm -rf {abs}"), true),
        (format!("rm -rf \"{abs_back}\""), true),
        (format!("cat {abs}/src/../state.json"), true),
        // Typed into another terminal.
        (
            "orca terminal send --terminal t1 --text \"rm -rf .git/phase\"".to_string(),
            true,
        ),
        // Look-alikes.
        ("git status".to_string(), false),
        ("cat .git/config".to_string(), false),
        ("ls .git/hooks".to_string(), false),
        ("cat .git/phase.bak".to_string(), false),
        ("ls .git/phase-notes".to_string(), false),
        ("cat .git/phasex/state.json".to_string(), false),
        ("cat docs/.git/phases".to_string(), false),
        ("cat src/phase/mod.rs".to_string(), false),
        ("phase status".to_string(), false),
        ("phase log --limit 5".to_string(), false),
        ("git rev-parse --git-common-dir".to_string(), false),
        (format!("cat {}/config", env.common.display()), false),
        (format!("ls {}", env.main.display()), false),
    ];
    for phase in ALL_PHASES {
        for (command, blocked) in &cases {
            let decision = env.eval(phase, &shell(command));
            assert_eq!(
                decision.is_block(),
                *blocked,
                "phase {phase:?}, command {command:?}: {decision:?}"
            );
        }
    }
}

#[cfg(windows)]
#[test]
fn git_bash_spelling_of_the_state_folder_is_denied() {
    let env = Env::new();
    let abs = env.common.join("phase").display().to_string();
    let mut chars = abs.chars();
    let drive = chars.next().expect("drive letter").to_ascii_lowercase();
    let rest: String = chars.skip(1).collect::<String>().replace('\\', "/");
    let bash = format!("/{drive}{rest}");
    let decision = env.eval(PhaseKind::Code, &shell(&format!("cat {bash}/state.json")));
    assert!(decision.is_block(), "{bash}: {decision:?}");
    let decision = env.eval(PhaseKind::Code, &path_edit(&format!("{bash}/state.json")));
    assert!(decision.is_block(), "{bash}: {decision:?}");
}

// ---------------------------------------------------------------------------
// Linked worktrees
// ---------------------------------------------------------------------------

#[test]
fn a_linked_worktree_is_protected_like_the_main_checkout() {
    let env = Env::new();
    let state = env.common.join("phase").join("state.json");
    let state_text = state.display().to_string();
    for phase in ALL_PHASES {
        let ctx = env.worktree_ctx(phase);
        // The shared state folder, by absolute path.
        assert!(evaluate_protect(&path_edit(&state_text), &ctx).is_block());
        assert!(evaluate_protect(&shell(&format!("cat {state_text}")), &ctx).is_block());
        // Owner-only commands do not depend on the checkout.
        assert!(evaluate_protect(&shell("phase off"), &ctx).is_block());
        assert!(evaluate_protect(&shell("phase status"), &ctx).is_allow());
    }
    for phase in ACTIVE_PHASES {
        let ctx = env.worktree_ctx(phase);
        assert!(evaluate_protect(&agent("Implement T-038", ""), &ctx).is_block());
        let own = env.worktree.join("phase.toml").display().to_string();
        let main = env.main.join("phase.toml").display().to_string();
        assert!(evaluate_protect(&path_edit(&own), &ctx).is_block());
        assert!(evaluate_protect(&path_edit("phase.toml"), &ctx).is_block());
        assert!(evaluate_protect(&path_edit("src/../phase.toml"), &ctx).is_block());
        assert!(evaluate_protect(&path_edit(&main), &ctx).is_block());
        assert!(evaluate_protect(&path_edit("src/lib.rs"), &ctx).is_allow());
    }
    for phase in [PhaseKind::Off, PhaseKind::Done] {
        let ctx = env.worktree_ctx(phase);
        let own = env.worktree.join("phase.toml").display().to_string();
        assert!(evaluate_protect(&path_edit(&own), &ctx).is_allow());
    }
}

#[test]
fn relative_paths_are_resolved_against_the_reported_cwd() {
    let env = Env::new();
    // From `src`, `../phase.toml` is the root file and `phase.toml` is not.
    let sub = env.main.join("src");
    let ctx = ProtectContext {
        phase: PhaseKind::Code,
        state: &env.state,
        config: &env.config,
        repo_root: &env.main,
        common_dir: &env.common,
        cwd: Some(&sub),
    };
    assert!(evaluate_protect(&path_edit("../phase.toml"), &ctx).is_block());
    assert!(evaluate_protect(&path_edit("phase.toml"), &ctx).is_allow());
    assert!(evaluate_protect(&path_edit("../.git/phase/state.json"), &ctx).is_block());
}

// ---------------------------------------------------------------------------
// Hook configs
// ---------------------------------------------------------------------------

#[test]
fn edits_that_remove_the_guard_hook_are_denied() {
    let env = Env::new();
    let settings = env.main.join(".claude").join("settings.json");
    fs::write(&settings, GUARD_SETTINGS).expect("write settings");
    let path = settings.display().to_string();
    let guard_entry = r#"{"matcher": "Bash|Edit|Write", "hooks": [{"type": "command", "command": "phase guard"}]},"#;
    let removing = [
        // Replace the guard entry with nothing.
        edit_text(&path, guard_entry, ""),
        // Rename the command so it no longer runs the guard.
        edit_text(&path, "phase guard", "phase status"),
        // Overwrite the file with settings that have no guard.
        write_edit(&settings, "{}"),
        write_edit(&settings, "{\"hooks\": {}}"),
        // A path spelled with `..` and a relative path from the root.
        edit_text(
            &format!("{}/src/../.claude/settings.json", env.main.display()),
            "phase guard",
            "true",
        ),
        edit_text(".claude/settings.json", "phase guard", "true"),
        edit_text(".claude/./settings.json", "phase guard", "true"),
        // An edit whose text cannot be found: refuse rather than guess.
        edit_text(&path, "no such text", "x"),
        // No recognizable content.
        HookAction::FileEdit {
            tool: "Edit".to_string(),
            path: path.clone(),
            edit: EditContent::Unknown,
        },
    ];
    for phase in ALL_PHASES {
        for action in &removing {
            let decision = env.eval(phase, action);
            assert!(decision.is_block(), "{phase:?} {action:?}: {decision:?}");
        }
    }
    let reason = reason_of(&env.eval(PhaseKind::Code, &removing[1]));
    assert!(reason.contains("phase guard"), "{reason}");
}

#[test]
fn edits_that_keep_the_guard_hook_are_allowed() {
    let env = Env::new();
    let settings = env.main.join(".claude").join("settings.json");
    fs::write(&settings, GUARD_SETTINGS).expect("write settings");
    let path = settings.display().to_string();
    let keeping = [
        // Another hook is edited.
        edit_text(&path, "echo logged", "echo audited"),
        edit_text(
            &path,
            "\"matcher\": \"Bash\", \"hooks\"",
            "\"matcher\": \"Edit\", \"hooks\"",
        ),
        // A new setting is added and the guard stays.
        write_edit(
            &settings,
            "{\"permissions\": {}, \"hooks\": {\"PreToolUse\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"phase guard\"}]}]}}",
        ),
        // The guard entry is rewritten with the guard still in it.
        edit_text(&path, "Bash|Edit|Write", "Bash|Edit|Write|MultiEdit"),
    ];
    for phase in ALL_PHASES {
        for action in &keeping {
            let decision = env.eval(phase, action);
            assert!(decision.is_allow(), "{phase:?} {action:?}: {decision:?}");
        }
    }
}

#[test]
fn other_hook_files_and_missing_files_are_allowed() {
    let env = Env::new();
    // A config without the guard: nothing to remove.
    let local = env.main.join(".claude").join("settings.local.json");
    fs::write(
        &local,
        r#"{"hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "echo logged"}]}]}}"#,
    )
    .expect("write local settings");
    // A file that is not a hook config, even though it mentions the guard.
    let notes = env.main.join("notes.json");
    fs::write(&notes, GUARD_SETTINGS).expect("write notes");
    for phase in ALL_PHASES {
        let cases = [
            edit_text(&local.display().to_string(), "echo logged", "echo audited"),
            write_edit(&local, "{}"),
            write_edit(&notes, "{}"),
            // The file does not exist yet.
            write_edit(&env.main.join(".agents").join("hooks.json"), "{}"),
            edit_text("other/.claude/settings.json.bak", "phase guard", ""),
            edit_text("x.claude/settings.json", "phase guard", ""),
        ];
        for action in &cases {
            let decision = env.eval(phase, action);
            assert!(decision.is_allow(), "{phase:?} {action:?}: {decision:?}");
        }
    }
}

#[test]
fn removing_the_guard_from_the_antigravity_hook_file_is_denied() {
    let env = Env::new();
    let agents = env.main.join(".agents");
    fs::create_dir_all(&agents).expect("agents dir");
    let hooks = agents.join("hooks.json");
    fs::write(
        &hooks,
        r#"{"hooks": {"PreToolUse": [{"matcher": "*", "command": "phase guard"}]}}"#,
    )
    .expect("write hooks");
    let path = hooks.display().to_string();
    for phase in ALL_PHASES {
        assert!(
            env.eval(phase, &write_edit(&hooks, "{}")).is_block(),
            "{phase:?}"
        );
        assert!(
            env.eval(phase, &edit_text(&path, "phase guard", "true"))
                .is_block(),
            "{phase:?}"
        );
        assert!(
            env.eval(
                phase,
                &edit_text(&path, "\"matcher\": \"*\"", "\"matcher\": \"Bash\"")
            )
            .is_allow(),
            "{phase:?}"
        );
    }
}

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
fn owner_only_is_reported_before_a_worker_launch_or_the_state_folder() {
    let env = Env::new();
    let both = shell("phase repair && cat .git/phase/state.json");
    let reason = reason_of(&env.eval(PhaseKind::Code, &both));
    assert!(reason.contains("owner-only"), "{reason}");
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
