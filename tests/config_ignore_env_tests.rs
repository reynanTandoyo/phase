//! Tests for `[test_select] ignore_env` (T-497, DEC-102): parsing,
//! classification, environment digest and stripping from tests and builds.

#[path = "support/config.rs"]
mod config_support;
#[path = "support/fake_program.rs"]
mod fake_program;
#[path = "support/new_repo.rs"]
mod new_repo;

use config_support::*;
use new_repo::new_repo;
use phase::accepted::{ChangeKind, classify};
use phase::cmd::init::render_config;
use phase::config::PhaseConfig;
use phase::presets::StackPreset;
use phase::select::trace::{
    env_digest_for, env_snapshot_for, is_session_variable, session_env_names_in, with_ignore_env,
};
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, content).expect("write file");
}

// ------------------------------------------------------------ parser

#[test]
fn ignore_env_defaults_to_empty_and_accepts_names_and_trailing_star() {
    assert!(ok(MINIMAL).test_select_ignore_env().is_empty());
    assert!(PhaseConfig::default().test_select.ignore_env.is_empty());

    let config = ok(&format!(
        "{MINIMAL}[test_select]\nignore_env = [\n  \"MY_TOOL_ID\",\n  \"MY_TOOL_*\",\n  \"_INTERNAL\",\n  \"V2_TOKEN\",\n  \"PATHEXT\",\n  \"PATH_*\",\n  \"NoDefaultCurrentDirectoryInExePath\",\n]\n"
    ));
    assert_eq!(
        config.test_select_ignore_env(),
        &strings(&[
            "MY_TOOL_ID",
            "MY_TOOL_*",
            "_INTERNAL",
            "V2_TOKEN",
            "PATHEXT",
            "PATH_*",
            "NoDefaultCurrentDirectoryInExePath",
        ])
    );
}

#[test]
fn ignore_env_rejects_empty_star_only_invalid_names_and_path() {
    let invalid_entries = [
        "", "   ", "*", "**", "FOO**", "*FOO", "FOO*BAR", "FOO=1", "FOO BAR", "FOO-BAR", "FOO?BAR",
        "1FOO", " FOO", "PATH", "path", "Path", "PATH*", "PAT*", "PA*", "P*",
    ];
    for entry in invalid_entries {
        let toml = format!("{MINIMAL}[test_select]\nignore_env = [\"{entry}\"]\n");
        let message = failure(&toml);
        assert!(
            message.contains("ignore_env"),
            "expected ignore_env in error for {entry:?}: {message}"
        );
        assert!(
            message.contains("line 3"),
            "expected line 3 in error for {entry:?}: {message}"
        );
    }
}

#[test]
fn init_template_documents_ignore_env_and_uncomments_cleanly() {
    let text = render_config(&[StackPreset::Rust]);
    assert!(text.contains("# ignore_env = "), "{text}");

    let uncommented = text
        .replace("live_check_cmd = \"\"", "live_check_cmd = \"true\"")
        .replace("# [test_select]", "[test_select]")
        .replace("# ignore_env = ", "ignore_env = ");
    let config = PhaseConfig::from_toml(&uncommented, "phase.toml")
        .expect("uncommented ignore_env example should parse");
    assert!(!config.test_select.ignore_env.is_empty());
}

// ------------------------------------------------------------ classification

#[test]
fn classify_ignore_env_added_loosens_and_removed_is_neutral() {
    let base = PhaseConfig::default();
    let mut added = base.clone();
    added.test_select.ignore_env.push("MY_TOOL_*".to_string());

    let changes = classify(&base, &added);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].key, "test_select.ignore_env");
    assert_eq!(changes[0].kind, ChangeKind::Loosening);

    let removed = classify(&added, &base);
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].key, "test_select.ignore_env");
    assert_eq!(removed[0].kind, ChangeKind::Neutral);
}

// ------------------------------------------------------------ digest & names

#[test]
fn ignore_env_leaves_matching_vars_out_of_digest_and_session_names() {
    assert!(!is_session_variable("CUSTOM_EXACT"));
    assert!(!is_session_variable("CUSTOM_PFX_ONE"));

    {
        let _guard = with_ignore_env(&["CUSTOM_EXACT".to_string(), "CUSTOM_PFX_*".to_string()]);

        assert!(is_session_variable("CUSTOM_EXACT"));
        assert!(is_session_variable("custom_exact"));
        assert!(is_session_variable("CUSTOM_PFX_ONE"));
        assert!(is_session_variable("custom_pfx_two"));
        assert!(!is_session_variable("CUSTOM_EXACT_2"));
        assert!(!is_session_variable("KEEP_ME"));

        let stripped = session_env_names_in([
            OsString::from("Custom_Exact"),
            OsString::from("custom_pfx_a"),
            OsString::from("KEEP_ME"),
        ]);
        assert_eq!(
            stripped,
            vec![
                OsString::from("Custom_Exact"),
                OsString::from("custom_pfx_a"),
            ]
        );

        for windows in [false, true] {
            let first = env_snapshot_for(
                [
                    ("KEEP_ME", "same"),
                    ("CUSTOM_EXACT", "v1"),
                    ("custom_pfx_a", "x1"),
                ],
                windows,
            );
            let second = env_snapshot_for(
                [
                    ("KEEP_ME", "same"),
                    ("custom_exact", "v2"),
                    ("CUSTOM_PFX_A", "x2"),
                    ("CUSTOM_PFX_B", "y2"),
                ],
                windows,
            );
            let different = env_digest_for(
                [
                    ("KEEP_ME", "changed"),
                    ("CUSTOM_EXACT", "v1"),
                    ("custom_pfx_a", "x1"),
                ],
                windows,
            );

            assert_eq!(first.digest, second.digest);
            assert!(!first.vars.contains_key("CUSTOM_EXACT"));
            assert!(!first.vars.contains_key("custom_pfx_a"));
            assert!(!first.vars.contains_key("CUSTOM_PFX_A"));
            assert!(first.vars.contains_key("KEEP_ME"));
            assert_ne!(first.digest, different);
        }
    }

    assert!(!is_session_variable("CUSTOM_EXACT"));
    assert!(!is_session_variable("CUSTOM_PFX_ONE"));
}

// ------------------------------------------------------------ end-to-end

#[test]
fn subprocess_rust_builds_and_tests_do_not_see_ignore_env_and_skip_when_only_they_change() {
    let queue_dir = TempDir::new().expect("queue tempdir");
    // phase asks todo and dossier whether the repository is set up.
    let tools = TempDir::new().expect("tools tempdir");
    fake_program::install(
        tools.path(),
        &["todo", "dossier"],
        r#"fn main() { println!("{{\"ok\": true, \"data\": {{\"running_version\": \"99.0.0\"}}}}"); }"#,
    );
    let mut folders = vec![tools.path().to_path_buf()];
    folders.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let path = std::env::join_paths(folders).expect("join PATH");
    let dir = TempDir::new().expect("project tempdir");
    let root = dir.path();
    new_repo(
        root,
        &[
            ("user.email", "test@example.com"),
            ("user.name", "Test User"),
        ],
    );

    write(
        root,
        "Cargo.toml",
        "[package]\nname = \"ignoreenv\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(root, ".gitignore", "target/\n");

    let check_fn = r#"fn assert_clean_env(where_from: &str) {
    for name in ["CUSTOM_EXACT", "CUSTOM_PFX_ONE", "CUSTOM_PFX_TWO"] {
        assert!(
            std::env::var_os(name).is_none(),
            "{where_from} unexpectedly saw ignored var {name}={:?}",
            std::env::var_os(name)
        );
    }
    assert_eq!(
        std::env::var("ENVCHECK_KEEP").ok().as_deref(),
        Some("keep-value"),
        "{where_from} lost normal variable"
    );
}
"#;
    write(
        root,
        "build.rs",
        &format!("{check_fn}\nfn main() {{ assert_clean_env(\"build.rs\"); }}\n"),
    );
    write(
        root,
        "src/lib.rs",
        &format!(
            "pub fn ok() -> bool {{ true }}\n\n#[cfg(test)]\nmod tests {{\n    {check_fn}\n    #[test]\n    fn lib_sees_no_ignored_vars() {{ assert_clean_env(\"lib test\"); }}\n}}\n"
        ),
    );
    write(
        root,
        "tests/env_test.rs",
        &format!(
            "{check_fn}\n#[test]\nfn integration_sees_no_ignored_vars() {{ assert_clean_env(\"integration test\"); }}\n"
        ),
    );
    write(
        root,
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\ntracer = \"off\"\nignore_env = [\"CUSTOM_EXACT\", \"CUSTOM_PFX_*\"]\n",
    );

    let lock = Command::new("cargo")
        .arg("generate-lockfile")
        .current_dir(root)
        .output()
        .expect("generate lockfile");
    assert!(lock.status.success());
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial commit"]);

    let run_phase = |extra_args: &[&str], use_second: bool, keep_val: &str| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_phase"));
        cmd.arg("--dir")
            .arg(root)
            .arg("--json")
            .arg("test-changed")
            .args(extra_args)
            .env("PHASE_QUEUE_DIR", queue_dir.path())
            .env_remove("PHASE_QUEUE_TOKEN")
            .env("PATH", &path)
            .env("ENVCHECK_KEEP", keep_val)
            .env("CUSTOM_EXACT", if use_second { "second" } else { "first" })
            .env("CUSTOM_PFX_ONE", if use_second { "b" } else { "a" })
            .stdin(Stdio::null());
        if use_second {
            cmd.env("CUSTOM_PFX_TWO", "extra");
        }
        cmd.output().expect("run phase")
    };

    // Untraced run: build.rs, lib test and integration test never see the ignored vars.
    let untraced = run_phase(&[], false, "keep-value");
    let stdout = String::from_utf8_lossy(&untraced.stdout);
    let stderr = String::from_utf8_lossy(&untraced.stderr);
    assert!(untraced.status.success(), "{stdout}\n{stderr}");

    // Traced run (Windows): changing ignored vars selects nothing; changing a normal var selects it.
    if phase::select::trace::tracer().check().is_ok() {
        write(
            root,
            "build.rs",
            &format!(
                "{check_fn}\n// trigger rebuild under RustBuild::build\nfn main() {{ assert_clean_env(\"build.rs\"); }}\n"
            ),
        );
        write(
            root,
            "phase.toml",
            "live_check_cmd = \"true\"\n\n[test_select]\nignore_env = [\"CUSTOM_EXACT\", \"CUSTOM_PFX_*\"]\n",
        );
        git(root, &["add", "build.rs", "phase.toml"]);
        git(root, &["commit", "-m", "enable tracer"]);

        let first = run_phase(&[], false, "keep-value");
        let stdout = String::from_utf8_lossy(&first.stdout);
        let stderr = String::from_utf8_lossy(&first.stderr);
        assert!(first.status.success(), "{stdout}\n{stderr}");

        // Changing CUSTOM_EXACT, CUSTOM_PFX_ONE and adding CUSTOM_PFX_TWO selects none.
        let second = run_phase(&["--dry-run"], true, "keep-value");
        let second_stdout = String::from_utf8_lossy(&second.stdout);
        let second_stderr = String::from_utf8_lossy(&second.stderr);
        assert!(second.status.success(), "{second_stdout}\n{second_stderr}");
        let skipped_json: serde_json::Value =
            serde_json::from_str(&second_stdout).expect("parse dry-run json");
        let skipped: Vec<&str> = skipped_json["data"]["skipped"]
            .as_array()
            .expect("skipped")
            .iter()
            .filter_map(|item| item["id"].as_str())
            .collect();
        assert!(
            skipped.contains(&"rust:ignoreenv:test:env_test"),
            "env_test should be skipped when only ignore_env vars change: {skipped_json}"
        );
        assert!(
            skipped.contains(&"rust:ignoreenv:lib:tests"),
            "lib:tests should be skipped when only ignore_env vars change: {skipped_json}"
        );

        // Changing a non-ignored variable selects the unit and names it.
        let third = run_phase(&["--dry-run"], true, "changed-value");
        let third_stdout = String::from_utf8_lossy(&third.stdout);
        let third_stderr = String::from_utf8_lossy(&third.stderr);
        assert!(third.status.success(), "{third_stdout}\n{third_stderr}");
        let changed_json: serde_json::Value =
            serde_json::from_str(&third_stdout).expect("parse changed json");
        let reason = changed_json["data"]["selected"]
            .as_array()
            .expect("selected")
            .iter()
            .find(|item| item["id"] == "rust:ignoreenv:test:env_test")
            .and_then(|item| item["reason"].as_str())
            .expect("env_test selected when ENVCHECK_KEEP changes");
        assert_eq!(reason, "environment changed: ENVCHECK_KEEP");
    }
}
