//! Integration tests for build-cache size reporting and warnings in
//! `phase status` (DEC-024, T-058).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use phase::cli::StatusArgs;
use phase::cmd::status::{run_in, run_in_with_args};
use phase::config::{CompiledConfig, DEFAULT_MAX_BUILD_CACHE_GB};
use phase::error::PhaseError;
use phase::gates::TodoInspector;
use phase::git::Repo;
use phase::presets::StackPreset;
use phase::state::{JournalEntry, PhaseKind, StateStore};
use phase::todo_cli::TaskInfo;
use serde_json::json;
use tempfile::TempDir;

struct EmptyTodo;

impl TodoInspector for EmptyTodo {
    fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        Ok(Vec::new())
    }

    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        Err(PhaseError::gate_refused(format!("task {id} not found")))
    }

    fn max_task_id(&self) -> Result<u32, PhaseError> {
        Ok(0)
    }
}

struct TestRepo {
    _tmp: TempDir,
    repo: Repo,
    store: StateStore,
}

impl TestRepo {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("main-repo");
        fs::create_dir_all(&root).unwrap();

        git(&root, &["init", "-b", "main"]);
        git(&root, &["config", "user.name", "Test User"]);
        git(&root, &["config", "user.email", "test@example.com"]);

        fs::write(root.join("app.txt"), "initial\n").unwrap();
        git(&root, &["add", "app.txt"]);
        git(&root, &["commit", "-m", "initial commit"]);

        let repo = Repo::discover(&root).unwrap();
        let store = StateStore::from_repo(&repo);
        Self {
            _tmp: tmp,
            repo,
            store,
        }
    }

    fn add_worktree(&self, name: &str) -> PathBuf {
        let path = self._tmp.path().join(name);
        git(
            self.repo.root(),
            &[
                "worktree",
                "add",
                "-b",
                name,
                path.to_str().unwrap(),
                "HEAD",
            ],
        );
        path
    }

    fn write_config(&self, toml: &str) {
        fs::write(self.repo.root().join("phase.toml"), toml).unwrap();
    }

    fn set_phase(&self, phase: PhaseKind) {
        let entry = JournalEntry::new("test", "setup", json!({}));
        self.store
            .mutate_locked_with_journal(entry, |state| {
                state.phase = phase;
                Ok(())
            })
            .unwrap();
    }
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn preset_build_cache_dirs_match_dec_024() {
    assert_eq!(StackPreset::Rust.build_cache_dirs(), &["target"]);
    assert_eq!(
        StackPreset::Flutter.build_cache_dirs(),
        &["build", ".dart_tool"]
    );
    assert!(StackPreset::Python.build_cache_dirs().is_empty());
    assert!(StackPreset::Node.build_cache_dirs().is_empty());
}

#[test]
fn max_build_cache_gb_defaults_to_20_and_rejects_negative() {
    let cfg = CompiledConfig::from_toml("live_check_cmd = \"echo ok\"\n", "phase.toml").unwrap();
    assert_eq!(cfg.max_build_cache_gb(), DEFAULT_MAX_BUILD_CACHE_GB);
    assert_eq!(cfg.max_build_cache_gb(), 20.0);

    let err = CompiledConfig::from_toml(
        "live_check_cmd = \"echo ok\"\nmax_build_cache_gb = -1\n",
        "phase.toml",
    )
    .unwrap_err();
    assert!(err.to_string().contains("max_build_cache_gb"));
}

#[test]
fn sums_cache_sizes_across_main_and_linked_worktree() {
    let fixture = TestRepo::new();
    fixture.write_config("presets = [\"rust\"]\nlive_check_cmd = \"echo ok\"\n");

    let wt = fixture.add_worktree("worker-1");

    let main_target = fixture.repo.root().join("target").join("debug");
    fs::create_dir_all(&main_target).unwrap();
    fs::write(main_target.join("a.bin"), vec![0u8; 1_500]).unwrap();

    let wt_target = wt.join("target").join("debug");
    fs::create_dir_all(&wt_target).unwrap();
    fs::write(wt_target.join("b.bin"), vec![0u8; 2_500]).unwrap();

    let report = run_in(&fixture.repo, &EmptyTodo).unwrap();
    let cache = &report.data["build_cache"];
    assert_eq!(cache["bytes"], 4_000);
    assert_eq!(cache["limit_gb"], 20.0);
    assert_eq!(cache["over"], false);
    assert!(
        !report.human.contains("Build cache:"),
        "the short OFF report omits Build cache under its limit:\n{}",
        report.human
    );
    assert!(!report.human.contains("Warning: build cache"));

    let full = run_in_with_args(
        &fixture.repo,
        &EmptyTodo,
        &StatusArgs {
            full: true,
            ..StatusArgs::default()
        },
    )
    .unwrap();
    assert!(full.human.contains("Build cache: 4.00 KB (limit 20 GB)"));
    assert!(!full.human.contains("Warning: build cache"));
}

#[test]
fn warns_above_small_limit_and_puts_cleanup_first_in_next() {
    let fixture = TestRepo::new();
    // 0.000001 GB = 1_000 bytes
    fixture.write_config(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo ok\"\nmax_build_cache_gb = 0.000001\n",
    );

    let target = fixture.repo.root().join("target");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("big.bin"), vec![0u8; 2_000]).unwrap();

    // In OFF: warning + `phase run clean` first in next.
    let off_report = run_in(&fixture.repo, &EmptyTodo).unwrap();
    assert_eq!(off_report.data["build_cache"]["bytes"], 2_000);
    assert_eq!(off_report.data["build_cache"]["over"], true);
    assert!(off_report.human.contains("Warning: build cache"));
    assert_eq!(
        off_report.next.first().map(String::as_str),
        Some("phase run clean")
    );

    // In DONE: warning + `phase finish` first in next.
    fixture.set_phase(PhaseKind::Done);
    let done_report = run_in(&fixture.repo, &EmptyTodo).unwrap();
    assert_eq!(done_report.data["build_cache"]["over"], true);
    assert!(done_report.human.contains("Warning: build cache"));
    assert_eq!(
        done_report.next.first().map(String::as_str),
        Some("phase finish")
    );
}

#[test]
fn zero_limit_turns_check_off() {
    let fixture = TestRepo::new();
    fixture.write_config(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo ok\"\nmax_build_cache_gb = 0\n",
    );

    let target = fixture.repo.root().join("target");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("a.bin"), vec![0u8; 5_000]).unwrap();

    let report = run_in_with_args(
        &fixture.repo,
        &EmptyTodo,
        &StatusArgs {
            full: true,
            ..StatusArgs::default()
        },
    )
    .unwrap();
    let cache = &report.data["build_cache"];
    assert_eq!(cache["bytes"], 0);
    assert_eq!(cache["limit_gb"], 0.0);
    assert_eq!(cache["over"], false);
    assert!(report.human.contains("(check off)"));
    assert!(!report.human.contains("Warning: build cache"));
    assert_ne!(
        report.next.first().map(String::as_str),
        Some("phase run clean")
    );
}

#[test]
fn no_preset_folders_gives_zero() {
    let fixture = TestRepo::new();
    fixture.write_config(
        "presets = [\"python\", \"node\"]\nlive_check_cmd = \"echo ok\"\nmax_build_cache_gb = 0.000001\n",
    );

    let target = fixture.repo.root().join("target");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("ignored.bin"), vec![0u8; 5_000]).unwrap();

    let report = run_in(&fixture.repo, &EmptyTodo).unwrap();
    let cache = &report.data["build_cache"];
    assert_eq!(cache["bytes"], 0);
    assert_eq!(cache["over"], false);
    assert!(!report.human.contains("Warning: build cache"));
}

// --- T-063: a recent measurement is reused instead of walking every time ---

use phase::cmd::status::run_in_with;

const RUST_CONFIG: &str = "presets = [\"rust\"]\nlive_check_cmd = \"echo ok\"\n";

fn cache_file(fixture: &TestRepo) -> PathBuf {
    fixture.repo.phase_dir().join("build-cache.json")
}

/// Writes (or rewrites in place) `<checkout>/target/debug/<name>` with `len` bytes.
fn write_cache_file(checkout: &Path, name: &str, len: usize) {
    let dir = checkout.join("target").join("debug");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(name), vec![0u8; len]).unwrap();
}

#[test]
fn second_status_within_window_reuses_stored_size() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    let root = fixture.repo.root().to_path_buf();
    write_cache_file(&root, "a.bin", 1_000);

    let first = run_in(&fixture.repo, &EmptyTodo).unwrap();
    assert_eq!(first.data["build_cache"]["bytes"], 1_000);
    let measured_at = first.data["build_cache"]["measured_at"].clone();
    assert!(measured_at.is_string());
    assert!(cache_file(&fixture).is_file());

    // The folder grows, but the stored size is still young: status reports the old number.
    write_cache_file(&root, "a.bin", 5_000);
    let second = run_in_with_args(
        &fixture.repo,
        &EmptyTodo,
        &StatusArgs {
            full: true,
            ..StatusArgs::default()
        },
    )
    .unwrap();
    assert_eq!(second.data["build_cache"]["bytes"], 1_000);
    assert_eq!(second.data["build_cache"]["measured_at"], measured_at);
    assert!(second.human.contains("Build cache: 1.00 KB (limit 20 GB)"));
}

#[test]
fn refresh_walks_again_and_rewrites_the_file() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    let root = fixture.repo.root().to_path_buf();
    write_cache_file(&root, "a.bin", 1_000);

    let first = run_in(&fixture.repo, &EmptyTodo).unwrap();
    let first_at = first.data["build_cache"]["measured_at"].clone();

    write_cache_file(&root, "a.bin", 5_000);
    std::thread::sleep(std::time::Duration::from_millis(20));
    let refreshed = run_in_with(&fixture.repo, &EmptyTodo, true).unwrap();
    assert_eq!(refreshed.data["build_cache"]["bytes"], 5_000);
    assert_ne!(refreshed.data["build_cache"]["measured_at"], first_at);

    // The new size is what the next plain status reuses.
    write_cache_file(&root, "a.bin", 9_000);
    let next = run_in(&fixture.repo, &EmptyTodo).unwrap();
    assert_eq!(next.data["build_cache"]["bytes"], 5_000);
}

#[test]
fn new_worktree_path_forces_a_walk() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    let root = fixture.repo.root().to_path_buf();
    write_cache_file(&root, "a.bin", 1_000);

    let first = run_in(&fixture.repo, &EmptyTodo).unwrap();
    assert_eq!(first.data["build_cache"]["bytes"], 1_000);

    let wt = fixture.add_worktree("worker-new");
    write_cache_file(&wt, "b.bin", 2_000);
    // The main checkout also changed, which proves the walk is a new one.
    write_cache_file(&root, "a.bin", 1_500);

    let second = run_in(&fixture.repo, &EmptyTodo).unwrap();
    assert_eq!(second.data["build_cache"]["bytes"], 3_500);
}

#[test]
fn stored_size_older_than_ten_minutes_is_measured_again() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    let root = fixture.repo.root().to_path_buf();
    write_cache_file(&root, "a.bin", 1_000);
    run_in(&fixture.repo, &EmptyTodo).unwrap();

    // Age the stored measurement to 11 minutes.
    let path = cache_file(&fixture);
    let mut stored: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let old = chrono::Utc::now() - chrono::TimeDelta::minutes(11);
    stored["measured_at"] = json!(old.to_rfc3339());
    fs::write(&path, serde_json::to_string(&stored).unwrap()).unwrap();

    write_cache_file(&root, "a.bin", 4_000);
    let report = run_in(&fixture.repo, &EmptyTodo).unwrap();
    assert_eq!(report.data["build_cache"]["bytes"], 4_000);
    assert_ne!(
        report.data["build_cache"]["measured_at"],
        json!(old.to_rfc3339())
    );
}

#[test]
fn young_stored_size_is_reused_and_unreadable_file_means_walk() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    let root = fixture.repo.root().to_path_buf();
    write_cache_file(&root, "a.bin", 1_000);
    run_in(&fixture.repo, &EmptyTodo).unwrap();

    write_cache_file(&root, "a.bin", 4_000);
    fs::write(cache_file(&fixture), "not json {").unwrap();
    let report = run_in(&fixture.repo, &EmptyTodo).unwrap();
    assert_eq!(report.data["build_cache"]["bytes"], 4_000);

    // The garbage was replaced by a readable file.
    let stored: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(cache_file(&fixture)).unwrap()).unwrap();
    assert_eq!(stored["bytes"], 4_000);
}

#[test]
fn removing_the_cache_folder_forces_a_walk() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    let root = fixture.repo.root().to_path_buf();
    write_cache_file(&root, "a.bin", 1_000);
    let first = run_in(&fixture.repo, &EmptyTodo).unwrap();
    assert_eq!(first.data["build_cache"]["bytes"], 1_000);

    // A clean removes the folder; status must not keep reporting the old size.
    fs::remove_dir_all(root.join("target")).unwrap();
    let second = run_in(&fixture.repo, &EmptyTodo).unwrap();
    assert_eq!(second.data["build_cache"]["bytes"], 0);
}

#[test]
fn warning_uses_the_current_limit_with_a_reused_size() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    let root = fixture.repo.root().to_path_buf();
    write_cache_file(&root, "a.bin", 2_000);
    let first = run_in(&fixture.repo, &EmptyTodo).unwrap();
    assert_eq!(first.data["build_cache"]["over"], false);

    fixture.write_config(&format!("{RUST_CONFIG}max_build_cache_gb = 0.000001\n"));
    let second = run_in(&fixture.repo, &EmptyTodo).unwrap();
    assert_eq!(second.data["build_cache"]["bytes"], 2_000);
    assert_eq!(second.data["build_cache"]["over"], true);
    assert!(second.human.contains("Warning: build cache"));
}

// --- T-323: Cargo folders below the root, and the measurement of phase finish ---

use phase::build_cache::measure_build_cache;

/// Makes `<checkout>/<folder>` a Cargo folder whose `target` holds `len` bytes.
fn write_cargo_folder(checkout: &Path, folder: &str, len: usize) {
    let dir = checkout.join(folder);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
    write_cache_file(&dir, "a.bin", len);
}

fn status_bytes(fixture: &TestRepo) -> serde_json::Value {
    run_in(&fixture.repo, &EmptyTodo).unwrap().data["build_cache"]["bytes"].clone()
}

fn rust_config() -> CompiledConfig {
    CompiledConfig::from_toml(RUST_CONFIG, "phase.toml").unwrap()
}

/// Makes `link` a link to the folder `target`: a junction on Windows.
fn link_folder(target: &Path, link: &Path) {
    #[cfg(windows)]
    {
        let native = |path: &Path| path.to_string_lossy().replace('/', "\\");
        let out = Command::new("cmd")
            .args(["/C", "mklink", "/J", &native(link), &native(target)])
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink failed: {out:?}");
    }
    #[cfg(not(windows))]
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[test]
fn counts_cargo_folders_in_main_and_linked_worktree() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    let wt = fixture.add_worktree("worker-1");
    write_cargo_folder(fixture.repo.root(), "crates", 1_000);
    write_cargo_folder(fixture.repo.root(), "src-tauri", 200);
    write_cargo_folder(&wt, "crates", 30);
    write_cargo_folder(&wt, "src-tauri", 4);
    assert_eq!(status_bytes(&fixture), 1_234);
}

#[test]
fn root_target_is_counted_once_next_to_a_cargo_folder() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    write_cargo_folder(fixture.repo.root(), "", 1_000);
    write_cargo_folder(fixture.repo.root(), "crates", 200);
    assert_eq!(status_bytes(&fixture), 1_200);
}

#[test]
fn worktree_inside_the_main_checkout_is_counted_once() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    let wt = fixture.add_worktree("main-repo/inner");
    write_cargo_folder(&wt, "", 700);
    assert_eq!(status_bytes(&fixture), 700);
}

#[test]
fn a_new_cargo_folder_forces_a_walk() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    write_cargo_folder(fixture.repo.root(), "crates", 100);
    assert_eq!(status_bytes(&fixture), 100);
    write_cargo_folder(fixture.repo.root(), "src-tauri", 20);
    assert_eq!(status_bytes(&fixture), 120);
}

#[test]
fn links_are_not_followed() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    let root = fixture.repo.root().to_path_buf();
    write_cargo_folder(&root, "crates", 100);
    let outside = fixture._tmp.path().join("outside");
    write_cargo_folder(&outside, "", 5_000);

    link_folder(&outside, &root.join("linked"));
    link_folder(&outside, &root.join("target"));
    link_folder(&outside, &root.join("crates").join("target").join("inner"));
    assert_eq!(status_bytes(&fixture), 100);
}

#[test]
fn finish_measurement_always_walks_and_is_stored() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    let root = fixture.repo.root().to_path_buf();
    write_cache_file(&root, "a.bin", 1_000);
    assert_eq!(status_bytes(&fixture), 1_000);

    write_cache_file(&root, "a.bin", 3_000);
    let measured = measure_build_cache(&fixture.repo, &rust_config(), &[]);
    assert_eq!(measured.bytes, 3_000);
    assert!(measured.measured_at.is_some());

    // phase status reuses the stored result.
    write_cache_file(&root, "a.bin", 9_000);
    assert_eq!(status_bytes(&fixture), 3_000);
}

#[test]
fn left_out_paths_are_not_counted_and_not_stored() {
    let fixture = TestRepo::new();
    fixture.write_config(RUST_CONFIG);
    let root = fixture.repo.root().to_path_buf();
    let wt = fixture.add_worktree("worker-1");
    write_cache_file(&root, "a.bin", 1_000);
    write_cache_file(&wt, "b.bin", 200);
    let land = root.join("target").join("phase-land-check");
    fs::create_dir_all(&land).unwrap();
    fs::write(land.join("c.bin"), vec![0u8; 30]).unwrap();

    let left_out = [wt, land];
    let measured = measure_build_cache(&fixture.repo, &rust_config(), &left_out);
    assert_eq!(measured.bytes, 1_000);
    assert!(!cache_file(&fixture).exists());

    // A stored full result stays as it is.
    assert_eq!(status_bytes(&fixture), 1_230);
    let before = fs::read_to_string(cache_file(&fixture)).unwrap();
    measure_build_cache(&fixture.repo, &rust_config(), &left_out);
    assert_eq!(fs::read_to_string(cache_file(&fixture)).unwrap(), before);
}
