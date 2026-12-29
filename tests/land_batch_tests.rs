//! Integration tests for `land_batch` and `LandCheckLine::acquire_unless`
//! (T-471, DEC-099, GitHub #84).

#[path = "support/git.rs"]
mod git_support;
use git_support::{commit_all, git, new_repo, write};

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use phase::land_batch::{
    LandResult, Ready, combine, has_result, judge, members, ready_path, result_path, take_result,
    write_ready, write_result,
};
use phase::land_tree::prepare;
use phase::queue::{LandCheckLine, LandSnapshot};
use tempfile::TempDir;

const DEADLINE: Duration = Duration::from_secs(30);
const CHECK_CMD: &str = "cargo clippy --all-targets -- -D warnings";

struct BatchRepo {
    _tmp: TempDir,
    root: PathBuf,
    base: String,
}

#[derive(Debug, PartialEq, Eq)]
struct RepoState {
    head: String,
    refs: String,
    status: String,
}

impl BatchRepo {
    fn new(initial_files: &[(&str, &str)]) -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("main");
        new_repo(
            &root,
            &[
                ("user.name", "Phase Test"),
                ("user.email", "phase@example.invalid"),
                ("commit.gpgsign", "false"),
                ("core.autocrlf", "false"),
            ],
        );
        write(&root, ".gitignore", "target/\n");
        for (path, content) in initial_files {
            write(&root, path, content);
        }
        let base = commit_all(&root, "initial");
        Self {
            _tmp: tmp,
            root,
            base,
        }
    }

    /// Creates a branch off `main` with `changes`, returns its [`Ready`] entry
    /// and switches back to `main`.
    fn task_branch(&self, task: &str, changes: &[(&str, &str)]) -> Ready {
        let branch = format!("task/{}", task.to_ascii_lowercase());
        git(&self.root, &["checkout", "-q", "-b", &branch, "main"]);
        for (path, content) in changes {
            write(&self.root, path, content);
        }
        let commit = commit_all(&self.root, &format!("{task}: changes"));
        git(&self.root, &["checkout", "-q", "main"]);
        Ready::new(task, commit, self.base.clone(), CHECK_CMD)
    }

    fn snapshot(&self) -> RepoState {
        RepoState {
            head: git(&self.root, &["rev-parse", "HEAD"]),
            refs: git(
                &self.root,
                &[
                    "for-each-ref",
                    "--format=%(refname) %(objectname)",
                    "refs/heads",
                ],
            ),
            status: git(&self.root, &["status", "--porcelain"]),
        }
    }
}

fn read(folder: &Path, path: &str) -> String {
    fs::read_to_string(folder.join(path)).unwrap()
}

fn wait_for_line(line: &LandCheckLine, what: &str, done: impl Fn(&LandSnapshot) -> bool) {
    let start = Instant::now();
    while !done(&line.snapshot()) {
        assert!(start.elapsed() < DEADLINE, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn task_ids(items: &[Ready]) -> Vec<&str> {
    items.iter().map(|item| item.task.as_str()).collect()
}

/// Spawns a short-lived process, waits for it to exit and returns its dead PID.
fn dead_pid() -> u32 {
    let mut child = Command::new("git")
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    let status = child.wait().unwrap();
    assert!(status.success());
    drop(child);
    pid
}

#[test]
fn three_members_pass_with_one_check_and_leave_repo_unchanged() {
    let repo = BatchRepo::new(&[
        ("a.txt", "base\n"),
        ("b.txt", "base\n"),
        ("c.txt", "base\n"),
    ]);
    let m1 = repo.task_branch("T-1", &[("a.txt", "from-1\n")]);
    let m2 = repo.task_branch("T-2", &[("b.txt", "from-2\n")]);
    let m3 = repo.task_branch("T-3", &[("c.txt", "from-3\n")]);
    let before = repo.snapshot();

    let combined = combine(&repo.root, "main", &[m1, m2, m3]).unwrap();
    assert_eq!(combined.trees.len(), 3);
    assert!(combined.left_out.is_empty());

    let mut checks = 0;
    let verdict = judge(&combined.trees, |tree| {
        checks += 1;
        let folder = prepare(&repo.root, tree)?;
        assert_eq!(read(&folder, "a.txt"), "from-1\n");
        assert_eq!(read(&folder, "b.txt"), "from-2\n");
        assert_eq!(read(&folder, "c.txt"), "from-3\n");
        Ok(true)
    })
    .unwrap();

    assert_eq!(checks, 1);
    assert_eq!(task_ids(&verdict.passed), ["T-1", "T-2", "T-3"]);
    assert_eq!(verdict.failed, None);
    assert_eq!(verdict.failed_tree, None);
    assert!(verdict.undecided.is_empty());
    assert_eq!(repo.snapshot(), before);
}

#[test]
fn second_of_four_bad_fails_first_passes_two_undecided_in_at_most_three_checks() {
    let repo = BatchRepo::new(&[
        ("f1.txt", "ok\n"),
        ("f2.txt", "ok\n"),
        ("f3.txt", "ok\n"),
        ("f4.txt", "ok\n"),
    ]);
    let m1 = repo.task_branch("T-1", &[("f1.txt", "ok-1\n")]);
    let m2 = repo.task_branch("T-2", &[("f2.txt", "BAD\n")]);
    let m3 = repo.task_branch("T-3", &[("f3.txt", "ok-3\n")]);
    let m4 = repo.task_branch("T-4", &[("f4.txt", "ok-4\n")]);
    let before = repo.snapshot();

    let combined = combine(&repo.root, "main", &[m1, m2, m3, m4]).unwrap();
    assert_eq!(combined.trees.len(), 4);
    assert!(combined.left_out.is_empty());

    let mut seen = HashSet::new();
    let mut checks = 0;
    let verdict = judge(&combined.trees, |tree| {
        assert!(seen.insert(tree.to_owned()), "tree {tree} checked twice");
        checks += 1;
        let folder = prepare(&repo.root, tree)?;
        let bad = ["f1.txt", "f2.txt", "f3.txt", "f4.txt"]
            .iter()
            .any(|file| read(&folder, file).contains("BAD"));
        Ok(!bad)
    })
    .unwrap();

    assert!(checks <= 3, "expected at most 3 checks, ran {checks}");
    assert_eq!(task_ids(&verdict.passed), ["T-1"]);
    assert_eq!(
        verdict.failed.as_ref().map(|m| m.task.as_str()),
        Some("T-2")
    );
    assert_eq!(
        verdict.failed_tree.as_deref(),
        Some(combined.trees[1].tree.as_str())
    );
    assert_eq!(task_ids(&verdict.undecided), ["T-3", "T-4"]);
    assert_eq!(repo.snapshot(), before);
}

#[test]
fn two_members_that_only_break_together_fail_the_later_one() {
    let repo = BatchRepo::new(&[("x.txt", "base\n"), ("y.txt", "base\n")]);
    let m1 = repo.task_branch("T-1", &[("x.txt", "changed\n")]);
    let m2 = repo.task_branch("T-2", &[("y.txt", "changed\n")]);
    let before = repo.snapshot();

    let combined = combine(&repo.root, "main", &[m1, m2]).unwrap();
    assert_eq!(combined.trees.len(), 2);

    let mut checks = 0;
    let verdict = judge(&combined.trees, |tree| {
        checks += 1;
        let folder = prepare(&repo.root, tree)?;
        let both_changed =
            read(&folder, "x.txt") == "changed\n" && read(&folder, "y.txt") == "changed\n";
        Ok(!both_changed)
    })
    .unwrap();

    assert_eq!(checks, 2);
    assert_eq!(task_ids(&verdict.passed), ["T-1"]);
    assert_eq!(
        verdict.failed.as_ref().map(|m| m.task.as_str()),
        Some("T-2")
    );
    assert_eq!(
        verdict.failed_tree.as_deref(),
        Some(combined.trees[1].tree.as_str())
    );
    assert!(verdict.undecided.is_empty());
    assert_eq!(repo.snapshot(), before);
}

#[test]
fn conflicting_member_is_left_out_without_touching_branches_or_status() {
    let repo = BatchRepo::new(&[("shared.txt", "base\n"), ("other.txt", "base\n")]);
    let m1 = repo.task_branch("T-1", &[("shared.txt", "from-1\n")]);
    let m2 = repo.task_branch("T-2", &[("shared.txt", "from-2\n")]);
    let m3 = repo.task_branch("T-3", &[("other.txt", "from-3\n")]);
    let before = repo.snapshot();

    let combined = combine(&repo.root, "main", &[m1, m2, m3]).unwrap();
    let included: Vec<&str> = combined
        .trees
        .iter()
        .map(|entry| entry.member.task.as_str())
        .collect();
    assert_eq!(included, ["T-1", "T-3"]);
    assert_eq!(task_ids(&combined.left_out), ["T-2"]);

    let folder = prepare(&repo.root, &combined.trees[1].tree).unwrap();
    assert_eq!(read(&folder, "shared.txt"), "from-1\n");
    assert_eq!(read(&folder, "other.txt"), "from-3\n");
    assert_eq!(repo.snapshot(), before);
}

#[test]
fn dead_process_and_different_check_command_are_excluded_from_members() {
    let tmp = TempDir::new().unwrap();
    let phase_dir = tmp.path();
    let line = LandCheckLine::at(phase_dir);

    let g1 = write_ready(phase_dir, &Ready::new("T-1", "c1", "b0", CHECK_CMD)).unwrap();
    assert!(ready_path(phase_dir, "T-1").is_file());
    let holder = line.acquire("T-1", |_| panic!("unexpected wait")).unwrap();

    let g2 = write_ready(phase_dir, &Ready::new("T-2", "c2", "b0", CHECK_CMD)).unwrap();
    let g3 = write_ready(phase_dir, &Ready::new("T-3", "c3", "b0", "cargo test")).unwrap();
    let mut dead_entry = Ready::new("T-4", "c4", "b0", CHECK_CMD);
    dead_entry.pid = dead_pid();
    let g4 = write_ready(phase_dir, &dead_entry).unwrap();
    let g5 = write_ready(phase_dir, &Ready::new("T-5", "c5", "b0", CHECK_CMD)).unwrap();

    let release = Arc::new(AtomicBool::new(false));
    let mut threads = Vec::new();
    for (idx, task) in ["T-2", "T-3", "T-4", "T-5"].into_iter().enumerate() {
        let own_line = line.clone();
        let flag = Arc::clone(&release);
        threads.push(thread::spawn(move || {
            let guard = own_line
                .acquire_unless(task, |_| {}, || flag.load(Ordering::Acquire))
                .unwrap();
            assert!(guard.is_none(), "{task} should have left the line");
        }));
        wait_for_line(&line, "waiter arrival", |s| s.waiting.len() == idx + 1);
    }

    let selected = members(phase_dir, "T-1");
    assert_eq!(task_ids(&selected), ["T-1", "T-2", "T-5"]);

    release.store(true, Ordering::Release);
    for handle in threads {
        handle.join().unwrap();
    }
    drop(holder);
    assert_eq!(line.snapshot(), LandSnapshot::default());

    drop((g1, g2, g3, g4, g5));
    for task in ["T-1", "T-2", "T-3", "T-4", "T-5"] {
        assert!(!ready_path(phase_dir, task).exists());
    }
}

#[test]
fn result_for_old_commit_is_removed_and_ignored() {
    let tmp = TempDir::new().unwrap();
    let phase_dir = tmp.path();

    let old = LandResult::passed(
        "old-sha",
        "target-sha",
        vec!["T-1".to_owned(), "T-2".to_owned()],
        vec!["old-sha".to_owned(), "other-sha".to_owned()],
    );
    write_result(phase_dir, "T-1", &old).unwrap();
    assert!(result_path(phase_dir, "T-1").is_file());
    assert!(!has_result(phase_dir, "T-1", "new-sha"));

    assert_eq!(take_result(phase_dir, "T-1", "new-sha"), None);
    assert!(!result_path(phase_dir, "T-1").exists());

    let failure = LandResult::failed(
        "new-sha",
        "target-sha",
        vec!["T-0".to_owned(), "T-1".to_owned()],
        Some("error[E0308]: mismatched types".to_owned()),
    );
    write_result(phase_dir, "T-1", &failure).unwrap();
    assert!(has_result(phase_dir, "T-1", "new-sha"));

    assert_eq!(take_result(phase_dir, "T-1", "new-sha"), Some(failure));
    assert!(!result_path(phase_dir, "T-1").exists());
    assert_eq!(take_result(phase_dir, "T-1", "new-sha"), None);
}

#[test]
fn acquire_unless_leaves_line_when_done_while_waiting_or_after_taking_lock() {
    let tmp = TempDir::new().unwrap();
    let phase_dir = tmp.path();
    let line = LandCheckLine::at(phase_dir);

    // Case 1: becomes done while waiting, giving its place back so the next
    // waiter takes the lock once the holder finishes.
    let holder = line.acquire("T-1", |_| panic!("unexpected wait")).unwrap();
    let dir_for_t2 = phase_dir.to_path_buf();
    let line_for_t2 = line.clone();
    let t2 = thread::spawn(move || {
        let mut taken = None;
        let guard = line_for_t2
            .acquire_unless(
                "T-2",
                |_| {},
                || {
                    taken = take_result(&dir_for_t2, "T-2", "commit-2");
                    taken.is_some()
                },
            )
            .unwrap();
        (guard.is_some(), taken)
    });
    wait_for_line(&line, "T-2 waiting", |s| s.waiting.len() == 1);

    let line_for_t3 = line.clone();
    let t3 = thread::spawn(move || {
        let guard = line_for_t3.acquire_unless("T-3", |_| {}, || false).unwrap();
        assert!(guard.is_some());
        guard
    });
    wait_for_line(&line, "T-3 waiting", |s| s.waiting.len() == 2);

    let expected = LandResult::passed(
        "commit-2",
        "target-0",
        vec!["T-1".to_owned(), "T-2".to_owned()],
        vec!["commit-1".to_owned(), "commit-2".to_owned()],
    );
    write_result(phase_dir, "T-2", &expected).unwrap();

    let (got_lock, got_result) = t2.join().unwrap();
    assert!(!got_lock);
    assert_eq!(got_result, Some(expected));
    wait_for_line(&line, "T-2 gone from waiting", |s| {
        s.waiting.len() == 1 && s.waiting[0].task == "T-3"
    });

    drop(holder);
    let t3_guard = t3.join().unwrap();
    assert_eq!(line.snapshot().holder.unwrap().task, "T-3");
    drop(t3_guard);
    assert_eq!(line.snapshot(), LandSnapshot::default());

    // Case 2: is_done is asked once more right after taking the lock; returning
    // true releases both the lock and the ticket.
    let mut calls = 0;
    let mut locked_on_recheck = false;
    let result = line
        .acquire_unless(
            "T-4",
            |_| panic!("unexpected wait"),
            || {
                calls += 1;
                if calls == 2 {
                    locked_on_recheck = line.snapshot().busy;
                    true
                } else {
                    false
                }
            },
        )
        .unwrap();
    assert!(result.is_none());
    assert_eq!(calls, 2);
    assert!(locked_on_recheck);
    assert_eq!(line.snapshot(), LandSnapshot::default());
}
