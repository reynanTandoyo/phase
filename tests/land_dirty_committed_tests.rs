//! Integration tests for `phase land` (T-115, T-116, T-117, T-118, T-119, DEC-037),

#[path = "support/land_1.rs"]
mod support1;
#[path = "support/land_2.rs"]
mod support2;

use phase::cmd::land::CleanMainWait;
use phase::cmd::status;
use phase::error::EXIT_REFUSED;
use phase::queue::LandLine;
use phase::state::PhaseKind;
use phase::todo_cli::TodoCli;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};
use support1::*;
use support2::*;

fn wait_for_land_reason(line: &LandLine, expected: &str) {
    let deadline = Instant::now();
    while line
        .snapshot()
        .holder
        .and_then(|holder| holder.reason)
        .as_deref()
        != Some(expected)
    {
        assert!(
            deadline.elapsed() < Duration::from_secs(120),
            "timed out waiting for land reason `{expected}`, got {:?}",
            line.snapshot()
        );
        thread::sleep(Duration::from_millis(10));
    }
}

/// Runs git in `dir`, retrying when another thread's `git merge --ff-only`
/// briefly holds `.git/index.lock`.
fn git_retry_busy(dir: &Path, args: &[&str]) {
    for attempt in 0..30 {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        if output.status.success() {
            return;
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("index.lock") && attempt + 1 < 30 {
            thread::sleep(Duration::from_millis(20));
            continue;
        }
        panic!("git {args:?} failed: {stderr}");
    }
}

#[test]
fn a_dirty_file_committed_during_the_wait_lets_the_land_finish_and_status_shows_the_reason() {
    let env = TestRepo::new();
    env.commit_on_main(
        "app.txt",
        "line 1\nline 2\nline 3\nline 4\nline 5\n",
        "setup multi-line app",
    );
    let log = env.tmp.path().join("runs.log");
    let cmd = install_count_script(env.tmp.path(), &log);
    env.set_land_check(&cmd);

    let path = env.add_empty_worktree("t-001");
    fs::write(
        path.join("app.txt"),
        "branch 1\nline 2\nline 3\nline 4\nline 5\n",
    )
    .unwrap();
    git(&path, &["commit", "-am", "T-001: edit line 1"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    // Uncommitted non-conflicting change on main in the same file.
    fs::write(
        env.root().join("app.txt"),
        "line 1\nline 2\nline 3\nline 4\nmain 5\n",
    )
    .unwrap();

    let line = LandLine::at(env.repo.phase_dir());
    let wait = CleanMainWait {
        retry_interval: Duration::from_millis(80),
        wait_limit: Duration::from_secs(10),
    };

    let (landed, progress) = thread::scope(|scope| {
        let land = scope.spawn(|| env.land_with_progress("T-001", &path, wait));
        wait_for_land_reason(&line, "waits for a clean main checkout (app.txt)");

        let report = status::run_in(&env.repo, &TodoCli::new(env.todo.as_os_str())).unwrap();
        assert!(
            report
                .human
                .contains("Land: T-001 waits for a clean main checkout (app.txt)"),
            "{}",
            report.human
        );
        assert_eq!(
            report.data["land"]["holder"]["reason"],
            "waits for a clean main checkout (app.txt)"
        );

        git_retry_busy(env.root(), &["add", "app.txt"]);
        git_retry_busy(env.root(), &["commit", "-m", "main: edit line 5"]);

        let (result, lines) = land.join().unwrap();
        (result.unwrap(), lines)
    });

    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    assert_eq!(
        fs::read_to_string(env.root().join("app.txt")).unwrap(),
        "branch 1\nline 2\nline 3\nline 4\nmain 5\n"
    );
    // Target moved in app.txt (outside clean_ignore), so DEC-070 repeats the check.
    assert_eq!(count_lines(&log), 2);
    assert_eq!(landed.data["land_check"]["status"], "repeated");
    assert_eq!(landed.data["land_check"]["runs"], 2);

    // Pre-check warning named app.txt before the first check ran.
    let warn_pos = progress
        .iter()
        .position(|line| line.contains("uncommitted changes") && line.contains("app.txt"))
        .unwrap_or_else(|| panic!("missing pre-check warning: {progress:?}"));
    let check_pos = progress
        .iter()
        .position(|line| line.starts_with("Running land check"))
        .unwrap_or_else(|| panic!("missing check line: {progress:?}"));
    assert!(warn_pos < check_pos, "{progress:?}");

    // Cache file is deleted after the land, and status no longer shows Land:.
    assert!(
        !env.repo
            .phase_dir()
            .join("run")
            .join("land-check-T-001.json")
            .exists()
    );
    let after = status::run_in(&env.repo, &TodoCli::new(env.todo.as_os_str())).unwrap();
    assert!(!after.human.contains("Land: "), "{}", after.human);
}

#[test]
fn a_dirty_clean_ignore_file_committed_during_wait_reuses_the_land_check() {
    let env = TestRepo::new();
    env.commit_on_main(
        "TODO.md",
        "line 1\nline 2\nline 3\nline 4\nline 5\n",
        "setup TODO.md",
    );
    let log = env.tmp.path().join("runs.log");
    let cmd = install_count_script(env.tmp.path(), &log);
    env.set_land_check(&cmd);

    let path = env.add_empty_worktree("t-001");
    fs::write(
        path.join("TODO.md"),
        "branch 1\nline 2\nline 3\nline 4\nline 5\n",
    )
    .unwrap();
    git(&path, &["commit", "-am", "T-001: edit TODO"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    fs::write(
        env.root().join("TODO.md"),
        "line 1\nline 2\nline 3\nline 4\nmain 5\n",
    )
    .unwrap();

    let line = LandLine::at(env.repo.phase_dir());
    let wait = CleanMainWait {
        retry_interval: Duration::from_millis(80),
        wait_limit: Duration::from_secs(10),
    };

    let landed = thread::scope(|scope| {
        let land = scope.spawn(|| env.land_with_wait("T-001", &path, wait));
        wait_for_land_reason(&line, "waits for a clean main checkout (TODO.md)");

        git_retry_busy(env.root(), &["add", "TODO.md"]);
        git_retry_busy(env.root(), &["commit", "-m", "main: edit TODO"]);

        land.join().unwrap().unwrap()
    });

    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    // Only TODO.md (in clean_ignore) moved, so DEC-070 keeps the previous pass.
    assert_eq!(count_lines(&log), 1);
    assert_eq!(landed.data["land_check"]["status"], "reused");
    assert_eq!(landed.data["land_check"]["runs"], 1);
    assert!(
        !env.repo
            .phase_dir()
            .join("run")
            .join("land-check-T-001.json")
            .exists()
    );
}

#[test]
fn dirty_main_wait_prints_files_once_and_again_when_they_change() {
    let env = TestRepo::new();
    env.commit_on_main("a.txt", "a0\n", "add a");
    env.commit_on_main("b.txt", "b0\n", "add b");

    let path = env.add_empty_worktree("t-001");
    fs::write(path.join("a.txt"), "a1\n").unwrap();
    fs::write(path.join("b.txt"), "b1\n").unwrap();
    git(&path, &["commit", "-am", "T-001: edit a and b"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);

    fs::write(env.root().join("a.txt"), "local a\n").unwrap();
    fs::write(env.root().join("b.txt"), "local b\n").unwrap();

    let line = LandLine::at(env.repo.phase_dir());
    let wait = CleanMainWait {
        retry_interval: Duration::from_millis(80),
        wait_limit: Duration::from_secs(60),
    };

    let (landed, progress) = thread::scope(|scope| {
        let land = scope.spawn(|| env.land_with_progress("T-001", &path, wait));
        wait_for_land_reason(&line, "waits for a clean main checkout (a.txt, b.txt)");
        // Let several retries pass with the same dirty files.
        thread::sleep(Duration::from_millis(200));

        git_retry_busy(env.root(), &["checkout", "--", "b.txt"]);
        wait_for_land_reason(&line, "waits for a clean main checkout (a.txt)");
        // While the land looks again, it has no reason to show for a moment.
        let start = Instant::now();
        loop {
            let report = status::run_in(&env.repo, &TodoCli::new(env.todo.as_os_str())).unwrap();
            let expected = "Land: T-001 waits for a clean main checkout (a.txt)";
            if report.human.contains(expected) {
                break;
            }
            assert!(start.elapsed() < wait.wait_limit, "{}", report.human);
        }

        git_retry_busy(env.root(), &["checkout", "--", "a.txt"]);
        let (result, lines) = land.join().unwrap();
        (result.unwrap(), lines)
    });

    assert_eq!(landed.data["task"], "T-001");
    let wait_lines: Vec<&str> = progress
        .iter()
        .map(String::as_str)
        .filter(|line| line.starts_with("Waiting for a clean main checkout"))
        .collect();
    assert_eq!(
        wait_lines,
        vec![
            "Waiting for a clean main checkout (a.txt, b.txt)...",
            "Waiting for a clean main checkout (a.txt)...",
        ]
    );
}

#[test]
fn dirty_main_timeout_refuses_naming_the_file_and_second_land_skips_the_check() {
    let env = TestRepo::new();
    let log = env.tmp.path().join("runs.log");
    let cmd = install_count_script(env.tmp.path(), &log);
    env.set_land_check(&cmd);

    let path = env.add_empty_worktree("t-001");
    fs::write(path.join("app.txt"), "branch edit\n").unwrap();
    git(&path, &["commit", "-am", "T-001: edit app"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    fs::write(env.root().join("app.txt"), "local edit\n").unwrap();

    let wait = CleanMainWait {
        retry_interval: Duration::from_millis(20),
        wait_limit: Duration::from_millis(80),
    };
    let (first, progress) = env.land_with_progress("T-001", &path, wait);
    let err = first.unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string()
            .contains("the main checkout has uncommitted changes in files this task changes:"),
        "{err}"
    );
    assert!(err.to_string().contains("app.txt"), "{err}");
    assert_eq!(count_lines(&log), 1);

    // Waiting message was printed only once during the retries.
    let wait_lines: Vec<&str> = progress
        .iter()
        .map(String::as_str)
        .filter(|line| line.starts_with("Waiting for a clean main checkout"))
        .collect();
    assert_eq!(
        wait_lines,
        vec!["Waiting for a clean main checkout (app.txt)..."]
    );

    // The passed check is saved in run/land-check-T-001.json.
    let cache_path = env
        .repo
        .phase_dir()
        .join("run")
        .join("land-check-T-001.json");
    assert!(cache_path.is_file(), "{}", cache_path.display());
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&cache_path).unwrap()).unwrap();
    assert_eq!(saved["source"], "configured");
    assert_eq!(saved["target_commit"], env.main_sha());
    assert_eq!(
        saved["head_commit"],
        git_stdout(&path, &["rev-parse", "HEAD"])
    );

    // Clean the main checkout and run phase land again: check must not run again.
    git(env.root(), &["checkout", "--", "app.txt"]);
    let landed = env.land("T-001", &path).unwrap();

    assert_eq!(count_lines(&log), 1, "second land must not re-run check");
    assert_eq!(landed.data["land_check"]["status"], "reused");
    assert_eq!(landed.data["land_check"]["runs"], 0);
    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    assert!(!cache_path.exists(), "cache file is deleted after land");
}

#[test]
fn second_land_with_changed_head_runs_the_check_again() {
    let env = TestRepo::new();
    let log = env.tmp.path().join("runs.log");
    let cmd = install_count_script(env.tmp.path(), &log);
    env.set_land_check(&cmd);

    let path = env.add_empty_worktree("t-001");
    fs::write(path.join("app.txt"), "branch edit\n").unwrap();
    git(&path, &["commit", "-am", "T-001: edit app"]);
    env.set_state(PhaseKind::Code, vec![record("T-001", &path, "t-001")]);
    fs::write(env.root().join("app.txt"), "local edit\n").unwrap();

    let wait = CleanMainWait {
        retry_interval: Duration::from_millis(20),
        wait_limit: Duration::from_millis(60),
    };
    env.land_with_wait("T-001", &path, wait).unwrap_err();
    assert_eq!(count_lines(&log), 1);
    let cache_path = env
        .repo
        .phase_dir()
        .join("run")
        .join("land-check-T-001.json");
    assert!(cache_path.is_file());

    // Clean main and add a new commit on the branch so HEAD changes.
    git(env.root(), &["checkout", "--", "app.txt"]);
    fs::write(path.join("more.txt"), "more\n").unwrap();
    git(&path, &["add", "more.txt"]);
    git(&path, &["commit", "-m", "T-001: more work"]);

    let landed = env.land("T-001", &path).unwrap();

    assert_eq!(count_lines(&log), 2, "changed head must run check again");
    assert_eq!(landed.data["land_check"]["status"], "passed");
    assert_eq!(landed.data["land_check"]["runs"], 1);
    assert_eq!(env.main_sha(), git_stdout(&path, &["rev-parse", "HEAD"]));
    assert!(!cache_path.exists(), "cache file is deleted after land");
}
