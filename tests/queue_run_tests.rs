//! Tests of the heavy commands in the machine-wide queue (DEC-068), with the
//! real binary. The configured commands start this test binary again as
//! `helper_process`, which marks its start, waits until the test releases it
//! and marks its end, so no test depends on timing.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use phase::accepted;
use phase::error::{EXIT_LOCK_BUSY, EXIT_REFUSED};
use phase::git::Repo;
use phase::queue::{Entry, Queue, Snapshot, Target, WaitStatus, spoken_duration};
use phase::state::{JournalEntry, PhaseKind, Stamp, StampOutcome, StateStore};
use serde_json::{Value, json};
use tempfile::TempDir;

/// The folder where `helper_process` puts its marks.
const MARKS_ENV: &str = "PHASE_QUEUE_RUN_TEST_MARKS";
/// Only a hanging run gets here: generous, because the PC may be busy.
const DEADLINE: Duration = Duration::from_secs(300);

/// Stands in for `todo` and `dossier`, which phase needs in every repository:
/// ready, and without any task.
const FAKE_TOOL: &str = r#"
fn main() {
    let data = match std::env::args().nth(1).as_deref() {
        Some("where") => "{\"running_version\": \"1.8.0\"}",
        Some("list") => "{\"tasks\": []}",
        other => {
            eprintln!("fake tool: unexpected command {other:?}");
            std::process::exit(1);
        }
    };
    println!("{{\"ok\": true, \"data\": {data}}}");
}
"#;

/// The folder with the fake `todo` and `dossier`. It stays in the target folder
/// for the next runs, because Windows can hold a program it has never seen for
/// many seconds when it first starts.
fn fake_tools() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let bin = Path::new(env!("CARGO_TARGET_TMPDIR")).join("queue_run_fake_tools");
        let source = bin.join("fake_tool.rs");
        let tool = |name| bin.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        let (todo, dossier) = (tool("todo"), tool("dossier"));
        // The source is written last, so it vouches for both programs.
        let is_built = fs::read_to_string(&source).is_ok_and(|text| text == FAKE_TOOL)
            && todo.exists()
            && dossier.exists();
        if !is_built {
            fs::create_dir_all(&bin).unwrap();
            let work = TempDir::new().unwrap();
            let new_source = work.path().join("fake_tool.rs");
            fs::write(&new_source, FAKE_TOOL).unwrap();
            let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
            let output = Command::new(rustc)
                .arg("--edition=2021")
                .arg("-o")
                .arg(&todo)
                .arg(&new_source)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            fs::copy(&todo, &dossier).unwrap();
            fs::copy(&new_source, &source).unwrap();
        }
        bin
    })
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < DEADLINE, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Not a test by itself: the body of `test_cmd`, `build_cmd` and `live_check_cmd`.
#[test]
fn helper_process() {
    let Some(marks) = std::env::var_os(MARKS_ENV).map(PathBuf::from) else {
        return;
    };
    fs::write(marks.join("start"), priority_class().to_string()).unwrap();
    wait_until("the release", || marks.join("release").exists());
    fs::write(marks.join("end"), "").unwrap();
    println!("\nPHASE-STEP helper ok 0.1");
}

#[cfg(windows)]
fn priority_class() -> u32 {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetPriorityClass};
    // SAFETY: the pseudo handle of the current process is always valid.
    unsafe { GetPriorityClass(GetCurrentProcess()) }
}

#[cfg(not(windows))]
fn priority_class() -> u32 {
    0
}

fn helper_cmd() -> String {
    let exe = std::env::current_exe().unwrap();
    format!(
        "\"{}\" --exact helper_process --nocapture",
        exe.to_str().unwrap()
    )
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

/// A repository in the middle of a cycle, with its marks beside it.
struct Project {
    dir: TempDir,
    repo: Repo,
}

impl Project {
    /// `phase` with fresh stamps, so every run of that phase is allowed.
    fn new(phase: PhaseKind) -> Self {
        Self::with_cmd(phase, &helper_cmd())
    }

    fn with_cmd(phase: PhaseKind, cmd: &str) -> Self {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("project");
        fs::create_dir(&root).unwrap();
        fs::create_dir(dir.path().join("marks")).unwrap();
        git(&root, &["init", "-b", "main"]);
        git(&root, &["config", "user.email", "test@example.com"]);
        git(&root, &["config", "user.name", "Test User"]);
        fs::write(
            root.join("phase.toml"),
            format!(
                "target_branch = \"main\"\ntest_cmd = {cmd:?}\nbuild_cmd = {cmd:?}\nlive_check_cmd = {cmd:?}\n"
            ),
        )
        .unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-m", "initial commit"]);

        let repo = Repo::discover(&root).unwrap();
        accepted::accept_for_start(&repo).unwrap();
        let project = Self { dir, repo };
        project.set_phase(phase);
        project
    }

    fn store(&self) -> StateStore {
        StateStore::from_repo(&self.repo)
    }

    fn set_phase(&self, phase: PhaseKind) {
        let sha = self.repo.head_sha().unwrap();
        let stamp = Stamp {
            sha: sha.clone(),
            at: "2026-12-24T12:00:00Z".to_owned(),
            command: "setup".to_owned(),
            exit_code: 0,
            outcome: StampOutcome::Pass,
        };
        let entry = JournalEntry::new("test", "setup", json!({ "phase": phase }));
        self.store()
            .mutate_locked_with_journal(entry, |state| {
                state.phase = phase;
                state.start_sha = Some(sha);
                state.test_stamp = Some(stamp.clone());
                state.build_stamp = Some(stamp);
                Ok(())
            })
            .unwrap();
    }

    fn mark(&self, name: &str) -> PathBuf {
        self.dir.path().join("marks").join(name)
    }

    fn has(&self, mark: &str) -> bool {
        self.mark(mark).exists()
    }

    fn release(&self) {
        fs::write(self.mark("release"), "").unwrap();
    }

    fn wait_for_start(&self) {
        wait_until("the command to start", || {
            fs::read_to_string(self.mark("start")).is_ok_and(|text| !text.is_empty())
        });
    }

    #[cfg(windows)]
    fn priority(&self) -> u32 {
        fs::read_to_string(self.mark("start"))
            .unwrap()
            .parse()
            .unwrap()
    }

    fn spawn(&self, queue: &Path, args: &[&str]) -> Running {
        let mut paths = vec![fake_tools().to_path_buf()];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let mut command = Command::new(env!("CARGO_BIN_EXE_phase"));
        command
            .env("PATH", std::env::join_paths(paths).unwrap())
            .args(args)
            .arg("--dir")
            .arg(self.repo.root())
            .env("PHASE_QUEUE_DIR", queue)
            .env_remove("PHASE_QUEUE_TOKEN")
            .env(MARKS_ENV, self.dir.path().join("marks"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::NORMAL_PRIORITY_CLASS;
            // `phase run test` runs this suite at below-normal priority.
            command.creation_flags(NORMAL_PRIORITY_CLASS);
        }
        Running(Some(command.spawn().unwrap()))
    }

    /// A failed live check still ends `phase` with exit 0, so look at its record.
    fn assert_live_check_passed(&self) {
        let details = self.last_details("run_live_check");
        assert_eq!(details["exit_code"], 0, "{details}");
    }

    fn last_details(&self, action: &str) -> Value {
        let journal = self.store().read_journal().unwrap();
        let entry = journal.iter().rev().find(|entry| entry.action == action);
        entry.expect(action).details.clone()
    }
}

/// A running phase command; killed when an assertion fails first.
struct Running(Option<Child>);

impl Running {
    fn finish(mut self) -> Output {
        let mut child = self.0.take().unwrap();
        let start = Instant::now();
        while child.try_wait().unwrap().is_none() {
            if start.elapsed() > DEADLINE {
                let _ = child.kill();
                panic!("phase did not end: {:?}", child.wait_with_output());
            }
            thread::sleep(Duration::from_millis(10));
        }
        child.wait_with_output().unwrap()
    }

    fn succeed(self) -> String {
        let output = self.finish();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// Everything a failed run printed.
    fn fail_with(self, exit_code: i32) -> String {
        let output = self.finish();
        assert_eq!(output.status.code(), Some(exit_code), "{output:?}");
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn wait_for_queue(queue: &Path, what: &str, done: impl Fn(&Snapshot) -> bool) {
    let queue = Queue::at(queue);
    wait_until(what, || done(&queue.snapshot()));
}

#[test]
fn tests_of_two_repositories_do_not_overlap() {
    let queue = TempDir::new().unwrap();
    let first = Project::new(PhaseKind::Test);
    let second = Project::new(PhaseKind::Test);

    let first_run = first.spawn(queue.path(), &["run", "test"]);
    first.wait_for_start();
    let second_run = second.spawn(queue.path(), &["run", "test"]);
    wait_for_queue(queue.path(), "the second run", |s| {
        s.compute.waiting.len() == 1
    });
    // Longer than one poll of the queue, so the waiter has reported its wait.
    thread::sleep(Duration::from_millis(500));
    assert!(!second.has("start"));

    second.release();
    first.release();
    let first_text = first_run.succeed();
    let second_text = second_run.succeed();
    assert!(!first_text.contains("Waiting for"), "{first_text}");
    assert!(
        second_text.contains("Waiting for project (test, running "),
        "{second_text}"
    );
    assert!(second_text.contains("; 1 ahead of you."), "{second_text}");
    assert!(second_text.contains("Your turn after "), "{second_text}");

    assert_eq!(first.last_details("run_test")["waited_ms"], 0);
    let waited = second.last_details("run_test")["waited_ms"].as_u64();
    assert!(waited >= Some(400), "{waited:?}");
}

#[test]
fn a_live_check_runs_beside_a_test_at_normal_priority() {
    let queue = TempDir::new().unwrap();
    let tested = Project::new(PhaseKind::Test);
    let checked = Project::new(PhaseKind::LiveTest);

    let test_run = tested.spawn(queue.path(), &["run", "test"]);
    tested.wait_for_start();
    checked.release();
    checked
        .spawn(queue.path(), &["run", "live-check"])
        .succeed();
    checked.assert_live_check_passed();
    assert!(checked.has("end"));
    assert!(!tested.has("end"));
    assert_eq!(checked.last_details("run_live_check")["waited_ms"], 0);

    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            BELOW_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
        };
        assert_eq!(tested.priority(), BELOW_NORMAL_PRIORITY_CLASS);
        assert_eq!(checked.priority(), NORMAL_PRIORITY_CLASS);
    }
    tested.release();
    test_run.succeed();
}

#[test]
fn two_live_checks_do_not_overlap() {
    let queue = TempDir::new().unwrap();
    let first = Project::new(PhaseKind::LiveTest);
    let second = Project::new(PhaseKind::LiveTest);

    let first_run = first.spawn(queue.path(), &["run", "live-check"]);
    first.wait_for_start();
    let second_run = second.spawn(queue.path(), &["run", "live-check"]);
    wait_for_queue(queue.path(), "the second run", |s| {
        s.live.waiting.len() == 1
    });
    assert!(!second.has("start"));

    second.release();
    first.release();
    first_run.succeed();
    second_run.succeed();
    first.assert_live_check_passed();
    second.assert_live_check_passed();
}

#[test]
fn a_test_cmd_that_calls_phase_does_not_wait_for_itself() {
    let queue = TempDir::new().unwrap();
    let cmd = format!("\"{}\" test-changed", env!("CARGO_BIN_EXE_phase"));
    let project = Project::with_cmd(PhaseKind::Test, &cmd);
    let text = project.spawn(queue.path(), &["run", "test"]).succeed();
    assert!(text.contains("No test units found."), "{text}");
    assert!(!text.contains("Waiting for"), "{text}");
}

#[test]
fn no_wait_exits_with_3_when_the_lane_is_taken() {
    let queue = TempDir::new().unwrap();
    let tested = Project::new(PhaseKind::Test);
    let checked = Project::new(PhaseKind::LiveTest);
    let test_run = tested.spawn(queue.path(), &["run", "test"]);
    let live_run = checked.spawn(queue.path(), &["run", "live-check"]);
    tested.wait_for_start();
    checked.wait_for_start();

    for (phase, args) in [
        (PhaseKind::Test, &["run", "test", "--no-wait"][..]),
        (PhaseKind::Build, &["run", "build", "--no-wait"]),
        (PhaseKind::Code, &["baseline", "--no-wait"]),
        (PhaseKind::Test, &["test-changed", "--no-wait"]),
        (PhaseKind::LiveTest, &["run", "live-check", "--no-wait"]),
    ] {
        let late = Project::new(phase);
        let text = late.spawn(queue.path(), args).fail_with(EXIT_LOCK_BUSY);
        assert!(text.contains("is taken by project"), "{args:?}: {text}");
        assert!(!late.has("start"), "{args:?}");
    }

    // A dry run starts no test, so it does not queue.
    Project::new(PhaseKind::Test)
        .spawn(queue.path(), &["test-changed", "--dry-run"])
        .succeed();

    tested.release();
    checked.release();
    test_run.succeed();
    live_run.succeed();
    checked.assert_live_check_passed();
}

#[test]
fn a_refused_run_never_waits_and_a_phase_changed_during_the_wait_is_refused() {
    let queue = TempDir::new().unwrap();
    let first = Project::new(PhaseKind::Test);
    let second = Project::new(PhaseKind::Test);
    let first_run = first.spawn(queue.path(), &["run", "test"]);
    first.wait_for_start();

    let text = second
        .spawn(queue.path(), &["run", "build"])
        .fail_with(EXIT_REFUSED);
    assert!(text.contains("in phase TEST"), "{text}");
    assert!(!text.contains("Waiting for"), "{text}");

    let second_run = second.spawn(queue.path(), &["run", "test"]);
    wait_for_queue(queue.path(), "the second run", |s| {
        s.compute.waiting.len() == 1
    });
    // This also shows that the waiter does not hold the state lock.
    second.set_phase(PhaseKind::Code);
    first.release();
    first_run.succeed();
    let text = second_run.fail_with(EXIT_REFUSED);
    assert!(text.contains("in phase CODE"), "{text}");
    assert!(!second.has("start"));
}

#[test]
fn the_wait_line_names_the_running_command() {
    let now = chrono::Utc::now();
    let mut status = WaitStatus {
        lane: Target::Test.lane(),
        ahead: 1,
        holder: Some(Entry {
            pid: 1,
            repo_root: PathBuf::from("C:/repos/Zephium"),
            project: "Zephium".to_owned(),
            target: Target::Test,
            since: (now - chrono::Duration::seconds(6 * 60 + 20)).to_rfc3339(),
            expected_ms: Some(12 * 60_000),
        }),
        waited_ms: 0,
    };
    assert_eq!(
        status.line(now),
        "Waiting for Zephium (test, running 6 min, usually 12 min); 1 ahead of you."
    );
    status.holder = None;
    status.ahead = 2;
    assert_eq!(
        status.line(now),
        "Waiting for another phase run; 2 ahead of you."
    );
    assert_eq!(spoken_duration(45_900), "45 s");
    assert_eq!(spoken_duration(370_000), "6 min 10 s");
    assert_eq!(spoken_duration(3_900_000), "1 h 5 min");
}
