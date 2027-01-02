//! Integration tests for `phase land` (T-115, T-116, T-117, T-118, T-119, DEC-037),

#[path = "support/land_1.rs"]
mod support1;
#[path = "support/land_2.rs"]
mod support2;

use phase::accepted;
use phase::cmd::finish::same_path;
use phase::cmd::land::shared_land_check_target_dir;

use phase::queue::{LandCheckLine, Queue, Request, Target};
use phase::state::PhaseKind;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use support1::*;
use support2::*;
use tempfile::TempDir;

fn run_phase_land_binary(
    dir: &Path,
    queue_dir: &Path,
    priority_out: &Path,
    args: &[&str],
) -> std::process::Output {
    let mut paths = vec![fake_todo_bin_dir().to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let mut command = Command::new(env!("CARGO_BIN_EXE_phase"));
    command
        .env("PATH", std::env::join_paths(paths).unwrap())
        .args(args)
        .arg("--dir")
        .arg(dir)
        .env("PHASE_QUEUE_DIR", queue_dir)
        .env_remove("PHASE_QUEUE_TOKEN")
        .env(PRIORITY_OUT_ENV, priority_out)
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::NORMAL_PRIORITY_CLASS;
        // `phase run test` runs this suite at below-normal priority; start
        // `phase` at normal priority so lowering is proven.
        command.creation_flags(NORMAL_PRIORITY_CLASS);
    }
    command.output().unwrap()
}

#[test]
fn land_check_runs_at_below_normal_priority_outside_the_machine_queue() {
    let env = TestRepo::new();
    let exe = std::env::current_exe().unwrap();
    let cmd = format!(
        "\\\"{}\\\" --exact {} --ignored --nocapture",
        toml_cmd_path(&exe),
        helpers::helper_name("land_priority_helper")
    );
    env.set_land_check(&cmd);

    let path = env.add_worktree("t-001");
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    // Hold the machine-wide Compute lane: land checks stay outside the queue
    // because CODE never waits (DEC-074).
    let queue_dir = TempDir::new().unwrap();
    let _compute = Queue::at(queue_dir.path())
        .acquire(
            &Request {
                target: Target::Test,
                repo_root: env.root().to_path_buf(),
                expected_ms: None,
                alone: false,
                expected_peak_bytes: None,
            },
            false,
            |_| {},
        )
        .unwrap();

    let check_out = env.tmp.path().join("priority-check.txt");
    let output = run_phase_land_binary(
        &path,
        queue_dir.path(),
        &check_out,
        &["land", "T-001", "--check"],
    );
    assert!(
        output.status.success(),
        "phase land --check failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let check_class: u32 = fs::read_to_string(&check_out)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    let land_out = env.tmp.path().join("priority-land.txt");
    let output = run_phase_land_binary(&path, queue_dir.path(), &land_out, &["land", "T-001"]);
    assert!(
        output.status.success(),
        "phase land failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let land_class: u32 = fs::read_to_string(&land_out)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));

    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS;
        assert_eq!(check_class, BELOW_NORMAL_PRIORITY_CLASS);
        assert_eq!(land_class, BELOW_NORMAL_PRIORITY_CLASS);
    }
    #[cfg(not(windows))]
    {
        assert_eq!(check_class, 0);
        assert_eq!(land_class, 0);
    }
}

#[test]
fn fresh_worktrees_share_cargo_target_dir_and_check_one_after_the_other() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    env.use_builtin_rust_land_check();

    let wt1 = add_rust_worktree(&env, "t-001", "one.rs");
    let wt2 = add_rust_worktree(&env, "t-002", "two.rs");
    assert!(!wt1.join("target").exists());
    assert!(!wt2.join("target").exists());
    env.set_state(
        PhaseKind::Code,
        vec![
            record("T-001", &wt1, "t-001"),
            record("T-002", &wt2, "t-002"),
        ],
    );

    let fake_cargo = install_fake_cargo(env.tmp.path());
    let log = env.tmp.path().join("cargo-events.log");
    let barrier = env.tmp.path().join("barrier");
    fs::create_dir_all(&barrier).unwrap();
    fs::write(barrier.join("T-001.wait"), "wait\n").unwrap();
    let check_line = LandCheckLine::at(env.repo.phase_dir());

    let (out1, out2) = thread::scope(|scope| {
        let t1 = scope.spawn(|| {
            run_phase_land_with_fake_cargo(
                &wt1,
                &fake_cargo,
                &log,
                Some(&barrier),
                None,
                &["land", "T-001"],
            )
        });
        let deadline = Instant::now();
        while !barrier.join("T-001.started").is_file() {
            assert!(
                deadline.elapsed() < Duration::from_secs(120),
                "T-001 never started fake cargo"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            check_line
                .snapshot()
                .holder
                .as_ref()
                .map(|h| h.task.as_str()),
            Some("T-001")
        );

        let t2 = scope.spawn(|| {
            run_phase_land_with_fake_cargo(
                &wt2,
                &fake_cargo,
                &log,
                Some(&barrier),
                None,
                &["land", "T-002"],
            )
        });
        let deadline = Instant::now();
        while !check_line
            .snapshot()
            .waiting
            .iter()
            .any(|entry| entry.task == "T-002")
        {
            assert!(
                deadline.elapsed() < Duration::from_secs(120),
                "T-002 never joined land-check line"
            );
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(300));
        assert!(
            !barrier.join("T-002.started").exists(),
            "T-002 must wait until T-001 finishes its check"
        );

        fs::write(barrier.join("T-001.go"), "go\n").unwrap();
        (t1.join().unwrap(), t2.join().unwrap())
    });

    assert!(
        out1.status.success(),
        "T-001 failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out1.stdout),
        String::from_utf8_lossy(&out1.stderr)
    );
    assert!(
        out2.status.success(),
        "T-002 failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out2.stdout),
        String::from_utf8_lossy(&out2.stderr)
    );

    let events = parse_cargo_events(&log);
    assert!(events.len() >= 4, "{events:?}");
    let (pairs, remainder) = events.as_chunks::<2>();
    assert!(remainder.is_empty(), "{events:?}");
    let expected_dir = shared_land_check_target_dir(env.root());
    for [enter, leave] in pairs {
        assert_eq!(enter.0, "enter", "{events:?}");
        assert_eq!(leave.0, "leave", "{events:?}");
        assert_eq!(enter.1, leave.1, "{events:?}");
        assert_eq!(enter.2, leave.2, "{events:?}");
        assert!(
            same_path(Path::new(&enter.2), &expected_dir),
            "expected {}, got {} in {events:?}",
            expected_dir.display(),
            enter.2
        );
    }
    assert_eq!(events[0].1, "T-001", "{events:?}");
    assert_eq!(events[2].1, "T-002", "{events:?}");
    assert_eq!(events[0].2, events[2].2, "{events:?}");

    let stderr2 = String::from_utf8_lossy(&out2.stderr);
    assert!(
        stderr2.contains("waiting for the land check, held by T-001 (pid "),
        "{stderr2}"
    );
    assert!(stderr2.contains("; 1 ahead of you"), "{stderr2}");
    assert!(!check_line.snapshot().busy);
    assert!(check_line.snapshot().waiting.is_empty());
    assert!(expected_dir.join("tree").is_dir());
    assert!(expected_dir.join("tree.index").is_file());
    assert!(expected_dir.join("tree/crates/app/src/one.rs").is_file());
    assert!(expected_dir.join("tree/crates/app/src/two.rs").is_file());
}

#[test]
fn worktree_with_own_target_folder_waits_and_uses_the_shared_folder() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    env.use_builtin_rust_land_check();

    let wt = add_rust_worktree(&env, "t-001", "one.rs");
    fs::create_dir_all(wt.join("target")).unwrap();
    env.set_state(PhaseKind::Code, vec![record("T-001", &wt, "t-001")]);

    let fake_cargo = install_fake_cargo(env.tmp.path());
    let log = env.tmp.path().join("cargo-events.log");
    let check_line = LandCheckLine::at(env.repo.phase_dir());
    let check_holder = check_line.acquire("T-009", |_| {}).unwrap();

    let out = thread::scope(|scope| {
        let t = scope.spawn(|| {
            run_phase_land_with_fake_cargo(&wt, &fake_cargo, &log, None, None, &["land", "T-001"])
        });
        let deadline = Instant::now();
        while !check_line
            .snapshot()
            .waiting
            .iter()
            .any(|entry| entry.task == "T-001")
        {
            assert!(
                deadline.elapsed() < Duration::from_secs(120),
                "T-001 never joined land-check line"
            );
            thread::sleep(Duration::from_millis(10));
        }
        drop(check_holder);
        t.join().unwrap()
    });
    assert!(
        out.status.success(),
        "phase land failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("waiting for the land check, held by T-009 (pid "),
        "{stderr}"
    );

    let events = parse_cargo_events(&log);
    assert_eq!(events.len(), 2, "{events:?}");
    let expected_dir = shared_land_check_target_dir(env.root());
    assert!(
        same_path(Path::new(&events[0].2), &expected_dir),
        "expected {}, got {} in {events:?}",
        expected_dir.display(),
        events[0].2
    );
    assert!(expected_dir.join("tree/crates/app/src/one.rs").is_file());
}

#[test]
fn worktree_with_own_target_folder_check_only_waits_and_uses_the_shared_folder() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    env.use_builtin_rust_land_check();

    let wt = add_rust_worktree(&env, "t-001", "one.rs");
    fs::create_dir_all(wt.join("target")).unwrap();
    env.set_state(PhaseKind::Code, vec![record("T-001", &wt, "t-001")]);

    let fake_cargo = install_fake_cargo(env.tmp.path());
    let log = env.tmp.path().join("cargo-events.log");
    let check_line = LandCheckLine::at(env.repo.phase_dir());
    let check_holder = check_line.acquire("T-009", |_| {}).unwrap();

    let out = thread::scope(|scope| {
        let t = scope.spawn(|| {
            run_phase_land_with_fake_cargo(
                &wt,
                &fake_cargo,
                &log,
                None,
                None,
                &["land", "T-001", "--check"],
            )
        });
        let deadline = Instant::now();
        while !check_line
            .snapshot()
            .waiting
            .iter()
            .any(|entry| entry.task == "T-001")
        {
            assert!(
                deadline.elapsed() < Duration::from_secs(120),
                "T-001 never joined land-check line"
            );
            thread::sleep(Duration::from_millis(10));
        }
        drop(check_holder);
        t.join().unwrap()
    });
    assert!(
        out.status.success(),
        "phase land --check failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("waiting for the land check, held by T-009 (pid "),
        "{stderr}"
    );

    let events = parse_cargo_events(&log);
    assert_eq!(events.len(), 2, "{events:?}");
    let expected_dir = shared_land_check_target_dir(env.root());
    assert!(
        same_path(Path::new(&events[0].2), &expected_dir),
        "expected {}, got {} in {events:?}",
        expected_dir.display(),
        events[0].2
    );
    assert!(expected_dir.join("tree/crates/app/src/one.rs").is_file());
}

#[test]
fn existing_cargo_target_dir_is_kept_and_does_not_wait() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    env.use_builtin_rust_land_check();

    let wt = add_rust_worktree(&env, "t-001", "one.rs");
    assert!(!wt.join("target").exists());
    env.set_state(PhaseKind::Code, vec![record("T-001", &wt, "t-001")]);

    let fake_cargo = install_fake_cargo(env.tmp.path());
    let log = env.tmp.path().join("cargo-events.log");
    let custom_target = env.tmp.path().join("custom-target");
    let _check_holder = LandCheckLine::at(env.repo.phase_dir())
        .acquire("T-009", |_| {})
        .unwrap();

    let out = run_phase_land_with_fake_cargo(
        &wt,
        &fake_cargo,
        &log,
        None,
        Some(&custom_target),
        &["land", "T-001"],
    );
    assert!(
        out.status.success(),
        "phase land failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let events = parse_cargo_events(&log);
    assert_eq!(events.len(), 2, "{events:?}");
    assert!(
        same_path(Path::new(&events[0].2), &custom_target),
        "expected {}, got {}",
        custom_target.display(),
        events[0].2
    );
    assert!(
        !shared_land_check_target_dir(env.root())
            .join("tree")
            .exists()
    );
}

#[test]
fn owner_land_check_cmd_gets_no_cargo_target_dir_and_does_not_wait() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    let toml = "presets = [\"rust\"]\ntarget_branch = \"main\"\nland_check_cmd = \"cargo check --all-targets\"\ntest_cmd = \"echo test\"\nbuild_cmd = \"echo build\"\nlive_check_cmd = \"echo live\"\nclean_cmd = \"echo clean\"\n";
    accepted::write_accepted_bytes(&env.repo, toml.as_bytes()).unwrap();

    let wt = add_rust_worktree(&env, "t-001", "one.rs");
    assert!(!wt.join("target").exists());
    env.set_state(PhaseKind::Code, vec![record("T-001", &wt, "t-001")]);

    let fake_cargo = install_fake_cargo(env.tmp.path());
    let log = env.tmp.path().join("cargo-events.log");
    let _check_holder = LandCheckLine::at(env.repo.phase_dir())
        .acquire("T-009", |_| {})
        .unwrap();

    let out =
        run_phase_land_with_fake_cargo(&wt, &fake_cargo, &log, None, None, &["land", "T-001"]);
    assert!(
        out.status.success(),
        "phase land failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let events = parse_cargo_events(&log);
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[0].2, UNSET_TARGET_DIR, "{events:?}");
    assert!(
        !shared_land_check_target_dir(env.root())
            .join("tree")
            .exists()
    );
}

#[test]
fn shared_target_folder_is_not_used_when_git_does_not_ignore_it() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    env.use_builtin_rust_land_check();
    env.commit_on_main(".gitignore", "Cargo.lock\n", "stop ignoring target");
    // Isolate from any user-level global excludes file so git really does not ignore target.
    let empty_excludes = env.tmp.path().join("empty-excludes");
    fs::write(&empty_excludes, "").unwrap();
    git(
        env.root(),
        &[
            "config",
            "core.excludesFile",
            empty_excludes.to_str().unwrap(),
        ],
    );

    let wt = add_rust_worktree(&env, "t-001", "one.rs");
    assert!(!wt.join("target").exists());
    env.set_state(PhaseKind::Code, vec![record("T-001", &wt, "t-001")]);

    let fake_cargo = install_fake_cargo(env.tmp.path());
    let log = env.tmp.path().join("cargo-events.log");
    let _check_holder = LandCheckLine::at(env.repo.phase_dir())
        .acquire("T-009", |_| {})
        .unwrap();

    let out =
        run_phase_land_with_fake_cargo(&wt, &fake_cargo, &log, None, None, &["land", "T-001"]);
    assert!(
        out.status.success(),
        "phase land failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let events = parse_cargo_events(&log);
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[0].2, UNSET_TARGET_DIR, "{events:?}");
    assert!(
        !shared_land_check_target_dir(env.root())
            .join("tree")
            .exists()
    );
}
