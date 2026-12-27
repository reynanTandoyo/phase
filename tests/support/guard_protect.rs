//! Shared helpers of the `guard_protect_*` tests.

#![allow(dead_code)]

use phase::config::CompiledConfig;
use phase::git::normalize_path;
use phase::guard::parse::{EditContent, HookAction};
use phase::guard::protect::{Decision, ProtectContext, evaluate_protect};
use phase::state::{CycleState, PhaseKind};
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

pub const ALL_PHASES: [PhaseKind; 6] = [
    PhaseKind::Off,
    PhaseKind::Code,
    PhaseKind::Test,
    PhaseKind::Build,
    PhaseKind::LiveTest,
    PhaseKind::Done,
];

pub const ACTIVE_PHASES: [PhaseKind; 4] = [
    PhaseKind::Code,
    PhaseKind::Test,
    PhaseKind::Build,
    PhaseKind::LiveTest,
];

/// A guard hook entry next to another hook, as `phase hooks install` writes it.
pub const GUARD_SETTINGS: &str = r#"{
  "hooks": {
    "PreToolUse": [
      {"matcher": "Bash|Edit|Write", "hooks": [{"type": "command", "command": "phase guard"}]},
      {"matcher": "Bash", "hooks": [{"type": "command", "command": "echo logged"}]}
    ]
  }
}"#;

/// A repository on disk: a main checkout with its `.git` folder, and a linked
/// worktree next to it that shares the common dir.
pub struct Env {
    pub _tmp: TempDir,
    pub main: PathBuf,
    pub worktree: PathBuf,
    pub common: PathBuf,
    pub config: CompiledConfig,
    pub state: CycleState,
}

impl Env {
    pub fn new() -> Self {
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
    pub fn ctx(&self, phase: PhaseKind) -> ProtectContext<'_> {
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
    pub fn worktree_ctx(&self, phase: PhaseKind) -> ProtectContext<'_> {
        ProtectContext {
            phase,
            state: &self.state,
            config: &self.config,
            repo_root: &self.worktree,
            common_dir: &self.common,
            cwd: Some(&self.worktree),
        }
    }

    pub fn eval(&self, phase: PhaseKind, action: &HookAction) -> Decision {
        evaluate_protect(action, &self.ctx(phase))
    }
}

/// A cycle with some open tasks; the highest task at its start was T-200.
pub fn cycle_state() -> CycleState {
    CycleState {
        open_at_start: ["T-002", "T-007", "T-009", "T-012", "T-038", "T-123"]
            .map(String::from)
            .to_vec(),
        start_max_task_id: Some(200),
        ..CycleState::default()
    }
}

pub fn shell(command: &str) -> HookAction {
    HookAction::ShellCommand {
        tool: "Bash".to_string(),
        command: command.to_string(),
    }
}

pub fn agent(prompt: &str, description: &str) -> HookAction {
    HookAction::SpawnSubagent {
        tool: "Agent".to_string(),
        prompt: prompt.to_string(),
        description: description.to_string(),
        subagent_type: None,
        model: None,
        effort: None,
    }
}

pub fn write_edit(path: &Path, content: &str) -> HookAction {
    HookAction::FileEdit {
        tool: "Write".to_string(),
        path: path.to_string_lossy().into_owned(),
        edit: EditContent::Write {
            content: content.to_string(),
        },
    }
}

pub fn edit_text(path: &str, old: &str, new: &str) -> HookAction {
    HookAction::FileEdit {
        tool: "Edit".to_string(),
        path: path.to_string(),
        edit: EditContent::Replace {
            old: old.to_string(),
            new: new.to_string(),
        },
    }
}

pub fn path_edit(path: &str) -> HookAction {
    edit_text(path, "a", "b")
}

pub fn reason_of(decision: &Decision) -> String {
    match decision {
        Decision::Block { reason, hint } => format!("{reason} | {hint}"),
        Decision::Allow => String::new(),
    }
}

/// Checks a table of `(input, blocked)` shell commands in `phases`.
pub fn check_shell_table_in(env: &Env, phases: &[PhaseKind], cases: &[(&str, bool)]) {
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
