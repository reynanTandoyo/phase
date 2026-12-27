//! Integration tests for `phase land` (T-115, T-116, T-117, T-118, T-119, DEC-037),

#[path = "support/land_1.rs"]
mod support1;
#[path = "support/land_2.rs"]
mod support2;

use phase::accepted;
use phase::lock::FileLock;
use phase::queue::LandLine;
use phase::state::PhaseKind;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};
use support1::*;
use support2::*;

/// Writes a check script that succeeds on its first run (creating `log`) and
/// fails with exit 1 on every later run.
fn install_pass_once_then_fail_script(dir: &Path, log: &Path) -> String {
    #[cfg(windows)]
    {
        let script = dir.join("pass_once.cmd");
        let content = format!(
            "@echo off\r\nif exist \"{log}\" (\r\n  >> \"{log}\" echo fail\r\n  exit /b 1\r\n)\r\n>> \"{log}\" echo pass\r\nexit /b 0\r\n",
            log = log.display()
        );
        fs::write(&script, content).unwrap();
        toml_cmd_path(&script)
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("pass_once.sh");
        let content = format!(
            "#!/bin/sh\nif [ -f \"{log}\" ]; then\n  printf 'fail\\n' >> \"{log}\"\n  exit 1\nfi\nprintf 'pass\\n' >> \"{log}\"\nexit 0\n",
            log = log.display()
        );
        fs::write(&script, content).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
        toml_cmd_path(&script)
    }
}

#[cfg(windows)]
fn current_priority_class() -> u32 {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetPriorityClass};
    // SAFETY: the pseudo handle of the current process is always valid.
    unsafe { GetPriorityClass(GetCurrentProcess()) }
}

#[cfg(not(windows))]
fn current_priority_class() -> u32 {
    0
}

fn append_cargo_event(log_path: &Path, kind: &str, task: &str, target_dir: &str) {
    let mut lock_os = log_path.as_os_str().to_os_string();
    lock_os.push(".lock");
    let _lock = FileLock::acquire(PathBuf::from(lock_os)).unwrap();
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
        .unwrap();
    writeln!(file, "{kind}\t{task}\t{target_dir}").unwrap();
}

#[test]
fn a_docs_only_branch_outside_the_packages_skips_the_builtin_rust_check() {
    let env = TestRepo::new();
    // Broken Rust source proves `cargo check --all-targets` would fail if it ran.
    setup_virtual_rust_workspace(&env, "this is intentionally broken rust syntax;\n");
    env.use_builtin_rust_land_check();

    let path = env.add_empty_worktree("t-001");
    fs::create_dir_all(path.join("docs")).unwrap();
    fs::write(path.join("docs/guide.md"), "# Guide\n").unwrap();
    git(&path, &["add", "docs/guide.md"]);
    git(&path, &["commit", "-m", "T-001: docs only"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    let landed = env.land("T-001", &path).unwrap();

    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    assert!(env.root().join("docs/guide.md").is_file());
    assert_eq!(landed.data["land_check"]["status"], "skipped");
    assert_eq!(landed.data["land_check"]["runs"], 0);
    let reason = landed.data["land_check"]["reason"]
        .as_str()
        .expect("skip reason in JSON");
    assert!(reason.contains("docs/guide.md"), "{reason}");
    assert!(reason.contains("Cargo package"), "{reason}");

    let entry = last_land_journal_entry(&env.store);
    assert_eq!(entry["details"]["land_check"]["status"], "skipped");
    assert_eq!(entry["details"]["land_check"]["runs"], 0);
    assert_eq!(entry["details"]["land_check"]["reason"], reason);
}

#[test]
fn the_builtin_rust_check_runs_only_for_the_outside_file_that_a_rust_file_names() {
    let env = TestRepo::new();
    fs::create_dir_all(env.root().join("ui/src")).unwrap();
    env.commit_on_main("ui/src/a.json", "{}\n", "add a.json");
    setup_virtual_rust_workspace(
        &env,
        "pub const A: &str = include_str!(\"../../../ui/src/a.json\");\n",
    );
    env.use_builtin_rust_land_check();

    let wt1 = env.add_empty_worktree("t-001");
    fs::write(wt1.join("ui/src/b.svelte"), "<p>b</p>\n").unwrap();
    git(&wt1, &["add", "ui/src/b.svelte"]);
    git(&wt1, &["commit", "-m", "T-001: b.svelte"]);
    let wt2 = env.add_empty_worktree("t-002");
    fs::write(wt2.join("ui/src/a.json"), "{\"a\": 1}\n").unwrap();
    git(&wt2, &["add", "ui/src/a.json"]);
    git(&wt2, &["commit", "-m", "T-002: a.json"]);
    env.set_state(
        PhaseKind::Code,
        vec![
            record("T-001", &wt1, "t-001"),
            record("T-002", &wt2, "t-002"),
        ],
    );

    let skipped = env.land("T-001", &wt1).unwrap();
    assert_eq!(skipped.data["land_check"]["status"], "skipped");
    assert!(skipped.data["land_check"].get("referenced").is_none());

    let checked = env.land("T-002", &wt2).unwrap();
    assert_eq!(checked.data["land_check"]["status"], "passed");
    assert_eq!(checked.data["land_check"]["runs"], 1);
    let expected = serde_json::json!([
        { "path": "ui/src/a.json", "named_by": "crates/app/src/lib.rs" }
    ]);
    assert_eq!(checked.data["land_check"]["referenced"], expected);
    let entry = last_land_journal_entry(&env.store);
    assert_eq!(entry["details"]["land_check"]["referenced"], expected);
}

#[test]
fn owner_configured_land_check_never_skips_docs_branch_and_repeats_outside_clean_ignore() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    let log = env.tmp.path().join("runs.log");
    let cmd = install_count_script(env.tmp.path(), &log);
    // Explicitly configured land_check_cmd (DEC-063) even with a Rust workspace.
    let toml = format!(
        "presets = [\"rust\"]\ntarget_branch = \"main\"\nland_check_cmd = \"{cmd}\"\ntest_cmd = \"echo test\"\nbuild_cmd = \"echo build\"\nlive_check_cmd = \"echo live\"\nclean_cmd = \"echo clean\"\n"
    );
    accepted::write_accepted_bytes(&env.repo, toml.as_bytes()).unwrap();

    let path = env.add_empty_worktree("t-001");
    fs::create_dir_all(path.join("docs")).unwrap();
    fs::write(path.join("docs/guide.md"), "# Guide\n").unwrap();
    git(&path, &["add", "docs/guide.md"]);
    git(&path, &["commit", "-m", "T-001: docs only"]);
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
        assert_eq!(
            count_lines(&log),
            1,
            "configured land_check_cmd must run on the branch itself"
        );

        fs::create_dir_all(env.root().join("docs")).unwrap();
        env.commit_on_main("docs/other.md", "other\n", "T-009: other doc");
        drop(holder);
        land.join().unwrap().unwrap()
    });

    assert_eq!(
        count_lines(&log),
        2,
        "configured land_check_cmd must repeat whenever target moves outside clean_ignore"
    );
    assert_eq!(landed.data["land_check"]["status"], "repeated");
    assert_eq!(landed.data["land_check"]["runs"], 2);
}

#[test]
fn a_failing_second_check_lands_nothing() {
    let env = TestRepo::new();
    let log = env.tmp.path().join("runs.log");
    let cmd = install_pass_once_then_fail_script(env.tmp.path(), &log);
    env.set_land_check(&cmd);

    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    let line = LandLine::at(env.repo.phase_dir());

    let (err, main_after_move) = thread::scope(|scope| {
        let holder = line.acquire("T-009", |_| {}).unwrap();
        let land = scope.spawn(|| env.land("T-001", &path));
        let deadline = Instant::now();
        while line.snapshot().waiting.is_empty() {
            assert!(deadline.elapsed() < Duration::from_secs(120), "T-001 waits");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(count_lines(&log), 1, "first check passed before lock");

        fs::create_dir_all(env.root().join("src")).unwrap();
        env.commit_on_main("src/break.rs", "pub fn broken() {}\n", "T-009: move main");
        let moved_sha = env.main_sha();
        drop(holder);
        (land.join().unwrap().unwrap_err(), moved_sha)
    });

    assert_eq!(count_lines(&log), 2, "second check ran under lock");
    assert_eq!(err.code(), "command_failed");
    assert!(err.to_string().contains("nothing was merged"), "{err}");
    assert_eq!(
        env.main_sha(),
        main_after_move,
        "target must not move on failing second check"
    );
    assert!(
        env.store
            .read_unlocked()
            .unwrap()
            .land_for("T-001")
            .is_none(),
        "no land may be recorded"
    );
    assert!(env.todo_calls().is_empty(), "{:?}", env.todo_calls());
}

#[test]
fn builtin_rust_check_reuses_outside_packages_and_catches_breaking_rs_move() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn helper() -> i32 { 1 }\n");
    env.use_builtin_rust_land_check();

    // T-001 edits Rust code; main moves only in docs/notes.md -> built-in check is reused.
    let wt1 = env.add_empty_worktree("t-001");
    fs::create_dir_all(wt1.join("crates/app/tests")).unwrap();
    fs::write(
        wt1.join("crates/app/tests/use_helper.rs"),
        "#[test]\nfn calls_helper() { assert_eq!(app::helper(), 1); }\n",
    )
    .unwrap();
    git(&wt1, &["add", "crates/app/tests/use_helper.rs"]);
    git(&wt1, &["commit", "-m", "T-001: test helper"]);

    // T-002 also calls helper(); main will rename helper() in crates/app/src/lib.rs
    // while T-002 waits, so the repeated built-in cargo check fails and lands nothing.
    let wt2 = env.add_empty_worktree("t-002");
    fs::create_dir_all(wt2.join("crates/app/tests")).unwrap();
    fs::write(
        wt2.join("crates/app/tests/use_helper_two.rs"),
        "#[test]\nfn calls_helper_two() { assert_eq!(app::helper(), 1); }\n",
    )
    .unwrap();
    git(&wt2, &["add", "crates/app/tests/use_helper_two.rs"]);
    git(&wt2, &["commit", "-m", "T-002: second helper caller"]);

    env.set_state(
        PhaseKind::Code,
        vec![
            record("T-001", &wt1, "t-001"),
            record("T-002", &wt2, "t-002"),
        ],
    );
    let line = LandLine::at(env.repo.phase_dir());

    let landed = thread::scope(|scope| {
        let holder = line.acquire("T-009", |_| {}).unwrap();
        let land = scope.spawn(|| env.land("T-001", &wt1));
        let deadline = Instant::now();
        while line.snapshot().waiting.is_empty() {
            assert!(deadline.elapsed() < Duration::from_secs(60), "T-001 waits");
            thread::sleep(Duration::from_millis(20));
        }
        fs::create_dir_all(env.root().join("docs")).unwrap();
        env.commit_on_main("docs/notes.md", "notes\n", "T-009: docs only");
        drop(holder);
        land.join().unwrap().unwrap()
    });
    assert_eq!(landed.data["land_check"]["status"], "reused");
    assert_eq!(landed.data["land_check"]["runs"], 1);
    assert!(
        landed.data["land_check"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("docs/notes.md")
    );

    let (err, main_after_break) = thread::scope(|scope| {
        let holder = line.acquire("T-009", |_| {}).unwrap();
        let land = scope.spawn(|| env.land("T-002", &wt2));
        let deadline = Instant::now();
        while line.snapshot().waiting.is_empty() {
            assert!(deadline.elapsed() < Duration::from_secs(60), "T-002 waits");
            thread::sleep(Duration::from_millis(20));
        }
        env.commit_on_main(
            "crates/app/src/lib.rs",
            "pub fn helper_v2() -> i32 { 2 }\n",
            "T-009: rename helper",
        );
        let sha = env.main_sha();
        drop(holder);
        (land.join().unwrap().unwrap_err(), sha)
    });

    assert_eq!(err.code(), "command_failed");
    assert!(err.to_string().contains("nothing was merged"), "{err}");
    assert_eq!(env.main_sha(), main_after_break);
    assert!(
        env.store
            .read_unlocked()
            .unwrap()
            .land_for("T-002")
            .is_none()
    );
}

/// Not a test by itself: invoked as `land_check_cmd` to record its own priority
/// class to `PRIORITY_OUT_ENV`.
#[test]
fn land_priority_helper() {
    let Some(out) = std::env::var_os(PRIORITY_OUT_ENV) else {
        return;
    };
    fs::write(out, current_priority_class().to_string()).unwrap();
}

/// Not a test by itself: invoked by a fake `cargo` wrapper on `PATH` to record
/// `CARGO_TARGET_DIR` and optionally pause on a barrier file.
#[test]
fn fake_cargo_helper() {
    let Some(log_path) = std::env::var_os(FAKE_CARGO_LOG_ENV) else {
        return;
    };
    let log_path = PathBuf::from(log_path);
    let task = std::env::var("PHASE_TASK").unwrap_or_else(|_| "<unknown>".to_owned());
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .filter(|value| !value.is_empty())
        .map_or_else(
            || UNSET_TARGET_DIR.to_owned(),
            |value| value.to_string_lossy().into_owned(),
        );

    append_cargo_event(&log_path, "enter", &task, &target_dir);

    if let Some(barrier_dir) = std::env::var_os(FAKE_CARGO_BARRIER_DIR_ENV) {
        let barrier_dir = PathBuf::from(barrier_dir);
        fs::write(barrier_dir.join(format!("{task}.started")), "started\n").unwrap();
        if barrier_dir.join(format!("{task}.wait")).is_file() {
            let go = barrier_dir.join(format!("{task}.go"));
            let deadline = Instant::now();
            while !go.is_file() {
                assert!(
                    deadline.elapsed() < Duration::from_secs(120),
                    "fake_cargo_helper timed out waiting for {}",
                    go.display()
                );
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    append_cargo_event(&log_path, "leave", &task, &target_dir);
}
