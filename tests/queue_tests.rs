//! Tests of the machine-wide queue (DEC-069). Tests that need another process
//! start this test binary again with `helper_process` and a role.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use phase::error::{EXIT_LOCK_BUSY, PhaseError};
use phase::lock::{FileLock, is_locked};
use phase::queue::{
    LandLine, LandSnapshot, LandWait, Lane, Queue, QueueEvent, QueueGuard, Request, Snapshot,
    Target, WaitStatus, lower_priority,
};
use phase::state::{CycleState, PhaseKind, StateStore};
use tempfile::TempDir;

const ROLE_ENV: &str = "PHASE_QUEUE_TEST_ROLE";
const PATH_ENV: &str = "PHASE_QUEUE_TEST_PATH";
const DEADLINE: Duration = Duration::from_secs(30);

fn request(project: &str, target: Target) -> Request {
    Request {
        target,
        repo_root: Path::new("C:/repos").join(project),
        expected_ms: Some(1234),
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
        "land" => {
            let _guard = LandLine::at(&path).acquire("T-099", |_| {}).unwrap();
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
    ] {
        assert_eq!(target.lane(), Lane::Compute);
    }
    assert_eq!(Target::LiveCheck.lane(), Lane::Live);
    assert_eq!(Target::LiveTest.lane(), Lane::Live);
    assert_eq!(Target::LiveTest.as_str(), "live-test");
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
    assert!(matches!(event, QueueEvent::Started(_)), "{event:?}");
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
    assert!(!first.waited);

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
            assert!(guard.waited);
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
    let second = line
        .acquire("T-002", |wait| {
            assert_eq!(wait.ahead, 1);
            reports += 1;
            // Many reports after the short limit the wait still goes on.
            if reports == 10 {
                first = None;
            }
        })
        .unwrap();
    assert!(second.waited);
    assert_eq!(reports, 10);
}

#[test]
fn a_land_of_an_older_phase_is_waited_for() {
    let dir = TempDir::new().unwrap();
    let line = LandLine::at(dir.path()).with_reminder(Duration::from_millis(1));
    // An older phase locks the empty file and leaves no record.
    let mut old = Some(FileLock::try_acquire(dir.path().join("land.lock")).unwrap());
    let mut reports = 0;
    let guard = line
        .acquire("T-002", |wait| {
            assert_eq!(wait.ahead, 1);
            reports += 1;
            if reports == 3 {
                old = None;
            }
        })
        .unwrap();
    assert!(guard.waited);
    assert_eq!(reports, 3);
    assert_eq!(line.snapshot().holder.unwrap().task, "T-002");
}

#[test]
fn lands_of_two_repositories_do_not_wait_for_each_other() {
    let (one, two) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let _first = LandLine::at(one.path()).acquire("T-001", no_wait).unwrap();
    let _second = LandLine::at(two.path()).acquire("T-001", no_wait).unwrap();
}
