//! Integration tests for `phase land` (T-115, T-116, T-117, T-118, T-119, DEC-037),

#[path = "support/land_1.rs"]
mod support1;
#[path = "support/land_2.rs"]
mod support2;

use phase::cmd::status;
use phase::error::EXIT_REFUSED;
use phase::queue::LandLine;
use phase::state::PhaseKind;
use phase::todo_cli::TodoCli;
use serde_json::json;
use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};
use support1::*;
use support2::*;

/// Writes a small check script that records `PHASE_TASK`, `PHASE_CHANGED_FILES`
/// and `PHASE_CHANGED_FILES_PATH` (one per line) into `out` and exits 0.
/// Returns the command string suitable for `land_check_cmd` in `phase.toml`.
fn install_env_dump_script(dir: &Path, out: &Path) -> String {
    #[cfg(windows)]
    {
        let script = dir.join("dump_env.cmd");
        let content = format!(
            "@echo off\r\n> \"{out}\" (\r\n  echo TASK=%PHASE_TASK%\r\n  echo FILES=%PHASE_CHANGED_FILES%\r\n  echo PATH=%PHASE_CHANGED_FILES_PATH%\r\n)\r\nexit /b 0\r\n",
            out = out.display()
        );
        fs::write(&script, content).unwrap();
        // Escape backslashes for TOML double-quoted string.
        script.display().to_string().replace('\\', "\\\\")
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("dump_env.sh");
        let content = format!(
            "#!/bin/sh\nprintf 'TASK=%s\\nFILES=%s\\nPATH=%s\\n' \"$PHASE_TASK\" \"$PHASE_CHANGED_FILES\" \"$PHASE_CHANGED_FILES_PATH\" > \"{out}\"\nexit 0\n",
            out = out.display()
        );
        fs::write(&script, content).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
        script.display().to_string()
    }
}

/// Writes a check script that creates `started` and waits until `go` appears.
fn install_barrier_script(dir: &Path, started: &Path, go: &Path) -> String {
    #[cfg(windows)]
    {
        let script = dir.join("barrier_check.cmd");
        let content = format!(
            "@echo off\r\n> \"{started}\" echo started\r\n:wait\r\nif exist \"{go}\" exit /b 0\r\nping -n 2 127.0.0.1 >nul\r\ngoto wait\r\n",
            started = started.display(),
            go = go.display(),
        );
        fs::write(&script, content).unwrap();
        toml_cmd_path(&script)
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("barrier_check.sh");
        let content = format!(
            "#!/bin/sh\nprintf 'started\\n' > \"{started}\"\nwhile [ ! -f \"{go}\" ]; do\n  sleep 0.05\ndone\nexit 0\n",
            started = started.display(),
            go = go.display(),
        );
        fs::write(&script, content).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
        toml_cmd_path(&script)
    }
}

#[test]
fn land_check_receives_phase_task_and_changed_files() {
    let env = TestRepo::new();
    let dump = env.tmp.path().join("land-env.txt");
    let cmd = install_env_dump_script(env.tmp.path(), &dump);
    env.set_land_check(&cmd);

    let path = env.add_worktree("t-001");
    fs::write(path.join("extra.txt"), "extra\n").unwrap();
    git(&path, &["add", "extra.txt"]);
    git(&path, &["commit", "-m", "t-001: extra"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    env.land("T-001", &path).unwrap();

    let text = fs::read_to_string(&dump).unwrap();
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    assert_eq!(lines[0], "TASK=T-001", "{text}");
    assert_eq!(lines[1], "FILES=extra.txt t-001.txt", "{text}");
    let list_path = lines[2].strip_prefix("PATH=").unwrap();
    assert!(
        list_path.contains("land-changed-T-001.txt"),
        "expected task-named file, got {list_path}"
    );
    let file_content = fs::read_to_string(list_path).unwrap();
    assert_eq!(file_content, "extra.txt\nt-001.txt\n");
}

#[test]
fn land_check_flag_runs_without_moving_target_or_branch_and_sees_uncommitted_file() {
    let env = TestRepo::new();
    let dump = env.tmp.path().join("check-env.txt");
    let cmd = install_env_dump_script(env.tmp.path(), &dump);
    env.set_land_check(&cmd);

    let path = env.add_worktree("t-001");
    env.commit_on_main("other.txt", "main moved\n", "main: move ahead");
    // Uncommitted untracked file in the worktree.
    fs::write(path.join("wip.txt"), "draft\n").unwrap();
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    let main_before = env.main_sha();
    let head_before = git_stdout(&path, &["rev-parse", "HEAD"]);
    let journal_before = env.store.read_unlocked().unwrap().journal_head;

    let report = env.land_check("T-001", &path).unwrap();

    assert!(
        report.human.contains("land check passed"),
        "{}",
        report.human
    );
    assert_eq!(env.main_sha(), main_before);
    assert_eq!(git_stdout(&path, &["rev-parse", "HEAD"]), head_before);
    assert!(env.todo_calls().is_empty(), "{:?}", env.todo_calls());
    assert_eq!(
        env.store.read_unlocked().unwrap().journal_head,
        journal_before
    );

    let text = fs::read_to_string(&dump).unwrap();
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    assert_eq!(lines[0], "TASK=T-001", "{text}");
    assert_eq!(lines[1], "FILES=t-001.txt wip.txt", "{text}");
}

#[test]
fn land_check_flag_fails_with_exit_1_when_check_fails() {
    let env = TestRepo::new();
    env.set_land_check("exit 7");

    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let main_before = env.main_sha();

    let err = env.land_check("T-001", &path).unwrap_err();

    assert_eq!(err.code(), "command_failed");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.to_string().contains("exit 7"), "{err}");
    assert_eq!(env.main_sha(), main_before);
    assert!(env.todo_calls().is_empty(), "{:?}", env.todo_calls());
}

#[test]
fn land_check_flag_passes_with_no_check_configured() {
    let env = TestRepo::new();
    env.clear_land_check();

    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    let report = env.land_check("T-001", &path).unwrap();

    assert!(
        report.human.to_lowercase().contains("no land check"),
        "{}",
        report.human
    );
    assert_eq!(report.data["configured"], json!(false));
    assert_eq!(report.data["passed"], json!(true));
}

#[test]
fn three_waiting_lands_land_in_order_of_arrival_and_status_shows_them() {
    let env = TestRepo::new();
    // Not in the order of the task IDs, so the order can only come from arrival.
    let tasks = ["T-003", "T-001", "T-002"];
    let worktrees = tasks.map(|task| env.add_worktree(&task.to_lowercase()));
    let records = tasks
        .iter()
        .zip(&worktrees)
        .map(|(task, path)| record(task, path, &task.to_lowercase()))
        .collect();
    env.set_state(PhaseKind::Code, records);
    let line = LandLine::at(env.repo.phase_dir());
    let status = || status::run_in(&env.repo, &TodoCli::new(env.todo.as_os_str())).unwrap();
    assert!(!status().human.contains("Land: "));

    thread::scope(|scope| {
        let holder = line.acquire("T-009", |_| {}).unwrap();
        let mut lands = Vec::new();
        for (index, (task, path)) in tasks.iter().zip(&worktrees).enumerate() {
            let env = &env;
            lands.push(scope.spawn(move || env.land(task, path)));
            let start = Instant::now();
            while line.snapshot().waiting.len() != index + 1 {
                assert!(start.elapsed() < Duration::from_secs(120), "{task} waits");
                thread::sleep(Duration::from_millis(10));
            }
        }
        let report = status();
        assert!(
            report.human.contains("Land: T-009 for "),
            "{}",
            report.human
        );
        assert!(
            !report.human.contains("Land: T-009 since "),
            "{}",
            report.human
        );
        assert!(
            report.human.contains("; waiting: T-003, T-001, T-002"),
            "{}",
            report.human
        );
        assert_eq!(report.data["land"]["holder"]["task"], "T-009");
        assert!(report.data["land"]["holder"]["since"].is_string());
        assert_eq!(report.data["land"]["waiting"][0]["task"], "T-003");

        drop(holder);
        for land in lands {
            land.join().unwrap().unwrap();
        }
    });

    let state = env.store.read_unlocked().unwrap();
    let landed: Vec<_> = state.lands.iter().map(|l| l.task_id.as_str()).collect();
    assert_eq!(landed, tasks);
    assert!(!status().human.contains("Land: "));
}

#[test]
fn a_land_that_waited_checks_the_cycle_again() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let before = env.main_sha();
    let line = LandLine::at(env.repo.phase_dir());

    let err = thread::scope(|scope| {
        let holder = line.acquire("T-009", |_| {}).unwrap();
        let land = scope.spawn(|| env.land("T-001", &path));
        let start = Instant::now();
        while line.snapshot().waiting.is_empty() {
            assert!(start.elapsed() < Duration::from_secs(120), "T-001 waits");
            thread::sleep(Duration::from_millis(10));
        }
        // Long enough for the waiter to see that the lock is taken.
        thread::sleep(Duration::from_millis(500));
        env.set_state(PhaseKind::Test, vec![record("T-001", &path, "t-001")]);
        drop(holder);
        land.join().unwrap().unwrap_err()
    });

    assert!(err.to_string().contains("phase land runs in CODE"), "{err}");
    assert_eq!(env.main_sha(), before);
}

#[test]
fn the_land_lock_is_free_while_the_first_check_runs() {
    let env = TestRepo::new();
    let started = env.tmp.path().join("check-started");
    let go = env.tmp.path().join("check-go");
    let cmd = install_barrier_script(env.tmp.path(), &started, &go);
    env.set_land_check(&cmd);

    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let line = LandLine::at(env.repo.phase_dir());

    let landed = thread::scope(|scope| {
        let land = scope.spawn(|| env.land("T-001", &path));
        let deadline = Instant::now();
        while !started.is_file() {
            assert!(
                deadline.elapsed() < Duration::from_secs(120),
                "first land check never started"
            );
            thread::sleep(Duration::from_millis(10));
        }

        // While T-001's first land check is running, the land lock is completely free.
        assert!(
            !line.snapshot().busy,
            "lock must be free during first check"
        );
        let holder = line
            .acquire("T-009", |wait| {
                panic!("acquiring the lock must not wait: {wait:?}")
            })
            .unwrap();
        drop(holder);

        fs::write(&go, "go\n").unwrap();
        land.join().unwrap().unwrap()
    });

    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    assert_eq!(landed.data["land_check"]["status"], "passed");
    assert_eq!(landed.data["land_check"]["runs"], 1);
    assert!(landed.data["land_check"]["reason"].is_null());
}

#[test]
fn a_target_that_moved_only_in_todo_md_causes_no_second_check() {
    let env = TestRepo::new();
    let log = env.tmp.path().join("runs.log");
    let cmd = install_count_script(env.tmp.path(), &log);
    env.set_land_check(&cmd);

    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let line = LandLine::at(env.repo.phase_dir());

    let landed = thread::scope(|scope| {
        let holder = line.acquire("T-009", |_| {}).unwrap();
        let land = scope.spawn(|| env.land("T-001", &path));
        let deadline = Instant::now();
        while line.snapshot().waiting.is_empty() {
            assert!(deadline.elapsed() < Duration::from_secs(120), "T-001 waits");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(count_lines(&log), 1, "first check ran before joining line");

        env.commit_on_main("TODO.md", "- T-009 done\n", "T-009: update TODO");
        drop(holder);
        land.join().unwrap().unwrap()
    });

    assert_eq!(count_lines(&log), 1, "TODO.md move must not repeat check");
    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    assert!(env.root().join("TODO.md").is_file());
    assert!(env.root().join("t-001.txt").is_file());

    assert_eq!(landed.data["land_check"]["status"], "reused");
    assert_eq!(landed.data["land_check"]["runs"], 1);
    let reason = landed.data["land_check"]["reason"]
        .as_str()
        .expect("skip reason in JSON");
    assert!(reason.contains("TODO.md"), "{reason}");
    assert!(reason.contains("clean_ignore"), "{reason}");

    let entry = last_land_journal_entry(&env.store);
    assert_eq!(entry["details"]["land_check"]["status"], "reused");
    assert_eq!(entry["details"]["land_check"]["runs"], 1);
    assert_eq!(entry["details"]["land_check"]["reason"], reason);
}

#[test]
fn a_target_that_moved_in_a_rs_file_repeats_the_check() {
    let env = TestRepo::new();
    let log = env.tmp.path().join("runs.log");
    let cmd = install_count_script(env.tmp.path(), &log);
    env.set_land_check(&cmd);

    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let line = LandLine::at(env.repo.phase_dir());

    let landed = thread::scope(|scope| {
        let holder = line.acquire("T-009", |_| {}).unwrap();
        let land = scope.spawn(|| env.land("T-001", &path));
        let deadline = Instant::now();
        while line.snapshot().waiting.is_empty() {
            assert!(deadline.elapsed() < Duration::from_secs(120), "T-001 waits");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(count_lines(&log), 1);

        fs::create_dir_all(env.root().join("src")).unwrap();
        env.commit_on_main("src/other.rs", "pub fn other() {}\n", "T-009: add other");
        drop(holder);
        land.join().unwrap().unwrap()
    });

    assert_eq!(count_lines(&log), 2, "a .rs move must repeat the check");
    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));

    assert_eq!(landed.data["land_check"]["status"], "repeated");
    assert_eq!(landed.data["land_check"]["runs"], 2);
    let reason = landed.data["land_check"]["reason"]
        .as_str()
        .expect("repeat reason in JSON");
    assert!(reason.contains("src/other.rs"), "{reason}");

    let entry = last_land_journal_entry(&env.store);
    assert_eq!(entry["details"]["land_check"]["status"], "repeated");
    assert_eq!(entry["details"]["land_check"]["runs"], 2);
    assert_eq!(entry["details"]["land_check"]["reason"], reason);
}
