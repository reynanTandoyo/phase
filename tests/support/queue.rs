//! Shared helpers of the `queue_*` tests.

#![allow(dead_code)]

use chrono::{TimeDelta, Utc};
use phase::atomic::write_atomic;
use phase::error::{EXIT_LOCK_BUSY, PhaseError};
use phase::queue::{
    Entry, LandWait, Load, Meter, Queue, QueueEvent, QueueGuard, Request, Snapshot, Target,
    WaitReason, WaitStatus,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

#[path = "queue_helpers.rs"]
mod helpers;

pub const ROLE_ENV: &str = "PHASE_QUEUE_TEST_ROLE";

pub const PATH_ENV: &str = "PHASE_QUEUE_TEST_PATH";

pub const DEADLINE: Duration = Duration::from_secs(30);

/// A run in a folder that is no git repository, so it never has a neighbour.
pub fn request(project: &str, target: Target) -> Request {
    Request {
        target,
        repo_root: Path::new("C:/repos").join(project),
        expected_ms: Some(1234),
        alone: false,
        expected_peak_bytes: None,
    }
}

pub fn take(queue: &Queue, project: &str, target: Target) -> QueueGuard {
    queue
        .acquire(&request(project, target), false, |event| {
            panic!("unexpected event {event:?}")
        })
        .unwrap()
}

pub fn assert_busy(queue: &Queue, target: Target) -> PhaseError {
    let err = queue
        .acquire(&request("late", target), false, |_| {})
        .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_LOCK_BUSY, "{err}");
    err
}

pub fn wait_until(queue: &Queue, what: &str, done: impl Fn(&Snapshot) -> bool) {
    let start = Instant::now();
    while !done(&queue.snapshot()) {
        assert!(start.elapsed() < DEADLINE, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

pub fn helper(role: &str, path: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", &helpers::helper_name("helper_process")])
        .args(["--ignored", "--nocapture"])
        .env(ROLE_ENV, role)
        .env(PATH_ENV, path)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    command
}

/// Kills the helper even when an assertion fails first.
pub struct Killed(pub Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// ------------------------------------------ four seats in the Compute lane

pub const GIB: u64 = 1 << 30;

/// Just enough for two runs that usually need up to 1 GiB each.
pub const ROOM: Load = Load {
    cpu_use: Some(0.5),
    free_memory: Some(4 * GIB),
};

/// Just enough for four such runs.
pub const ROOM_FOR_FOUR: Load = Load {
    free_memory: Some(6 * GIB),
    ..ROOM
};

pub const FULL_CPU: Load = Load {
    cpu_use: Some(1.0),
    ..ROOM
};

pub fn free(bytes: u64) -> Load {
    Load {
        free_memory: Some(bytes),
        ..ROOM
    }
}

/// The names of the files of the four seats.
pub const SEATS: [&str; 4] = ["compute", "compute.2", "compute.3", "compute.4"];

/// Long enough for a waiter to look several times.
pub const SEVERAL_ROUNDS: Duration = Duration::from_millis(700);

/// Gives the values that a function returns, call by call.
pub struct FakeMeter(pub Arc<dyn Fn() -> Load + Send + Sync>);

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

pub fn with_load(queue: Queue, read: impl Fn() -> Load + Send + Sync + 'static) -> Queue {
    queue.with_meter(Arc::new(FakeMeter(Arc::new(read))))
}

pub fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A run that usually needs up to 1 GiB.
pub fn small_run(repo_root: PathBuf) -> Request {
    Request {
        target: Target::Test,
        repo_root,
        expected_ms: None,
        alone: false,
        expected_peak_bytes: Some(GIB),
    }
}

pub fn names(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.project.as_str()).collect()
}

/// The data file of `ticket`.
pub fn ticket_data(ticket: &Path) -> PathBuf {
    ticket.with_extension("ticket.json")
}

/// A queue on a PC whose load the test sets, with real git repositories.
pub struct FakePc {
    pub dir: TempDir,
    pub load: Arc<Mutex<Load>>,
    pub queue: Queue,
}

impl FakePc {
    pub fn with_room() -> Self {
        let dir = TempDir::new().unwrap();
        let load = Arc::new(Mutex::new(ROOM));
        let read = Arc::clone(&load);
        let queue = with_load(Queue::at(dir.path().join("queue")), move || {
            *read.lock().unwrap()
        });
        Self { dir, load, queue }
    }

    pub fn set_load(&self, load: Load) {
        *self.load.lock().unwrap() = load;
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join("queue").join(name)
    }

    /// The repository `project`, created when it is missing.
    pub fn repo(&self, project: &str) -> PathBuf {
        let root = self.dir.path().join(project);
        if !root.exists() {
            std::fs::create_dir(&root).unwrap();
            git(&root, &["init", "--quiet"]);
        }
        root
    }

    pub fn request(&self, project: &str) -> Request {
        small_run(self.repo(project))
    }

    /// Starts a run that must not wait.
    pub fn start(&self, request: &Request) -> QueueGuard {
        self.queue
            .acquire(request, false, |event| panic!("unexpected event {event:?}"))
            .unwrap()
    }

    /// A run of `project` in the first seat, for a minute already.
    pub fn running(&self, project: &str) -> QueueGuard {
        let guard = self.start(&self.request(project));
        self.set_age("compute", 60);
        guard
    }

    /// Runs of `projects` in the first seats, for a minute already, on a PC
    /// with room for four.
    pub fn running_all<const N: usize>(&self, projects: [&str; N]) -> [QueueGuard; N] {
        self.set_load(ROOM_FOR_FOUR);
        let mut seats = SEATS.into_iter();
        projects.map(|project| {
            let guard = self.start(&self.request(project));
            self.set_age(seats.next().unwrap(), 60);
            guard
        })
    }

    /// The ticket files of the Compute lane in order of arrival.
    pub fn tickets(&self) -> Vec<PathBuf> {
        let files = std::fs::read_dir(self.file("compute")).unwrap();
        let mut tickets: Vec<_> = files
            .map(|file| file.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "ticket"))
            .collect();
        tickets.sort();
        tickets
    }

    /// The tickets of runs that wait or have not finished their start.
    pub fn unmarked_tickets(&self) -> usize {
        let is_marked = |ticket: &PathBuf| {
            let data = std::fs::read(ticket_data(ticket)).unwrap_or_default();
            serde_json::from_slice::<Value>(&data).is_ok_and(|data| data["is_running"] == true)
        };
        self.tickets()
            .iter()
            .filter(|path| !is_marked(path))
            .count()
    }

    pub fn edit_record(&self, seat: &str, edit: impl FnOnce(&mut Value)) {
        let path = self.file(&format!("{seat}.json"));
        let mut record = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        edit(&mut record);
        write_atomic(&path, record.to_string().as_bytes()).unwrap();
    }

    /// Makes the run in `seat` look as if it had started `seconds` ago.
    pub fn set_age(&self, seat: &str, seconds: i64) {
        let since = Utc::now() - TimeDelta::seconds(seconds);
        self.edit_record(seat, |record| record["since"] = json!(since.to_rfc3339()));
    }

    pub fn holders(&self) -> Vec<String> {
        let holders = self.queue.snapshot().compute.holders;
        holders.into_iter().map(|entry| entry.project).collect()
    }

    /// `late` has to wait beside `running` for `reason`, and starts when
    /// `running` has ended.
    pub fn assert_waits(&self, running: QueueGuard, late: &Request, reason: WaitReason) {
        self.assert_waits_for_all(vec![running], late, reason);
    }

    /// Like [`Self::assert_waits`] beside several `running` commands, which all
    /// end at once.
    pub fn assert_waits_for_all(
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
    pub fn wait_as(&self, request: Request) -> (thread::JoinHandle<QueueGuard>, WaitStatus) {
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
    pub fn helper(&self) -> Killed {
        self.repo("helper");
        let before = self.holders().len();
        let child = Killed(helper("acquire-beside", self.dir.path()).spawn().unwrap());
        wait_until(&self.queue, "the helper", |s| {
            s.compute.holders.len() == before + 1 && self.unmarked_tickets() == 0
        });
        child
    }
}

pub fn large_run(pc: &FakePc, project: &str) -> Request {
    Request {
        expected_peak_bytes: Some(6 * GIB),
        ..pc.request(project)
    }
}

pub fn no_wait(wait: &LandWait) {
    panic!("unexpected wait {wait:?}");
}
