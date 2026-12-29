//! Full end-to-end delivery lifecycle and linked-worktree integration test suite (T-028).

#[path = "support/e2e_lifecycle_1.rs"]
mod support1;
#[path = "support/e2e_lifecycle_2.rs"]
mod support2;

use phase::error::{EXIT_OK, EXIT_REFUSED, EXIT_USAGE};
use phase::integrity;
use phase::lock::FileLock;
use serde_json::{Value, json};
use std::error::Error;
use std::fs;
use std::process::Output;
use support1::*;
use support2::*;

fn assert_guard_denied(output: &Output, context: &str) -> Result<Value, Box<dyn Error>> {
    assert_eq!(
        output.status.code(),
        Some(EXIT_OK),
        "{context}: guard must exit 0 even when denying; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let body: Value = serde_json::from_slice(&output.stdout).map_err(|err| {
        format!(
            "{context}: expected deny JSON on stdout: {err}; stdout={}",
            String::from_utf8_lossy(&output.stdout)
        )
    })?;
    assert_eq!(
        body["hookSpecificOutput"]["permissionDecision"], "deny",
        "{context}: expected deny decision, got {body}"
    );
    Ok(body)
}

// ---------------------------------------------------------------------------
// 1. Full end-to-end delivery lifecycle + linked worktree + journal audit
// ---------------------------------------------------------------------------

#[test]
fn e2e_full_delivery_lifecycle_and_linked_worktree() -> TestResult {
    let mut env = E2eEnv::new()?;

    // 1. Commands refused before todo and dossier are initialized.
    let (code, body) = env.phase_json(&["init"])?;
    assert_eq!(code, EXIT_USAGE, "{body}");
    assert_eq!(body["ok"], false, "{body}");
    assert_eq!(body["error"]["code"], "prereq_missing", "{body}");
    assert_eq!(
        body["error"]["fixes"],
        json!(["todo init", "dossier init --code <CODE>"]),
        "{body}"
    );

    let (code, body) = env.phase_json(&["status"])?;
    assert_eq!(code, EXIT_USAGE, "{body}");
    assert_eq!(body["error"]["code"], "prereq_missing", "{body}");

    // Initialize fake todo and dossier, then run `phase init`.
    env.init_prereqs()?;
    let (code, body) = env.phase_json(&["init"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["ok"], true, "{body}");
    assert_eq!(body["data"]["presets"], json!(["rust"]), "{body}");
    assert!(env.root.join("phase.toml").is_file());

    // Configure test/build/live-check commands and install Claude + Antigravity hooks.
    env.configure_commands_and_hooks()?;

    // Seed a level-1 task and two level-3 tasks.
    env.set_tasks(vec![
        FakeTask::open("T-001", "Level one task", 1),
        FakeTask::open("T-002", "Level three task alpha", 3),
        FakeTask::open("T-003", "Level three task beta", 3),
    ])?;

    // 2. Start cycle: first phase.toml accepted and frozen.
    let (code, body) = env.phase_json(&["start"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["phase"], "CODE", "{body}");
    assert_eq!(body["data"]["config"]["first_accept"], true, "{body}");
    assert_eq!(body["data"]["config"]["updated"], true, "{body}");

    // The cycle froze the models in force (DEC-067).
    let repo = phase::git::Repo::discover(&env.root)?;
    let state = phase::state::StateStore::from_repo(&repo).read_unlocked()?;
    assert_eq!(
        state.agent_levels,
        phase::levels::effective(&Default::default())
    );

    // 3. Dispatch level-1 and two level-3 tasks; verify DEC-016 model/effort and alternation.
    let (code, body) = env.phase_json(&["dispatch", "T-001"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["record"]["runner"], "claude", "{body}");
    assert_eq!(
        body["data"]["record"]["model"], "claude-haiku-5-5",
        "{body}"
    );
    assert_eq!(body["data"]["record"]["effort"], "xhigh", "{body}");
    assert_eq!(
        body["data"]["record"]["agent_name"], "phase-T-001-claude",
        "{body}"
    );

    let (code, body) = env.phase_json(&["dispatch", "T-002"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["record"]["runner"], "antigravity", "{body}");
    assert_eq!(
        body["data"]["record"]["model"], "gemini-4-neon-xhigh",
        "{body}"
    );
    assert_eq!(body["data"]["record"]["effort"], "default", "{body}");
    assert_eq!(
        body["data"]["record"]["agent_name"], "phase-T-002-antigravity",
        "{body}"
    );

    let (code, body) = env.phase_json(&["dispatch", "T-003"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["record"]["runner"], "claude", "{body}");
    assert_eq!(body["data"]["record"]["model"], "claude-opus-5-6", "{body}");
    assert_eq!(body["data"]["record"]["effort"], "low", "{body}");
    assert_eq!(
        body["data"]["record"]["agent_name"], "phase-T-003-claude",
        "{body}"
    );

    let orca_calls = env.orca_calls()?;
    assert_eq!(orca_calls.len(), 3, "expected 3 worker-start calls to orca");
    assert_eq!(flag_value(&orca_calls[0], "--agent"), Some("claude"));
    assert_eq!(
        flag_value(&orca_calls[0], "--model"),
        Some("claude-haiku-5-5")
    );
    assert_eq!(flag_value(&orca_calls[0], "--effort"), Some("xhigh"));

    assert_eq!(flag_value(&orca_calls[1], "--agent"), Some("antigravity"));
    assert_eq!(
        flag_value(&orca_calls[1], "--model"),
        Some("gemini-4-neon-xhigh")
    );
    assert_eq!(flag_value(&orca_calls[1], "--effort"), None);

    assert_eq!(flag_value(&orca_calls[2], "--agent"), Some("claude"));
    assert_eq!(
        flag_value(&orca_calls[2], "--model"),
        Some("claude-opus-5-6")
    );
    assert_eq!(flag_value(&orca_calls[2], "--effort"), Some("low"));

    // 4. Guard in CODE blocks direct Agent launch naming a task and blocks test runs.
    let agent_payload = json!({
        "tool_name": "Agent",
        "tool_input": {
            "prompt": "Implement T-001 directly",
            "description": "Work on T-001"
        },
        "cwd": env.root.display().to_string(),
    });
    assert_guard_denied(&env.run_guard(&agent_payload)?, "direct Agent launch")?;

    let test_run_payload = json!({
        "tool_name": "Bash",
        "tool_input": { "command": "cargo test" },
        "cwd": env.root.display().to_string(),
    });
    assert_guard_denied(&env.run_guard(&test_run_payload)?, "cargo test in CODE")?;

    // 5. Advance refused when a task was finished under another agent name; fix it.
    env.mark_done("T-001", "rogue-agent")?;
    env.mark_done("T-002", "phase-T-002-antigravity")?;
    env.mark_done("T-003", "phase-T-003-claude")?;

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "gate_refused", "{body}");
    let msg = body["error"]["message"].as_str().unwrap_or("");
    assert!(
        msg.contains("rogue-agent") && msg.contains("phase-T-001-claude"),
        "expected wrong agent refusal, got: {body}"
    );

    env.mark_done("T-001", "phase-T-001-claude")?;

    // 6. Linked worktree with unmerged commit shares state and blocks advance until merged.
    let wt_path = env.worktrees_dir.join("t-001");
    git(
        &env.root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/t-001",
            wt_path.to_str().expect("utf8 path"),
        ],
    );
    write_repo_file(
        &wt_path,
        "src/feature.rs",
        "pub fn feature() -> u32 { 1 }\n",
    );
    git(&wt_path, &["add", "src/feature.rs"]);
    git(&wt_path, &["commit", "-q", "-m", "T-001: add feature"]);

    // Linked worktree reads the shared state in <git-common-dir>/phase/.
    let (wt_code, wt_status) = env.phase_json_in(&wt_path, &["status"])?;
    assert_eq!(wt_code, EXIT_OK, "{wt_status}");
    assert_eq!(wt_status["data"]["phase"], "CODE", "{wt_status}");

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "gate_refused", "{body}");
    let msg = body["error"]["message"].as_str().unwrap_or("");
    assert!(
        msg.contains("feat/t-001") && msg.contains("not merged"),
        "expected unmerged worktree refusal, got: {body}"
    );

    // Merge the linked worktree branch into main and advance CODE -> TEST.
    git(
        &env.root,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "merge feat/t-001",
            "feat/t-001",
        ],
    );
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["from"], "CODE", "{body}");
    assert_eq!(body["data"]["to"], "TEST", "{body}");

    // 7. TEST: run test fails -> fix -> passes -> TODO.md keeps stamp fresh -> source commit makes it stale -> re-run -> advance to BUILD.
    env.set_script_fail("test", true)?;
    let (code, body) = env.phase_json(&["run", "test"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "command_failed", "{body}");

    env.set_script_fail("test", false)?;
    let (code, body) = env.phase_json(&["run", "test"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["outcome"], "pass", "{body}");

    // A TODO.md commit keeps the test stamp fresh (DEC-019 clean_ignore).
    env.commit_file("TODO.md", "# Demo tasks\n- [x] T-001\n", "update TODO.md");
    let head_after_todo = git(&env.root, &["rev-parse", "HEAD"]);
    let stamp_sha = body["data"]["stamp"]["sha"].as_str().unwrap_or("");
    assert_ne!(stamp_sha, head_after_todo);
    let repo = env.repo()?;
    assert!(
        repo.is_fresh(stamp_sha, &["TODO.md".to_owned()]),
        "TODO.md commit should keep stamp fresh"
    );

    // A source commit makes the test stamp stale and blocks `phase advance`.
    env.commit_file(
        "src/lib.rs",
        "pub fn answer() -> u32 { 43 }\n",
        "update source in TEST",
    );
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "gate_refused", "{body}");
    let msg = body["error"]["message"].as_str().unwrap_or("");
    assert!(
        msg.contains("stale"),
        "expected stale stamp refusal: {body}"
    );

    // Re-run tests, then commit another TODO.md update and verify `phase advance` still succeeds.
    let (code, body) = env.phase_json(&["run", "test"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["outcome"], "pass", "{body}");

    env.commit_file(
        "TODO.md",
        "# Demo tasks\n- [x] T-001\n- [x] T-002\n",
        "second TODO.md update",
    );
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["from"], "TEST", "{body}");
    assert_eq!(body["data"]["to"], "BUILD", "{body}");

    // 8. BUILD: run build fails and bounces to CODE -> fix -> re-test -> build passes -> advance to LIVE_TEST.
    env.set_script_fail("build", true)?;
    let (code, body) = env.phase_json(&["run", "build"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "command_failed", "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("bounced back to CODE"),
        "{body}"
    );

    let (code, status) = env.phase_json(&["status"])?;
    assert_eq!(code, EXIT_OK, "{status}");
    assert_eq!(status["data"]["phase"], "CODE", "{status}");

    // Fix build, commit, advance CODE -> TEST, re-test, advance TEST -> BUILD, run build, advance BUILD -> LIVE_TEST.
    env.set_script_fail("build", false)?;
    env.commit_file(
        "src/lib.rs",
        "pub fn answer() -> u32 { 44 }\n",
        "fix build failure",
    );

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["to"], "TEST", "{body}");

    let (code, body) = env.phase_json(&["run", "test"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["outcome"], "pass", "{body}");

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["to"], "BUILD", "{body}");

    let (code, body) = env.phase_json(&["run", "build"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["outcome"], "pass", "{body}");

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["from"], "BUILD", "{body}");
    assert_eq!(body["data"]["to"], "LIVE_TEST", "{body}");
    assert_eq!(body["data"]["live_start_max_task_id"], 3, "{body}");

    // 9. LIVE_TEST: guard blocks source edit, allows TODO.md.
    let src_edit = json!({
        "tool_name": "Edit",
        "tool_input": {
            "file_path": "src/lib.rs",
            "old_string": "44",
            "new_string": "45"
        },
        "cwd": env.root.display().to_string(),
    });
    assert_guard_denied(&env.run_guard(&src_edit)?, "source edit in LIVE_TEST")?;

    let todo_edit = json!({
        "tool_name": "Edit",
        "tool_input": {
            "file_path": "TODO.md",
            "old_string": "# Demo tasks",
            "new_string": "# Demo tasks (updated)"
        },
        "cwd": env.root.display().to_string(),
    });
    assert_guard_allowed(&env.run_guard(&todo_edit)?, "TODO.md edit in LIVE_TEST");

    // 10. live-check fails -> advance refused until a todo task is added and linked to a
    //     dossier finding -> advance to DONE (bugs_filed).
    env.set_script_fail("live", true)?;
    let (code, body) = env.phase_json(&["run", "live-check"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["outcome"], "fail", "{body}");

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "gate_refused", "{body}");

    // A task filed in todo without a linked dossier finding still blocks DONE (DEC-027).
    env.add_task(FakeTask::open("T-004", "Fix live-check regression", 2))?;
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "gate_refused", "{body}");
    let message = body["error"]["message"].as_str().unwrap_or("");
    assert!(
        message.contains("task T-004 (Fix live-check regression) was filed during LIVE_TEST but has no dossier finding (DEC-027)"),
        "{body}"
    );

    let found = env.dossier(&[
        "found",
        "live-check regression",
        "--task",
        "T-004",
        "--topic",
        "cli",
        "--evidence",
        "phase run live-check failed",
    ])?;
    assert!(found.status.success(), "{found:?}");

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["from"], "LIVE_TEST", "{body}");
    assert_eq!(body["data"]["to"], "DONE", "{body}");
    assert_eq!(body["data"]["outcome"], "bugs_filed", "{body}");

    // 11. Assert journal.jsonl holds the complete ordered, hash-chained audit trail
    //     and no temp files or held locks remain.
    let store = env.store()?;
    integrity::verify(&store)?;

    let entries = store.read_journal()?;
    let actions: Vec<&str> = entries.iter().map(|e| e.action.as_str()).collect();
    assert_eq!(
        actions,
        vec![
            "start",
            "dispatch_started", // the record before the launch (T-461)
            "dispatch",
            "dispatch_started",
            "dispatch",
            "dispatch_started",
            "dispatch",
            "advance",        // CODE -> TEST
            "run_test",       // failed test run, journaled too (DEC-040)
            "run_test",       // first passing test
            "run_test",       // re-run after stale source commit
            "advance",        // TEST -> BUILD
            "build_bounce",   // BUILD -> CODE
            "advance",        // CODE -> TEST
            "run_test",       // re-test after build fix
            "advance",        // TEST -> BUILD
            "run_build",      // build passes
            "advance",        // BUILD -> LIVE_TEST
            "run_live_check", // live-check fails (Fail stamp)
            "advance",        // LIVE_TEST -> DONE (bugs_filed)
        ]
    );

    let mut expected_prev: Option<&str> = None;
    for entry in &entries {
        assert_eq!(entry.prev_hash.as_deref(), expected_prev);
        assert!(entry.state_hash.is_some());
        assert!(entry.hash.is_some());
        expected_prev = entry.hash.as_deref();
    }
    let final_state = store.read_unlocked()?;
    assert_eq!(final_state.journal_head.as_deref(), expected_prev);

    // No atomic-write temp files remain in `<git-common-dir>/phase/`.
    for entry in fs::read_dir(store.phase_dir())? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        assert!(
            !name.ends_with(".tmp"),
            "unexpected leftover temp file in phase dir: {name}"
        );
    }
    // The OS lock on `state.lock` is released (non-blocking acquire succeeds).
    let lock = FileLock::try_acquire(store.lock_path())?;
    drop(lock);

    Ok(())
}
