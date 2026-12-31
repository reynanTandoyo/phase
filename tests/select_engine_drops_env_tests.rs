//! Tests for the selection engine of `phase test-changed` (T-178): unit

#[path = "support/select_engine.rs"]
mod support;

use phase::select::Deps;
use phase::select::engine::{Reason, TraceContext, select_traced};
use phase::select::store::PassStore;
use phase::select::trace::{env_snapshot, env_snapshot_for};
use std::fs;
use support::*;

#[test]
fn traced_changed_session_variables_select_nothing() {
    let (repo_dir, _outside_dir, outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let unit = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let projects = vec![py_project("", vec![unit.clone()], &[])];

    let snap1 = env_snapshot([
        ("PATH", "/usr/bin"),
        ("MODE", "test"),
        ("CLAUDE_CODE_SESSION_ID", "s1"),
        ("CLAUDECODE", "1"),
        ("AI_AGENT", "claude"),
        ("ORCA_AGENT_SESSION_ID", "o1"),
        ("ANTIGRAVITY_SESSION", "ag1"),
        ("GEMINI_CLI_SESSION_ID", "g1"),
        ("CODEX_SESSION", "c1"),
        ("TODO_AGENT", "a1"),
        ("TODO_SESSION", "ts1"),
        ("DOSSIER_AGENT", "d1"),
        ("SHLVL", "1"),
        ("PWD", "/one"),
        ("OLDPWD", "/zero"),
        ("_", "/bin/a"),
        ("EFC_1", "1"),
        ("CHROME_CRASHPAD_PIPE_NAME", "pipe-1"),
        ("WT_SESSION", "wt-1"),
        ("WT_PROFILE_ID", "prof-1"),
        ("TERM_SESSION_ID", "term-1"),
        ("VSCODE_IPC_HOOK", "/tmp/1"),
        ("SESSIONNAME", "Console"),
        ("FPS_BROWSER_APP_PROFILE_STRING", "IE1"),
    ]);
    let snap2 = env_snapshot([
        ("PATH", "/usr/bin"),
        ("MODE", "test"),
        ("claude_code_session_id", "s2"),
        ("CLAUDECODE", "2"),
        ("ai_agent", "codex"),
        ("ORCA_WORKTREE", "wt-2"),
        ("antigravity_mode", "xhigh"),
        ("GEMINI_CLI", "2"),
        ("codex_thread_id", "c2"),
        ("todo_agent", "a2"),
        ("TODO_SESSION", "ts2"),
        ("dossier_agent", "d2"),
        ("SHLVL", "5"),
        ("PWD", "/two"),
        ("OLDPWD", "/one"),
        ("_", "/bin/b"),
        ("EFC_999", "9"),
        ("chrome_crashpad_pipe_name", "pipe-2"),
        ("wt_session", "wt-2"),
        ("WT_PROFILE_ID", "prof-2"),
        ("TERM_SESSION_ID", "term-2"),
        ("VSCODE_GIT_ASKPASS", "/tmp/2"),
        ("sessionname", "RDP-Tcp#1"),
        ("FPS_BROWSER_USER_PROFILE_STRING", "Default2"),
    ]);

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    store.record_env(&snap1);
    let (uni, _) = record_traced_py_pass(
        root,
        &outside_file,
        &projects[0],
        &unit,
        &snap1.digest,
        &mut store,
    );

    let sel = select_traced(
        &projects,
        &uni,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::with_env(root, &snap2),
        &[],
        &[],
    )
    .unwrap();
    assert!(sel.selected.is_empty(), "{:?}", sel.selected);
    assert_eq!(sel.skipped_ids(), vec!["python:tests/test_a.py"]);
}

#[test]
fn traced_path_and_uppercase_path_are_the_same_on_windows() {
    let (repo_dir, _outside_dir, outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let unit = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let projects = vec![py_project("", vec![unit.clone()], &[])];

    let snap1 = env_snapshot_for([("Path", r"C:\Windows;C:\bin"), ("Mode", "test")], true);
    let snap2 = env_snapshot_for([("PATH", r"C:\Windows;C:\bin"), ("MODE", "test")], true);

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    store.record_env(&snap1);
    let (uni, _) = record_traced_py_pass(
        root,
        &outside_file,
        &projects[0],
        &unit,
        &snap1.digest,
        &mut store,
    );

    let sel = select_traced(
        &projects,
        &uni,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::with_env(root, &snap2),
        &[],
        &[],
    )
    .unwrap();
    assert!(sel.selected.is_empty(), "{:?}", sel.selected);
    assert_eq!(sel.skipped_ids(), vec!["python:tests/test_a.py"]);
}

#[test]
fn traced_changed_env_names_changed_vars_up_to_five_and_counts_others() {
    let (repo_dir, _outside_dir, outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let unit = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let projects = vec![py_project("", vec![unit.clone()], &[])];

    let snap1 = env_snapshot([
        ("PATH", "/bin"),
        ("JAVA_HOME", "/jdk-17"),
        ("VAR_A", "1"),
        ("VAR_B", "1"),
        ("VAR_C", "1"),
        ("VAR_D", "1"),
        ("VAR_E", "1"),
        ("VAR_F", "1"),
        ("VAR_G", "1"),
    ]);
    let store_dir = tempfile::tempdir().unwrap();
    let mut store = store_in(store_dir.path());
    store.record_env(&snap1);
    let (uni, _) = record_traced_py_pass(
        root,
        &outside_file,
        &projects[0],
        &unit,
        &snap1.digest,
        &mut store,
    );

    // Single variable (PATH) changed.
    let snap_path = env_snapshot([
        ("PATH", "/usr/local/bin"),
        ("JAVA_HOME", "/jdk-17"),
        ("VAR_A", "1"),
        ("VAR_B", "1"),
        ("VAR_C", "1"),
        ("VAR_D", "1"),
        ("VAR_E", "1"),
        ("VAR_F", "1"),
        ("VAR_G", "1"),
    ]);
    let sel = select_traced(
        &projects,
        &uni,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::with_env(root, &snap_path),
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(
        sel.selected[0].reason,
        Reason::EnvChanged {
            vars: vec!["PATH".to_string()],
            more: 0,
        }
    );
    assert_eq!(
        sel.selected[0].reason.to_string(),
        "environment changed: PATH"
    );

    // Two variables changed.
    let snap_two = env_snapshot([
        ("PATH", "/usr/local/bin"),
        ("JAVA_HOME", "/jdk-21"),
        ("VAR_A", "1"),
        ("VAR_B", "1"),
        ("VAR_C", "1"),
        ("VAR_D", "1"),
        ("VAR_E", "1"),
        ("VAR_F", "1"),
        ("VAR_G", "1"),
    ]);
    let sel_two = select_traced(
        &projects,
        &uni,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::with_env(root, &snap_two),
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(
        sel_two.selected[0].reason.to_string(),
        "environment changed: JAVA_HOME, PATH"
    );

    // Seven variables changed (modified, removed, added): first 5 named + "and 2 more".
    let snap_many = env_snapshot([
        ("PATH", "/bin"),
        ("JAVA_HOME", "/jdk-17"),
        ("VAR_A", "2"),
        ("VAR_B", "2"),
        ("VAR_C", "2"),
        ("VAR_D", "2"),
        ("VAR_E", "2"),
        ("VAR_F", "2"),
        // VAR_G removed, VAR_H added -> 8? keep VAR_G unchanged so 7 total.
        ("VAR_G", "1"),
        ("VAR_H", "new"),
    ]);
    let sel_many = select_traced(
        &projects,
        &uni,
        &ignore(),
        &[],
        &store,
        false,
        TraceContext::with_env(root, &snap_many),
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(
        sel_many.selected[0].reason,
        Reason::EnvChanged {
            vars: vec![
                "VAR_A".to_string(),
                "VAR_B".to_string(),
                "VAR_C".to_string(),
                "VAR_D".to_string(),
                "VAR_E".to_string(),
            ],
            more: 2,
        }
    );
    assert_eq!(
        sel_many.selected[0].reason.to_string(),
        "environment changed: VAR_A, VAR_B, VAR_C, VAR_D, VAR_E, and 2 more"
    );
}

#[test]
fn pass_store_keeps_env_hashes_once_per_digest_drops_unused_and_only_path_as_text() {
    let (repo_dir, _outside_dir, outside_file) = init_traced_repo();
    let root = repo_dir.path();
    let unit_a = py_unit(
        "python:tests/test_a.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let unit_b = py_unit(
        "python:tests/test_b.py",
        "",
        "tests/test_a.py",
        Deps::Global,
    );
    let project = py_project("", vec![unit_a.clone(), unit_b.clone()], &[]);

    let secret_val = "top-secret-api-token-never-save-me";
    let snap_with = |path| {
        env_snapshot([
            ("PATH", path),
            ("SECRET_KEY", secret_val),
            ("TOOLS_PATH", "/hashed/folder"),
        ])
    };
    let snap1 = snap_with("/custom/bin");
    let snap2 = snap_with("/other/bin");

    let store_dir = tempfile::tempdir().unwrap();
    let mut store = PassStore::load(store_dir.path()).unwrap();
    store.record_env(&snap1);
    record_traced_py_pass(
        root,
        &outside_file,
        &project,
        &unit_a,
        &snap1.digest,
        &mut store,
    );
    record_traced_py_pass(
        root,
        &outside_file,
        &project,
        &unit_b,
        &snap1.digest,
        &mut store,
    );
    store.save().unwrap();

    // Stored once for the shared digest, and only PATH is on disk as text (DEC-102).
    let raw = fs::read_to_string(store.path()).unwrap();
    assert!(raw.contains("SECRET_KEY"), "{raw}");
    assert!(
        !raw.contains(secret_val),
        "raw env value leaked into store: {raw}"
    );
    assert!(
        !raw.contains("/hashed/folder"),
        "raw env value leaked into store: {raw}"
    );
    assert_eq!(raw.matches("/custom/bin").count(), 1, "{raw}");

    let loaded = PassStore::load(store_dir.path()).unwrap();
    assert_eq!(loaded.envs().len(), 1);
    assert_eq!(loaded.env(&snap1.digest), Some(&snap1.vars));
    assert_eq!(loaded.env_path(&snap1.digest), Some("/custom/bin"));

    // One unit moves to snap2: both digests stay because unit_a still uses snap1.
    let mut store = loaded;
    store.record_env(&snap2);
    record_traced_py_pass(
        root,
        &outside_file,
        &project,
        &unit_b,
        &snap2.digest,
        &mut store,
    );
    store.save().unwrap();
    let loaded = PassStore::load(store_dir.path()).unwrap();
    assert_eq!(loaded.envs().len(), 2);

    // unit_a fails: snap1 is no longer used by any record and is dropped.
    let mut store = loaded;
    store.record_fail(&unit_a.id);
    store.save().unwrap();
    let loaded = PassStore::load(store_dir.path()).unwrap();
    assert_eq!(loaded.envs().len(), 1);
    assert!(loaded.env(&snap1.digest).is_none());
    assert!(loaded.env_path(&snap1.digest).is_none());
    assert_eq!(loaded.env_path(&snap2.digest), Some("/other/bin"));
    assert_eq!(loaded.env(&snap2.digest), Some(&snap2.vars));
}
