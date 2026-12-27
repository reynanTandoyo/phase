//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cmd::run::TEST_ALL_VAR;
use phase::queue::{Queue, QueueGuard, Request, Target};
use phase::select::mark::{Mark, SELECTION_PATH_VAR};

use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};
use support1::*;
use support2::*;
use support3::*;
use tempfile::TempDir;

// ------------------------------- the queue (T-368)

/// Only a run that hangs gets here: generous, because the PC may be busy.
const QUEUE_DEADLINE: Duration = Duration::from_secs(300);

/// A queue folder of its own in which another project holds the compute lane.
struct BusyQueue {
    dir: TempDir,
    _other: TempDir,
    seat: Option<QueueGuard>,
}

impl BusyQueue {
    fn new() -> Self {
        let dir = TempDir::new().expect("queue dir");
        let other = TempDir::new().expect("other project");
        let request = Request {
            target: Target::Test,
            repo_root: other.path().to_path_buf(),
            expected_ms: None,
            alone: true,
            expected_peak_bytes: None,
        };
        let seat = Queue::at(dir.path())
            .acquire(&request, false, |_| {})
            .expect("the free lane");
        assert!(seat.holds_lane());
        Self {
            dir,
            _other: other,
            seat: Some(seat),
        }
    }

    /// Starts the real `phase` in `root` with the fake tools in `tools`.
    fn spawn(&self, root: &Path, tools: &Path, args: &[&str]) -> QueuedRun {
        let child = Command::new(env!("CARGO_BIN_EXE_phase"))
            .arg("--dir")
            .arg(root)
            .args(args)
            .env("PATH", path_with_prefix(tools))
            .env("PHASE_QUEUE_DIR", self.dir.path())
            .env_remove("PHASE_QUEUE_TOKEN")
            .env_remove(TEST_ALL_VAR)
            .env(SELECTION_PATH_VAR, tools.join("marks.jsonl"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("start phase");
        QueuedRun(Some(child))
    }

    /// Lets the other project end.
    fn free(&mut self) {
        self.seat = None;
    }
}

/// A started `phase`, killed when an assertion fails first.
struct QueuedRun(Option<std::process::Child>);

impl QueuedRun {
    /// Waits until this run stands in line.
    fn wait_until_queued(&mut self, queue: &BusyQueue) {
        let start = Instant::now();
        while Queue::at(queue.dir.path())
            .snapshot()
            .compute
            .waiting
            .is_empty()
        {
            let child = self.0.as_mut().expect("child");
            if child.try_wait().expect("child status").is_some() {
                let child = self.0.take().expect("child");
                panic!("phase did not wait: {:?}", child.wait_with_output());
            }
            assert!(start.elapsed() < QUEUE_DEADLINE, "phase does not queue");
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// The exit code and everything the run printed.
    fn finish(mut self) -> (Option<i32>, String) {
        let output = self
            .0
            .take()
            .expect("child")
            .wait_with_output()
            .expect("phase output");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        (output.status.code(), text)
    }
}

impl Drop for QueuedRun {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Moves to a branch with one commit that no test depends on: a unit without
/// pass history then has nothing to run for (DEC-054).
fn start_feature_branch(root: &Path) {
    git(root, &["checkout", "-b", "feature"]);
    write(root, "notes.txt", "a note\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "a note"]);
}

/// A Python project of two test files on such a branch. Its runner is a fake
/// tool that writes no report, so a unit that runs fails.
fn unchanged_project(tools: &Path) -> PyProject {
    install_fake_prereqs(tools);
    let toml = "live_check_cmd = \"exit 0\"\n\n[test_select]\npython_runner = \"todo\"\n";
    let project = PyProject::new(&[], Some(toml));
    start_feature_branch(project.root());
    project
}

/// Without a tracer every unit runs, so nothing can be skipped here.
fn has_tracer() -> bool {
    phase::select::trace::tracer().check().is_ok()
}

#[test]
fn a_run_with_nothing_to_run_does_not_queue_and_leaves_its_mark() {
    if !has_tracer() {
        return;
    }
    let project = ListProject::new();
    let (root, tools) = (project.dir.path(), project.tools.path());
    install_fake_prereqs(tools);
    start_feature_branch(root);
    // The first run asks the runner for its test files, so it needs a turn.
    let mut free_queue = BusyQueue::new();
    free_queue.free();
    let (code, text) = free_queue.spawn(root, tools, &["test-changed"]).finish();
    assert_eq!(code, Some(0), "{text}");
    fs::remove_file(tools.join("marks.jsonl")).expect("the mark of the first run");

    let queue = BusyQueue::new();
    // With --no-wait a run that wants a turn ends with exit code 3 at once.
    let run = |args: &[&str]| queue.spawn(root, tools, args).finish();

    let (code, text) = run(&["test-changed", "--no-wait"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("Nothing to run"), "{text}");
    let marks = fs::read_to_string(tools.join("marks.jsonl")).expect("marks");
    let marks: Vec<Mark> = marks
        .lines()
        .map(|line| serde_json::from_str(line).expect("a mark"))
        .collect();
    assert_eq!(marks.len(), 1);
    let counts = &marks[0].stacks["js"].counts;
    assert_eq!((counts.units, counts.picked, counts.skipped), (2, 0, 2));

    for flag in ["--all", "--audit"] {
        let (code, text) = run(&["test-changed", flag, "--no-wait"]);
        assert_eq!(code, Some(3), "{flag}: {text}");
    }
}

#[test]
fn a_selected_unit_waits_and_a_file_changed_during_the_wait_is_seen() {
    if !has_tracer() {
        return;
    }
    let tools = TempDir::new().expect("tools dir");
    let project = unchanged_project(tools.path());
    let mut queue = BusyQueue::new();
    let changed = "def test_it():\n    assert 1\n";
    write(project.root(), "tests/test_b.py", changed);

    let mut run = queue.spawn(project.root(), tools.path(), &["test-changed"]);
    run.wait_until_queued(&queue);
    write(project.root(), "tests/test_a.py", changed);
    queue.free();

    let (_, text) = run.finish();
    assert!(text.contains("Ran 2 of 2 test units"), "{text}");
}

#[test]
fn an_outdated_list_of_test_files_waits() {
    if !has_tracer() {
        return;
    }
    let project = ListProject::new();
    let (root, tools) = (project.dir.path(), project.tools.path());
    install_fake_prereqs(tools);
    start_feature_branch(root);
    let mut queue = BusyQueue::new();

    let mut run = queue.spawn(root, tools, &["test-changed"]);
    run.wait_until_queued(&queue);
    assert_eq!(project.asked(), 0, "the runner is asked after the turn");
    queue.free();
    let (code, text) = run.finish();
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("Nothing to run"), "{text}");
    assert_eq!(project.asked(), 1);

    // Now the answer is known, so the next run has nothing to wait for.
    let queue = BusyQueue::new();
    let (code, text) = queue
        .spawn(root, tools, &["test-changed", "--no-wait"])
        .finish();
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(project.asked(), 1);
}
