//! Integration tests for `phase finish` (T-057, T-324, DEC-077).
//!
//! Every test uses a temporary repository and an empty directory as the
//! search path for `orca`, so removal always goes through git.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use phase::accepted;
use phase::cli::FinishArgs;
use phase::cmd::finish::run_in;
use phase::cmd::status;
use phase::cmd::{Ctx, Report};
use phase::error::{EXIT_REFUSED, PhaseError};
use phase::gates::TodoInspector;
use phase::git::{Repo, normalize_path};
use phase::state::{CycleState, DispatchRecord, JournalEntry, PhaseKind, StateStore};
use phase::todo_cli::TaskInfo;
use serde_json::{Value, json};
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

/// The clean command: works in `cmd` and `sh` alike.
const CLEAN_CMD: &str = "echo cleaned> cleaned.txt";

struct TestRepo {
    tmp: TempDir,
    repo: Repo,
    store: StateStore,
    no_orca: PathBuf,
}

impl TestRepo {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-b", "main"]);
        git(&root, &["config", "user.name", "Test User"]);
        git(&root, &["config", "user.email", "test@example.com"]);
        fs::write(root.join("app.txt"), "initial\n").unwrap();
        fs::write(root.join(".gitignore"), "target/\ncleaned.txt\n").unwrap();
        git(&root, &["add", "app.txt", ".gitignore"]);
        git(&root, &["commit", "-m", "initial commit"]);

        let no_orca = tmp.path().join("no-orca");
        fs::create_dir_all(&no_orca).unwrap();

        let repo = Repo::discover(&root).unwrap();
        let store = StateStore::from_repo(&repo);
        let toml = format!(
            "test_cmd = \"echo test\"\nbuild_cmd = \"echo build\"\nlive_check_cmd = \"echo live\"\nclean_cmd = \"{CLEAN_CMD}\"\n"
        );
        accepted::write_accepted_bytes(&repo, toml.as_bytes()).unwrap();
        Self {
            tmp,
            repo,
            store,
            no_orca,
        }
    }

    fn root(&self) -> &Path {
        self.repo.root()
    }

    /// Adds a linked worktree `<tmp>/worktrees/<name>` on a new branch
    /// `<name>` with one commit, and returns its normalized path.
    fn add_worktree(&self, name: &str) -> PathBuf {
        let path = self.tmp.path().join("worktrees").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        git(
            self.root(),
            &["worktree", "add", "-b", name, path.to_str().unwrap()],
        );
        fs::write(path.join(format!("{name}.txt")), "work\n").unwrap();
        git(&path, &["add", "."]);
        git(&path, &["commit", "-m", &format!("{name}: work")]);
        normalize_path(&path)
    }

    fn merge(&self, branch: &str) {
        git(self.root(), &["merge", "--no-ff", "-m", "merge", branch]);
    }

    fn set_state(&self, phase: PhaseKind, dispatches: Vec<DispatchRecord>) {
        let entry = JournalEntry::new("test", "setup", json!({}));
        self.store
            .mutate_locked_with_journal(entry, |state| {
                *state = CycleState {
                    phase,
                    dispatches,
                    journal_head: state.journal_head.clone(),
                    ..CycleState::default()
                };
                Ok(())
            })
            .unwrap();
    }

    fn finish_report(&self, dry_run: bool) -> Result<Report, phase::error::PhaseError> {
        let ctx = Ctx {
            json: true,
            dir: self.root().to_path_buf(),
            quiet: true,
        };
        run_in(
            &FinishArgs { dry_run },
            &ctx,
            Some(self.no_orca.as_os_str()),
        )
    }

    fn finish(&self, dry_run: bool) -> Result<Value, phase::error::PhaseError> {
        self.finish_report(dry_run).map(|report| report.data)
    }

    fn branch_exists(&self, branch: &str) -> bool {
        Command::new("git")
            .arg("-C")
            .arg(self.root())
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("refs/heads/{branch}"))
            .output()
            .unwrap()
            .status
            .success()
    }

    fn cleaned(&self) -> bool {
        self.root().join("cleaned.txt").is_file()
    }

    fn set_config(&self, toml: &str) {
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }

    fn cache_file(&self) -> PathBuf {
        self.repo.phase_dir().join("build-cache.json")
    }

    fn status_report(&self) -> Report {
        status::run_in(&self.repo, &EmptyTodo).unwrap()
    }
}

/// Writes `<checkout>/target/debug/<name>` with `len` bytes.
fn write_target_file(checkout: &Path, profile: &str, name: &str, len: usize) {
    let dir = checkout.join("target").join(profile);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(name), vec![0u8; len]).unwrap();
}

/// A cross-platform clean command that deletes `relative` (using `/`
/// separators) and writes `cleaned.txt` so tests can verify both execution
/// and post-clean size.
fn remove_file_clean_cmd(relative: &str) -> String {
    #[cfg(windows)]
    {
        let native = relative.replace('/', "\\");
        format!("del /Q {native} && echo cleaned> cleaned.txt")
    }
    #[cfg(not(windows))]
    {
        format!("rm -f {relative} && echo cleaned> cleaned.txt")
    }
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn record(task_id: &str, path: &Path, branch: &str) -> DispatchRecord {
    DispatchRecord {
        task_id: task_id.to_owned(),
        level: 2,
        runner: "claude".to_owned(),
        model: "claude-sonnet-5-5".to_owned(),
        effort: "high".to_owned(),
        agent_name: format!("phase-{task_id}-claude"),
        at: "2026-12-15T00:00:00Z".to_owned(),
        fallback_reason: None,
        worktree_path: Some(path.display().to_string()),
        branch: Some(branch.to_owned()),
    }
}

fn paths(data: &Value, list: &str) -> Vec<String> {
    data[list]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["path"].as_str().unwrap().to_owned())
        .collect()
}

fn same(a: &str, b: &Path) -> bool {
    phase::cmd::finish::same_path(Path::new(a), b)
}

#[test]
fn recorded_merged_worktree_is_removed_with_its_branch() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-100");
    // Build output is gitignored and does not keep the worktree.
    fs::create_dir_all(path.join("target")).unwrap();
    fs::write(path.join("target").join("big.bin"), "bytes").unwrap();
    env.merge("t-100");
    env.set_state(PhaseKind::Done, vec![record("T-100", &path, "t-100")]);

    let data = env.finish(false).unwrap();

    assert!(!path.exists(), "worktree folder should be gone");
    assert!(!env.branch_exists("t-100"), "branch should be deleted");
    let removed = paths(&data, "removed");
    assert_eq!(removed.len(), 1, "{data}");
    assert!(same(&removed[0], &path), "{data}");
    assert_eq!(data["removed"][0]["method"], "git");
    assert_eq!(data["removed"][0]["branch"], "t-100");
    assert_eq!(data["removed"][0]["task_id"], "T-100");
    assert!(data["failed"].as_array().unwrap().is_empty());
    assert!(env.cleaned(), "the clean command should have run");
}

#[test]
fn merged_worktree_without_dispatch_record_is_left_alone_and_listed() {
    let env = TestRepo::new();
    let path = env.add_worktree("by-hand");
    env.merge("by-hand");
    env.set_state(PhaseKind::Done, Vec::new());

    let data = env.finish(false).unwrap();

    assert!(path.is_dir(), "an unrecorded worktree must stay");
    assert!(env.branch_exists("by-hand"));
    let not_phase = paths(&data, "not_phase");
    assert_eq!(not_phase.len(), 1, "{data}");
    assert!(same(&not_phase[0], &path), "{data}");
    assert!(data["removed"].as_array().unwrap().is_empty());
    assert!(data["kept"].as_array().unwrap().is_empty());
}

#[test]
fn recorded_unmerged_and_dirty_worktrees_are_kept_with_a_reason() {
    let env = TestRepo::new();
    let unmerged = env.add_worktree("t-101");
    let dirty = env.add_worktree("t-102");
    env.merge("t-102");
    fs::write(dirty.join("notes.txt"), "not committed\n").unwrap();
    env.set_state(
        PhaseKind::Done,
        vec![
            record("T-101", &unmerged, "t-101"),
            record("T-102", &dirty, "t-102"),
        ],
    );

    let data = env.finish(false).unwrap();

    assert!(unmerged.is_dir());
    assert!(dirty.is_dir());
    assert!(env.branch_exists("t-101"));
    assert!(env.branch_exists("t-102"));
    let kept = data["kept"].as_array().unwrap();
    assert_eq!(kept.len(), 2, "{data}");
    let reason_of = |path: &Path| {
        kept.iter()
            .find(|entry| same(entry["path"].as_str().unwrap(), path))
            .map(|entry| entry["reason"].as_str().unwrap().to_owned())
            .unwrap()
    };
    assert!(reason_of(&unmerged).contains("not merged"), "{data}");
    assert!(reason_of(&dirty).contains("uncommitted"), "{data}");
    assert!(data["removed"].as_array().unwrap().is_empty());
}

#[test]
fn main_checkout_is_never_removed_even_when_recorded() {
    let env = TestRepo::new();
    let main = env.root().to_path_buf();
    env.set_state(PhaseKind::Done, vec![record("T-103", &main, "main")]);

    let data = env.finish(false).unwrap();

    assert!(main.join("app.txt").is_file());
    assert!(data["removed"].as_array().unwrap().is_empty(), "{data}");
    assert!(data["kept"].as_array().unwrap().is_empty(), "{data}");
    assert!(data["not_phase"].as_array().unwrap().is_empty(), "{data}");
}

#[test]
fn finish_is_refused_outside_done() {
    for phase in [
        PhaseKind::Off,
        PhaseKind::Code,
        PhaseKind::Test,
        PhaseKind::Build,
        PhaseKind::LiveTest,
    ] {
        let env = TestRepo::new();
        let path = env.add_worktree("t-104");
        env.merge("t-104");
        env.set_state(phase, vec![record("T-104", &path, "t-104")]);

        let err = env.finish(false).unwrap_err();

        assert_eq!(err.exit_code(), EXIT_REFUSED, "{phase}");
        assert_eq!(err.code(), "gate_refused", "{phase}");
        assert!(err.fixes().iter().any(|fix| fix == "phase status"));
        assert!(path.is_dir(), "{phase}: nothing may be removed");
        assert!(!env.cleaned(), "{phase}: nothing may be cleaned");
    }
}

#[test]
fn dry_run_lists_everything_and_changes_nothing() {
    let env = TestRepo::new();
    let merged = env.add_worktree("t-105");
    env.merge("t-105");
    let unmerged = env.add_worktree("t-106");
    let by_hand = env.add_worktree("by-hand");
    env.set_state(
        PhaseKind::Done,
        vec![
            record("T-105", &merged, "t-105"),
            record("T-106", &unmerged, "t-106"),
        ],
    );
    let journal_before = env.store.read_journal().unwrap().len();

    let data = env.finish(true).unwrap();

    assert_eq!(data["dry_run"], true);
    assert!(merged.is_dir() && unmerged.is_dir() && by_hand.is_dir());
    assert!(env.branch_exists("t-105"));
    assert!(!env.cleaned(), "dry run must not clean");
    assert_eq!(env.store.read_journal().unwrap().len(), journal_before);
    let removed = paths(&data, "removed");
    assert_eq!(removed.len(), 1, "{data}");
    assert!(same(&removed[0], &merged));
    assert_eq!(paths(&data, "kept").len(), 1, "{data}");
    assert_eq!(paths(&data, "not_phase").len(), 1, "{data}");
    assert_eq!(data["clean"]["command"], CLEAN_CMD);
    assert_eq!(data["clean"]["ran"], false);
}

#[test]
fn the_clean_command_runs_and_is_reported() {
    let env = TestRepo::new();
    env.set_state(PhaseKind::Done, Vec::new());

    let data = env.finish(false).unwrap();

    assert!(env.cleaned());
    assert_eq!(data["clean"]["command"], CLEAN_CMD);
    assert_eq!(data["clean"]["ran"], true);
    assert_eq!(data["clean"]["exit_code"], 0);
    assert_eq!(data["clean"]["failed"], false);
    let journal = env.store.read_journal().unwrap();
    assert_eq!(
        journal.last().map(|entry| entry.action.as_str()),
        Some("finish")
    );
}

#[test]
fn a_failed_clean_command_is_a_warning_when_every_removal_succeeded() {
    let env = TestRepo::new();
    let toml = "test_cmd = \"echo test\"\nbuild_cmd = \"echo build\"\nlive_check_cmd = \"echo live\"\nclean_cmd = \"exit 3\"\n";
    accepted::write_accepted_bytes(&env.repo, toml.as_bytes()).unwrap();
    env.set_state(PhaseKind::Done, Vec::new());

    let report = env.finish_report(false).unwrap();

    assert_eq!(report.data["clean"]["ran"], true, "{}", report.data);
    assert_eq!(report.data["clean"]["exit_code"], 3, "{}", report.data);
    assert_eq!(report.data["clean"]["failed"], true, "{}", report.data);
    assert!(report.data["failed"].as_array().unwrap().is_empty());
    assert!(
        report
            .human
            .ends_with("Warning: the clean command failed; every worktree removal succeeded."),
        "{}",
        report.human
    );
}

#[test]
fn worktree_with_only_line_ending_changes_is_restored_and_removed() {
    let env = TestRepo::new();
    git(env.root(), &["config", "core.autocrlf", "false"]);
    let path = env.add_worktree("t-107");
    // The tracked file gets CRLF line endings and nothing else changes.
    fs::write(path.join("t-107.txt"), "work\r\n").unwrap();
    env.merge("t-107");
    env.set_state(PhaseKind::Done, vec![record("T-107", &path, "t-107")]);

    let report = env.finish_report(false).unwrap();
    let data = &report.data;

    assert!(!path.exists(), "worktree folder should be gone: {data}");
    assert!(!env.branch_exists("t-107"), "branch should be deleted");
    let removed = paths(data, "removed");
    assert_eq!(removed.len(), 1, "{data}");
    assert!(same(&removed[0], &path), "{data}");
    assert_eq!(data["removed"][0]["line_endings_restored"], true, "{data}");
    assert!(data["kept"].as_array().unwrap().is_empty(), "{data}");
    assert!(
        report
            .human
            .contains("(only line-ending changes; restored before removal)"),
        "{}",
        report.human
    );
}

#[test]
fn line_ending_changes_with_an_untracked_file_keep_the_worktree() {
    let env = TestRepo::new();
    git(env.root(), &["config", "core.autocrlf", "false"]);
    let path = env.add_worktree("t-108");
    fs::write(path.join("t-108.txt"), "work\r\n").unwrap();
    fs::write(path.join("notes.txt"), "not committed\n").unwrap();
    env.merge("t-108");
    env.set_state(PhaseKind::Done, vec![record("T-108", &path, "t-108")]);

    let data = env.finish(false).unwrap();

    assert!(path.is_dir(), "an untracked file keeps the worktree");
    assert!(env.branch_exists("t-108"));
    assert!(data["removed"].as_array().unwrap().is_empty(), "{data}");
    let kept = data["kept"].as_array().unwrap();
    assert_eq!(kept.len(), 1, "{data}");
    assert!(
        kept[0]["reason"].as_str().unwrap().contains("uncommitted"),
        "{data}"
    );
    assert_eq!(
        fs::read_to_string(path.join("t-108.txt")).unwrap(),
        "work\r\n",
        "the line endings of a kept worktree must not be restored"
    );
}

#[test]
fn kept_worktree_names_its_two_uncommitted_files() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-109");
    fs::write(path.join("a.txt"), "not committed\n").unwrap();
    fs::write(path.join("b.txt"), "not committed\n").unwrap();
    env.merge("t-109");
    env.set_state(PhaseKind::Done, vec![record("T-109", &path, "t-109")]);

    let data = env.finish(false).unwrap();

    let kept = data["kept"].as_array().unwrap();
    assert_eq!(kept.len(), 1, "{data}");
    assert_eq!(
        kept[0]["reason"], "it has uncommitted changes: a.txt, b.txt",
        "{data}"
    );
}

#[test]
fn kept_worktree_names_five_uncommitted_files_and_counts_the_rest() {
    let env = TestRepo::new();
    let path = env.add_worktree("t-110");
    for n in 1..=7 {
        fs::write(path.join(format!("f{n}.txt")), "not committed\n").unwrap();
    }
    env.merge("t-110");
    env.set_state(PhaseKind::Done, vec![record("T-110", &path, "t-110")]);

    let data = env.finish(false).unwrap();

    let kept = data["kept"].as_array().unwrap();
    assert_eq!(kept.len(), 1, "{data}");
    assert_eq!(
        kept[0]["reason"],
        "it has uncommitted changes: f1.txt, f2.txt, f3.txt, f4.txt, f5.txt ... (2 more)",
        "{data}"
    );
}

fn create_dir_link(link: &Path, target: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        let output = Command::new("cmd")
            .args(["/D", "/S", "/C"])
            .raw_arg(format!(
                "\"mklink /J \"{}\" \"{}\"\"",
                link.display(),
                target.display()
            ))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "mklink /J failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(target, link).unwrap();
    }
}

#[test]
fn finish_removes_shared_land_check_folder_and_dry_run_lists_it() {
    let env = TestRepo::new();
    env.set_state(PhaseKind::Done, Vec::new());

    let cache_dir = env.root().join("target").join("phase-land-check");
    fs::create_dir_all(cache_dir.join("debug").join("deps")).unwrap();
    fs::write(cache_dir.join("debug").join("deps").join("a.rmeta"), "data").unwrap();
    let release_file = env.root().join("target").join("release").join("app.bin");
    fs::create_dir_all(release_file.parent().unwrap()).unwrap();
    fs::write(&release_file, "release").unwrap();

    let dry = env.finish_report(true).unwrap();
    assert!(cache_dir.is_dir(), "dry run must not delete the folder");
    assert_eq!(dry.data["land_check_cache"]["removed"], false);
    assert!(same(
        dry.data["land_check_cache"]["path"].as_str().unwrap(),
        &cache_dir
    ));
    assert!(dry.data["land_check_cache"].get("skipped").is_none());
    assert!(dry.data["land_check_cache"].get("error").is_none());
    assert!(
        dry.human.contains("would remove") && dry.human.contains("phase-land-check"),
        "{}",
        dry.human
    );

    let report = env.finish_report(false).unwrap();
    assert!(!cache_dir.exists(), "shared land check folder must be gone");
    assert!(release_file.is_file(), "release build must be kept");
    assert_eq!(report.data["land_check_cache"]["removed"], true);
    assert!(same(
        report.data["land_check_cache"]["path"].as_str().unwrap(),
        &cache_dir
    ));
    assert!(
        report.human.contains("removed") && report.human.contains("phase-land-check"),
        "{}",
        report.human
    );

    let after = env.finish_report(false).unwrap();
    assert!(
        after.data.get("land_check_cache").is_none(),
        "{}",
        after.data
    );
}

#[test]
fn finish_does_not_follow_links_for_shared_land_check_folder() {
    // Case A: target/phase-land-check itself is a link/junction to an outside folder.
    let env_a = TestRepo::new();
    env_a.set_state(PhaseKind::Done, Vec::new());
    let outside_a = env_a.tmp.path().join("outside-a");
    fs::create_dir_all(&outside_a).unwrap();
    fs::write(outside_a.join("keep.txt"), "safe\n").unwrap();
    fs::create_dir_all(env_a.root().join("target")).unwrap();
    create_dir_link(
        &env_a.root().join("target").join("phase-land-check"),
        &outside_a,
    );

    let data_a = env_a.finish(false).unwrap();
    assert!(
        outside_a.join("keep.txt").is_file(),
        "outside target must never be deleted through a link"
    );
    assert_eq!(data_a["land_check_cache"]["removed"], false, "{data_a}");
    assert!(
        data_a["land_check_cache"]["skipped"]
            .as_str()
            .is_some_and(|reason| reason.contains("link")),
        "{data_a}"
    );

    // Case B: target itself is a link/junction to an outside folder containing phase-land-check.
    let env_b = TestRepo::new();
    env_b.set_state(PhaseKind::Done, Vec::new());
    let outside_b = env_b.tmp.path().join("outside-b");
    fs::create_dir_all(outside_b.join("phase-land-check")).unwrap();
    fs::write(
        outside_b.join("phase-land-check").join("keep.txt"),
        "safe\n",
    )
    .unwrap();
    create_dir_link(&env_b.root().join("target"), &outside_b);

    let data_b = env_b.finish(false).unwrap();
    assert!(
        outside_b
            .join("phase-land-check")
            .join("keep.txt")
            .is_file(),
        "linked target folder must never be followed"
    );
    assert_eq!(data_b["land_check_cache"]["removed"], false, "{data_b}");
    assert!(
        data_b["land_check_cache"]["skipped"]
            .as_str()
            .is_some_and(|reason| reason.contains("link")),
        "{data_b}"
    );

    // Case C: a link/junction sits inside a real target/phase-land-check directory.
    let env_c = TestRepo::new();
    env_c.set_state(PhaseKind::Done, Vec::new());
    let outside_c = env_c.tmp.path().join("outside-c");
    fs::create_dir_all(&outside_c).unwrap();
    fs::write(outside_c.join("keep.txt"), "safe\n").unwrap();
    let cache_c = env_c.root().join("target").join("phase-land-check");
    fs::create_dir_all(&cache_c).unwrap();
    fs::write(cache_c.join("artifact.o"), "obj\n").unwrap();
    create_dir_link(&cache_c.join("nested-link"), &outside_c);

    let data_c = env_c.finish(false).unwrap();
    assert!(!cache_c.exists(), "real cache folder must be removed");
    assert!(
        outside_c.join("keep.txt").is_file(),
        "nested link target must stay untouched"
    );
    assert_eq!(data_c["land_check_cache"]["removed"], true, "{data_c}");
}

// --- T-324 (DEC-077): clean runs only when the build cache is above max_build_cache_gb ---

#[test]
fn build_cache_at_or_below_limit_is_kept_and_clean_does_not_run() {
    let env = TestRepo::new();
    // 0.000001 GB = 1_000 bytes
    env.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = \"{CLEAN_CMD}\"\n"
    ));
    env.set_state(PhaseKind::Done, Vec::new());

    // Strictly below the limit.
    write_target_file(env.root(), "debug", "a.bin", 400);
    let report = env.finish_report(false).unwrap();
    assert!(!env.cleaned(), "clean command must not run below limit");
    assert_eq!(report.data["clean"]["command"], CLEAN_CMD);
    assert_eq!(report.data["clean"]["ran"], false);
    assert_eq!(report.data["clean"]["reason"], "under_limit");
    assert_eq!(report.data["clean"]["cache_bytes"], 400);
    assert_eq!(report.data["clean"]["limit_gb"], 0.000001);
    assert!(report.data["clean"].get("cache_bytes_after").is_none());
    assert!(report.data["clean"].get("exit_code").is_none());
    assert!(report.data["clean"].get("duration_ms").is_none());
    assert_eq!(report.data["clean"]["failed"], false);
    assert!(
        report
            .human
            .contains("Build cache kept: 400 B (limit 0.000001 GB)."),
        "{}",
        report.human
    );

    // Exactly at the limit: still kept.
    write_target_file(env.root(), "debug", "a.bin", 1_000);
    let at_limit = env.finish_report(false).unwrap();
    assert!(!env.cleaned(), "clean command must not run at the limit");
    assert_eq!(at_limit.data["clean"]["ran"], false);
    assert_eq!(at_limit.data["clean"]["reason"], "under_limit");
    assert_eq!(at_limit.data["clean"]["cache_bytes"], 1_000);
    assert!(at_limit.data["clean"].get("cache_bytes_after").is_none());
    assert!(
        at_limit
            .human
            .contains("Build cache kept: 1.00 KB (limit 0.000001 GB)."),
        "{}",
        at_limit.human
    );
}

#[test]
fn build_cache_above_limit_runs_clean_reports_after_size_and_updates_status_cache() {
    let env = TestRepo::new();
    let clean_cmd = remove_file_clean_cmd("target/debug/big.bin");
    env.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = '{clean_cmd}'\n"
    ));
    env.set_state(PhaseKind::Done, Vec::new());

    write_target_file(env.root(), "debug", "big.bin", 2_000);
    write_target_file(env.root(), "release", "app.bin", 300);

    // Seed phase status with the pre-clean size so it warns.
    let before_status = env.status_report();
    assert_eq!(before_status.data["build_cache"]["bytes"], 2_300);
    assert_eq!(before_status.data["build_cache"]["over"], true);
    assert!(before_status.human.contains("Warning: build cache"));

    let report = env.finish_report(false).unwrap();
    assert!(env.cleaned(), "clean command must run above limit");
    assert_eq!(report.data["clean"]["command"], clean_cmd);
    assert_eq!(report.data["clean"]["ran"], true);
    assert_eq!(report.data["clean"]["reason"], "over_limit");
    assert_eq!(report.data["clean"]["cache_bytes"], 2_300);
    assert_eq!(report.data["clean"]["limit_gb"], 0.000001);
    assert_eq!(report.data["clean"]["cache_bytes_after"], 300);
    assert_eq!(report.data["clean"]["exit_code"], 0);
    assert_eq!(report.data["clean"]["failed"], false);
    assert!(
        report.human.contains("2.30 KB -> 300 B")
            && report.human.contains("limit 0.000001 GB")
            && report.human.contains("passed (exit 0)"),
        "{}",
        report.human
    );
    assert!(
        !report.human.contains("still above the limit"),
        "{}",
        report.human
    );

    // phase status reads the stored post-clean size and no longer warns.
    let after_status = env.status_report();
    assert_eq!(after_status.data["build_cache"]["bytes"], 300);
    assert_eq!(after_status.data["build_cache"]["over"], false);
    assert!(
        !after_status.human.contains("Warning: build cache"),
        "{}",
        after_status.human
    );
}

#[test]
fn build_cache_still_above_limit_after_clean_explains_what_is_left_to_do() {
    let env = TestRepo::new();
    let clean_cmd = remove_file_clean_cmd("target/debug/big.bin");
    env.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = '{clean_cmd}'\n"
    ));
    env.set_state(PhaseKind::Done, Vec::new());

    write_target_file(env.root(), "debug", "big.bin", 1_500);
    // The release build alone stays above the 1_000-byte limit.
    write_target_file(env.root(), "release", "app.bin", 1_200);

    let report = env.finish_report(false).unwrap();
    assert!(env.cleaned());
    assert_eq!(report.data["clean"]["reason"], "over_limit");
    assert_eq!(report.data["clean"]["cache_bytes"], 2_700);
    assert_eq!(report.data["clean"]["cache_bytes_after"], 1_200);
    assert!(
        report.human.contains("2.70 KB -> 1.20 KB")
            && report
                .human
                .contains("Build cache is still above the limit after clean: 1.20 KB")
            && report.human.contains("release build")
            && report.human.contains("cargo clean"),
        "{}",
        report.human
    );

    let after_status = env.status_report();
    assert_eq!(after_status.data["build_cache"]["bytes"], 1_200);
    assert_eq!(after_status.data["build_cache"]["over"], true);
}

#[test]
fn limit_zero_cleans_every_time_without_measuring() {
    let env = TestRepo::new();
    env.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0\nclean_cmd = \"{CLEAN_CMD}\"\n"
    ));
    env.set_state(PhaseKind::Done, Vec::new());
    write_target_file(env.root(), "debug", "tiny.bin", 100);

    let dry = env.finish_report(true).unwrap();
    assert!(!env.cleaned());
    assert_eq!(dry.data["clean"]["ran"], false);
    assert_eq!(dry.data["clean"]["reason"], "no_limit");
    assert!(dry.data["clean"].get("cache_bytes").is_none());
    assert!(dry.data["clean"].get("limit_gb").is_none());
    assert!(dry.data["clean"].get("cache_bytes_after").is_none());
    assert!(
        dry.human.contains("would run") && dry.human.contains("max_build_cache_gb is 0"),
        "{}",
        dry.human
    );

    let report = env.finish_report(false).unwrap();
    assert!(env.cleaned());
    assert_eq!(report.data["clean"]["ran"], true);
    assert_eq!(report.data["clean"]["reason"], "no_limit");
    assert_eq!(report.data["clean"]["exit_code"], 0);
    assert!(report.data["clean"].get("cache_bytes").is_none());
    assert!(report.data["clean"].get("limit_gb").is_none());
    assert!(report.data["clean"].get("cache_bytes_after").is_none());
    assert!(
        report.human.contains("max_build_cache_gb is 0"),
        "{}",
        report.human
    );
}

#[test]
fn preset_without_cache_folder_cleans_every_time() {
    for preset in ["python", "node"] {
        let env = TestRepo::new();
        env.set_config(&format!(
            "presets = [\"{preset}\"]\nlive_check_cmd = \"echo live\"\nclean_cmd = \"{CLEAN_CMD}\"\n"
        ));
        env.set_state(PhaseKind::Done, Vec::new());

        let dry = env.finish_report(true).unwrap();
        assert!(!env.cleaned(), "{preset}");
        assert_eq!(dry.data["clean"]["ran"], false, "{preset}");
        assert_eq!(dry.data["clean"]["reason"], "no_cache_folder", "{preset}");
        assert!(dry.data["clean"].get("cache_bytes").is_none(), "{preset}");
        assert!(dry.data["clean"].get("limit_gb").is_none(), "{preset}");
        assert!(
            dry.data["clean"].get("cache_bytes_after").is_none(),
            "{preset}"
        );
        assert!(
            dry.human.contains("would run") && dry.human.contains("no preset build-cache folder"),
            "{preset}: {}",
            dry.human
        );

        let report = env.finish_report(false).unwrap();
        assert!(env.cleaned(), "{preset}");
        assert_eq!(report.data["clean"]["ran"], true, "{preset}");
        assert_eq!(
            report.data["clean"]["reason"], "no_cache_folder",
            "{preset}"
        );
        assert_eq!(report.data["clean"]["exit_code"], 0, "{preset}");
        assert!(
            report.data["clean"].get("cache_bytes").is_none(),
            "{preset}"
        );
        assert!(report.data["clean"].get("limit_gb").is_none(), "{preset}");
        assert!(
            report.data["clean"].get("cache_bytes_after").is_none(),
            "{preset}"
        );
    }
}

#[test]
fn without_clean_command_nothing_changes_in_clean_data() {
    let env = TestRepo::new();
    env.set_config("presets = [\"python\"]\nlive_check_cmd = \"echo live\"\n");
    env.set_state(PhaseKind::Done, Vec::new());

    let report = env.finish_report(false).unwrap();
    assert_eq!(report.data["clean"]["command"], Value::Null);
    assert_eq!(report.data["clean"]["ran"], false);
    assert_eq!(report.data["clean"]["failed"], false);
    assert!(report.data["clean"].get("reason").is_none());
    assert!(report.data["clean"].get("cache_bytes").is_none());
    assert!(report.data["clean"].get("limit_gb").is_none());
    assert!(report.data["clean"].get("cache_bytes_after").is_none());
    assert!(
        report.human.contains("no clean command found"),
        "{}",
        report.human
    );
}

#[test]
fn rust_workspace_in_subfolder_above_limit_is_measured_and_cleaned() {
    let env = TestRepo::new();
    let sub = env.root().join("crates");
    fs::create_dir_all(&sub).unwrap();
    fs::write(sub.join("Cargo.toml"), "[workspace]\n").unwrap();
    write_target_file(&sub, "debug", "a.bin", 2_000);
    env.set_state(PhaseKind::Done, Vec::new());

    // Without clean_cmd, --dry-run picks the subfolder preset command and sees over_limit.
    env.set_config(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\n",
    );
    let dry = env.finish_report(true).unwrap();
    assert_eq!(
        dry.data["clean"]["command"],
        "cargo clean --profile dev --manifest-path crates/Cargo.toml"
    );
    assert_eq!(dry.data["clean"]["reason"], "over_limit");
    assert_eq!(dry.data["clean"]["cache_bytes"], 2_000);
    assert_eq!(dry.data["clean"]["limit_gb"], 0.000001);
    assert_eq!(dry.data["clean"]["ran"], false);
    assert!(dry.data["clean"].get("cache_bytes_after").is_none());
    assert!(
        !env.cache_file().exists(),
        "dry run must not store build-cache.json"
    );

    // Real run with a clean command that deletes the subfolder target output.
    let clean_cmd = remove_file_clean_cmd("crates/target/debug/a.bin");
    env.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = '{clean_cmd}'\n"
    ));
    let report = env.finish_report(false).unwrap();
    assert!(env.cleaned());
    assert_eq!(report.data["clean"]["reason"], "over_limit");
    assert_eq!(report.data["clean"]["cache_bytes"], 2_000);
    assert_eq!(report.data["clean"]["cache_bytes_after"], 0);
    assert_eq!(report.data["clean"]["ran"], true);
    assert_eq!(report.data["clean"]["exit_code"], 0);
    assert_eq!(env.status_report().data["build_cache"]["bytes"], 0);
}

#[test]
fn merged_worktree_over_limit_is_removed_then_remaining_cache_is_kept() {
    let env = TestRepo::new();
    env.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = \"{CLEAN_CMD}\"\n"
    ));

    // Main target is below the 1_000-byte limit; worktree and phase-land-check are each above it.
    write_target_file(env.root(), "debug", "main.bin", 400);
    let land_check = env.root().join("target").join("phase-land-check");
    fs::create_dir_all(&land_check).unwrap();
    fs::write(land_check.join("land.bin"), vec![0u8; 2_000]).unwrap();

    let wt = env.add_worktree("t-200");
    write_target_file(&wt, "debug", "wt.bin", 2_000);
    env.merge("t-200");
    env.set_state(PhaseKind::Done, vec![record("T-200", &wt, "t-200")]);

    let report = env.finish_report(false).unwrap();
    assert!(!wt.exists(), "merged worktree must be removed first");
    assert!(
        !land_check.exists(),
        "phase-land-check must be removed first"
    );
    assert!(
        !env.cleaned(),
        "remaining main cache is below limit so clean must not run"
    );
    assert_eq!(report.data["clean"]["reason"], "under_limit");
    assert_eq!(report.data["clean"]["cache_bytes"], 400);
    assert_eq!(report.data["clean"]["limit_gb"], 0.000001);
    assert_eq!(report.data["clean"]["ran"], false);
    assert!(report.data["clean"].get("cache_bytes_after").is_none());
    assert!(
        report
            .human
            .contains("Build cache kept: 400 B (limit 0.000001 GB)."),
        "{}",
        report.human
    );

    let after_status = env.status_report();
    assert_eq!(after_status.data["build_cache"]["bytes"], 400);
    assert_eq!(after_status.data["build_cache"]["over"], false);
}

#[test]
fn dry_run_leaves_out_removable_worktree_and_land_check_and_says_kept() {
    let env = TestRepo::new();
    env.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = \"{CLEAN_CMD}\"\n"
    ));

    write_target_file(env.root(), "debug", "main.bin", 400);
    let land_check = env.root().join("target").join("phase-land-check");
    fs::create_dir_all(&land_check).unwrap();
    fs::write(land_check.join("land.bin"), vec![0u8; 2_000]).unwrap();

    let wt = env.add_worktree("t-201");
    write_target_file(&wt, "debug", "wt.bin", 2_000);
    env.merge("t-201");
    env.set_state(PhaseKind::Done, vec![record("T-201", &wt, "t-201")]);
    let journal_before = env.store.read_journal().unwrap().len();

    let dry = env.finish_report(true).unwrap();
    assert!(wt.is_dir(), "dry run must not remove worktree");
    assert!(
        land_check.is_dir(),
        "dry run must not remove land-check dir"
    );
    assert!(!env.cleaned(), "dry run must not run clean");
    assert!(
        !env.cache_file().exists(),
        "dry run must not store build-cache.json"
    );
    assert_eq!(env.store.read_journal().unwrap().len(), journal_before);
    assert_eq!(dry.data["clean"]["reason"], "under_limit");
    assert_eq!(dry.data["clean"]["cache_bytes"], 400);
    assert_eq!(dry.data["clean"]["limit_gb"], 0.000001);
    assert_eq!(dry.data["clean"]["ran"], false);
    assert!(dry.data["clean"].get("cache_bytes_after").is_none());
    assert!(
        dry.human
            .contains("Build cache would be kept: 400 B (limit 0.000001 GB)")
            && dry.human.contains("would not run"),
        "{}",
        dry.human
    );
}

#[test]
fn dry_run_above_limit_says_would_clean_and_stores_nothing() {
    let env = TestRepo::new();
    env.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = \"{CLEAN_CMD}\"\n"
    ));
    env.set_state(PhaseKind::Done, Vec::new());
    write_target_file(env.root(), "debug", "big.bin", 2_000);
    let journal_before = env.store.read_journal().unwrap().len();

    let dry = env.finish_report(true).unwrap();
    assert!(!env.cleaned(), "dry run must not run clean");
    assert!(
        !env.cache_file().exists(),
        "dry run must not store build-cache.json even when nothing is left out"
    );
    assert_eq!(env.store.read_journal().unwrap().len(), journal_before);
    assert_eq!(dry.data["clean"]["reason"], "over_limit");
    assert_eq!(dry.data["clean"]["cache_bytes"], 2_000);
    assert_eq!(dry.data["clean"]["limit_gb"], 0.000001);
    assert_eq!(dry.data["clean"]["ran"], false);
    assert!(dry.data["clean"].get("cache_bytes_after").is_none());
    assert!(
        dry.human.contains("would run")
            && dry.human.contains("2.00 KB")
            && dry.human.contains("0.000001 GB"),
        "{}",
        dry.human
    );

    // An existing stored measurement stays untouched by --dry-run.
    let status = env.status_report();
    assert_eq!(status.data["build_cache"]["bytes"], 2_000);
    let stored_before = fs::read_to_string(env.cache_file()).unwrap();
    write_target_file(env.root(), "debug", "big.bin", 3_000);
    let dry2 = env.finish_report(true).unwrap();
    assert_eq!(dry2.data["clean"]["cache_bytes"], 3_000);
    assert_eq!(
        fs::read_to_string(env.cache_file()).unwrap(),
        stored_before,
        "dry run must not overwrite build-cache.json"
    );
}

#[test]
fn old_stored_cache_size_is_not_used_by_finish() {
    // Case A: stored size is below the limit, but disk grew above the limit.
    let env_a = TestRepo::new();
    let clean_cmd = remove_file_clean_cmd("target/debug/a.bin");
    env_a.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = '{clean_cmd}'\n"
    ));
    env_a.set_state(PhaseKind::Done, Vec::new());

    write_target_file(env_a.root(), "debug", "a.bin", 200);
    assert_eq!(env_a.status_report().data["build_cache"]["bytes"], 200);
    write_target_file(env_a.root(), "debug", "a.bin", 2_000);
    // Confirm status reuses the old 200-byte measurement.
    assert_eq!(env_a.status_report().data["build_cache"]["bytes"], 200);

    let report_a = env_a.finish_report(false).unwrap();
    assert!(env_a.cleaned(), "finish must measure fresh and clean");
    assert_eq!(report_a.data["clean"]["reason"], "over_limit");
    assert_eq!(report_a.data["clean"]["cache_bytes"], 2_000);
    assert_eq!(report_a.data["clean"]["cache_bytes_after"], 0);
    assert_eq!(report_a.data["clean"]["ran"], true);
    assert_eq!(env_a.status_report().data["build_cache"]["bytes"], 0);

    // Case B: stored size is above the limit, but disk shrank below the limit.
    let env_b = TestRepo::new();
    env_b.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = \"{CLEAN_CMD}\"\n"
    ));
    env_b.set_state(PhaseKind::Done, Vec::new());

    write_target_file(env_b.root(), "debug", "a.bin", 2_000);
    assert_eq!(env_b.status_report().data["build_cache"]["bytes"], 2_000);
    write_target_file(env_b.root(), "debug", "a.bin", 200);
    // Confirm status still reuses the stale 2_000-byte measurement.
    assert_eq!(env_b.status_report().data["build_cache"]["bytes"], 2_000);

    let report_b = env_b.finish_report(false).unwrap();
    assert!(!env_b.cleaned(), "finish must measure fresh and keep");
    assert_eq!(report_b.data["clean"]["reason"], "under_limit");
    assert_eq!(report_b.data["clean"]["cache_bytes"], 200);
    assert_eq!(report_b.data["clean"]["ran"], false);
    assert!(report_b.data["clean"].get("cache_bytes_after").is_none());
    let status_b = env_b.status_report();
    assert_eq!(status_b.data["build_cache"]["bytes"], 200);
    assert_eq!(status_b.data["build_cache"]["over"], false);
}
