//! Integration tests for `phase finish` (T-057, DEC-024).
//!
//! Every test uses a temporary repository and an empty directory as the
//! search path for `orca`, so removal always goes through git.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use phase::accepted;
use phase::cli::FinishArgs;
use phase::cmd::finish::run_in;
use phase::cmd::{Ctx, Report};
use phase::error::EXIT_REFUSED;
use phase::git::{Repo, normalize_path};
use phase::state::{CycleState, DispatchRecord, JournalEntry, PhaseKind, StateStore};
use serde_json::{Value, json};
use tempfile::TempDir;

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
