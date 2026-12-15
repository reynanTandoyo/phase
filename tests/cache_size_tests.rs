//! Integration tests for build-cache size reporting and warnings in
//! `phase status` (DEC-024, T-058).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use phase::cmd::status::run_in;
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
    assert!(report.human.contains("Build cache: 4.00 KB (limit 20 GB)"));
    assert!(!report.human.contains("Warning: build cache"));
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

    let report = run_in(&fixture.repo, &EmptyTodo).unwrap();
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
