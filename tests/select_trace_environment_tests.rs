//! Tests for the trace model of traced test selection (T-198): merging trace

#[path = "support/select_trace.rs"]
mod support;

use phase::select::trace::{
    ENV_VALUE_HASH_LEN, changed_env_vars_for, env_digest, env_digest_for, env_snapshot,
    env_snapshot_for, env_value_hash, is_run_variable, is_session_variable, session_env_names_in,
};
use std::collections::BTreeMap;
use std::ffi::OsString;

// ---- environment -------------------------------------------------------

#[test]
fn env_digest_sorts_pairs_and_leaves_out_run_variables() {
    let base = env_digest([("PATH", "C:\\bin"), ("LANG", "en")]);
    assert_eq!(base.len(), 64);
    assert_eq!(base, env_digest([("LANG", "en"), ("PATH", "C:\\bin")]));
    assert_eq!(
        base,
        env_digest([
            ("LANG", "en"),
            ("PHASE_CHANGED_FILES", "a.rs"),
            ("phase_step", "test"),
            ("=C:", "C:\\Repo"),
            ("PATH", "C:\\bin"),
        ])
    );
    assert_ne!(base, env_digest([("PATH", "C:\\bin"), ("LANG", "de")]));
    assert_ne!(base, env_digest([("PATH", "C:\\bin")]));
    assert_ne!(
        base,
        env_digest([("PATH", "C:\\bin"), ("LANG", "en"), ("PYTHONPATH", "x")])
    );
    // A name with `=` cannot exist, so `A=B` + `C` cannot collide with
    // `A` + `B=C`: it is left out.
    assert_eq!(
        env_digest([("A=B", "C")]),
        env_digest(Vec::<(&str, &str)>::new())
    );
    assert_ne!(env_digest([("A", "B=C")]), env_digest([("A=B", "C")]));

    assert!(is_run_variable("PHASE_CHANGED_FILES"));
    assert!(is_run_variable("Phase_x"));
    assert!(!is_run_variable("PHASER"));
    assert!(!is_run_variable("MY_PHASE_X"));
}

#[test]
fn session_variables_of_every_group_are_left_out_case_insensitively() {
    let base = env_digest([("PATH", r"C:\bin"), ("LANG", "en")]);

    // One or more representatives for every exact name and prefix in the
    // built-in session/terminal/agent list, including mixed case.
    let session_vars = [
        ("CLAUDE_CODE_SESSION_ID", "s1"),
        ("claude_pid", "1234"),
        ("CLAUDECODE", "1"),
        ("claudecode", "2"),
        ("AI_AGENT", "claude"),
        ("ai_agent", "antigravity"),
        ("ORCA_AGENT_SESSION_ID", "o1"),
        ("orca_worktree", "wt-1"),
        ("ANTIGRAVITY_SESSION_ID", "ag1"),
        ("antigravity_mode", "xhigh"),
        ("GEMINI_CLI", "1"),
        ("GEMINI_CLI_SESSION_ID", "g1"),
        ("gemini_cli_token", "tok"),
        ("CODEX_THREAD_ID", "c1"),
        ("codex_session", "c2"),
        ("TODO_AGENT", "phase-T-340-antigravity"),
        ("todo_session", "ts1"),
        ("DOSSIER_AGENT", "phase-T-340-antigravity"),
        ("SHLVL", "3"),
        ("shlvl", "4"),
        ("PWD", "/repo"),
        ("OLDPWD", "/prev"),
        ("_", "/usr/bin/phase"),
        ("PROMPT", "$P$G"),
        ("SHELL", "C:/Program Files/Git/bin/bash.exe"),
        ("Shell", "C:/Program Files/Git/usr/bin/bash.exe"),
        ("EXEPATH", r"C:\Program Files\Git"),
        ("MSYSTEM", "MINGW64"),
        ("PLINK_PROTOCOL", "ssh"),
        ("TERM", "xterm"),
        ("COLORTERM", "truecolor"),
        ("GIT_ASKPASS", "askpass"),
        ("SSH_ASKPASS", "askpass"),
        ("GCM_INTERACTIVE", "never"),
        ("GIT_TERMINAL_PROMPT", "0"),
        ("POWERSHELL_DISTRIBUTION_CHANNEL", "MSI"),
        ("powershell_telemetry_optout", "1"),
        ("!EXITCODE", "00000000"),
        ("EFC_12345", "1"),
        ("efc_pipe", "p"),
        ("CHROME_CRASHPAD_PIPE_NAME", r"\\.\pipe\crashpad_1"),
        ("WT_SESSION", "wt-guid-1"),
        ("WT_PROFILE_ID", "wt-prof-1"),
        ("TERM_SESSION_ID", "term-1"),
        ("VSCODE_IPC_HOOK_CLI", "/tmp/vscode.sock"),
        ("vscode_git_ipc_handle", "/tmp/git.sock"),
        ("SESSIONNAME", "Console"),
        ("FPS_BROWSER_APP_PROFILE_STRING", "Internet Explorer"),
        ("fps_browser_user_profile_string", "Default"),
        ("PHASE_TEST_ALL", "1"),
        ("phase_test_selection_path", "C:/marks"),
    ];

    for (name, _) in session_vars {
        assert!(is_session_variable(name), "{name} should be a session var");
    }

    // Adding all session variables with one set of values, or changing every
    // single value, keeps the digest identical to the base environment.
    let mut with_first = vec![("PATH", r"C:\bin"), ("LANG", "en")];
    with_first.extend(session_vars);
    assert_eq!(env_digest(with_first), base);

    let mut with_second: Vec<(&str, String)> =
        vec![("PATH", r"C:\bin".to_string()), ("LANG", "en".to_string())];
    for (name, val) in session_vars {
        with_second.push((name, format!("{val}-changed")));
    }
    assert_eq!(env_digest(with_second), base);

    // Non-matching neighbours and PHASE_* are NOT session variables.
    let non_session = [
        "CLAUDE",
        "CLAUDECODE_EXTRA",
        "MY_AI_AGENT",
        "ORCA",
        "ANTIGRAVITY",
        "GEMINI_API_KEY",
        "CODEX",
        "TODO_FILE",
        "DOSSIER_DIR",
        "MY_PWD",
        "_EXTRA",
        "SHELL_X",
        "TERMINFO",
        "HOME",
        "EFC",
        "VSCODE",
        "FPS_BROWSER",
        "PATH",
        "JAVA_HOME",
        "PHASE_CHANGED_FILES",
        "PHASE_QUEUE_TOKEN",
    ];
    for name in non_session {
        assert!(
            !is_session_variable(name),
            "{name} must not be treated as a session var"
        );
    }
    for name in ["GEMINI_API_KEY", "TODO_FILE", "JAVA_HOME"] {
        assert_ne!(
            env_digest([("PATH", r"C:\bin"), ("LANG", "en"), (name, "v1")]),
            base,
            "{name} must affect env_digest"
        );
    }

    // `session_env_names_in` preserves exact OS spelling and keeps `PHASE_*`.
    let input_names = [
        "PATH",
        "PHASE_CHANGED_FILES",
        "PHASE_QUEUE_TOKEN",
        "Claude_Pid",
        "ORCA_AGENT_SESSION_ID",
        "wt_session",
        "GEMINI_API_KEY",
    ]
    .map(OsString::from);
    let stripped = session_env_names_in(input_names);
    assert_eq!(
        stripped,
        ["Claude_Pid", "ORCA_AGENT_SESSION_ID", "wt_session"].map(OsString::from)
    );
}

#[test]
fn env_digest_leaves_out_home_only_when_it_is_the_user_folder() {
    let profile = ("USERPROFILE", r"C:\Users\me");
    let base = env_digest_for([profile], true);
    for home in [
        r"C:\Users\me",
        "C:/Users/me",
        "c:/users/ME/",
        r"C:\Users\me\",
    ] {
        assert_eq!(
            env_digest_for([profile, ("HOME", home)], true),
            base,
            "{home}"
        );
        assert_eq!(
            env_digest_for([("Home", home), profile], true),
            base,
            "{home}"
        );
    }
    for home in [r"C:\Users\other", "C:/Users/me/sub", "/c/Users/me", ""] {
        assert_ne!(
            env_digest_for([profile, ("HOME", home)], true),
            base,
            "{home}"
        );
    }
    // Without USERPROFILE, HOME is an input.
    assert_ne!(
        env_digest_for([("HOME", "/home/me")], false),
        env_digest_for(Vec::<(&str, &str)>::new(), false)
    );
}

#[test]
fn env_digest_compares_names_without_case_on_windows_and_with_case_on_unix() {
    let win_mixed = env_snapshot_for([("Path", r"C:\bin"), ("ComSpec", r"C:\cmd.exe")], true);
    let win_upper = env_snapshot_for([("PATH", r"C:\bin"), ("COMSPEC", r"C:\cmd.exe")], true);
    assert_eq!(win_mixed.digest, win_upper.digest);
    assert_eq!(win_mixed.vars, win_upper.vars);
    assert!(win_mixed.vars.contains_key("PATH"));
    assert!(win_mixed.vars.contains_key("COMSPEC"));

    assert_ne!(
        env_digest_for([("Path", "/bin")], false),
        env_digest_for([("PATH", "/bin")], false)
    );

    if cfg!(windows) {
        assert_eq!(
            env_digest([("Path", r"C:\bin")]),
            env_digest([("PATH", r"C:\bin")])
        );
    }
}

#[test]
fn env_snapshot_hashes_values_and_changed_env_vars_diffs_sorted() {
    let secret = "super-secret-value-12345";
    let snap1 = env_snapshot([
        ("PATH", "/usr/bin"),
        ("SECRET_TOKEN", secret),
        ("REMOVED_VAR", "gone"),
    ]);
    let hashed = snap1.vars.get("SECRET_TOKEN").expect("SECRET_TOKEN entry");
    assert_eq!(hashed.len(), ENV_VALUE_HASH_LEN);
    assert!(hashed.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(hashed, &env_value_hash(secret));
    assert!(!hashed.contains("secret"));

    let snap2 = env_snapshot([
        ("PATH", "/usr/local/bin"),
        ("SECRET_TOKEN", secret),
        ("ADDED_VAR", "new"),
    ]);
    assert_eq!(
        changed_env_vars_for(&snap1.vars, &snap2.vars, false),
        vec!["ADDED_VAR", "PATH", "REMOVED_VAR"]
    );

    // Case-insensitive diff on Windows treats Path and PATH as one variable.
    let old_mixed = BTreeMap::from([
        ("Path".to_string(), env_value_hash(r"C:\a")),
        ("Lang".to_string(), env_value_hash("en")),
    ]);
    let new_upper = BTreeMap::from([
        ("PATH".to_string(), env_value_hash(r"C:\b")),
        ("LANG".to_string(), env_value_hash("en")),
    ]);
    assert_eq!(
        changed_env_vars_for(&old_mixed, &new_upper, true),
        vec!["PATH"]
    );
    assert_eq!(
        changed_env_vars_for(&old_mixed, &new_upper, false),
        vec!["LANG", "Lang", "PATH", "Path"]
    );
}

#[test]
fn agent_tool_and_terminal_variables_are_left_out() {
    let base = env_digest([("PATH", r"C:\bin"), ("LANG", "en")]);
    let names = [
        "AGY_UNIFIED_LOGIN",
        "agy_unified_login",
        "GIT_EDITOR",
        "git_editor",
        "COREPACK_ENABLE_AUTO_PIN",
        "corepack_enable_auto_pin",
        "BUN_ENABLE_CRASH_REPORTING",
        "bun_enable_crash_reporting",
        "NoDefaultCurrentDirectoryInExePath",
        "nodefaultcurrentdirectoryinexepath",
    ];

    for name in names {
        assert!(is_session_variable(name), "{name} should be a session var");
        assert_eq!(
            env_digest([("PATH", r"C:\bin"), ("LANG", "en"), (name, "1")]),
            base,
            "{name} should not affect env_digest"
        );
    }

    for name in ["AGYX", "GIT_EDITOR_X"] {
        assert!(
            !is_session_variable(name),
            "{name} must not be treated as a session var"
        );
    }
}
