//! Full end-to-end delivery lifecycle and linked-worktree integration test suite (T-028).

#[path = "support/e2e_lifecycle_1.rs"]
mod support1;
#[path = "support/e2e_lifecycle_2.rs"]
mod support2;

use phase::error::{EXIT_OK, EXIT_REFUSED};
use phase::integrity;
use serde_json::json;
use std::fs;
use std::process::Command as Process;
use support1::*;
use support2::*;

// ---------------------------------------------------------------------------
// 2. Loosening phase.toml change refuses the next `phase start`
// ---------------------------------------------------------------------------

#[test]
fn loosening_phase_toml_refuses_next_start() -> TestResult {
    let env = E2eEnv::new()?;
    env.init_prereqs()?;

    let (code, body) = env.phase_json(&["init"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    env.configure_commands_and_hooks()?;

    // Run a clean cycle with no open tasks to reach DONE.
    let (code, body) = env.phase_json(&["start"])?;
    assert_eq!(code, EXIT_OK, "{body}");

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}"); // CODE -> TEST
    let (code, body) = env.phase_json(&["run", "test"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}"); // TEST -> BUILD
    let (code, body) = env.phase_json(&["run", "build"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}"); // BUILD -> LIVE_TEST
    let (code, body) = env.phase_json(&["run", "live-check"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}"); // LIVE_TEST -> DONE
    assert_eq!(body["data"]["to"], "DONE", "{body}");
    assert_eq!(body["data"]["outcome"], "clean", "{body}");

    // Loosen phase.toml by disabling agent dispatch enforcement.
    let config_path = env.root.join("phase.toml");
    let config = fs::read_to_string(&config_path)?;
    let loosened = config.replace("enforce = true", "enforce = false");
    assert_ne!(config, loosened, "phase.toml should contain enforce = true");
    fs::write(&config_path, loosened)?;

    let (code, diff) = env.phase_json(&["config", "diff"])?;
    assert_eq!(code, EXIT_OK, "{diff}");
    assert_eq!(diff["data"]["has_loosening"], true, "{diff}");

    let (code, body) = env.phase_json(&["start"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["ok"], false, "{body}");
    assert_eq!(body["error"]["code"], "gate_refused", "{body}");
    assert_eq!(
        body["error"]["hint"], "phase config accept",
        "expected owner accept hint: {body}"
    );

    Ok(())
}

// ---------------------------------------------------------------------------
// 3. Hand-editing state.json refuses advance while guard fails open
// ---------------------------------------------------------------------------

#[test]
fn hand_edited_state_refuses_advance_while_guard_fails_open() -> TestResult {
    let env = E2eEnv::new()?;
    env.init_prereqs()?;

    let (code, body) = env.phase_json(&["init"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    env.configure_commands_and_hooks()?;

    let (code, body) = env.phase_json(&["start"])?;
    assert_eq!(code, EXIT_OK, "{body}");

    let store = env.store()?;
    let original_state = fs::read_to_string(store.state_path())?;

    // Case A: valid JSON hand-edited so the hash chain no longer matches.
    // `gates::check_advance` propagates `integrity::verify` as `integrity_error`
    // pointing to `phase repair`, while the guard never runs `integrity::verify`.
    let tampered = original_state.replace("\"CODE\"", "\"TEST\"");
    assert_ne!(tampered, original_state);
    fs::write(store.state_path(), tampered)?;

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "integrity_error", "{body}");
    let msg = body["error"]["message"].as_str().unwrap_or("");
    assert!(
        msg.contains("hash mismatch"),
        "expected hash mismatch message: {body}"
    );
    let fixes = body["error"]["fixes"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        fixes.iter().any(|f| f.as_str() == Some("phase repair")),
        "expected phase repair fix: {body}"
    );

    // Case B: corrupt JSON in state.json makes `advance` refuse directly with
    // `integrity_error` while `phase guard` fails open (exit 0, empty stdout,
    // one-line warning on stderr).
    fs::write(store.state_path(), "{corrupt state json")?;

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "integrity_error", "{body}");

    let payload = json!({
        "tool_name": "Bash",
        "tool_input": { "command": "cargo test" },
        "cwd": env.root.display().to_string(),
    });
    let guard_out = env.run_guard(&payload)?;
    assert_guard_allowed(&guard_out, "guard fail-open on corrupt state.json");
    let stderr = String::from_utf8_lossy(&guard_out.stderr);
    assert!(
        stderr.contains("phase guard:") && stderr.contains("allowing the tool call"),
        "expected fail-open warning on stderr, got: {stderr}"
    );

    Ok(())
}

// ---------------------------------------------------------------------------
// 4. `off` and `set --force` refuse with OwnerRequired under piped stdin
// ---------------------------------------------------------------------------

#[test]
fn off_and_set_force_refuse_with_owner_required_under_piped_stdin() -> TestResult {
    let env = E2eEnv::new()?;
    env.init_prereqs()?;

    let (code, body) = env.phase_json(&["init"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    env.configure_commands_and_hooks()?;

    let (code, body) = env.phase_json(&["start"])?;
    assert_eq!(code, EXIT_OK, "{body}");

    let (code, body) = env.phase_json_with_stdin(&["off"], "yes-off\n")?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["ok"], false, "{body}");
    assert_eq!(body["error"]["code"], "owner_required", "{body}");
    assert_eq!(body["error"]["hint"], "phase off", "{body}");

    let (code, body) = env.phase_json_with_stdin(
        &["set", "done", "--force", "--reason", "bypass"],
        "yes-set\n",
    )?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["ok"], false, "{body}");
    assert_eq!(body["error"]["code"], "owner_required", "{body}");
    assert!(
        body["error"]["hint"]
            .as_str()
            .unwrap_or("")
            .contains("phase set done --force"),
        "{body}"
    );

    // State remains CODE and hash chain remains intact.
    let store = env.store()?;
    integrity::verify(&store)?;
    assert_eq!(store.read_unlocked()?.phase.as_str(), "CODE");

    Ok(())
}

// ---------------------------------------------------------------------------
// 5. The test_cmd of `phase init` works from the first cycle; a whole-suite one
//    is refused (DEC-079)
// ---------------------------------------------------------------------------

#[test]
fn the_first_cycle_after_init_gets_its_stamp_through_test_changed() -> TestResult {
    let env = E2eEnv::new()?;
    env.init_prereqs()?;
    // `phase test-changed` in test_cmd is the binary under test.
    install_binary(
        &env.bin_dir,
        "phase",
        &fs::read(env!("CARGO_BIN_EXE_phase"))?,
    )?;
    write_repo_file(&env.root, ".gitignore", "target/\n");
    write_repo_file(
        &env.root,
        "tests/answer.rs",
        "#[test]\nfn is_the_answer() {\n    assert_eq!(demo::answer(), 42);\n}\n",
    );
    let lockfile = Process::new("cargo")
        .arg("generate-lockfile")
        .current_dir(&env.root)
        .output()?;
    assert!(lockfile.status.success(), "{lockfile:?}");

    let (code, body) = env.phase_json(&["init"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    env.configure_with_test_cmd("test_cmd = \"cargo test\"")?;

    let (code, body) = env.phase_json(&["start"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "gate_refused", "{body}");
    let line = INIT_TEST_CMD.trim_start();
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("the tests of rust") && message.contains(line)),
        "{body}"
    );
    assert_eq!(body["error"]["fixes"], json!([line]), "{body}");
    assert_eq!(env.store()?.read_unlocked()?.phase.as_str(), "OFF");

    // The tracer has its own tests; without it this one is quick.
    let config_path = env.root.join("phase.toml");
    let config = fs::read_to_string(&config_path)?;
    let config = config.replace("\ntest_cmd = \"cargo test\"", INIT_TEST_CMD);
    fs::write(
        &config_path,
        format!("{config}\n[test_select]\ntracer = \"off\"\n"),
    )?;
    git(
        &env.root,
        &["commit", "-q", "-am", "test_cmd of phase init"],
    );

    let (code, body) = env.phase_json(&["start"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    let (code, body) = env.phase_json(&["run", "test"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["outcome"], "pass", "{body}");
    assert_eq!(
        body["data"]["selection"]["stacks"],
        json!({ "rust": { "units": 2, "picked": 2, "skipped": 0 } }),
        "{body}"
    );
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["to"], "BUILD", "{body}");

    Ok(())
}
