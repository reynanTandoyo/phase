//! Integration tests for running the built-in Rust land check in the fixed
//! folder `<main checkout>/target/phase-land-check/tree` (T-459, GitHub #81).

#[path = "support/land_1.rs"]
mod support1;
#[path = "support/land_2.rs"]
mod support2;

use phase::accepted;
use phase::build_cache::measure_build_cache;
use phase::cli::FinishArgs;
use phase::cmd::Ctx;
use phase::cmd::finish::{run_in as finish_run_in, same_path};
use phase::cmd::land::{CleanMainWait, shared_land_check_target_dir};
use phase::land_tree;
use phase::queue::LandCheckLine;
use phase::state::PhaseKind;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};
use support1::*;
use support2::*;

/// Writes `go` on drop so a panicking test thread never leaves a barriered
/// `build.rs` waiting for its full timeout.
struct ReleaseOnDrop(PathBuf);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        let _ = fs::write(&self.0, "go\n");
    }
}

/// Recursively collects every regular file named `target_name` under `root`.
fn find_files_named(root: &Path, target_name: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().is_some_and(|name| name == target_name) {
                found.push(path);
            }
        }
    }
    found
}

/// Sums the byte sizes of all regular files under `root`.
fn dir_bytes(root: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                total += meta.len();
            }
        }
    }
    total
}

#[test]
fn second_task_sees_constant_added_by_first_even_from_older_worktree() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    env.use_builtin_rust_land_check();

    // Create T-002's worktree first so its checkout is older than T-001's.
    let wt2 = env.add_empty_worktree("t-002");
    thread::sleep(Duration::from_millis(50));
    let wt1 = env.add_empty_worktree("t-001");

    fs::write(
        wt1.join("crates/app/src/lib.rs"),
        "pub const FROM_FIRST: i32 = 42;\npub fn ok() -> i32 { FROM_FIRST }\n",
    )
    .unwrap();
    git(&wt1, &["add", "crates/app/src/lib.rs"]);
    git(&wt1, &["commit", "-m", "T-001: add FROM_FIRST"]);

    env.set_state(
        PhaseKind::Code,
        vec![
            record("T-001", &wt1, "t-001"),
            record("T-002", &wt2, "t-002"),
        ],
    );

    // Warm the shared cache from the older worktree before T-001 adds FROM_FIRST.
    env.land_check("T-002", &wt2).unwrap();
    let cache_dir = shared_land_check_target_dir(env.root());
    assert!(cache_dir.join("tree").is_dir());
    assert!(cache_dir.join("tree.index").is_file());

    // Now T-002 depends on FROM_FIRST while its branch is still based on the older main.
    fs::create_dir_all(wt2.join("crates/app/tests")).unwrap();
    fs::write(
        wt2.join("crates/app/tests/uses_first.rs"),
        "#[test]\nfn sees_first() { assert_eq!(app::FROM_FIRST, 42); }\n",
    )
    .unwrap();
    git(&wt2, &["add", "crates/app/tests/uses_first.rs"]);
    git(&wt2, &["commit", "-m", "T-002: use FROM_FIRST"]);

    let first = env.land("T-001", &wt1).unwrap();
    assert_eq!(first.data["land_check"]["status"], "passed");

    let second = env.land("T-002", &wt2).unwrap();
    assert_eq!(second.data["land_check"]["status"], "passed");
    assert_eq!(env.main_sha(), git_stdout(&wt2, &["rev-parse", "HEAD"]));
    assert!(env.root().join("crates/app/tests/uses_first.rs").is_file());
    assert!(!wt1.join("target").exists());
    assert!(!wt2.join("target").exists());
    assert!(
        fs::read_to_string(cache_dir.join("tree/crates/app/src/lib.rs"))
            .unwrap()
            .contains("FROM_FIRST")
    );
}

#[test]
fn build_script_output_names_fixed_folder_not_first_worktree() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(
        &env,
        "include!(concat!(env!(\"OUT_DIR\"), \"/where.rs\"));\npub fn ok() -> &'static str { BUILD_DIR }\n",
    );
    let build_rs = concat!(
        "use std::env;\n",
        "use std::fs;\n",
        "use std::path::PathBuf;\n",
        "fn main() {\n",
        "    let out = PathBuf::from(env::var_os(\"OUT_DIR\").unwrap());\n",
        "    let dir = env::var(\"CARGO_MANIFEST_DIR\").unwrap();\n",
        "    fs::write(out.join(\"where.rs\"), format!(\"pub const BUILD_DIR: &str = {dir:?};\\n\")).unwrap();\n",
        "    fs::write(out.join(\"where.txt\"), &dir).unwrap();\n",
        "    println!(\"cargo::rerun-if-changed=build.rs\");\n",
        "}\n",
    );
    env.commit_on_main("crates/app/build.rs", build_rs, "add build script");
    env.use_builtin_rust_land_check();

    let wt1 = add_rust_worktree(&env, "t-001", "one.rs");
    let wt2 = add_rust_worktree(&env, "t-002", "two.rs");
    env.set_state(
        PhaseKind::Code,
        vec![
            record("T-001", &wt1, "t-001"),
            record("T-002", &wt2, "t-002"),
        ],
    );

    env.land("T-001", &wt1).unwrap();
    env.land("T-002", &wt2).unwrap();

    let cache_dir = shared_land_check_target_dir(env.root());
    let expected_pkg = cache_dir.join("tree/crates/app");
    let outputs = find_files_named(&cache_dir.join("debug/build"), "where.txt");
    assert!(
        !outputs.is_empty(),
        "build script must have written where.txt under {}",
        cache_dir.display()
    );
    for output in outputs {
        let recorded = fs::read_to_string(&output).unwrap();
        assert!(
            same_path(Path::new(recorded.trim()), &expected_pkg),
            "expected {}, got {recorded:?}",
            expected_pkg.display()
        );
        let lower = recorded.to_lowercase();
        assert!(
            !lower.contains("t-001"),
            "build script output must not name the first task's worktree: {recorded}"
        );
        assert!(
            !lower.contains("t-002"),
            "build script output must not name the second task's worktree: {recorded}"
        );
    }
}

#[test]
fn land_check_flag_sees_uncommitted_error_and_failures_hint_fixed_folder() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    env.use_builtin_rust_land_check();

    let wt = add_rust_worktree(&env, "t-001", "one.rs");
    env.set_state(PhaseKind::Code, vec![record("T-001", &wt, "t-001")]);

    env.land_check("T-001", &wt).unwrap();

    // Uncommitted type error in the worktree (unstaged).
    fs::write(
        wt.join("crates/app/src/lib.rs"),
        "pub fn ok() -> i32 { \"not a number\" }\n",
    )
    .unwrap();
    let status_before = git_stdout(&wt, &["status", "--porcelain"]);

    let check_err = env.land_check("T-001", &wt).unwrap_err();
    assert_eq!(check_err.code(), "command_failed");
    assert!(
        check_err
            .to_string()
            .contains("land check `cargo check --all-targets` failed with exit "),
        "{check_err}"
    );
    let check_hint = check_err.hint().expect("hint on failed --check");
    assert!(
        check_hint.contains("target/phase-land-check/tree")
            && check_hint.contains("without files that git ignores"),
        "{check_hint}"
    );
    assert_eq!(
        git_stdout(&wt, &["status", "--porcelain"]),
        status_before,
        "phase land --check must leave the worktree index untouched"
    );

    // Committing the broken code and running phase land fails with the same fixed-folder hint.
    git(&wt, &["add", "crates/app/src/lib.rs"]);
    git(&wt, &["commit", "-m", "T-001: break build"]);
    let land_err = env.land("T-001", &wt).unwrap_err();
    assert_eq!(land_err.code(), "command_failed");
    assert!(
        land_err
            .to_string()
            .contains("land check `cargo check --all-targets` failed with exit ")
            && land_err
                .to_string()
                .contains("after rebasing onto main; nothing was merged"),
        "{land_err}"
    );
    let land_hint = land_err.hint().expect("hint on failed land");
    assert!(
        land_hint.contains("target/phase-land-check/tree")
            && land_hint.contains("without files that git ignores")
            && land_hint.contains("todo stuck"),
        "{land_hint}"
    );
}

#[test]
fn two_real_checks_at_the_same_time_wait_for_each_other() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    env.use_builtin_rust_land_check();

    let barrier = env.tmp.path().join("barrier");
    fs::create_dir_all(&barrier).unwrap();
    let started = barrier.join("started");
    let go = barrier.join("go");

    let wt1 = env.add_empty_worktree("t-001");
    let build_rs = format!(
        concat!(
            "use std::fs;\n",
            "use std::path::Path;\n",
            "use std::thread;\n",
            "use std::time::{{Duration, Instant}};\n",
            "fn main() {{\n",
            "    let started = Path::new({started:?});\n",
            "    let go = Path::new({go:?});\n",
            "    fs::write(started, \"started\\n\").unwrap();\n",
            "    let deadline = Instant::now();\n",
            "    while !go.is_file() {{\n",
            "        assert!(deadline.elapsed() < Duration::from_secs(60));\n",
            "        thread::sleep(Duration::from_millis(10));\n",
            "    }}\n",
            "}}\n",
        ),
        started = started.to_str().unwrap(),
        go = go.to_str().unwrap(),
    );
    fs::write(wt1.join("crates/app/build.rs"), build_rs).unwrap();
    git(&wt1, &["add", "crates/app/build.rs"]);
    git(&wt1, &["commit", "-m", "T-001: add barrier build script"]);

    let wt2 = env.add_empty_worktree("t-002");
    fs::create_dir_all(wt2.join("crates/app/tests")).unwrap();
    fs::write(
        wt2.join("crates/app/tests/two.rs"),
        "#[test]\nfn two() { assert_eq!(app::ok(), 1); }\n",
    )
    .unwrap();
    git(&wt2, &["add", "crates/app/tests/two.rs"]);
    git(&wt2, &["commit", "-m", "T-002: add test two"]);

    env.set_state(
        PhaseKind::Code,
        vec![
            record("T-001", &wt1, "t-001"),
            record("T-002", &wt2, "t-002"),
        ],
    );
    let check_line = LandCheckLine::at(env.repo.phase_dir());
    let cache_dir = shared_land_check_target_dir(env.root());

    let (res1, res2) = thread::scope(|scope| {
        let _release = ReleaseOnDrop(go.clone());
        let t1 = scope.spawn(|| env.land("T-001", &wt1));
        let deadline = Instant::now();
        while !started.is_file() {
            assert!(
                deadline.elapsed() < Duration::from_secs(120),
                "T-001 build script never started"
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

        let t2 = scope.spawn(|| env.land("T-002", &wt2));
        let deadline = Instant::now();
        while !check_line
            .snapshot()
            .waiting
            .iter()
            .any(|w| w.task == "T-002")
        {
            assert!(
                deadline.elapsed() < Duration::from_secs(120),
                "T-002 never joined LandCheckLine"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !cache_dir.join("tree/crates/app/tests/two.rs").exists(),
            "T-002 must wait before touching target/phase-land-check/tree"
        );

        fs::write(&go, "go\n").unwrap();
        (t1.join().unwrap(), t2.join().unwrap())
    });

    res1.unwrap();
    res2.unwrap();
    assert!(!check_line.snapshot().busy);
    assert!(check_line.snapshot().waiting.is_empty());
    assert!(env.root().join("crates/app/build.rs").is_file());
    assert!(env.root().join("crates/app/tests/two.rs").is_file());
}

#[test]
fn old_cache_without_tree_index_is_deleted_once() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    env.use_builtin_rust_land_check();

    // Simulate a cache written by an older version before the fixed folder existed.
    let cache_dir = shared_land_check_target_dir(env.root());
    fs::create_dir_all(cache_dir.join("debug")).unwrap();
    let legacy_file = cache_dir.join("debug/from-old-version.rmeta");
    fs::write(&legacy_file, "old cache\n").unwrap();
    assert!(!cache_dir.join("tree.index").exists());

    let wt1 = add_rust_worktree(&env, "t-001", "one.rs");
    let wt2 = add_rust_worktree(&env, "t-002", "two.rs");
    env.set_state(
        PhaseKind::Code,
        vec![
            record("T-001", &wt1, "t-001"),
            record("T-002", &wt2, "t-002"),
        ],
    );

    let (res1, lines1) = env.land_with_progress("T-001", &wt1, CleanMainWait::default());
    res1.unwrap();
    assert!(!legacy_file.exists(), "old cache must be deleted");
    assert!(cache_dir.join("tree").is_dir());
    assert!(cache_dir.join("tree.index").is_file());
    assert_eq!(
        lines1
            .iter()
            .filter(|line| line.contains("phase-land-check"))
            .count(),
        1,
        "expected one line about deleting the old cache, got {lines1:?}"
    );

    // A file placed after migration must survive the second landing.
    let keep_marker = cache_dir.join("keep-after-migration.txt");
    fs::write(&keep_marker, "keep\n").unwrap();

    let (res2, lines2) = env.land_with_progress("T-002", &wt2, CleanMainWait::default());
    res2.unwrap();
    assert!(
        keep_marker.is_file(),
        "cache with tree.index must not be deleted again"
    );
    assert!(
        !lines2.iter().any(|line| line.contains("phase-land-check")),
        "second landing must not repeat the old-cache deletion line: {lines2:?}"
    );
}

#[test]
fn finish_deletes_fixed_folder_and_index_and_measured_size_includes_them() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    // Add a tracked file larger than the 1_000-byte cache limit so tree/ alone exceeds it.
    env.commit_on_main("crates/app/src/data.txt", &"x".repeat(1_200), "add data");
    let toml = "presets = [\"rust\"]\ntarget_branch = \"main\"\nmax_build_cache_gb = 0.000001\ntest_cmd = \"echo test\"\nbuild_cmd = \"echo build\"\nlive_check_cmd = \"echo live\"\nclean_cmd = \"echo clean\"\n";
    accepted::write_accepted_bytes(&env.repo, toml.as_bytes()).unwrap();

    let main_target_file = env.root().join("target/debug/main.bin");
    fs::create_dir_all(main_target_file.parent().unwrap()).unwrap();
    fs::write(&main_target_file, vec![0u8; 400]).unwrap();

    let cache_dir = shared_land_check_target_dir(env.root());
    let tree_dir = land_tree::prepare(env.root(), &env.main_sha()).unwrap();
    let index_file = cache_dir.join("tree.index");
    assert!(tree_dir.is_dir());
    assert!(index_file.is_file());

    let tree_bytes = dir_bytes(&tree_dir);
    let index_bytes = fs::metadata(&index_file).unwrap().len();
    assert!(tree_bytes >= 1_200);
    assert!(index_bytes > 0);

    let config = accepted::load_accepted(&env.repo).unwrap().unwrap();
    let before = measure_build_cache(&env.repo, &config, &[]);
    assert_eq!(
        before.bytes,
        400 + tree_bytes + index_bytes,
        "measured size must include both tree/ and tree.index"
    );
    assert!(before.over);

    env.set_state(PhaseKind::Done, Vec::new());
    let ctx = Ctx {
        json: true,
        dir: env.root().to_path_buf(),
        quiet: true,
    };

    let dry = finish_run_in(
        &FinishArgs { dry_run: true },
        &ctx,
        Some(env.no_orca.as_os_str()),
    )
    .unwrap();
    assert!(tree_dir.is_dir(), "dry run must keep tree/");
    assert!(index_file.is_file(), "dry run must keep tree.index");
    assert_eq!(dry.data["clean"]["cache_bytes"], 400);
    assert_eq!(dry.data["clean"]["reason"], "under_limit");

    let report = finish_run_in(
        &FinishArgs { dry_run: false },
        &ctx,
        Some(env.no_orca.as_os_str()),
    )
    .unwrap();
    assert!(!cache_dir.exists(), "target/phase-land-check must be gone");
    assert!(!tree_dir.exists(), "tree/ must be gone");
    assert!(!index_file.exists(), "tree.index must be gone");
    assert_eq!(report.data["land_check_cache"]["removed"], true);
    assert_eq!(report.data["clean"]["cache_bytes"], 400);
    assert_eq!(report.data["clean"]["reason"], "under_limit");
    assert_eq!(report.data["clean"]["ran"], false);
    assert_eq!(measure_build_cache(&env.repo, &config, &[]).bytes, 400);
}
