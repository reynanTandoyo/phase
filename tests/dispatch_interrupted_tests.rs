//! Integration tests for recording a worker before launch (T-461, GitHub #82).

#[path = "support/dispatch_1.rs"]
mod support1;
#[path = "support/dispatch_2.rs"]
mod support2;

use chrono::{Duration, Utc};
use phase::cli::LandArgs;
use phase::cmd::Ctx;
use phase::cmd::land::run_land_with_todo;
use phase::cmd::status;
use phase::error::PhaseError;
use phase::gates::{DossierInspector, awaiting_dispatched_worker};
use phase::integrity;
use phase::state::{CycleState, DispatchRecord, JournalEntry, PhaseKind};
use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration as StdDuration, Instant};
use support1::*;

struct EmptyDossier;

impl DossierInspector for EmptyDossier {
    fn findings_for_task(&self, _id: &str) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }
}

/// Formats a path for a TOML double-quoted string.
fn toml_path(path: &Path) -> String {
    #[cfg(windows)]
    {
        path.display().to_string().replace('\\', "\\\\")
    }
    #[cfg(not(windows))]
    {
        path.display().to_string()
    }
}

/// Installs a fake `todo` executable in `dir` that answers `show`, `brief` and
/// `done` for `T-001`.
fn install_fake_todo(dir: &Path) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let show_json =
        r#"{"ok":true,"data":{"id":"T-001","title":"Task T-001","status":"open","difficulty":1}}"#;
    let done_json = r#"{"schema":"todo.done.v1","ok":true,"data":{"id":"T-001"},"warnings":[]}"#;
    let show_file = dir.join("show.json");
    let done_file = dir.join("done.json");
    fs::write(&show_file, show_json).unwrap();
    fs::write(&done_file, done_json).unwrap();

    #[cfg(windows)]
    {
        let path = dir.join("todo.cmd");
        let content = format!(
            "@echo off\r\n\
             if /I \"%~1\"==\"show\" (\r\n\
               type \"{show}\"\r\n\
               exit /b 0\r\n\
             )\r\n\
             if /I \"%~1\"==\"brief\" (\r\n\
               echo T-001 brief\r\n\
               exit /b 0\r\n\
             )\r\n\
             if /I \"%~1\"==\"done\" (\r\n\
               type \"{done}\"\r\n\
               exit /b 0\r\n\
             )\r\n\
             exit /b 0\r\n",
            show = show_file.display(),
            done = done_file.display(),
        );
        fs::write(&path, content).unwrap();
        path
    }

    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join("todo");
        let content = format!(
            "#!/bin/sh\n\
             case \"$1\" in\n\
               show) cat '{show}'; exit 0 ;;\n\
               brief) echo 'T-001 brief'; exit 0 ;;\n\
               done) cat '{done}'; exit 0 ;;\n\
             esac\n\
             exit 0\n",
            show = show_file.display(),
            done = done_file.display(),
        );
        fs::write(&path, content).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

/// Installs a fake launcher script that creates a linked worktree at `worktree`
/// on `branch`, writes `ready_file`, and waits until `release_file` appears (or
/// a short timeout expires) so the test can kill the `phase` process in flight.
fn install_hanging_launcher(
    dir: &Path,
    repo: &Path,
    worktree: &Path,
    branch: &str,
    ready_file: &Path,
    release_file: &Path,
) -> PathBuf {
    fs::create_dir_all(dir).unwrap();

    #[cfg(windows)]
    {
        let path = dir.join("launcher.cmd");
        let content = format!(
            "@echo off\r\n\
             git -C \"{repo}\" worktree add -q -b \"{branch}\" \"{wt}\"\r\n\
             echo ready > \"{ready}\"\r\n\
             for /L %%i in (1,1,100) do (\r\n\
               if exist \"{release}\" exit /b 0\r\n\
               ping -n 1 -w 100 127.0.0.1 >nul\r\n\
             )\r\n\
             exit /b 0\r\n",
            repo = repo.display(),
            branch = branch,
            wt = worktree.display(),
            ready = ready_file.display(),
            release = release_file.display(),
        );
        fs::write(&path, content).unwrap();
        path
    }

    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join("launcher.sh");
        let content = format!(
            "#!/bin/sh\n\
             git -C '{repo}' worktree add -q -b '{branch}' '{wt}'\n\
             echo ready > '{ready}'\n\
             i=0\n\
             while [ $i -lt 100 ]; do\n\
               if [ -f '{release}' ]; then exit 0; fi\n\
               sleep 0.1\n\
               i=$((i + 1))\n\
             done\n\
             exit 0\n",
            repo = repo.display(),
            branch = branch,
            wt = worktree.display(),
            ready = ready_file.display(),
            release = release_file.display(),
        );
        fs::write(&path, content).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

fn path_with_first(dir: &Path) -> OsString {
    let mut paths = vec![dir.to_path_buf()];
    if let Some(existing) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&existing));
    }
    std::env::join_paths(paths).unwrap()
}

fn wait_for_file(path: &Path, timeout: StdDuration) {
    let start = Instant::now();
    while !path.exists() {
        assert!(
            start.elapsed() < timeout,
            "timed out waiting for {}",
            path.display()
        );
        thread::sleep(StdDuration::from_millis(20));
    }
}

#[test]
fn killed_dispatch_after_worktree_creation_leaves_record_and_phase_land_confirms_it() {
    let tmp = tempfile::TempDir::new().unwrap();
    let bin_dir = tmp.path().join("bin");
    let todo_script = install_fake_todo(&bin_dir);
    let wt_dir = tmp.path().join("wt-t-001");
    let ready_file = tmp.path().join("ready");
    let release_file = tmp.path().join("release");

    // Pre-create fixture with placeholder, then rewrite phase.toml with the
    // launcher path pointing at the fixture's repo root.
    let fx = Fixture::new();
    let launcher = install_hanging_launcher(
        &bin_dir,
        &fx.root,
        &wt_dir,
        "feat/t-001",
        &ready_file,
        &release_file,
    );
    let config = format!(
        "{}\nland_check_cmd = \"exit 0\"\n[runners.claude]\nlaunch = \"\\\"{}\\\"\"\n",
        default_phase_toml(),
        toml_path(&launcher),
    );
    write_file(&fx.root, "phase.toml", &config);
    git(&fx.root, &["add", "phase.toml"]);
    git(&fx.root, &["commit", "-q", "-m", "configure launcher"]);

    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    let mut child = Command::new(env!("CARGO_BIN_EXE_phase"))
        .args(["dispatch", "T-001", "--dir"])
        .arg(&fx.root)
        .env("PATH", path_with_first(&bin_dir))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    wait_for_file(&ready_file, StdDuration::from_secs(15));
    let _ = child.kill();
    let _ = child.wait();
    fs::write(&release_file, "go\n").unwrap();

    // The killed process left an unconfirmed record with valid hash chain.
    integrity::verify(&fx.store()).unwrap();
    let state = fx.state();
    assert_eq!(state.dispatches.len(), 1);
    let record = &state.dispatches[0];
    assert_eq!(record.task_id, "T-001");
    assert_eq!(record.agent_name, "phase-T-001-claude");
    assert!(record.unconfirmed);
    assert!(record.worktree_path.is_none());
    assert!(record.branch.is_none());

    let actions = journal_actions(&fx);
    assert!(
        actions.iter().any(|a| a == "dispatch_started"),
        "{actions:?}"
    );
    assert!(!actions.iter().any(|a| a == "dispatch"), "{actions:?}");

    // Unconfirmed record counts as a dispatch and refuses a second start without --again.
    assert!(awaiting_dispatched_worker("T-001", &state).is_some());
    let orca = FakeOrca::new();
    let err = refusal(dispatch(&fx, &todo, &orca, "T-001", None));
    assert_refused(&err, "has not claimed it yet");

    // `phase status` shows start not confirmed and no retry fix yet (< 5 min).
    let status_report =
        status::run_in_with_dossier(&fx.repo(), &todo, &EmptyDossier, false).unwrap();
    assert!(
        status_report
            .human
            .contains("start not confirmed: claude claude-haiku-5-5 as phase-T-001-claude"),
        "{}",
        status_report.human
    );
    assert!(
        !status_report.human.contains("phase dispatch T-001 --again"),
        "{}",
        status_report.human
    );
    assert!(
        !status_report
            .next
            .iter()
            .any(|cmd| cmd == "phase dispatch T-001 --again"),
        "{:?}",
        status_report.next
    );

    // Worker commits work in the created worktree and runs `phase land`.
    write_file(&wt_dir, "work.txt", "finished work\n");
    git(&wt_dir, &["add", "work.txt"]);
    git(&wt_dir, &["commit", "-q", "-m", "T-001: finished work"]);

    let land_args = LandArgs {
        task: "T-001".to_owned(),
        note: Some("done".to_owned()),
        check: false,
        already_landed: None,
    };
    let land_ctx = Ctx {
        json: false,
        dir: wt_dir.clone(),
        quiet: true,
    };
    run_land_with_todo(&land_args, &land_ctx, todo_script.as_os_str()).unwrap();

    // After landing, the record is confirmed with its branch and worktree path.
    integrity::verify(&fx.store()).unwrap();
    let landed_state = fx.state();
    assert_eq!(landed_state.dispatches.len(), 1);
    let confirmed = &landed_state.dispatches[0];
    assert!(!confirmed.unconfirmed);
    assert_eq!(confirmed.branch.as_deref(), Some("feat/t-001"));
    assert_eq!(
        confirmed
            .worktree_path
            .as_deref()
            .map(|p| fs::canonicalize(p).unwrap()),
        Some(fs::canonicalize(&wt_dir).unwrap())
    );
}

#[test]
fn failed_launch_removes_the_unconfirmed_record() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    orca.fail("claude");
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    let error = refusal(dispatch(&fx, &todo, &orca, "T-001", None));
    assert_refused(&error, "no worker could be started for T-001");

    assert!(fx.state().dispatches.is_empty());
    let actions = journal_actions(&fx);
    assert!(
        actions.iter().any(|a| a == "dispatch_started"),
        "{actions:?}"
    );
    assert!(
        actions.iter().any(|a| a == "dispatch_fallback"),
        "{actions:?}"
    );
    assert!(!actions.iter().any(|a| a == "dispatch"), "{actions:?}");
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn failed_primary_launch_leaves_only_the_fallback_record() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    orca.fail("claude");
    let todo = FakeTodo::with(&[task("T-002", "open", Some(2))]);
    fx.start(&todo, &[]);

    let report = dispatch(&fx, &todo, &orca, "T-002", None).unwrap();
    assert_eq!(report.data["record"]["runner"], "antigravity");

    let state = fx.state();
    assert_eq!(state.dispatches.len(), 1);
    assert_eq!(state.dispatches[0].runner, "antigravity");
    assert!(!state.dispatches[0].unconfirmed);
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn good_launch_replaces_unconfirmed_record_with_one_complete_record() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);
    let wt = fx._tmp.path().join("t-001");
    orca.on_launch_add_worktree(&fx.root, &wt, "user/t-001");

    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let state = fx.state();
    assert_eq!(state.dispatches.len(), 1);
    let record = &state.dispatches[0];
    assert!(!record.unconfirmed);
    assert_eq!(record.branch.as_deref(), Some("user/t-001"));
    assert_eq!(
        record
            .worktree_path
            .as_deref()
            .map(|p| fs::canonicalize(p).unwrap()),
        Some(fs::canonicalize(&wt).unwrap())
    );

    let journal = fx.journal();
    let started = journal
        .iter()
        .find(|entry| entry.action == "dispatch_started")
        .expect("dispatch_started journal entry");
    assert_eq!(started.details["record"]["unconfirmed"], json!(true));
    assert_eq!(started.details["record"]["at"], json!(record.at));
    assert_eq!(journal.last().unwrap().action, "dispatch");
    integrity::verify(&fx.store()).unwrap();
}

#[test]
fn status_shows_retry_fix_for_open_unconfirmed_record_older_than_five_minutes() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);
    fx.start(&todo, &[]);

    let six_min_ago = (Utc::now() - Duration::minutes(6)).to_rfc3339();
    fx.edit_state(|state| {
        state.dispatches.push(DispatchRecord {
            task_id: "T-001".to_owned(),
            level: 1,
            runner: "claude".to_owned(),
            model: "claude-haiku-5-5".to_owned(),
            effort: "high".to_owned(),
            agent_name: "phase-T-001-claude".to_owned(),
            at: six_min_ago.clone(),
            fallback_reason: None,
            worktree_path: None,
            branch: None,
            unconfirmed: true,
        });
    });

    let report = status::run_in_with_dossier(&fx.repo(), &todo, &EmptyDossier, false).unwrap();
    assert!(
        report
            .human
            .contains("start not confirmed: claude claude-haiku-5-5 as phase-T-001-claude"),
        "{}",
        report.human
    );
    assert!(
        report.human.contains("phase dispatch T-001 --again"),
        "{}",
        report.human
    );
    assert!(
        report
            .next
            .iter()
            .any(|cmd| cmd == "phase dispatch T-001 --again"),
        "{:?}",
        report.next
    );

    // Once claimed, the retry fix is no longer suggested.
    let claimed = FakeTodo::with(&[task("T-001", "claimed", Some(1))]);
    let claimed_report =
        status::run_in_with_dossier(&fx.repo(), &claimed, &EmptyDossier, false).unwrap();
    assert!(
        claimed_report
            .human
            .contains("start not confirmed: claude claude-haiku-5-5 as phase-T-001-claude"),
        "{}",
        claimed_report.human
    );
    assert!(
        !claimed_report
            .human
            .contains("phase dispatch T-001 --again"),
        "{}",
        claimed_report.human
    );
    assert!(
        !claimed_report
            .next
            .iter()
            .any(|cmd| cmd == "phase dispatch T-001 --again"),
        "{:?}",
        claimed_report.next
    );
}

#[test]
fn state_without_unconfirmed_field_reads_as_before_and_keeps_its_hash() {
    let fx = Fixture::new();
    let old_record_json = json!({
        "task_id": "T-001",
        "level": 1,
        "runner": "claude",
        "model": "claude-haiku-5-5",
        "effort": "high",
        "agent_name": "phase-T-001-claude",
        "at": "2026-12-20T10:00:00Z",
        "worktree_path": "/wt/t-001",
        "branch": "t-001"
    });
    let old_state_json = json!({
        "version": 1,
        "phase": "CODE",
        "cycle_id": "cycle-old",
        "started_at": "2026-12-20T09:55:00Z",
        "scope_only": [],
        "scope_exclude": [],
        "deferred": [],
        "dispatches": [old_record_json],
    });

    // Deserialize an older state written before `unconfirmed` existed.
    let parsed: CycleState = serde_json::from_value(old_state_json.clone()).unwrap();
    assert_eq!(parsed.phase, PhaseKind::Code);
    assert_eq!(parsed.dispatches.len(), 1);
    assert!(!parsed.dispatches[0].unconfirmed);

    // Re-serializing omits `unconfirmed` when false, so the canonical JSON and
    // hash match the older state byte-for-byte.
    let reserialized: Value = serde_json::to_value(&parsed).unwrap();
    assert!(
        reserialized["dispatches"][0].get("unconfirmed").is_none(),
        "expected unconfirmed to be omitted: {reserialized}"
    );
    assert_eq!(reserialized, old_state_json);

    // Build a chained journal entry using the hash of the older state and verify
    // `integrity::verify` accepts it without any mismatch.
    let store = fx.store();
    let state_hash = integrity::hash_state(&parsed).unwrap();
    let mut entry = JournalEntry::new("orchestrator", "dispatch", json!({}));
    let entry_hash = integrity::hash_entry(None, &entry).unwrap();
    entry.state_hash = Some(state_hash);
    entry.hash = Some(entry_hash.clone());

    let mut disk_state = old_state_json;
    disk_state["journal_head"] = Value::String(entry_hash);

    fs::create_dir_all(store.phase_dir()).unwrap();
    fs::write(
        store.journal_path(),
        format!("{}\n", serde_json::to_string(&entry).unwrap()),
    )
    .unwrap();
    fs::write(
        store.state_path(),
        format!("{}\n", serde_json::to_string_pretty(&disk_state).unwrap()),
    )
    .unwrap();

    integrity::verify(&store).unwrap();
}
