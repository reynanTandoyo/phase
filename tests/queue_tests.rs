//! Tests of the machine-wide queue (DEC-083). Tests that need another process
//! start this test binary again with `helper_process` and a role.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{TimeDelta, Utc};
use phase::atomic::write_atomic;
use phase::error::{EXIT_LOCK_BUSY, PhaseError};
use phase::lock::{FileLock, is_locked};
use phase::queue::{
    Entry, LandCheckLine, LandLine, LandSnapshot, LandWait, Lane, Load, Meter, Queue, QueueEvent,
    QueueGuard, Request, Snapshot, Target, WaitReason, WaitStatus, lower_priority,
};
use phase::state::{CycleState, PhaseKind, StateStore};
use serde_json::{Value, json};
use tempfile::TempDir;

const ROLE_ENV: &str = "PHASE_QUEUE_TEST_ROLE";
const PATH_ENV: &str = "PHASE_QUEUE_TEST_PATH";
const DEADLINE: Duration = Duration::from_secs(30);

/// A run in a folder that is no git repository, so it never has a neighbour.
fn request(project: &str, target: Target) -> Request {
    Request {
        target,
        repo_root: Path::new("C:/repos").join(project),
        expected_ms: Some(1234),
        alone: false,
        expected_peak_bytes: None,
    }
}

fn take(queue: &Queue, project: &str, target: Target) -> QueueGuard {
    queue
        .acquire(&request(project, target), false, |event| {
            panic!("unexpected event {event:?}")
        })
        .unwrap()
}

fn assert_busy(queue: &Queue, target: Target) -> PhaseError {
    let err = queue
        .acquire(&request("late", target), false, |_| {})
        .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_LOCK_BUSY, "{err}");
    err
}

fn wait_until(queue: &Queue, what: &str, done: impl Fn(&Snapshot) -> bool) {
    let start = Instant::now();
    while !done(&queue.snapshot()) {
        assert!(start.elapsed() < DEADLINE, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn helper(role: &str, path: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "helper_process", "--nocapture"])
        .env(ROLE_ENV, role)
        .env(PATH_ENV, path)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    command
}

/// Kills the helper even when an assertion fails first.
struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Not a test by itself: the body of the processes that other tests start.
#[test]
fn helper_process() {
    let Ok(role) = std::env::var(ROLE_ENV) else {
        return;
    };
    let path = std::env::var_os(PATH_ENV).unwrap();
    match role.as_str() {
        "acquire" => {
            let _guard = Queue::at(&path)
                .acquire(&request("helper", Target::Test), true, |_| {})
                .unwrap();
            // The parent kills this process long before.
            thread::sleep(DEADLINE);
        }
        "acquire-beside" => {
            let dir = Path::new(&path);
            let _guard = with_load(Queue::at(dir.join("queue")), || ROOM_FOR_FOUR)
                .acquire(&small_run(dir.join("helper")), true, |_| {})
                .unwrap();
            thread::sleep(DEADLINE);
        }
        "land" => {
            let _guard = LandLine::at(&path).acquire("T-099", |_| {}).unwrap();
            thread::sleep(DEADLINE);
        }
        "land-check" => {
            let _guard = LandCheckLine::at(&path).acquire("T-099", |_| {}).unwrap();
            thread::sleep(DEADLINE);
        }
        #[cfg(windows)]
        "lower" => {
            assert_eq!(lower_priority(), None);
            let status = helper("report", Path::new(&path)).status().unwrap();
            assert!(status.success());
        }
        #[cfg(windows)]
        "report" => {
            use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetPriorityClass};
            // SAFETY: the pseudo handle of the current process is always valid.
            let class = unsafe { GetPriorityClass(GetCurrentProcess()) };
            std::fs::write(&path, class.to_string()).unwrap();
        }
        other => panic!("unknown role {other}"),
    }
}

#[test]
fn targets_choose_their_lane() {
    for target in [
        Target::Test,
        Target::Build,
        Target::Baseline,
        Target::TestChanged,
        Target::Probe,
    ] {
        assert_eq!(target.lane(), Lane::Compute);
    }
    assert_eq!(Target::Probe.as_str(), "probe");
    assert_eq!(Target::LiveCheck.lane(), Lane::Live);
    assert_eq!(Target::LiveTest.lane(), Lane::Live);
    assert_eq!(Target::LiveTest.as_str(), "live-test");
}

#[test]
fn probe_waits_in_compute_lane_behind_a_test() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let first = take(&queue, "first", Target::Test);
    assert_busy(&queue, Target::Probe);

    let (waits, waiting) = mpsc::channel();
    let waiter = {
        let queue = queue.clone();
        thread::spawn(move || {
            let guard = queue
                .acquire(&request("second", Target::Probe), true, |event| {
                    if matches!(event, QueueEvent::Started(_)) {
                        waits.send(()).unwrap();
                    }
                })
                .unwrap();
            guard.waited_ms
        })
    };
    waiting.recv_timeout(DEADLINE).unwrap();
    let snapshot = queue.snapshot();
    assert_eq!(snapshot.compute.waiting.len(), 1);
    assert_eq!(snapshot.compute.waiting[0].target, Target::Probe);

    drop(first);
    let waited_ms = waiter.join().unwrap();
    assert!(waited_ms > 0);
}

#[test]
fn is_locked_sees_a_lock_without_taking_it() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("x.lock");
    assert!(!is_locked(&path).unwrap());
    assert!(!path.exists());
    std::fs::write(&path, b"1").unwrap();
    assert!(!is_locked(&path).unwrap());
    let lock = FileLock::try_acquire(&path).unwrap();
    assert!(is_locked(&path).unwrap());
    drop(lock);
    assert!(!is_locked(&path).unwrap());
}

#[test]
fn three_waiters_run_in_order_of_arrival() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let first = take(&queue, "first", Target::Test);
    assert_eq!(first.waited_ms, 0);

    let (sender, receiver) = mpsc::channel();
    let (waits, waiting) = mpsc::channel();
    let mut threads = Vec::new();
    for (index, name) in ["a", "b", "c"].into_iter().enumerate() {
        let (queue_copy, sender, waits) = (queue.clone(), sender.clone(), waits.clone());
        threads.push(thread::spawn(move || {
            let mut events = Vec::new();
            let guard = queue_copy
                .acquire(&request(name, Target::Build), true, |event| {
                    if matches!(event, QueueEvent::Started(_)) {
                        waits.send(()).unwrap();
                    }
                    events.push(event);
                })
                .unwrap();
            sender.send(name).unwrap();
            assert!(guard.waited_ms > 0);
            drop(guard);
            events
        }));
        wait_until(&queue, "the next waiter", |s| {
            s.compute.waiting.len() == index + 1
        });
        // Its ticket comes first; only this shows that it has seen who is ahead.
        waiting.recv_timeout(DEADLINE).unwrap();
    }

    let snapshot = queue.snapshot();
    let holder = snapshot.compute.holder.unwrap();
    assert_eq!(holder.project, "first");
    assert_eq!(holder.target, Target::Test);
    assert_eq!(holder.pid, std::process::id());
    assert_eq!(holder.expected_ms, Some(1234));
    let names: Vec<_> = snapshot
        .compute
        .waiting
        .iter()
        .map(|entry| entry.project.as_str())
        .collect();
    assert_eq!(names, ["a", "b", "c"]);

    drop(first);
    let events: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(receiver.try_iter().collect::<Vec<_>>(), ["a", "b", "c"]);
    for (index, events) in events.iter().enumerate() {
        let QueueEvent::Started(status) = &events[0] else {
            panic!("expected the start of a wait, got {events:?}");
        };
        assert_eq!(status.ahead, index + 1);
        assert_eq!(status.holder.as_ref().unwrap().project, "first");
        let mut last = status.ahead;
        for event in &events[1..] {
            let QueueEvent::Moved(status) = event else {
                panic!("expected only position changes, got {event:?}");
            };
            assert!(status.ahead < last);
            last = status.ahead;
        }
    }
    assert_eq!(queue.snapshot(), Snapshot::default());
}

#[test]
fn a_long_wait_reports_again() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path()).with_reminder(Duration::ZERO);
    let mut first = Some(take(&queue, "first", Target::Test));
    let mut reminders = 0;
    queue
        .acquire(&request("second", Target::Test), true, |event| {
            if matches!(event, QueueEvent::StillWaiting(_)) {
                reminders += 1;
                first = None;
            }
        })
        .unwrap();
    assert!(reminders >= 1);
}

#[test]
fn compute_and_live_run_together() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let compute = take(&queue, "one", Target::Test);
    let live = take(&queue, "two", Target::LiveCheck);
    assert!(compute.holds_lane() && live.holds_lane());
    let snapshot = queue.snapshot();
    assert_eq!(names(&snapshot.compute.holders), ["one"]);
    assert_eq!(names(&snapshot.live.holders), ["two"]);
    assert_eq!(snapshot.compute.holder.unwrap().project, "one");
    assert_eq!(snapshot.live.holder.unwrap().project, "two");
}

#[test]
fn two_live_runs_take_turns() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let first = take(&queue, "one", Target::LiveCheck);
    let (waits, waiting) = mpsc::channel();
    let waiter = {
        let queue = queue.clone();
        thread::spawn(move || {
            let guard = queue
                .acquire(&request("two", Target::LiveCheck), true, |event| {
                    waits.send(event).unwrap();
                })
                .unwrap();
            (Instant::now(), guard.waited_ms)
        })
    };
    let event = waiting.recv_timeout(DEADLINE).unwrap();
    let QueueEvent::Started(status) = &event else {
        panic!("expected the start of a wait, got {event:?}");
    };
    assert_eq!(status.reason, None);
    assert_eq!(queue.snapshot().live.waiting.len(), 1);
    let released = Instant::now();
    drop(first);
    let (taken, waited_ms) = waiter.join().unwrap();
    assert!(taken >= released);
    assert!(waited_ms > 0);
}

#[test]
fn a_killed_holder_frees_the_lane() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let child = Killed(helper("acquire", dir.path()).spawn().unwrap());
    wait_until(&queue, "the helper", |s| s.compute.holder.is_some());
    assert_busy(&queue, Target::Test);
    drop(child);

    let guard = queue
        .acquire(&request("next", Target::Test), true, |_| {})
        .unwrap();
    assert!(guard.holds_lane());
    assert_eq!(queue.snapshot().compute.holder.unwrap().project, "next");
}

#[test]
fn a_killed_waiter_is_skipped_and_removed() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let first = take(&queue, "first", Target::Test);
    let child = Killed(helper("acquire", dir.path()).spawn().unwrap());
    wait_until(&queue, "the helper", |s| s.compute.waiting.len() == 1);
    drop(child);
    wait_until(&queue, "the helper's end", |s| s.compute.waiting.is_empty());
    let tickets = || {
        std::fs::read_dir(dir.path().join("compute"))
            .unwrap()
            .count()
    };
    assert!(tickets() > 0, "the dead process leaves its ticket behind");

    drop(first);
    let next = queue
        .acquire(&request("next", Target::Test), true, |_| {})
        .unwrap();
    assert!(next.holds_lane());
    assert_eq!(tickets(), 0);
}

#[test]
fn inside_a_compute_run_nothing_waits() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let outer = take(&queue, "outer", Target::Test);
    let _live = take(&queue, "other", Target::LiveCheck);
    let token = outer.child_token().unwrap();
    assert_eq!(outer.token(), Some(token.as_str()));

    let nested = queue.clone().with_token(&token);
    for target in [Target::TestChanged, Target::LiveCheck] {
        let inner = take(&nested, "outer", target);
        assert!(!inner.holds_lane());
        assert_eq!(inner.child_token().as_deref(), Some(token.as_str()));
    }
    // The nested guards are gone; the outer run still holds its lane.
    assert_busy(&queue, Target::Test);
}

#[test]
fn inside_a_live_run_only_compute_waits() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let live = take(&queue, "outer", Target::LiveCheck);
    let live_token = live.child_token().unwrap();
    let nested = queue.clone().with_token(&live_token);
    assert!(!take(&nested, "outer", Target::LiveCheck).holds_lane());

    let other = take(&queue, "other", Target::Build);
    assert_busy(&nested, Target::Test);
    drop(other);

    let compute = take(&nested, "outer", Target::Test);
    assert!(compute.holds_lane());
    let both = compute.child_token().unwrap();
    let own = compute.token().unwrap();
    assert_eq!(both.split(',').collect::<Vec<_>>(), [&live_token, own]);

    let innermost = queue.clone().with_token(&both);
    assert!(!take(&innermost, "outer", Target::Test).holds_lane());
    assert!(!take(&innermost, "outer", Target::LiveCheck).holds_lane());
}

#[test]
fn a_stale_or_unknown_token_is_ignored() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let ended = take(&queue, "ended", Target::Test);
    let stale = ended.child_token().unwrap();
    drop(ended);

    let running = take(&queue, "running", Target::Test);
    assert_ne!(running.token(), Some(stale.as_str()));
    let late = queue.clone().with_token(&format!("{stale},unknown"));
    assert_busy(&late, Target::Test);
    drop(running);

    let guard = take(&late, "late", Target::Test);
    assert!(guard.holds_lane());
    assert_eq!(guard.child_token().as_deref(), guard.token());
}

#[test]
fn no_wait_names_the_holder_and_leaves_no_ticket() {
    let dir = TempDir::new().unwrap();
    let queue = Queue::at(dir.path());
    let _first = take(&queue, "Zephium", Target::Build);
    let message = assert_busy(&queue, Target::Test).to_string();
    assert!(message.contains("Zephium"), "{message}");
    assert!(message.contains("build"), "{message}");
    assert!(queue.snapshot().compute.waiting.is_empty());
}

#[test]
fn an_unusable_folder_warns_once_and_runs() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("file");
    std::fs::write(&file, b"not a folder").unwrap();
    let queue = Queue::at(file.join("queue"));
    for wait in [true, false] {
        let mut events = Vec::new();
        let guard = queue
            .acquire(&request("any", Target::Test), wait, |e| events.push(e))
            .unwrap();
        assert!(!guard.holds_lane());
        assert_eq!(guard.child_token(), None);
        assert!(
            matches!(events.as_slice(), [QueueEvent::Unavailable(_)]),
            "{events:?}"
        );
    }
    assert_eq!(queue.snapshot(), Snapshot::default());
}

#[test]
fn a_snapshot_creates_nothing() {
    let dir = TempDir::new().unwrap();
    let missing = dir.path().join("queue");
    assert_eq!(Queue::at(&missing).snapshot(), Snapshot::default());
    assert!(!missing.exists());
}

#[cfg(windows)]
#[test]
fn children_inherit_the_lower_priority() {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
    };

    let dir = TempDir::new().unwrap();
    let report = dir.path().join("class");
    for (start, expected) in [
        (NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS),
        (IDLE_PRIORITY_CLASS, IDLE_PRIORITY_CLASS),
    ] {
        let status = helper("lower", &report)
            .creation_flags(start)
            .status()
            .unwrap();
        assert!(status.success());
        let class = std::fs::read_to_string(&report).unwrap();
        assert_eq!(class, expected.to_string());
    }
}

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

// ------------------------------------------ four seats in the Compute lane

const GIB: u64 = 1 << 30;
/// Just enough for two runs that usually need up to 1 GiB each.
const ROOM: Load = Load {
    cpu_use: Some(0.5),
    free_memory: Some(4 * GIB),
};
/// Just enough for four such runs.
const ROOM_FOR_FOUR: Load = Load {
    free_memory: Some(6 * GIB),
    ..ROOM
};
const FULL_CPU: Load = Load {
    cpu_use: Some(1.0),
    ..ROOM
};

fn free(bytes: u64) -> Load {
    Load {
        free_memory: Some(bytes),
        ..ROOM
    }
}

/// The names of the files of the four seats.
const SEATS: [&str; 4] = ["compute", "compute.2", "compute.3", "compute.4"];

/// Long enough for a waiter to look several times.
const SEVERAL_ROUNDS: Duration = Duration::from_millis(700);

/// Gives the values that a function returns, call by call.
struct FakeMeter(Arc<dyn Fn() -> Load + Send + Sync>);

impl std::fmt::Debug for FakeMeter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FakeMeter")
    }
}

impl Meter for FakeMeter {
    fn start(&self) -> Box<dyn FnMut() -> Load> {
        let read = Arc::clone(&self.0);
        Box::new(move || read())
    }
}

fn with_load(queue: Queue, read: impl Fn() -> Load + Send + Sync + 'static) -> Queue {
    queue.with_meter(Arc::new(FakeMeter(Arc::new(read))))
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A run that usually needs up to 1 GiB.
fn small_run(repo_root: PathBuf) -> Request {
    Request {
        target: Target::Test,
        repo_root,
        expected_ms: None,
        alone: false,
        expected_peak_bytes: Some(GIB),
    }
}

fn names(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.project.as_str()).collect()
}

/// The data file of `ticket`.
fn ticket_data(ticket: &Path) -> PathBuf {
    ticket.with_extension("ticket.json")
}

/// A queue on a PC whose load the test sets, with real git repositories.
struct FakePc {
    dir: TempDir,
    load: Arc<Mutex<Load>>,
    queue: Queue,
}

impl FakePc {
    fn with_room() -> Self {
        let dir = TempDir::new().unwrap();
        let load = Arc::new(Mutex::new(ROOM));
        let read = Arc::clone(&load);
        let queue = with_load(Queue::at(dir.path().join("queue")), move || {
            *read.lock().unwrap()
        });
        Self { dir, load, queue }
    }

    fn set_load(&self, load: Load) {
        *self.load.lock().unwrap() = load;
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join("queue").join(name)
    }

    /// The repository `project`, created when it is missing.
    fn repo(&self, project: &str) -> PathBuf {
        let root = self.dir.path().join(project);
        if !root.exists() {
            std::fs::create_dir(&root).unwrap();
            git(&root, &["init", "--quiet"]);
        }
        root
    }

    fn request(&self, project: &str) -> Request {
        small_run(self.repo(project))
    }

    /// Starts a run that must not wait.
    fn start(&self, request: &Request) -> QueueGuard {
        self.queue
            .acquire(request, false, |event| panic!("unexpected event {event:?}"))
            .unwrap()
    }

    /// A run of `project` in the first seat, for a minute already.
    fn running(&self, project: &str) -> QueueGuard {
        let guard = self.start(&self.request(project));
        self.set_age("compute", 60);
        guard
    }

    /// Runs of `projects` in the first seats, for a minute already, on a PC
    /// with room for four.
    fn running_all<const N: usize>(&self, projects: [&str; N]) -> [QueueGuard; N] {
        self.set_load(ROOM_FOR_FOUR);
        let mut seats = SEATS.into_iter();
        projects.map(|project| {
            let guard = self.start(&self.request(project));
            self.set_age(seats.next().unwrap(), 60);
            guard
        })
    }

    /// The ticket files of the Compute lane in order of arrival.
    fn tickets(&self) -> Vec<PathBuf> {
        let files = std::fs::read_dir(self.file("compute")).unwrap();
        let mut tickets: Vec<_> = files
            .map(|file| file.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "ticket"))
            .collect();
        tickets.sort();
        tickets
    }

    /// The tickets of runs that wait or have not finished their start.
    fn unmarked_tickets(&self) -> usize {
        let is_marked = |ticket: &PathBuf| {
            let data = std::fs::read(ticket_data(ticket)).unwrap_or_default();
            serde_json::from_slice::<Value>(&data).is_ok_and(|data| data["is_running"] == true)
        };
        self.tickets()
            .iter()
            .filter(|path| !is_marked(path))
            .count()
    }

    fn edit_record(&self, seat: &str, edit: impl FnOnce(&mut Value)) {
        let path = self.file(&format!("{seat}.json"));
        let mut record = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        edit(&mut record);
        write_atomic(&path, record.to_string().as_bytes()).unwrap();
    }

    /// Makes the run in `seat` look as if it had started `seconds` ago.
    fn set_age(&self, seat: &str, seconds: i64) {
        let since = Utc::now() - TimeDelta::seconds(seconds);
        self.edit_record(seat, |record| record["since"] = json!(since.to_rfc3339()));
    }

    fn holders(&self) -> Vec<String> {
        let holders = self.queue.snapshot().compute.holders;
        holders.into_iter().map(|entry| entry.project).collect()
    }

    /// `late` has to wait beside `running` for `reason`, and starts when
    /// `running` has ended.
    fn assert_waits(&self, running: QueueGuard, late: &Request, reason: WaitReason) {
        self.assert_waits_for_all(vec![running], late, reason);
    }

    /// Like [`Self::assert_waits`] beside several `running` commands, which all
    /// end at once.
    fn assert_waits_for_all(
        &self,
        mut running: Vec<QueueGuard>,
        late: &Request,
        reason: WaitReason,
    ) {
        let neighbours = |running: &[QueueGuard]| -> Vec<Vec<Entry>> {
            running.iter().map(QueueGuard::shared_with).collect()
        };
        let before = neighbours(&running);
        let mut reasons = Vec::new();
        let guard = self
            .queue
            .acquire(late, true, |event| {
                if let QueueEvent::Started(status) = event {
                    assert_eq!(status.ahead, running.len());
                    reasons.push(status.reason);
                    assert_eq!(neighbours(&running), before);
                    running.clear();
                }
            })
            .unwrap();
        assert_eq!(reasons, [Some(reason)]);
        assert!(guard.holds_lane());
        assert!(guard.shared_with().is_empty());
    }

    /// Starts a waiter and returns once it has reported its wait.
    fn wait_as(&self, request: Request) -> (thread::JoinHandle<QueueGuard>, WaitStatus) {
        let (events, started) = mpsc::channel();
        let queue = self.queue.clone();
        let thread = thread::spawn(move || {
            queue
                .acquire(&request, true, |event| {
                    let _ = events.send(event);
                })
                .unwrap()
        });
        match started.recv_timeout(DEADLINE).unwrap() {
            QueueEvent::Started(status) => (thread, status),
            other => panic!("expected the start of a wait, got {other:?}"),
        }
    }

    /// Starts `helper` in another process and waits until it has a seat. Its
    /// ticket goes or is marked last, after it has told its neighbours.
    fn helper(&self) -> Killed {
        self.repo("helper");
        let before = self.holders().len();
        let child = Killed(helper("acquire-beside", self.dir.path()).spawn().unwrap());
        wait_until(&self.queue, "the helper", |s| {
            s.compute.holders.len() == before + 1 && self.unmarked_tickets() == 0
        });
        child
    }
}

#[test]
fn two_repositories_run_together_when_the_pc_has_room() {
    let pc = FakePc::with_room();
    let one = pc.running("one");
    assert!(one.shared_with().is_empty());
    let two = pc.start(&pc.request("two"));
    assert!(two.holds_lane());
    assert_eq!(two.waited_ms, 0);
    for seat in ["compute.lock", "compute.2.lock"] {
        assert!(is_locked(pc.file(seat)).unwrap(), "{seat}");
    }

    let compute = pc.queue.snapshot().compute;
    assert!(compute.busy);
    assert_eq!(compute.holder.unwrap().project, "one");
    assert_eq!(names(&compute.holders), ["one", "two"]);
    assert!(compute.waiting.is_empty());
    assert_eq!(names(&one.shared_with()), ["two"]);
    assert_eq!(names(&two.shared_with()), ["one"]);

    // The next one takes the seat that is free again, beside `two`.
    drop(one);
    assert_eq!(pc.queue.snapshot().compute.holder.unwrap().project, "two");
    pc.set_age("compute.2", 60);
    let three = pc.start(&pc.request("three"));
    assert_eq!(pc.holders(), ["three", "two"]);
    // A run that has ended still counts as a neighbour.
    assert_eq!(names(&two.shared_with()), ["one", "three"]);
    assert_eq!(names(&three.shared_with()), ["two"]);

    drop(two);
    drop(three);
    assert_eq!(pc.queue.snapshot(), Snapshot::default());
}

#[test]
fn the_second_run_waits_when_the_pc_has_no_room_or_does_not_know() {
    for (load, reason) in [
        (
            Load {
                cpu_use: Some(0.51),
                ..ROOM
            },
            WaitReason::BusyCpu,
        ),
        (
            Load {
                cpu_use: None,
                ..ROOM
            },
            WaitReason::Measuring,
        ),
        (
            // `one` has taken its whole peak, so 1 + 2 GiB are needed.
            Load {
                free_memory: Some(3 * GIB - 1),
                ..ROOM
            },
            WaitReason::LowMemory,
        ),
        (
            Load {
                free_memory: None,
                ..ROOM
            },
            WaitReason::Unknown,
        ),
    ] {
        let pc = FakePc::with_room();
        let one = pc.running("one");
        pc.set_load(load);
        pc.assert_waits(one, &pc.request("two"), reason);
    }
}

#[test]
fn a_run_without_a_known_peak_counts_as_4_gib() {
    let pc = FakePc::with_room();
    let one = pc.running("one");
    let unknown = Request {
        expected_peak_bytes: None,
        ..pc.request("two")
    };
    pc.set_load(free(7 * GIB));
    drop(pc.start(&unknown));
    drop(one);

    pc.set_load(ROOM);
    let one = pc.running("one");
    pc.set_load(free(7 * GIB - 1));
    pc.assert_waits(one, &unknown, WaitReason::LowMemory);
}

/// A PC where `one`, which usually needs up to 6 GiB, started with 14 GiB free
/// and has run for a minute.
fn pc_with_a_large_run() -> (FakePc, QueueGuard) {
    let pc = FakePc::with_room();
    pc.set_load(free(14 * GIB));
    let one = pc.start(&large_run(&pc, "one"));
    pc.set_age("compute", 60);
    (pc, one)
}

fn large_run(pc: &FakePc, project: &str) -> Request {
    Request {
        expected_peak_bytes: Some(6 * GIB),
        ..pc.request(project)
    }
}

#[test]
fn memory_that_the_running_command_has_taken_is_not_counted_twice() {
    // `one` has its 6 GiB, so 6 + 2 are enough. Both whole peaks would need 14.
    let (pc, _one) = pc_with_a_large_run();
    pc.set_load(free(8 * GIB));
    let two = pc.start(&large_run(&pc, "two"));
    assert_eq!(names(&two.shared_with()), ["one"]);

    let (pc, one) = pc_with_a_large_run();
    pc.set_load(free(8 * GIB - 1));
    pc.assert_waits(one, &large_run(&pc, "two"), WaitReason::LowMemory);
}

#[test]
fn a_running_command_that_has_taken_nothing_yet_counts_in_full() {
    let (pc, _one) = pc_with_a_large_run();
    drop(pc.start(&large_run(&pc, "two")));

    let (pc, one) = pc_with_a_large_run();
    let larger = Request {
        expected_peak_bytes: Some(6 * GIB + 1),
        ..pc.request("two")
    };
    pc.assert_waits(one, &larger, WaitReason::LowMemory);
}

#[test]
fn memory_that_became_free_does_not_raise_the_need_above_the_peak() {
    let pc = FakePc::with_room();
    pc.set_load(free(5 * GIB));
    let _one = pc.start(&large_run(&pc, "one"));
    pc.set_age("compute", 60);
    pc.set_load(free(14 * GIB));
    drop(pc.start(&large_run(&pc, "two")));
}

#[test]
fn an_unknown_free_memory_at_the_start_counts_the_whole_peak() {
    let pc = FakePc::with_room();
    let start_one = || {
        pc.set_load(Load {
            free_memory: None,
            ..ROOM
        });
        let one = pc.start(&large_run(&pc, "one"));
        pc.set_age("compute", 60);
        one
    };
    let one = start_one();
    pc.set_load(free(14 * GIB));
    drop(pc.start(&large_run(&pc, "two")));
    drop(one);

    let one = start_one();
    pc.set_load(free(14 * GIB - 1));
    pc.assert_waits(one, &large_run(&pc, "two"), WaitReason::LowMemory);
}

#[test]
fn two_runs_of_one_repository_never_run_together() {
    let pc = FakePc::with_room();
    let one = pc.running("one");
    pc.assert_waits(one, &pc.request("one"), WaitReason::SameRepository);

    // A linked worktree has another folder but the same repository.
    let root = pc.repo("one");
    let identity = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
    let commit = ["-c", "commit.gpgsign=false", "commit", "--quiet"];
    let empty = ["--allow-empty", "-m", "init"];
    git(&root, &[&identity[..], &commit, &empty].concat());
    git(&root, &["worktree", "add", "--quiet", "../linked"]);
    let one = pc.running("one");
    pc.assert_waits(one, &pc.request("linked"), WaitReason::SameRepository);

    // Git cannot name the repository of this folder.
    let one = pc.running("one");
    let nowhere = small_run(pc.dir.path().join("nowhere"));
    pc.assert_waits(one, &nowhere, WaitReason::Unknown);
}

#[test]
fn a_run_that_asked_to_be_alone_has_no_neighbour() {
    let pc = FakePc::with_room();
    let alone = |project| Request {
        alone: true,
        ..pc.request(project)
    };
    let one = pc.running("one");
    pc.assert_waits(one, &alone("two"), WaitReason::Alone);

    let first = pc.start(&alone("one"));
    pc.set_age("compute", 60);
    pc.assert_waits(first, &pc.request("two"), WaitReason::Alone);
}

#[test]
fn four_runs_share_the_pc_and_the_fifth_waits_for_a_free_seat() {
    let pc = FakePc::with_room();
    let [one, two, three, four] = pc.running_all(["one", "two", "three", "four"]);
    for seat in SEATS {
        assert!(
            is_locked(pc.file(&format!("{seat}.lock"))).unwrap(),
            "{seat}"
        );
    }
    let compute = pc.queue.snapshot().compute;
    assert_eq!(names(&compute.holders), ["one", "two", "three", "four"]);
    // Only the runs in the last two seats keep their tickets.
    assert_eq!(pc.tickets().len(), 2);
    assert!(compute.waiting.is_empty());

    let (five, status) = pc.wait_as(pc.request("five"));
    assert_eq!(status.reason, Some(WaitReason::NoFreeSeat));
    assert_eq!(status.ahead, 4);
    assert_eq!(status.holder.unwrap().project, "one");
    let compute = pc.queue.snapshot().compute;
    assert_eq!(names(&compute.waiting), ["five"]);
    assert_eq!(compute.reason, Some(WaitReason::NoFreeSeat));
    thread::sleep(SEVERAL_ROUNDS);
    assert!(!five.is_finished());
    assert_eq!(pc.holders(), ["one", "two", "three", "four"]);

    drop(two);
    let five = five.join().unwrap();
    assert_eq!(pc.holders(), ["one", "five", "three", "four"]);
    for (guard, others) in [
        (&one, ["two", "three", "four", "five"].as_slice()),
        (&three, &["one", "two", "four", "five"]),
        (&four, &["one", "two", "three", "five"]),
        (&five, &["one", "three", "four"]),
    ] {
        assert_eq!(names(&guard.shared_with()), others);
    }

    drop([one, three, four, five]);
    assert_eq!(pc.queue.snapshot(), Snapshot::default());
    assert!(pc.tickets().is_empty());
}

#[test]
fn the_memory_must_be_enough_for_all_runs_together() {
    let pc = FakePc::with_room();
    let _one = pc.running("one");
    let _two = pc.start(&pc.request("two"));
    pc.set_age("compute.2", 60);
    // It was enough for two, but a third run needs 1 + 2 + 2 GiB.
    let (three, status) = pc.wait_as(pc.request("three"));
    assert_eq!(status.reason, Some(WaitReason::LowMemory));
    assert_eq!(status.ahead, 2);
    pc.set_load(free(5 * GIB - 1));
    thread::sleep(SEVERAL_ROUNDS);
    assert!(!three.is_finished());
    pc.set_load(free(5 * GIB));
    assert_eq!(names(&three.join().unwrap().shared_with()), ["one", "two"]);
}

/// A PC where `one` and `two`, which usually need up to 6 GiB each, started
/// with 20 GiB free and have run for a minute.
fn pc_with_two_large_runs() -> (FakePc, Vec<QueueGuard>) {
    let pc = FakePc::with_room();
    pc.set_load(free(20 * GIB));
    let running = ["one", "two"]
        .into_iter()
        .zip(SEATS)
        .map(|(project, seat)| {
            let guard = pc.start(&large_run(&pc, project));
            pc.set_age(seat, 60);
            guard
        });
    let running = running.collect();
    (pc, running)
}

#[test]
fn memory_that_a_later_run_has_taken_counts_only_once() {
    // One of them has its 6 GiB and the other one still needs them, whichever
    // it is. So a third run may need 14 - 6 - 2 GiB.
    let (pc, _running) = pc_with_two_large_runs();
    pc.set_load(free(14 * GIB));
    drop(pc.start(&large_run(&pc, "three")));

    let (pc, running) = pc_with_two_large_runs();
    pc.set_load(free(14 * GIB));
    let larger = Request {
        expected_peak_bytes: Some(6 * GIB + 1),
        ..pc.request("three")
    };
    pc.assert_waits_for_all(running, &larger, WaitReason::LowMemory);
}

#[test]
fn the_earliest_run_tells_how_much_memory_is_gone() {
    let pc = FakePc::with_room();
    pc.set_load(free(20 * GIB));
    let ended = pc.running("ended");
    let _two = pc.start(&large_run(&pc, "two"));
    pc.set_age("compute.2", 60);
    drop(ended);
    // `two` has its 6 GiB when `one` starts in the first seat.
    pc.set_load(free(14 * GIB));
    let _one = pc.start(&large_run(&pc, "one"));
    pc.set_age("compute", 30);

    let _three = pc.start(&large_run(&pc, "three"));
    assert_eq!(pc.holders(), ["one", "two", "three"]);
}

#[test]
fn one_unknown_start_is_enough_to_count_all_whole_peaks() {
    for seat in ["compute", "compute.2"] {
        let (pc, _running) = pc_with_two_large_runs();
        pc.edit_record(seat, |record| record["free_memory_at_start"] = Value::Null);
        pc.set_load(free(15 * GIB - 1));
        let (three, status) = pc.wait_as(pc.request("three"));
        assert_eq!(status.reason, Some(WaitReason::LowMemory), "{seat}");
        pc.set_load(free(15 * GIB));
        assert!(three.join().unwrap().holds_lane());
    }
}

#[test]
fn a_busy_cpu_keeps_the_third_run_waiting() {
    let pc = FakePc::with_room();
    let running = pc.running_all(["one", "two"]);
    pc.set_load(Load {
        cpu_use: Some(0.51),
        ..ROOM_FOR_FOUR
    });
    pc.assert_waits_for_all(running.into(), &pc.request("three"), WaitReason::BusyCpu);
}

#[test]
fn every_neighbour_must_have_run_for_15_seconds() {
    for young in ["compute", "compute.2"] {
        let pc = FakePc::with_room();
        let _running = pc.running_all(["one", "two"]);
        let three = pc.request("three");
        pc.set_age(young, 5);
        let (three, status) = pc.wait_as(three);
        assert_eq!(status.reason, Some(WaitReason::Measuring), "{young}");
        pc.set_age(young, 16);
        assert_eq!(names(&three.join().unwrap().shared_with()), ["one", "two"]);
    }
}

#[test]
fn a_run_that_asked_to_be_alone_waits_for_all_and_lets_nobody_in() {
    let pc = FakePc::with_room();
    let [one, two, three] = pc.running_all(["one", "two", "three"]);
    let alone = Request {
        alone: true,
        ..pc.request("alone")
    };
    let (alone, status) = pc.wait_as(alone);
    assert_eq!(status.reason, Some(WaitReason::Alone));
    assert_eq!(status.ahead, 3);
    drop(one);
    drop(two);
    thread::sleep(SEVERAL_ROUNDS);
    assert!(!alone.is_finished());
    assert_eq!(pc.holders(), ["three"]);

    drop(three);
    let alone = alone.join().unwrap();
    assert!(alone.shared_with().is_empty());
    pc.set_age("compute", 60);
    pc.assert_waits(alone, &pc.request("late"), WaitReason::Alone);
}

#[test]
fn a_repository_with_a_run_in_any_seat_waits() {
    let pc = FakePc::with_room();
    for project in ["one", "two", "three"] {
        let running = pc.running_all(["one", "two", "three"]);
        let again = pc.request(project);
        pc.assert_waits_for_all(running.into(), &again, WaitReason::SameRepository);
    }
}

#[test]
fn one_seat_that_cannot_be_read_is_enough_to_wait() {
    let pc = FakePc::with_room();
    for (project, reason) in [
        ("three", WaitReason::Unknown),
        // This lasts as long as `one` runs, whatever is in the other seat.
        ("one", WaitReason::SameRepository),
    ] {
        let running = pc.running_all(["one", "two"]);
        std::fs::write(pc.file("compute.2.json"), "{ not json").unwrap();
        pc.assert_waits_for_all(running.into(), &pc.request(project), reason);
    }
}

#[test]
fn waiters_that_ask_at_once_start_one_after_the_other() {
    let pc = FakePc::with_room();
    let [one] = pc.running_all(["one"]);
    pc.set_load(Load {
        cpu_use: Some(1.0),
        ..ROOM_FOR_FOUR
    });
    let at_once = Arc::new(Barrier::new(3));
    let threads = ["a", "b", "c"].map(|project| {
        let request = pc.request(project);
        let (queue, at_once) = (pc.queue.clone(), Arc::clone(&at_once));
        thread::spawn(move || {
            at_once.wait();
            queue.acquire(&request, true, |_| {}).unwrap()
        })
    });
    wait_until(&pc.queue, "all waiters", |s| s.compute.waiting.len() == 3);
    let waiting = pc.queue.snapshot().compute.waiting;

    let mut expected = vec!["one"];
    pc.set_load(ROOM_FOR_FOUR);
    for (next, seat) in names(&waiting).into_iter().zip(&SEATS[1..]) {
        expected.push(next);
        wait_until(&pc.queue, next, |s| names(&s.compute.holders) == expected);
        // Its load does not show yet, so the one after it still waits.
        thread::sleep(SEVERAL_ROUNDS);
        assert_eq!(pc.holders(), expected);
        pc.set_age(seat, 60);
    }

    let guards = threads.map(|thread| thread.join().unwrap());
    for guard in guards.iter().chain([&one]) {
        let shared_with = guard.shared_with();
        let mut met = names(&shared_with);
        met.sort_unstable();
        met.dedup();
        assert_eq!(met.len(), 3, "{met:?}");
        assert_eq!(shared_with.len(), 3, "{shared_with:?}");
    }
}

/// While the data of one neighbour cannot be replaced, the start fails after it
/// has told the other one, and is tried again.
#[cfg(windows)]
#[test]
fn a_start_that_is_tried_again_is_recorded_once() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    let pc = FakePc::with_room();
    let [one, two] = pc.running_all(["one", "two"]);
    let only_reads = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(pc.file("compute.2.json"))
        .unwrap();
    let (three, status) = pc.wait_as(pc.request("three"));
    assert_eq!(status.reason, Some(WaitReason::Unknown));
    thread::sleep(SEVERAL_ROUNDS);
    assert!(!three.is_finished());
    assert_eq!(names(&one.shared_with()), ["two", "three"]);
    assert_eq!(names(&two.shared_with()), ["one"]);

    drop(only_reads);
    let three = three.join().unwrap();
    assert_eq!(names(&one.shared_with()), ["two", "three"]);
    assert_eq!(names(&two.shared_with()), ["one", "three"]);
    assert_eq!(names(&three.shared_with()), ["one", "two"]);
    // Both know the start that succeeded.
    let started = &pc.queue.snapshot().compute.holders[2];
    assert_eq!(&one.shared_with()[1], started);
    assert_eq!(&two.shared_with()[1], started);
}

/// A waiter of phase 1.11, which knows two seats and no marked tickets.
struct OlderWaiter {
    ticket: PathBuf,
    _lock: FileLock,
}

impl OlderWaiter {
    fn new(pc: &FakePc) -> Self {
        let arrival = Utc::now().timestamp_micros();
        let pid = std::process::id();
        let ticket = pc
            .file("compute")
            .join(format!("{arrival:020}-{pid:010}.ticket"));
        std::fs::write(&ticket, b"1").unwrap();
        let lock = FileLock::try_acquire(&ticket).unwrap();
        let data = json!({
            "pid": pid,
            "repo_root": pc.repo("older"),
            "project": "older",
            "target": "test",
            "since": Utc::now().to_rfc3339(),
            "expected_ms": null,
            "alone": false,
            "expected_peak_bytes": GIB,
            "token": "older",
            "shared_with": [],
            "free_memory_at_start": null,
        });
        write_atomic(ticket_data(&ticket), data.to_string().as_bytes()).unwrap();
        Self {
            ticket,
            _lock: lock,
        }
    }

    /// Only then it looks at the two seats: no earlier ticket is locked.
    fn is_next(&self, pc: &FakePc) -> bool {
        let tickets = pc.tickets();
        let mut earlier = tickets.iter().filter(|ticket| **ticket < self.ticket);
        earlier.all(|ticket| !is_locked(ticket).unwrap())
    }
}

#[test]
fn a_run_in_the_third_seat_keeps_an_older_phase_waiting() {
    let pc = FakePc::with_room();
    let [one, two, three] = pc.running_all(["one", "two", "three"]);
    let older = OlderWaiter::new(&pc);
    assert!(!older.is_next(&pc));
    // Also when both seats that it knows are free.
    drop(one);
    drop(two);
    assert!(!older.is_next(&pc));

    // This version counts `three` once and does not pass the older phase.
    let compute = pc.queue.snapshot().compute;
    assert_eq!(names(&compute.holders), ["three"]);
    assert_eq!(names(&compute.waiting), ["older"]);
    let (next, status) = pc.wait_as(pc.request("next"));
    assert_eq!(status.ahead, 2);
    assert_eq!(status.reason, None);
    thread::sleep(SEVERAL_ROUNDS);
    assert!(!next.is_finished());

    drop(three);
    assert!(older.is_next(&pc));
    drop(older);
    assert!(next.join().unwrap().holds_lane());
}

#[test]
fn a_run_with_a_marked_ticket_is_no_waiter_even_when_its_seat_cannot_be_read() {
    let pc = FakePc::with_room();
    let running = pc.running_all(["one", "two", "three"]);
    std::fs::write(pc.file("compute.3.json"), "{ not json").unwrap();
    let compute = pc.queue.snapshot().compute;
    assert_eq!(names(&compute.holders), ["one", "two"]);
    assert!(compute.waiting.is_empty());

    // It counts once for the runs ahead, as a taken seat.
    pc.assert_waits_for_all(running.into(), &pc.request("next"), WaitReason::Unknown);
}

#[test]
fn an_older_phase_does_not_wait_for_a_run_in_the_first_two_seats() {
    let pc = FakePc::with_room();
    let _running = pc.running_all(["one", "two"]);
    assert!(pc.tickets().is_empty());
    assert!(OlderWaiter::new(&pc).is_next(&pc));
}

#[test]
fn reasons_have_a_text_and_keep_their_json_name() {
    for (reason, text, name) in [
        (
            WaitReason::NoFreeSeat,
            "four runs are already active",
            "no-free-seat",
        ),
        (WaitReason::Alone, "one of the runs must run alone", "alone"),
        (
            WaitReason::SameRepository,
            "an active run is of the same repository",
            "same-repository",
        ),
    ] {
        assert_eq!(reason.as_str(), text);
        assert_eq!(json!(reason), name);
    }
}

#[test]
fn the_first_waiter_writes_its_reason_and_updates_it() {
    let pc = FakePc::with_room();
    let one = pc.running("one");
    pc.set_load(FULL_CPU);
    let (two, _) = pc.wait_as(pc.request("two"));
    wait_until(&pc.queue, "the reason", |s| {
        s.compute.reason == Some(WaitReason::BusyCpu)
    });

    pc.set_load(Load {
        free_memory: Some(0),
        ..ROOM
    });
    wait_until(&pc.queue, "the new reason", |s| {
        s.compute.reason == Some(WaitReason::LowMemory)
    });

    pc.set_load(ROOM);
    let two = two.join().unwrap();
    assert_eq!(pc.queue.snapshot().compute.reason, None);
    drop(one);
    drop(two);
}

#[test]
fn nobody_overtakes_a_run_that_does_not_fit_yet() {
    let pc = FakePc::with_room();
    let one = pc.running("one");
    let large = Request {
        expected_peak_bytes: Some(100 * GIB),
        ..pc.request("large")
    };
    let (large, status) = pc.wait_as(large);
    assert_eq!(status.reason, Some(WaitReason::LowMemory));
    // It would fit beside `one`, but it is not the first in line.
    let (small, status) = pc.wait_as(pc.request("small"));
    assert_eq!(status.reason, None);
    assert_eq!(status.ahead, 2);
    thread::sleep(SEVERAL_ROUNDS);
    assert!(!large.is_finished() && !small.is_finished());

    drop(one);
    let large = large.join().unwrap();
    pc.set_age("compute", 60);
    thread::sleep(SEVERAL_ROUNDS);
    assert!(!small.is_finished());
    assert_eq!(pc.holders(), ["large"]);
    drop(large);
    assert!(small.join().unwrap().holds_lane());
}

#[test]
fn the_cpu_average_must_cover_the_running_neighbour() {
    let pc = FakePc::with_room();
    let alone = |project| Request {
        alone: true,
        ..pc.request(project)
    };
    let ended = pc.start(&alone("ended"));
    let (next, status) = pc.wait_as(pc.request("next"));
    assert_eq!(status.reason, Some(WaitReason::Alone));
    let (last, _) = pc.wait_as(pc.request("last"));

    // `next` starts at once. The average is low, but it describes `ended`.
    drop(ended);
    let next = next.join().unwrap();
    for age in [0, 10] {
        pc.set_age("compute", age);
        thread::sleep(SEVERAL_ROUNDS);
        assert!(!last.is_finished(), "after {age} s");
        assert_eq!(pc.holders(), ["next"]);
    }
    pc.set_age("compute", 16);
    let last = last.join().unwrap();
    assert_eq!(pc.holders(), ["next", "last"]);
    assert_eq!(names(&last.shared_with()), ["next"]);
    assert_eq!(names(&next.shared_with()), ["last"]);
}

#[test]
fn a_start_that_is_unknown_counts_as_a_missing_average() {
    let tomorrow = (Utc::now() + TimeDelta::days(1)).to_rfc3339();
    for since in ["no time", &tomorrow] {
        let pc = FakePc::with_room();
        let one = pc.running("one");
        pc.edit_record("compute", |record| record["since"] = json!(since));
        pc.assert_waits(one, &pc.request("two"), WaitReason::Measuring);
    }
}

#[test]
fn a_seat_whose_data_cannot_be_read_keeps_the_next_one_waiting() {
    let pc = FakePc::with_room();
    let one = pc.running("one");
    std::fs::write(pc.file("compute.json"), "{ not json").unwrap();
    let compute = pc.queue.snapshot().compute;
    assert!(compute.busy && compute.holders.is_empty());
    pc.assert_waits(one, &pc.request("two"), WaitReason::Unknown);
}

#[test]
fn a_seat_is_given_back_when_the_room_is_gone_after_the_lock() {
    let pc = FakePc::with_room();
    let one = pc.running("one");
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    // Room at the first look, none at the second one, which has the lock.
    let queue = with_load(pc.queue.clone(), move || {
        match counter.fetch_add(1, Ordering::SeqCst) % 2 {
            0 => ROOM,
            _ => FULL_CPU,
        }
    });
    let two = pc.request("two");
    let err = queue.acquire(&two, false, |_| {}).unwrap_err();
    assert_eq!(err.exit_code(), EXIT_LOCK_BUSY, "{err}");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(!is_locked(pc.file("compute.2.lock")).unwrap());
    assert!(!pc.file("compute.2.json").exists());
    assert!(one.shared_with().is_empty());

    // The seat is free for the next one.
    let two = pc.start(&two);
    assert_eq!(pc.holders(), ["one", "two"]);
    drop(two);
}

#[test]
fn a_killed_run_frees_only_its_own_seat() {
    for is_first in [true, false] {
        let pc = FakePc::with_room();
        let (killed, own) = if is_first {
            let killed = pc.helper();
            pc.set_age("compute", 60);
            (killed, pc.start(&pc.request("own")))
        } else {
            let own = pc.running("own");
            (pc.helper(), own)
        };
        drop(killed);
        wait_until(&pc.queue, "the helper's end", |s| {
            names(&s.compute.holders) == ["own"]
        });
        assert_eq!(names(&own.shared_with()), ["helper"]);

        pc.set_age(if is_first { "compute.2" } else { "compute" }, 60);
        let next = pc.start(&pc.request("next"));
        assert_eq!(names(&next.shared_with()), ["own"]);
        assert_eq!(names(&own.shared_with()), ["helper", "next"]);
        assert_eq!(pc.holders().len(), 2);
    }
}

#[test]
fn a_killed_run_frees_the_third_seat_and_its_ticket() {
    let pc = FakePc::with_room();
    let [one, two] = pc.running_all(["one", "two"]);
    let killed = pc.helper();
    assert_eq!(pc.holders(), ["one", "two", "helper"]);
    let tickets = pc.tickets();
    let [ticket] = tickets.as_slice() else {
        panic!("expected only the ticket of the helper, got {tickets:?}");
    };
    assert!(is_locked(ticket).unwrap());

    drop(killed);
    wait_until(&pc.queue, "the helper's end", |s| {
        names(&s.compute.holders) == ["one", "two"] && !is_locked(ticket).unwrap()
    });
    let next = pc.start(&pc.request("next"));
    assert_eq!(pc.holders(), ["one", "two", "next"]);
    assert!(!ticket.exists(), "the next run removes the dead ticket");
    assert_eq!(names(&next.shared_with()), ["one", "two"]);
    assert_eq!(names(&one.shared_with()), ["two", "helper", "next"]);
    assert_eq!(names(&two.shared_with()), ["one", "helper", "next"]);
}

#[test]
fn a_run_inside_any_compute_run_does_not_wait() {
    let pc = FakePc::with_room();
    let [one, two, three, four] = pc.running_all(["one", "two", "three", "four"]);
    let _live = take(&pc.queue, "other", Target::LiveCheck);
    let tokens = [&one, &two, &three, &four].map(|guard| guard.child_token().unwrap());
    for token in &tokens {
        let nested = pc.queue.clone().with_token(token);
        for target in [Target::TestChanged, Target::LiveCheck] {
            let inner = take(&nested, "inner", target);
            assert!(!inner.holds_lane());
            assert!(inner.shared_with().is_empty());
            assert_eq!(inner.child_token().as_ref(), Some(token));
        }
    }

    // The token of a run that has ended opens nothing.
    drop(four);
    let stale = pc.queue.clone().with_token(&tokens[3]);
    assert_busy(&stale, Target::Test);
}

#[test]
fn data_of_an_older_phase_still_reads() {
    let pc = FakePc::with_room();
    let one = pc.running("one");
    pc.edit_record("compute", |record| {
        let fields = record.as_object_mut().unwrap();
        for new in [
            "alone",
            "expected_peak_bytes",
            "shared_with",
            "free_memory_at_start",
        ] {
            assert!(fields.remove(new).is_some(), "{new}");
        }
    });
    let holder = pc.queue.snapshot().compute.holder.unwrap();
    assert_eq!(holder.project, "one");
    assert!(!holder.alone);
    assert_eq!(holder.expected_peak_bytes, None);
    assert!(one.shared_with().is_empty());

    // Its peak is not known, so it counts as 4 GiB.
    pc.set_load(Load {
        free_memory: Some(7 * GIB),
        ..ROOM
    });
    let two = pc.start(&pc.request("two"));
    assert_eq!(names(&one.shared_with()), ["two"]);
    assert_eq!(names(&two.shared_with()), ["one"]);
}

// ------------------------------------------------------------ the land line

fn wait_for_land(line: &LandLine, what: &str, done: impl Fn(&LandSnapshot) -> bool) {
    let start = Instant::now();
    while !done(&line.snapshot()) {
        assert!(start.elapsed() < DEADLINE, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn no_wait(wait: &LandWait) {
    panic!("unexpected wait {wait:?}");
}

#[test]
fn lands_run_in_order_of_arrival() {
    let dir = TempDir::new().unwrap();
    let line = LandLine::at(dir.path());
    let first = line.acquire("T-001", no_wait).unwrap();

    let (sender, receiver) = mpsc::channel();
    let (waits, waiting) = mpsc::channel();
    let mut threads = Vec::new();
    for (index, task) in ["T-004", "T-003", "T-002"].into_iter().enumerate() {
        let (own_line, sender, waits) = (line.clone(), sender.clone(), waits.clone());
        threads.push(thread::spawn(move || {
            let mut places = Vec::new();
            let guard = own_line
                .acquire(task, |wait| {
                    if places.is_empty() {
                        waits.send(wait.clone()).unwrap();
                    }
                    places.push(wait.ahead);
                })
                .unwrap();
            sender.send(task).unwrap();
            assert!(!places.is_empty());
            drop(guard);
            places
        }));
        wait_for_land(&line, "the next waiter", |s| s.waiting.len() == index + 1);
        let wait = waiting.recv_timeout(DEADLINE).unwrap();
        assert_eq!(wait.ahead, index + 1);
        assert!(wait.line().contains("held by T-001 (pid "), "{wait:?}");
        assert!(
            wait.line()
                .ends_with(&format!("; {} ahead of you", index + 1))
        );
    }

    let snapshot = line.snapshot();
    assert!(snapshot.busy);
    assert_eq!(snapshot.holder.unwrap().task, "T-001");
    let tasks: Vec<_> = snapshot.waiting.iter().map(|w| w.task.as_str()).collect();
    assert_eq!(tasks, ["T-004", "T-003", "T-002"]);

    drop(first);
    for places in threads.into_iter().map(|t| t.join().unwrap()) {
        assert!(
            places.windows(2).all(|pair| pair[1] < pair[0]),
            "{places:?}"
        );
    }
    assert_eq!(
        receiver.try_iter().collect::<Vec<_>>(),
        ["T-004", "T-003", "T-002"]
    );
    assert_eq!(line.snapshot(), LandSnapshot::default());
}

#[test]
fn a_killed_land_gives_up_its_lock_or_its_place() {
    let dir = TempDir::new().unwrap();
    let line = LandLine::at(dir.path());
    let holder = Killed(helper("land", dir.path()).spawn().unwrap());
    wait_for_land(&line, "the holder", |s| s.holder.is_some());
    drop(holder);
    let first = line.acquire("T-001", |_| {}).unwrap();
    assert_eq!(line.snapshot().holder.unwrap().task, "T-001");

    let waiter = Killed(helper("land", dir.path()).spawn().unwrap());
    wait_for_land(&line, "the waiter", |s| s.waiting.len() == 1);
    drop(waiter);
    wait_for_land(&line, "the waiter's end", |s| s.waiting.is_empty());
    let tickets = || std::fs::read_dir(dir.path().join("land")).unwrap().count();
    assert!(tickets() > 0, "the dead process leaves its ticket behind");
    drop(first);
    let _next = line.acquire("T-002", |_| {}).unwrap();
    assert_eq!(tickets(), 0);
}

#[test]
fn a_land_waits_as_long_as_the_holder_is_alive() {
    let dir = TempDir::new().unwrap();
    let line = LandLine::at(dir.path()).with_reminder(Duration::from_millis(1));
    let mut first = Some(line.acquire("T-001", no_wait).unwrap());
    let mut reports = 0;
    let _second = line
        .acquire("T-002", |wait| {
            assert_eq!(wait.ahead, 1);
            reports += 1;
            // Many reports after the short limit the wait still goes on.
            if reports == 10 {
                first = None;
            }
        })
        .unwrap();
    assert_eq!(reports, 10);
}

#[test]
fn a_land_of_an_older_phase_is_waited_for() {
    let dir = TempDir::new().unwrap();
    let line = LandLine::at(dir.path()).with_reminder(Duration::from_millis(1));
    // An older phase locks the empty file and leaves no record.
    let mut old = Some(FileLock::try_acquire(dir.path().join("land.lock")).unwrap());
    let mut reports = 0;
    let _guard = line
        .acquire("T-002", |wait| {
            assert_eq!(wait.ahead, 1);
            reports += 1;
            if reports == 3 {
                old = None;
            }
        })
        .unwrap();
    assert_eq!(reports, 3);
    assert_eq!(line.snapshot().holder.unwrap().task, "T-002");
}

#[test]
fn lands_of_two_repositories_do_not_wait_for_each_other() {
    let (one, two) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let _first = LandLine::at(one.path()).acquire("T-001", no_wait).unwrap();
    let _second = LandLine::at(two.path()).acquire("T-001", no_wait).unwrap();
}

// ------------------------------------------------------ the land-check line

fn wait_for_land_check(line: &LandCheckLine, what: &str, done: impl Fn(&LandSnapshot) -> bool) {
    let start = Instant::now();
    while !done(&line.snapshot()) {
        assert!(start.elapsed() < DEADLINE, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn land_checks_run_in_order_of_arrival() {
    let dir = TempDir::new().unwrap();
    let line = LandCheckLine::at(dir.path());
    let first = line.acquire("T-001", no_wait).unwrap();
    assert!(dir.path().join("land-check.lock").is_file());
    assert!(dir.path().join("land-check.json").is_file());

    let (sender, receiver) = mpsc::channel();
    let (waits, waiting) = mpsc::channel();
    let mut threads = Vec::new();
    for (index, task) in ["T-004", "T-003", "T-002"].into_iter().enumerate() {
        let (own_line, sender, waits) = (line.clone(), sender.clone(), waits.clone());
        threads.push(thread::spawn(move || {
            let mut places = Vec::new();
            let guard = own_line
                .acquire(task, |wait| {
                    if places.is_empty() {
                        waits.send(wait.clone()).unwrap();
                    }
                    places.push(wait.ahead);
                })
                .unwrap();
            sender.send(task).unwrap();
            assert!(!places.is_empty());
            drop(guard);
            places
        }));
        wait_for_land_check(&line, "the next waiter", |s| s.waiting.len() == index + 1);
        let wait = waiting.recv_timeout(DEADLINE).unwrap();
        assert_eq!(wait.ahead, index + 1);
        assert!(
            wait.line()
                .contains("waiting for the land check, held by T-001 (pid "),
            "{wait:?}"
        );
        assert!(wait.line().contains("checking for "), "{wait:?}");
        assert!(
            wait.line()
                .ends_with(&format!("; {} ahead of you", index + 1)),
            "{wait:?}"
        );
    }

    let snapshot = line.snapshot();
    assert!(snapshot.busy);
    assert_eq!(snapshot.holder.unwrap().task, "T-001");
    let tasks: Vec<_> = snapshot.waiting.iter().map(|w| w.task.as_str()).collect();
    assert_eq!(tasks, ["T-004", "T-003", "T-002"]);

    drop(first);
    for places in threads.into_iter().map(|t| t.join().unwrap()) {
        assert!(
            places.windows(2).all(|pair| pair[1] < pair[0]),
            "{places:?}"
        );
    }
    assert_eq!(
        receiver.try_iter().collect::<Vec<_>>(),
        ["T-004", "T-003", "T-002"]
    );
    assert_eq!(line.snapshot(), LandSnapshot::default());
}

#[test]
fn a_killed_land_check_gives_up_its_lock_or_its_place() {
    let dir = TempDir::new().unwrap();
    let line = LandCheckLine::at(dir.path());
    let holder = Killed(helper("land-check", dir.path()).spawn().unwrap());
    wait_for_land_check(&line, "the holder", |s| s.holder.is_some());
    drop(holder);
    let first = line.acquire("T-001", |_| {}).unwrap();
    assert_eq!(line.snapshot().holder.unwrap().task, "T-001");

    let waiter = Killed(helper("land-check", dir.path()).spawn().unwrap());
    wait_for_land_check(&line, "the waiter", |s| s.waiting.len() == 1);
    drop(waiter);
    wait_for_land_check(&line, "the waiter's end", |s| s.waiting.is_empty());
    let tickets = || {
        std::fs::read_dir(dir.path().join("land-check"))
            .unwrap()
            .count()
    };
    assert!(tickets() > 0, "the dead process leaves its ticket behind");
    drop(first);
    let _next = line.acquire("T-002", |_| {}).unwrap();
    assert_eq!(tickets(), 0);
}

#[test]
fn land_line_and_land_check_line_do_not_block_each_other() {
    let dir = TempDir::new().unwrap();
    let land = LandLine::at(dir.path());
    let check = LandCheckLine::at(dir.path());

    let land_guard = land.acquire("T-001", no_wait).unwrap();
    let check_guard = check.acquire("T-002", no_wait).unwrap();
    drop(land_guard);
    drop(check_guard);

    let check_guard = check.acquire("T-002", no_wait).unwrap();
    let land_guard = land.acquire("T-001", no_wait).unwrap();
    drop(land_guard);
    drop(check_guard);
}

#[test]
fn land_guard_reason_is_visible_in_snapshot_and_wait_line_and_can_be_cleared() {
    let dir = TempDir::new().unwrap();
    let line = LandLine::at(dir.path());
    let mut guard = line.acquire("T-012", no_wait).unwrap();

    let initial = line.snapshot().holder.unwrap();
    assert_eq!(initial.task, "T-012");
    assert_eq!(initial.reason, None);
    let raw: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("land.json")).unwrap()).unwrap();
    assert!(raw.get("reason").is_none(), "{raw}");

    let reason = "waits for a clean main checkout (TODO.md, src/a.rs)";
    guard.set_reason(Some(reason.to_owned()));
    let updated = line.snapshot().holder.unwrap();
    assert_eq!(updated.since, initial.since);
    assert_eq!(updated.reason.as_deref(), Some(reason));

    let (waits, waiting) = mpsc::channel();
    let waiter_line = line.clone();
    let waiter = thread::spawn(move || {
        let mut sent = false;
        let _next = waiter_line
            .acquire("T-013", |wait| {
                if !sent {
                    waits.send(wait.clone()).unwrap();
                    sent = true;
                }
            })
            .unwrap();
    });
    let wait = waiting.recv_timeout(DEADLINE).unwrap();
    assert!(wait.line().contains(reason), "{}", wait.line());

    guard.set_reason(None);
    assert_eq!(line.snapshot().holder.unwrap().reason, None);
    drop(guard);
    waiter.join().unwrap();
}
