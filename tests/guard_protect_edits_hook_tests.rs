#[path = "support/guard_protect.rs"]
mod support;

use phase::guard::parse::{EditContent, HookAction};
use phase::guard::protect::{ProtectContext, evaluate_protect};
use phase::state::PhaseKind;
use std::fs;
use support::*;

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
        // Former owner-only commands are allowed from a worktree too.
        assert!(evaluate_protect(&shell("phase off"), &ctx).is_allow());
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
