//! Tests of the machine-wide queue (DEC-083). Tests that need another process

#[path = "support/queue.rs"]
mod support;

use phase::queue::{Queue, QueueEvent, Request, Target, WaitStatus};
use phase::state::{CycleState, PhaseKind, StateStore};
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use support::*;
use tempfile::TempDir;

/// A queue and the git common directory of one project, `Zephium`.
struct ScreenFixture {
    dir: TempDir,
    queue: Queue,
}

impl ScreenFixture {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let queue = Queue::at(dir.path().join("queue"));
        Self { dir, queue }
    }

    /// `Zephium` has entered LIVE_TEST and its `phase advance` has ended.
    fn claimed() -> Self {
        let fixture = Self::new();
        let guard = take(&fixture.queue, "Zephium", Target::LiveTest);
        assert!(guard.claim_screen(&fixture.common_dir(), "c1").unwrap());
        fixture.set_state(PhaseKind::LiveTest, "c1");
        drop(guard);
        fixture
    }

    fn common_dir(&self) -> PathBuf {
        self.dir.path().join("Zephium.git")
    }

    fn claim_file(&self) -> PathBuf {
        self.dir.path().join("queue").join("live.hold.json")
    }

    fn write_state(&self, content: &str) {
        let path = StateStore::open(self.common_dir())
            .state_path()
            .to_path_buf();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn set_state(&self, phase: PhaseKind, cycle_id: &str) {
        let state = CycleState {
            phase,
            cycle_id: Some(cycle_id.to_owned()),
            ..CycleState::default()
        };
        self.write_state(&serde_json::to_string(&state).unwrap());
    }

    /// Starts a waiter and returns once it has reported its wait. The thread
    /// sends its name when it has the lane.
    fn wait_as(
        &self,
        project: &'static str,
        taken: &mpsc::Sender<&'static str>,
    ) -> (thread::JoinHandle<()>, WaitStatus) {
        let (events, started) = mpsc::channel();
        let (queue, taken) = (self.queue.clone(), taken.clone());
        let thread = thread::spawn(move || {
            let guard = queue
                .acquire(&request(project, Target::LiveTest), true, |event| {
                    let _ = events.send(event);
                })
                .unwrap();
            taken.send(project).unwrap();
            drop(guard);
        });
        match started.recv_timeout(DEADLINE).unwrap() {
            QueueEvent::Started(status) => (thread, status),
            other => panic!("expected the start of a wait, got {other:?}"),
        }
    }
}

#[test]
fn a_claim_blocks_other_projects_but_not_its_own() {
    let fixture = ScreenFixture::claimed();
    let queue = &fixture.queue;
    let message = assert_busy(queue, Target::LiveTest).to_string();
    assert!(message.contains("Zephium (live-test"), "{message}");
    assert_busy(queue, Target::LiveCheck);

    let live = queue.snapshot().live;
    assert!(live.busy);
    assert_eq!(live.holder, None);
    let claim = live.claim.unwrap();
    assert_eq!(claim.project, "Zephium");
    assert_eq!(claim.target, Target::LiveTest);

    let own = take(queue, "Zephium", Target::LiveCheck);
    assert!(own.holds_lane());
    let live = queue.snapshot().live;
    assert_eq!(live.holder.unwrap().target, Target::LiveCheck);
    assert_eq!(live.claim.as_ref(), Some(&claim));

    // Claiming again in the same cycle keeps the start.
    assert!(own.claim_screen(&fixture.common_dir(), "c1").unwrap());
    drop(own);
    assert_eq!(queue.snapshot().live.claim, Some(claim));
}

#[test]
fn a_linked_worktree_owns_the_claim_of_its_repository() {
    let fixture = ScreenFixture::new();
    let root = fixture.dir.path().join("checkout");
    std::fs::create_dir(&root).unwrap();
    let status = Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&root)
        .status()
        .unwrap();
    assert!(status.success());
    let common_dir = phase::git::Repo::discover(&root)
        .unwrap()
        .common_dir()
        .to_path_buf();
    let guard = take(&fixture.queue, "elsewhere", Target::LiveTest);
    guard.claim_screen(&common_dir, "c1").unwrap();
    fixture.set_state(PhaseKind::LiveTest, "c1");
    let state_path = StateStore::open(&common_dir).state_path().to_path_buf();
    std::fs::create_dir_all(state_path.parent().unwrap()).unwrap();
    std::fs::copy(
        StateStore::open(fixture.common_dir()).state_path(),
        state_path,
    )
    .unwrap();
    drop(guard);

    assert_busy(&fixture.queue, Target::LiveCheck);
    let own = Request {
        target: Target::LiveCheck,
        repo_root: root,
        expected_ms: None,
        alone: false,
        expected_peak_bytes: None,
    };
    let guard = fixture.queue.acquire(&own, false, |_| {}).unwrap();
    assert!(guard.holds_lane());
}

#[test]
fn a_claim_ends_with_the_live_test_of_its_cycle() {
    let fixture = ScreenFixture::claimed();
    let is_free = || {
        let live = fixture.queue.snapshot().live;
        assert_eq!(live.busy, live.claim.is_some());
        let result = fixture
            .queue
            .acquire(&request("late", Target::LiveTest), false, |_| {});
        assert_eq!(result.is_ok(), !live.busy);
        !live.busy
    };
    for (phase, cycle_id) in [
        (PhaseKind::Done, "c1"),
        (PhaseKind::Code, "c1"),
        (PhaseKind::Build, "c1"),
        (PhaseKind::Off, "c1"),
        (PhaseKind::LiveTest, "c2"),
    ] {
        fixture.set_state(PhaseKind::LiveTest, "c1");
        assert!(!is_free());
        fixture.set_state(phase, cycle_id);
        assert!(is_free(), "{phase} {cycle_id}");
    }

    fixture.set_state(PhaseKind::LiveTest, "c1");
    assert!(!is_free());
    std::fs::remove_file(StateStore::open(fixture.common_dir()).state_path()).unwrap();
    assert!(is_free());
    std::fs::remove_dir_all(fixture.common_dir()).unwrap();
    assert!(is_free());
    assert!(!fixture.common_dir().exists(), "nothing is created there");
}

#[test]
fn an_unreadable_state_still_blocks() {
    let fixture = ScreenFixture::claimed();
    fixture.write_state("{ not json");
    assert_busy(&fixture.queue, Target::LiveTest);
    assert!(fixture.queue.snapshot().live.claim.is_some());

    // A folder in place of the file cannot be read either.
    let path = StateStore::open(fixture.common_dir())
        .state_path()
        .to_path_buf();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert_busy(&fixture.queue, Target::LiveTest);
}

#[test]
fn an_own_live_check_passes_a_waiter_that_waits_for_the_claim() {
    let fixture = ScreenFixture::claimed();
    let (sender, taken) = mpsc::channel();
    let (waiter, status) = fixture.wait_as("next", &sender);
    assert_eq!(status.ahead, 1);
    let holder = status.holder.as_ref().unwrap();
    assert_eq!(holder.project, "Zephium");
    let now = chrono::DateTime::parse_from_rfc3339(&holder.since).unwrap()
        + chrono::TimeDelta::minutes(6);
    assert_eq!(
        status.line(now.to_utc()),
        "Waiting for Zephium (live-test, running 6 min); 1 ahead of you."
    );

    // It must not wait for the ticket of `next`: `take` refuses any wait.
    let own = take(&fixture.queue, "Zephium", Target::LiveCheck);
    // The claim and its live check count as one.
    let (second, status) = fixture.wait_as("second", &sender);
    assert_eq!(status.ahead, 2);
    assert_eq!(status.holder.unwrap().target, Target::LiveTest);
    drop(own);

    // The claim holds after the live check has ended.
    thread::sleep(Duration::from_millis(600));
    assert!(taken.try_recv().is_err());
    fixture.set_state(PhaseKind::Done, "c1");
    waiter.join().unwrap();
    second.join().unwrap();
    assert_eq!(taken.try_iter().collect::<Vec<_>>(), ["next", "second"]);
}

#[test]
fn a_claim_made_during_the_wait_for_the_lock_counts() {
    let fixture = ScreenFixture::new();
    let guard = take(&fixture.queue, "Zephium", Target::LiveTest);
    let (sender, taken) = mpsc::channel();
    let (waiter, _) = fixture.wait_as("next", &sender);
    guard.claim_screen(&fixture.common_dir(), "c1").unwrap();
    fixture.set_state(PhaseKind::LiveTest, "c1");
    drop(guard);
    thread::sleep(Duration::from_millis(600));
    assert!(taken.try_recv().is_err());
    fixture.set_state(PhaseKind::Code, "c1");
    waiter.join().unwrap();
}

#[test]
fn removing_the_claim_lets_the_waiter_in() {
    let fixture = ScreenFixture::claimed();
    let (sender, taken) = mpsc::channel();
    let (waiter, _) = fixture.wait_as("next", &sender);
    let removed = fixture.queue.remove_screen_claim().unwrap().unwrap();
    assert_eq!(removed.project, "Zephium");
    assert_eq!(taken.recv_timeout(DEADLINE).unwrap(), "next");
    waiter.join().unwrap();
    assert_eq!(fixture.queue.remove_screen_claim().unwrap(), None);

    // The project is still in LIVE_TEST and can claim the screen again.
    let own = take(&fixture.queue, "Zephium", Target::LiveCheck);
    assert!(own.claim_screen(&fixture.common_dir(), "c1").unwrap());
    drop(own);
    assert_busy(&fixture.queue, Target::LiveTest);
}

#[test]
fn a_claim_before_live_test_does_not_count_and_can_be_taken_back() {
    let fixture = ScreenFixture::new();
    fixture.set_state(PhaseKind::Build, "c1");
    let guard = take(&fixture.queue, "Zephium", Target::LiveTest);
    guard.claim_screen(&fixture.common_dir(), "c1").unwrap();
    assert_eq!(fixture.queue.snapshot().live.claim, None);
    assert_eq!(fixture.queue.remove_screen_claim().unwrap(), None);
    assert!(fixture.claim_file().exists());
    guard.unclaim_screen().unwrap();
    assert!(!fixture.claim_file().exists());
    guard.unclaim_screen().unwrap();
}

#[test]
fn only_a_guard_of_the_live_lane_claims_the_screen() {
    let fixture = ScreenFixture::new();
    fixture.set_state(PhaseKind::LiveTest, "c1");
    let outer = take(&fixture.queue, "Zephium", Target::Test);
    let nested = fixture
        .queue
        .clone()
        .with_token(&outer.child_token().unwrap());
    let nested = take(&nested, "Zephium", Target::LiveCheck);
    let file = fixture.dir.path().join("file");
    std::fs::write(&file, b"not a folder").unwrap();
    let unavailable = Queue::at(file.join("queue"))
        .acquire(&request("Zephium", Target::LiveTest), true, |_| {})
        .unwrap();
    for guard in [&outer, &nested, &unavailable] {
        assert!(!guard.claim_screen(&fixture.common_dir(), "c1").unwrap());
        guard.unclaim_screen().unwrap();
    }
    assert!(!fixture.claim_file().exists());
}

#[test]
fn a_claim_does_not_affect_the_compute_lane() {
    let fixture = ScreenFixture::claimed();
    let compute = take(&fixture.queue, "other", Target::Test);
    assert!(compute.holds_lane());
    let snapshot = fixture.queue.snapshot();
    assert_eq!(snapshot.compute.claim, None);
    assert!(snapshot.live.claim.is_some());
}
