//! Tests of the heavy commands in the machine-wide queue (DEC-068), with the
//! real binary. The configured commands start this test binary again as
//! `helper_process`, which marks its start, waits until the test releases it
//! and marks its end, so no test depends on timing.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::{OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use phase::accepted;
use phase::config::AgentSpec;
use phase::error::{EXIT_LOCK_BUSY, EXIT_REFUSED};
use phase::git::Repo;
use phase::integrity;
use phase::queue::{Entry, Queue, Snapshot, Target, WaitStatus, spoken_duration};
use phase::state::{CycleState, JournalEntry, PhaseKind, Stamp, StampOutcome, StateStore};
use serde_json::{Value, json};
use tempfile::TempDir;

/// The folder where `helper_process` puts its marks.
const MARKS_ENV: &str = "PHASE_QUEUE_RUN_TEST_MARKS";
/// Optional file containing the highest todo task ID for `FAKE_TOOL`.
const MAX_TASK_ID_ENV: &str = "PHASE_QUEUE_RUN_MAX_TASK_ID_FILE";
/// Only a hanging run gets here: generous, because the PC may be busy.
const DEADLINE: Duration = Duration::from_secs(300);
/// Claude guard hook installed in each fixture so `phase advance` gates pass.
const CLAUDE_HOOK: &str = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"phase guard"}]}]}}"#;
/// Hint printed once when a wait is caused by another project's screen claim.
const FREE_SCREEN_HINT: &str = "The owner can free the screen with: phase queue free-screen";

/// Stands in for `todo` and `dossier`, which phase needs in every repository:
/// ready, and without any open task. Reads `PHASE_QUEUE_RUN_MAX_TASK_ID_FILE`
/// when set so tests can verify `live_start_max_task_id` is read after a wait.
const FAKE_TOOL: &str = r#"
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let data = match args.first().map(String::as_str) {
        Some("where") => "{\"running_version\": \"1.8.0\"}".to_owned(),
        Some("list") if args.iter().any(|arg| arg == "--kind") => "[]".to_owned(),
        Some("list") => {
            let max_id = std::env::var_os("PHASE_QUEUE_RUN_MAX_TASK_ID_FILE")
                .and_then(|path| std::fs::read_to_string(path).ok())
                .and_then(|text| text.trim().parse::<u32>().ok())
                .unwrap_or(0);
            if max_id > 0 {
                format!(
                    "{{\"tasks\": [{{\"id\": \"T-{max_id:03}\", \"title\": \"task\", \"status\": \"done\"}}]}}"
                )
            } else {
                "{\"tasks\": []}".to_owned()
            }
        }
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
    cycle_id: String,
    agent_levels: BTreeMap<u8, Vec<AgentSpec>>,
}

impl Project {
    /// `phase` with fresh stamps, so every run of that phase is allowed.
    fn new(phase: PhaseKind) -> Self {
        Self::named("project", phase)
    }

    fn named(name: &str, phase: PhaseKind) -> Self {
        Self::named_with_cmd(name, phase, &helper_cmd())
    }

    fn with_cmd(phase: PhaseKind, cmd: &str) -> Self {
        Self::named_with_cmd("project", phase, cmd)
    }

    fn named_with_cmd(name: &str, phase: PhaseKind, cmd: &str) -> Self {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join(name);
        fs::create_dir(&root).unwrap();
        fs::create_dir(dir.path().join("marks")).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["config", "user.email", "test@example.com"]);
        git(&root, &["config", "user.name", "Test User"]);
        fs::create_dir_all(root.join(".claude")).unwrap();
        fs::write(root.join(".claude").join("settings.json"), CLAUDE_HOOK).unwrap();
        fs::write(
            root.join("phase.toml"),
            format!(
                "target_branch = \"main\"\ntest_cmd = {cmd:?}\nbuild_cmd = {cmd:?}\nlive_check_cmd = {cmd:?}\nagents.levels.1 = [{{ runner = \"claude\", model = \"claude-test\" }}]\nagents.levels.2 = [{{ runner = \"claude\", model = \"claude-test\" }}]\nagents.levels.3 = [{{ runner = \"claude\", model = \"claude-test\" }}]\n"
            ),
        )
        .unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "initial commit"]);

        let repo = Repo::discover(&root).unwrap();
        let accept = accepted::accept_for_start(&repo).unwrap();
        let project = Self {
            dir,
            repo,
            cycle_id: format!("cycle-{name}"),
            agent_levels: accept.config.agent_levels,
        };
        project.set_phase(phase);
        project
    }

    fn store(&self) -> StateStore {
        StateStore::from_repo(&self.repo)
    }

    fn state(&self) -> CycleState {
        self.store().read_unlocked().unwrap()
    }

    fn phase(&self) -> PhaseKind {
        self.state().phase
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
                state.cycle_id = Some(self.cycle_id.clone());
                state.start_sha = Some(sha);
                state.agent_levels = self.agent_levels.clone();
                state.test_stamp = Some(stamp.clone());
                state.build_stamp = Some(stamp);
                Ok(())
            })
            .unwrap();
    }

    fn clear_build_stamp(&self) {
        let entry = JournalEntry::new("test", "clear_build_stamp", json!({}));
        self.store()
            .mutate_locked_with_journal(entry, |state| {
                state.build_stamp = None;
                Ok(())
            })
            .unwrap();
    }

    fn set_max_task_id(&self, max_id: u32) {
        fs::write(self.dir.path().join("max_task_id"), max_id.to_string()).unwrap();
    }

    fn commit_change(&self, rel: &str, content: &str, message: &str) {
        fs::write(self.repo.root().join(rel), content).unwrap();
        git(self.repo.root(), &["add", rel]);
        git(self.repo.root(), &["commit", "-q", "-m", message]);
    }

    fn mark(&self, name: &str) -> PathBuf {
        self.dir.path().join("marks").join(name)
    }

    fn has(&self, mark: &str) -> bool {
        self.mark(mark).exists()
    }

    fn reset_marks(&self) {
        for name in ["start", "release", "end"] {
            let _ = fs::remove_file(self.mark(name));
        }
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

    fn command(&self, queue: &Path, args: &[&str]) -> Command {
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
            .env(MAX_TASK_ID_ENV, self.dir.path().join("max_task_id"))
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
        command
    }

    fn spawn(&self, queue: &Path, args: &[&str]) -> Running {
        Running(Some(self.command(queue, args).spawn().unwrap()))
    }

    fn spawn_live(&self, queue: &Path, args: &[&str]) -> LiveChild {
        LiveChild::from_child(self.command(queue, args).spawn().unwrap())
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

/// A running phase command whose stdout and stderr lines can be watched as
/// events instead of sleeping.
struct LiveChild {
    child: Option<Child>,
    stdout_lines: mpsc::Receiver<String>,
    stderr_lines: mpsc::Receiver<String>,
    stdout: Option<thread::JoinHandle<String>>,
    stderr: Option<thread::JoinHandle<String>>,
}

fn spawn_line_reader<R: Read + Send + 'static>(
    pipe: R,
    tx: mpsc::Sender<String>,
) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut all = String::new();
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            let _ = tx.send(line.clone());
            all.push_str(&line);
            all.push('\n');
        }
        all
    })
}

fn wait_for_line(rx: &mpsc::Receiver<String>, what: &str, matches: impl Fn(&str) -> bool) {
    let start = Instant::now();
    let mut seen = Vec::new();
    loop {
        let remaining = DEADLINE.saturating_sub(start.elapsed());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for {what}; saw lines: {seen:?}"
        );
        match rx.recv_timeout(remaining) {
            Ok(line) => {
                if matches(&line) {
                    return;
                }
                seen.push(line);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                panic!("timed out waiting for {what}; saw lines: {seen:?}");
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                panic!("stream ended while waiting for {what}; saw lines: {seen:?}");
            }
        }
    }
}

impl LiveChild {
    fn from_child(mut child: Child) -> Self {
        let out = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        let (out_tx, stdout_lines) = mpsc::channel();
        let (err_tx, stderr_lines) = mpsc::channel();
        Self {
            child: Some(child),
            stdout_lines,
            stderr_lines,
            stdout: Some(spawn_line_reader(out, out_tx)),
            stderr: Some(spawn_line_reader(err, err_tx)),
        }
    }

    fn wait_for_stdout(&self, what: &str, matches: impl Fn(&str) -> bool) {
        wait_for_line(&self.stdout_lines, what, matches);
    }

    fn wait_for_stderr(&self, what: &str, matches: impl Fn(&str) -> bool) {
        wait_for_line(&self.stderr_lines, what, matches);
    }

    fn finish(mut self) -> (ExitStatus, String, String) {
        let mut child = self.child.take().unwrap();
        let start = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if start.elapsed() > DEADLINE {
                let _ = child.kill();
                let _ = child.wait();
                let out = self.stdout.take().map(|h| h.join().unwrap_or_default());
                let err = self.stderr.take().map(|h| h.join().unwrap_or_default());
                panic!("phase did not end: stdout={out:?} stderr={err:?}");
            }
            thread::sleep(Duration::from_millis(10));
        };
        let stdout = self.stdout.take().unwrap().join().unwrap();
        let stderr = self.stderr.take().unwrap().join().unwrap();
        (status, stdout, stderr)
    }

    fn succeed(self) -> (String, String) {
        let (status, stdout, stderr) = self.finish();
        assert!(
            status.success(),
            "status={status:?}\nstdout={stdout}\nstderr={stderr}"
        );
        (stdout, stderr)
    }

    fn fail_with(self, exit_code: i32) -> (String, String) {
        let (status, stdout, stderr) = self.finish();
        assert_eq!(
            status.code(),
            Some(exit_code),
            "status={status:?}\nstdout={stdout}\nstderr={stderr}"
        );
        (stdout, stderr)
    }

    fn kill(mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(handle) = self.stdout.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.stderr.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for LiveChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(handle) = self.stdout.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.stderr.take() {
            let _ = handle.join();
        }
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
    let second_run = second.spawn_live(queue.path(), &["run", "live-check"]);
    second_run.wait_for_stdout("the free-screen hint", |line| line == FREE_SCREEN_HINT);
    assert!(!second.has("start"));

    // First's live check finishes, yet its screen claim stays until LIVE_TEST ends.
    second.release();
    first.release();
    first_run.succeed();
    first.assert_live_check_passed();
    assert!(Queue::at(queue.path()).snapshot().live.claim.is_some());
    assert!(!second.has("start"));

    first.set_phase(PhaseKind::Done);
    let (second_text, _) = second_run.succeed();
    second.assert_live_check_passed();
    assert!(
        second_text.contains("Waiting for project (live-test, running "),
        "{second_text}"
    );
    assert_eq!(
        second_text.matches(FREE_SCREEN_HINT).count(),
        1,
        "{second_text}"
    );
    assert!(second_text.contains("Your turn after "), "{second_text}");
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
        (PhaseKind::Build, &["advance", "--no-wait"]),
    ] {
        let late = Project::new(phase);
        let text = late.spawn(queue.path(), args).fail_with(EXIT_LOCK_BUSY);
        assert!(text.contains("is taken by project"), "{args:?}: {text}");
        assert!(!late.has("start"), "{args:?}");
        assert_eq!(late.phase(), phase, "{args:?}");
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
            alone: false,
            expected_peak_bytes: None,
        }),
        reason: None,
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

#[test]
fn advance_waits_for_screen_while_own_live_check_and_third_project_run_and_goes_on_after_done() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::Build);
    let beta = Project::named("beta", PhaseKind::Build);
    let gamma = Project::named("gamma", PhaseKind::Test);
    let delta = Project::named("delta", PhaseKind::Build);
    beta.set_max_task_id(3);

    // Alpha takes the screen when advancing BUILD -> LIVE_TEST.
    let alpha_adv = alpha.spawn(queue.path(), &["advance"]).succeed();
    assert!(!alpha_adv.contains("Waiting for"), "{alpha_adv}");
    assert_eq!(alpha.phase(), PhaseKind::LiveTest);
    assert_eq!(alpha.last_details("advance")["waited_ms"], 0);
    assert_eq!(
        Queue::at(queue.path())
            .snapshot()
            .live
            .claim
            .unwrap()
            .project,
        "alpha"
    );

    // Beta waits in BUILD and prints the Waiting line plus the owner hint once.
    let beta_adv = beta.spawn_live(queue.path(), &["advance"]);
    beta_adv.wait_for_stdout("beta free-screen hint", |line| line == FREE_SCREEN_HINT);
    assert_eq!(beta.phase(), PhaseKind::Build);
    assert_eq!(Queue::at(queue.path()).snapshot().live.waiting.len(), 1);

    // A task added while beta waits must be captured after the wait.
    beta.set_max_task_id(9);

    // Alpha's own live check runs immediately while beta waits in line.
    let alpha_live = alpha.spawn(queue.path(), &["run", "live-check"]);
    alpha.wait_for_start();
    alpha.release();
    let alpha_live_out = alpha_live.succeed();
    assert!(!alpha_live_out.contains("Waiting for"), "{alpha_live_out}");
    alpha.assert_live_check_passed();
    assert_eq!(alpha.last_details("run_live_check")["waited_ms"], 0);

    // Between alpha's live check and its end, beta still waits in BUILD.
    let snapshot = Queue::at(queue.path()).snapshot();
    assert_eq!(snapshot.live.holder, None);
    assert_eq!(snapshot.live.claim.unwrap().project, "alpha");
    assert_eq!(snapshot.live.waiting.len(), 1);
    assert_eq!(beta.phase(), PhaseKind::Build);

    // Meanwhile, a test and a build of other projects run freely on the Compute lane.
    gamma.release();
    let gamma_out = gamma.spawn(queue.path(), &["run", "test"]).succeed();
    assert!(!gamma_out.contains("Waiting for"), "{gamma_out}");
    assert_eq!(gamma.last_details("run_test")["waited_ms"], 0);

    delta.release();
    let delta_out = delta.spawn(queue.path(), &["run", "build"]).succeed();
    assert!(!delta_out.contains("Waiting for"), "{delta_out}");
    assert_eq!(delta.last_details("run_build")["waited_ms"], 0);

    // Still between alpha's live check and DONE: beta has not advanced yet.
    assert_eq!(beta.phase(), PhaseKind::Build);
    assert_eq!(Queue::at(queue.path()).snapshot().live.waiting.len(), 1);

    // Alpha reaches DONE: its claim ends and beta advances by itself.
    let alpha_done = alpha.spawn(queue.path(), &["advance"]).succeed();
    assert!(!alpha_done.contains("Waiting for"), "{alpha_done}");
    assert_eq!(alpha.phase(), PhaseKind::Done);
    assert_eq!(alpha.last_details("advance")["waited_ms"], 0);

    let (beta_out, _) = beta_adv.succeed();
    assert!(
        beta_out.contains("Waiting for alpha (live-test, running "),
        "{beta_out}"
    );
    assert!(beta_out.contains("; 1 ahead of you."), "{beta_out}");
    assert_eq!(beta_out.matches(FREE_SCREEN_HINT).count(), 1, "{beta_out}");
    assert!(beta_out.contains("Your turn after "), "{beta_out}");
    assert_eq!(beta.phase(), PhaseKind::LiveTest);
    assert_eq!(beta.state().live_start_max_task_id, Some(9));
    let waited = beta.last_details("advance")["waited_ms"].as_u64();
    assert!(waited > Some(0), "{waited:?}");
    assert_eq!(
        Queue::at(queue.path())
            .snapshot()
            .live
            .claim
            .unwrap()
            .project,
        "beta"
    );
}

#[test]
fn second_advance_goes_on_after_phase_back_and_json_waits_on_stderr() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::Build);
    let beta = Project::named("beta", PhaseKind::Build);

    alpha.spawn(queue.path(), &["advance"]).succeed();
    assert_eq!(alpha.phase(), PhaseKind::LiveTest);

    let beta_adv = beta.spawn_live(queue.path(), &["advance", "--json"]);
    beta_adv.wait_for_stderr("beta free-screen hint", |line| line == FREE_SCREEN_HINT);
    assert_eq!(beta.phase(), PhaseKind::Build);

    alpha
        .spawn(queue.path(), &["back", "--reason", "bug in live test"])
        .succeed();
    assert_eq!(alpha.phase(), PhaseKind::Code);

    let (stdout, stderr) = beta_adv.succeed();
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    let body: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(body["ok"], true);
    assert_eq!(body["data"]["from"], "BUILD");
    assert_eq!(body["data"]["to"], "LIVE_TEST");
    assert!(body["data"]["waited_ms"].as_u64() > Some(0), "{body}");
    assert!(
        stderr.contains("Waiting for alpha (live-test, running "),
        "{stderr}"
    );
    assert_eq!(stderr.matches(FREE_SCREEN_HINT).count(), 1, "{stderr}");
    assert!(stderr.contains("Your turn after "), "{stderr}");
    assert_eq!(beta.phase(), PhaseKind::LiveTest);
    assert_eq!(
        Queue::at(queue.path())
            .snapshot()
            .live
            .claim
            .unwrap()
            .project,
        "beta"
    );
}

#[test]
fn advance_no_wait_other_transitions_refusals_and_killed_waiter() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::Build);
    let beta = Project::named("beta", PhaseKind::Build);
    let other = Project::named("other", PhaseKind::Code);
    let refused = Project::named("refused", PhaseKind::Build);
    refused.clear_build_stamp();

    alpha.spawn(queue.path(), &["advance"]).succeed();
    assert_eq!(alpha.phase(), PhaseKind::LiveTest);

    // --no-wait exits 3 at once when alpha holds the screen (even with no live-check running).
    let text = beta
        .spawn(queue.path(), &["advance", "--no-wait"])
        .fail_with(EXIT_LOCK_BUSY);
    assert!(text.contains("is taken by alpha (live-test"), "{text}");
    assert_eq!(beta.phase(), PhaseKind::Build);
    assert!(
        beta.store()
            .read_journal()
            .unwrap()
            .iter()
            .all(|entry| entry.action != "advance")
    );

    // Refused BUILD -> LIVE_TEST never waits.
    let refused_text = refused
        .spawn(queue.path(), &["advance"])
        .fail_with(EXIT_REFUSED);
    assert!(!refused_text.contains("Waiting for"), "{refused_text}");
    assert_eq!(refused.phase(), PhaseKind::Build);

    // CODE -> TEST and TEST -> BUILD never wait even while alpha has the screen.
    let code_to_test = other.spawn(queue.path(), &["advance"]).succeed();
    assert!(!code_to_test.contains("Waiting for"), "{code_to_test}");
    assert_eq!(other.phase(), PhaseKind::Test);
    let test_to_build = other.spawn(queue.path(), &["advance"]).succeed();
    assert!(!test_to_build.contains("Waiting for"), "{test_to_build}");
    assert_eq!(other.phase(), PhaseKind::Build);

    // Killing a waiting advance leaves BUILD unchanged and removes it from the line.
    let killed_waiter = beta.spawn_live(queue.path(), &["advance"]);
    killed_waiter.wait_for_stdout("beta waiting", |line| line.contains("Waiting for alpha"));
    killed_waiter.kill();
    wait_for_queue(queue.path(), "killed waiter to vanish", |s| {
        s.live.waiting.is_empty()
    });
    assert_eq!(beta.phase(), PhaseKind::Build);
    integrity::verify(&beta.store()).unwrap();
    assert_eq!(
        Queue::at(queue.path())
            .snapshot()
            .live
            .claim
            .unwrap()
            .project,
        "alpha"
    );

    // Changing state while waiting (proves state lock is not held) makes the
    // waiter refuse after its turn arrives without claiming the screen.
    let changed_waiter = beta.spawn_live(queue.path(), &["advance"]);
    changed_waiter.wait_for_stdout("beta waiting again", |line| {
        line.contains("Waiting for alpha")
    });
    beta.spawn(queue.path(), &["back", "--reason", "not ready"])
        .succeed();
    assert_eq!(beta.phase(), PhaseKind::Code);

    // A stale build stamp introduced during the wait also refuses after the wait.
    let stale_waiter = other.spawn_live(queue.path(), &["advance"]);
    stale_waiter.wait_for_stdout("other waiting", |line| line.contains("Waiting for alpha"));
    other.commit_change("changed.txt", "dirty\n", "invalidate build stamp");

    alpha
        .spawn(queue.path(), &["back", "--reason", "release screen"])
        .succeed();

    let (_, changed_err) = changed_waiter.fail_with(EXIT_REFUSED);
    assert!(
        changed_err.contains("changed while waiting"),
        "{changed_err}"
    );
    assert_eq!(beta.phase(), PhaseKind::Code);

    let (_, stale_err) = stale_waiter.fail_with(EXIT_REFUSED);
    assert!(stale_err.contains("stale"), "{stale_err}");
    assert_eq!(other.phase(), PhaseKind::Build);

    assert_eq!(Queue::at(queue.path()).snapshot().live.claim, None);
}

#[test]
fn live_check_claims_screen_when_missing_or_freed_and_skips_unavailable_or_nested() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::LiveTest);
    assert_eq!(Queue::at(queue.path()).snapshot().live.claim, None);

    // Cycle already in LIVE_TEST without a claim: live-check claims it and keeps it.
    alpha.release();
    alpha.spawn(queue.path(), &["run", "live-check"]).succeed();
    alpha.assert_live_check_passed();
    assert_eq!(
        Queue::at(queue.path())
            .snapshot()
            .live
            .claim
            .unwrap()
            .project,
        "alpha"
    );

    // Owner removes the claim: the next live-check claims the screen again and keeps it.
    let removed = Queue::at(queue.path()).remove_screen_claim().unwrap();
    assert_eq!(removed.unwrap().project, "alpha");
    assert_eq!(Queue::at(queue.path()).snapshot().live.claim, None);

    alpha.reset_marks();
    alpha.release();
    alpha.spawn(queue.path(), &["run", "live-check"]).succeed();
    assert_eq!(
        Queue::at(queue.path())
            .snapshot()
            .live
            .claim
            .unwrap()
            .project,
        "alpha"
    );

    // Unavailable queue: live-check succeeds, prints no error, and claims nothing.
    let bad_dir = TempDir::new().unwrap();
    let blocker_file = bad_dir.path().join("not_a_dir");
    fs::write(&blocker_file, b"file").unwrap();
    let unavailable_queue = blocker_file.join("queue");
    let beta = Project::named("beta", PhaseKind::LiveTest);
    beta.release();
    let (out, err) = beta
        .spawn_live(&unavailable_queue, &["run", "live-check"])
        .succeed();
    assert!(!out.contains("error["), "{out}");
    assert!(!err.contains("error["), "{err}");
    beta.assert_live_check_passed();

    // Nested run inside a Compute run: live-check succeeds without error and claims nothing.
    let nested_queue = TempDir::new().unwrap();
    let inner = Project::named_with_cmd("inner", PhaseKind::LiveTest, "exit 0");
    // Place `--dir` before `run live-check` so Windows cmd.exe never strips outer quotes.
    let nested_cmd = format!(
        "\"{}\" --dir \"{}\" run live-check",
        env!("CARGO_BIN_EXE_phase"),
        inner.repo.root().display()
    );
    let outer = Project::named_with_cmd("outer", PhaseKind::Test, &nested_cmd);
    let (out, err) = outer
        .spawn_live(nested_queue.path(), &["run", "test"])
        .succeed();
    assert!(!out.contains("Waiting for"), "{out}");
    assert!(!err.contains("error["), "{err}");
    inner.assert_live_check_passed();
    assert_eq!(Queue::at(nested_queue.path()).snapshot().live.claim, None);
}

#[test]
fn status_of_a_live_test_reports_the_screen_and_an_unusable_queue_folder() {
    // A cycle that entered LIVE_TEST without a claim, before any queue exists.
    let project = Project::new(PhaseKind::LiveTest);
    let queue_dir = project.dir.path().join("queue");
    let queue_status = || {
        let output = project
            .command(&queue_dir, &["status", "--json"])
            .output()
            .unwrap();
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["ok"], true, "{report}");
        report["data"]["queue"].clone()
    };

    let status = queue_status();
    assert_eq!(status["has_screen"], false);
    assert_eq!(
        status["summary"],
        "this repository does not have the screen; do not test by hand; phase run live-check takes the screen when it is free"
    );

    // A file where the queue folder should be.
    fs::write(&queue_dir, "").unwrap();
    let status = queue_status();
    assert_eq!(status["has_screen"], false);
    assert_eq!(status["relevant"], false);
    assert_eq!(status.get("summary"), None);
}
