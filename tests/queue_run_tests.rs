//! Tests of the heavy commands in the machine-wide queue (DEC-074), with the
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
use phase::cmd::run::last_run_needs;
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
/// Executable that `FAKE_TOOL` runs during `todo verify --wave`, when set.
const CHECK_EXE_ENV: &str = "PHASE_QUEUE_RUN_CHECK_EXE";
/// Triggers `busy_mem_check_helper` when set.
const BUSY_MEM_ENV: &str = "PHASE_QUEUE_RUN_BUSY_MEM";
/// Memory allocated by `busy_mem_check_helper` (200 MiB).
const CHECK_MEMORY_BYTES: usize = 200 * 1024 * 1024;
/// Only a hanging run gets here: generous, because the PC may be busy.
const DEADLINE: Duration = Duration::from_secs(300);
/// Claude guard hook installed in each fixture so `phase advance` gates pass.
const CLAUDE_HOOK: &str = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"phase guard"}]}]}}"#;
/// Hint printed once when a wait is caused by another project's screen claim.
const FREE_SCREEN_HINT: &str = "The owner can free the screen with: phase queue free-screen";

/// Stands in for `todo` and `dossier`, which phase needs in every repository:
/// ready, and without any open task. Reads `PHASE_QUEUE_RUN_MAX_TASK_ID_FILE`
/// when set so tests can verify `live_start_max_task_id` is read after a wait.
/// When `PHASE_QUEUE_RUN_CHECK_EXE` is set, `todo verify --wave` runs that
/// executable's `busy_mem_check_helper` as a real task check child process.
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
        Some("verify") if args.iter().any(|arg| arg == "--retry-given-back") => {
            "{\"checked\": 0, \"passed\": [], \"failed\": [], \"given_back\": []}".to_owned()
        }
        Some("verify") if args.iter().any(|arg| arg == "--wave") => {
            if let Some(exe) = std::env::var_os("PHASE_QUEUE_RUN_CHECK_EXE") {
                let status = std::process::Command::new(exe)
                    .args(["--exact", "busy_mem_check_helper", "--nocapture"])
                    .env("PHASE_QUEUE_RUN_BUSY_MEM", "1")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .expect("spawn busy_mem_check_helper");
                assert!(status.success(), "busy_mem_check_helper failed: {status:?}");
                "{\"checked\": 1, \"passed\": [\"T-001\"], \"failed\": [], \"given_back\": []}"
                    .to_owned()
            } else {
                "{\"checked\": 0, \"passed\": [], \"failed\": [], \"given_back\": []}".to_owned()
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
/// The second run of failed steps (DEC-075) has marks of its own and passes.
#[test]
fn helper_process() {
    use std::io::Write;

    let Some(marks) = std::env::var_os(MARKS_ENV).map(PathBuf::from) else {
        return;
    };
    if std::env::var_os("PHASE_RETRY_ALONE").is_some() {
        fs::write(marks.join("retry_start"), "").unwrap();
        wait_until("the release", || marks.join("retry_release").exists());
        println!("\nPHASE-STEP helper ok 0.1");
        return;
    }
    fs::write(marks.join("start"), priority_class().to_string()).unwrap();
    wait_until("the release", || marks.join("release").exists());
    fs::write(marks.join("end"), "").unwrap();
    if marks.join("fail").exists() {
        println!("\nPHASE-STEP helper failed 0.1");
        let _ = std::io::stdout().flush();
        std::process::exit(1);
    }
    println!("\nPHASE-STEP helper ok 0.1");
}

/// Not a test by itself: task check child spawned by `FAKE_TOOL` to keep a core
/// busy for one CPU second and hold 200 MiB of committed memory.
#[test]
fn busy_mem_check_helper() {
    if std::env::var_os(BUSY_MEM_ENV).is_none() {
        return;
    }
    let mut mem = vec![1u8; CHECK_MEMORY_BYTES];
    std::hint::black_box(&mut mem);
    burn_one_cpu_second();
    assert_eq!(mem[0], 1);
    assert_eq!(mem[CHECK_MEMORY_BYTES - 1], 1);
}

#[cfg(windows)]
fn burn_one_cpu_second() {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    let own_cpu_ms = || {
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut create, mut exit, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: GetCurrentProcess is valid and all pointers refer to local FILETIMEs.
        let ok = unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut create,
                &mut exit,
                &mut kernel,
                &mut user,
            )
        };
        assert_ne!(ok, 0, "GetProcessTimes failed");
        let to_u64 =
            |ft: FILETIME| (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
        to_u64(kernel).saturating_add(to_u64(user)) / 10_000
    };

    let start = own_cpu_ms();
    let mut acc = 0u64;
    while own_cpu_ms().saturating_sub(start) < 1000 {
        for i in 0..100_000u64 {
            acc = acc.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(i);
        }
        std::hint::black_box(acc);
    }
}

#[cfg(not(windows))]
fn burn_one_cpu_second() {
    let start = Instant::now();
    let mut acc = 0u64;
    while start.elapsed() < Duration::from_secs(1) {
        for i in 0..100_000u64 {
            acc = acc.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(i);
        }
        std::hint::black_box(acc);
    }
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

    fn clear_test_stamp(&self) {
        let entry = JournalEntry::new("test", "clear_test_stamp", json!({}));
        self.store()
            .mutate_locked_with_journal(entry, |state| {
                state.test_stamp = None;
                Ok(())
            })
            .unwrap();
    }

    fn set_open_at_start(&self, ids: &[&str]) {
        let entry = JournalEntry::new("test", "set_open_at_start", json!({ "ids": ids }));
        self.store()
            .mutate_locked_with_journal(entry, |state| {
                state.open_at_start = ids.iter().map(|id| (*id).to_owned()).collect();
                Ok(())
            })
            .unwrap();
    }

    fn seed_run(&self, action: &str, outcome: &str, duration_ms: u64, peak_memory_bytes: u64) {
        let entry = JournalEntry::new(
            "orchestrator",
            action,
            json!({
                "outcome": outcome,
                "duration_ms": duration_ms,
                "peak_memory_bytes": peak_memory_bytes,
            }),
        );
        self.store()
            .mutate_locked_with_journal(entry, |_| Ok(()))
            .unwrap();
    }

    fn fail_on_release(&self) {
        fs::write(self.mark("fail"), "").unwrap();
    }

    /// Lets the failed steps run once more, alone, and drops the stamp of the setup.
    fn retry_failed_alone(&self) {
        let toml = fs::read_to_string(self.repo.root().join("phase.toml")).unwrap();
        let toml = format!("retry_failed_alone = true\n{toml}");
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
        self.clear_test_stamp();
    }

    fn release_retry(&self) {
        fs::write(self.mark("retry_release"), "").unwrap();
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
            .env_remove("PHASE_RETRY_ALONE")
            .env_remove(CHECK_EXE_ENV)
            .env_remove(BUSY_MEM_ENV)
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
        (PhaseKind::Test, &["test-changed", "--all", "--no-wait"]),
        (PhaseKind::LiveTest, &["run", "live-check", "--no-wait"]),
        (PhaseKind::Build, &["advance", "--no-wait"]),
        (PhaseKind::Done, &["run", "test", "--no-wait"]),
        (PhaseKind::Off, &["run", "build", "--no-wait"]),
        (PhaseKind::Done, &["run", "live-check", "--no-wait"]),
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

#[cfg(windows)]
#[test]
fn a_test_run_with_a_busy_200mb_task_check_records_its_usage() {
    let queue = TempDir::new().unwrap();
    let project = Project::named_with_cmd("checked", PhaseKind::Test, "exit 0");
    project.set_open_at_start(&["T-001"]);

    let mut cmd = project.command(queue.path(), &["run", "test", "--json"]);
    cmd.env(CHECK_EXE_ENV, std::env::current_exe().unwrap());
    let output = cmd.output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "status={:?}\nstdout={stdout}\nstderr={stderr}",
        output.status
    );
    assert_eq!(stdout.lines().count(), 1, "{stdout}");

    let body: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(body["ok"], true, "{body}");
    assert_eq!(body["data"]["deferred_checks"]["checked"], 1, "{body}");
    assert_eq!(body["data"]["shared_with"], json!([]), "{body}");

    let details = project.last_details("run_test");
    for (label, value) in [("json", &body["data"]), ("journal", &details)] {
        let cpu_ms = value["cpu_ms"]
            .as_u64()
            .unwrap_or_else(|| panic!("{label} missing cpu_ms: {value}"));
        let peak = value["peak_memory_bytes"]
            .as_u64()
            .unwrap_or_else(|| panic!("{label} missing peak_memory_bytes: {value}"));
        assert!(
            cpu_ms >= 950,
            "{label}: expected cpu_ms >= 950 from task check, got {cpu_ms} ({value})"
        );
        assert!(
            peak >= CHECK_MEMORY_BYTES as u64,
            "{label}: expected peak_memory_bytes >= {CHECK_MEMORY_BYTES}, got {peak} ({value})"
        );
    }
}

#[test]
fn take_turn_passes_expected_peak_bytes_from_last_passed_run() {
    let queue = TempDir::new().unwrap();
    let project = Project::named("needs", PhaseKind::Test);
    project.seed_run("run_test", "pass", 4_000, 512_000_000);
    project.seed_run("run_test", "fail", 100, 100_000_000);
    project.seed_run("run_build", "pass", 9_000, 999_000_000);

    let test_run = project.spawn(queue.path(), &["run", "test"]);
    project.wait_for_start();
    let holder = Queue::at(queue.path())
        .snapshot()
        .compute
        .holder
        .expect("test holder");
    assert_eq!(holder.expected_ms, Some(4_000));
    assert_eq!(holder.expected_peak_bytes, Some(512_000_000));
    project.release();
    test_run.succeed();

    project.set_phase(PhaseKind::Build);
    project.reset_marks();
    let build_run = project.spawn(queue.path(), &["run", "build"]);
    project.wait_for_start();
    let holder = Queue::at(queue.path())
        .snapshot()
        .compute
        .holder
        .expect("build holder");
    assert_eq!(holder.expected_ms, Some(9_000));
    assert_eq!(holder.expected_peak_bytes, Some(999_000_000));
    project.release();
    build_run.succeed();
}

#[test]
fn baseline_always_runs_alone_and_refuses_neighbours() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::Test);
    let beta = Project::named("beta", PhaseKind::Code);
    let gamma = Project::named("gamma", PhaseKind::Test);

    // Part A: baseline waits behind an active test with WaitReason::Alone.
    let alpha_run = alpha.spawn(queue.path(), &["run", "test"]);
    alpha.wait_for_start();
    let beta_run = beta.spawn_live(queue.path(), &["baseline"]);
    beta_run.wait_for_stdout("baseline alone wait reason", |line| {
        line.contains("Waiting for alpha (test, running ")
            && line.contains("Waiting because one of the runs must run alone.")
    });
    assert!(!beta.has("start"));

    alpha.release();
    alpha_run.succeed();
    beta.wait_for_start();

    // Part B: while baseline holds seat 1, it marks alone=true and blocks neighbours.
    let holder = Queue::at(queue.path())
        .snapshot()
        .compute
        .holder
        .expect("baseline holder");
    assert_eq!(holder.project, "beta");
    assert_eq!(holder.target, Target::Baseline);
    assert!(holder.alone);

    let gamma_run = gamma.spawn_live(queue.path(), &["run", "test"]);
    gamma_run.wait_for_stdout("gamma alone wait reason", |line| {
        line.contains("Waiting for beta (baseline, running ")
            && line.contains("Waiting because one of the runs must run alone.")
    });
    assert!(!gamma.has("start"));

    beta.release();
    beta_run.succeed();
    gamma.release();
    gamma_run.succeed();
    assert_eq!(gamma.last_details("run_test")["shared_with"], json!([]));
}

#[cfg(windows)]
#[test]
fn shared_failure_prints_hint_records_both_sides_and_alone_blocks_sharing() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::Build);
    let beta = Project::named("beta", PhaseKind::Test);
    let gamma = Project::named("gamma", PhaseKind::Test);
    let delta = Project::named("delta", PhaseKind::Test);

    // Seed small peak memory so the PC has plenty of memory room to share.
    alpha.seed_run("run_build", "pass", 60_000, 1_000_000);
    beta.seed_run("run_test", "pass", 60_000, 1_000_000);
    gamma.seed_run("run_test", "pass", 60_000, 1_000_000);
    delta.seed_run("run_test", "pass", 60_000, 1_000_000);
    beta.clear_test_stamp();
    gamma.clear_test_stamp();
    beta.fail_on_release();
    gamma.fail_on_release();

    // 1. Alpha starts a build in seat 1; beta (failing test) starts beside it
    // after the 15-second CPU measurement window.
    let alpha_run = alpha.spawn_live(queue.path(), &["run", "build", "--json"]);
    alpha.wait_for_start();

    let beta_run = beta.spawn_live(queue.path(), &["run", "test"]);
    beta_run.wait_for_stdout("beta measuring wait reason", |line| {
        line.contains("Waiting for alpha (build, running ")
            && line.contains("Waiting because the CPU use is still being measured.")
    });
    beta_run.wait_for_stdout("beta running beside alpha", |line| {
        line == "Running beside alpha (build)."
    });
    beta.wait_for_start();
    assert!(!alpha.has("end"), "alpha must still be running beside beta");
    assert_eq!(Queue::at(queue.path()).snapshot().compute.holders.len(), 2);

    // Beta fails while shared: prints neighbour hint and puts --alone in Next.
    beta.release();
    let (beta_out, beta_err) = beta_run.fail_with(EXIT_REFUSED);
    assert!(
        beta_out.contains("Running beside alpha (build)."),
        "{beta_out}"
    );
    assert!(
        beta_err.contains(
            "alpha (build) ran beside this test. If the failure looks like a timeout, repeat it with: phase run test --alone."
        ),
        "{beta_err}"
    );
    assert!(
        beta_err.contains("  - phase run test --alone"),
        "{beta_err}"
    );
    assert!(
        beta.state().test_stamp.is_none(),
        "a failed shared test must not stamp HEAD"
    );
    assert_eq!(
        beta.last_details("run_test")["shared_with"],
        json!([{ "project": "alpha", "target": "build" }])
    );

    // 2. Gamma runs with --alone while alpha is still running (> 15 s old):
    // it must wait with WaitReason::Alone and never share with alpha.
    let gamma_run = gamma.spawn_live(queue.path(), &["run", "test", "--alone"]);
    gamma_run.wait_for_stdout("gamma alone wait reason", |line| {
        line.contains("Waiting for alpha (build, running ")
            && line.contains("Waiting because one of the runs must run alone.")
    });
    thread::sleep(Duration::from_millis(500));
    assert!(!gamma.has("start"), "--alone must wait for active run");

    // 3. Alpha ends: its JSON and journal record beta (the later neighbour),
    // and not gamma.
    alpha.release();
    let (alpha_out, _alpha_err) = alpha_run.succeed();
    assert_eq!(alpha_out.lines().count(), 1, "{alpha_out}");
    let alpha_body: Value = serde_json::from_str(&alpha_out).unwrap();
    assert_eq!(
        alpha_body["data"]["shared_with"],
        json!([{ "project": "beta", "target": "test" }])
    );
    assert_eq!(
        alpha.last_details("run_build")["shared_with"],
        json!([{ "project": "beta", "target": "test" }])
    );

    // 4. Gamma (--alone) now holds seat 1 and keeps the other seats closed for delta.
    gamma.wait_for_start();
    assert!(
        Queue::at(queue.path())
            .snapshot()
            .compute
            .holder
            .expect("gamma holder")
            .alone
    );
    let delta_run = delta.spawn_live(queue.path(), &["run", "test", "--json"]);
    delta_run.wait_for_stderr("delta waits for --alone", |line| {
        line.contains("Waiting for gamma (test, running ")
            && line.contains("Waiting because one of the runs must run alone.")
    });
    thread::sleep(Duration::from_millis(500));
    assert!(!delta.has("start"), "--alone must let nobody in");

    // Gamma fails alone: no shared-failure hint and empty shared_with.
    gamma.release();
    let (gamma_out, gamma_err) = gamma_run.fail_with(EXIT_REFUSED);
    assert!(!gamma_out.contains("Running beside"), "{gamma_out}");
    assert!(!gamma_err.contains("ran beside this test"), "{gamma_err}");
    assert!(!gamma_err.contains("phase run test --alone"), "{gamma_err}");
    assert_eq!(gamma.last_details("run_test")["shared_with"], json!([]));

    // Delta runs alone after gamma ends and passes with empty shared_with.
    delta.release();
    let (delta_out, delta_err) = delta_run.succeed();
    assert!(!delta_err.contains("Running beside"), "{delta_err}");
    let delta_body: Value = serde_json::from_str(&delta_out).unwrap();
    assert_eq!(delta_body["data"]["shared_with"], json!([]));
    assert_eq!(delta.last_details("run_test")["shared_with"], json!([]));
}

#[cfg(windows)]
#[test]
fn shared_passing_test_has_no_hint_and_shared_json_failure_sets_next() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::Test);
    let beta = Project::named("beta", PhaseKind::Test);

    alpha.seed_run("run_test", "pass", 60_000, 1_000_000);
    beta.seed_run("run_test", "pass", 60_000, 1_000_000);
    beta.clear_test_stamp();
    beta.fail_on_release();

    let alpha_run = alpha.spawn_live(queue.path(), &["run", "test", "--json"]);
    alpha.wait_for_start();

    let beta_run = beta.spawn_live(queue.path(), &["run", "test", "--json"]);
    beta_run.wait_for_stderr("beta running beside alpha", |line| {
        line == "Running beside alpha (test)."
    });
    beta.wait_for_start();
    assert!(!alpha.has("end"), "alpha must still be running beside beta");

    beta.release();
    let (beta_out, beta_err) = beta_run.fail_with(EXIT_REFUSED);
    assert!(
        beta_err.contains("Running beside alpha (test)."),
        "{beta_err}"
    );
    assert_eq!(beta_out.lines().count(), 1, "{beta_out}");
    let beta_body: Value = serde_json::from_str(&beta_out).unwrap();
    assert_eq!(beta_body["ok"], false, "{beta_body}");
    assert!(
        beta_body["error"]["hint"]
            .as_str()
            .is_some_and(|hint| hint.contains(
                "alpha (test) ran beside this test. If the failure looks like a timeout, repeat it with: phase run test --alone."
            )),
        "{beta_body}"
    );
    assert!(
        beta_body["next"]
            .as_array()
            .is_some_and(|next| next.iter().any(|item| item == "phase run test --alone")),
        "{beta_body}"
    );
    assert_eq!(
        beta.last_details("run_test")["shared_with"],
        json!([{ "project": "alpha", "target": "test" }])
    );

    // Alpha passes after sharing with beta: records shared_with and prints no failure hint.
    alpha.release();
    let (alpha_out, alpha_err) = alpha_run.succeed();
    assert_eq!(alpha_out.lines().count(), 1, "{alpha_out}");
    let alpha_body: Value = serde_json::from_str(&alpha_out).unwrap();
    assert_eq!(alpha_body["ok"], true, "{alpha_body}");
    assert_eq!(
        alpha_body["data"]["shared_with"],
        json!([{ "project": "beta", "target": "test" }])
    );
    assert!(!alpha_out.contains("ran beside this test"), "{alpha_out}");
    assert!(!alpha_err.contains("ran beside this test"), "{alpha_err}");
    assert!(!alpha_out.contains("phase run test --alone"), "{alpha_out}");
    assert!(!alpha_err.contains("phase run test --alone"), "{alpha_err}");
    assert_eq!(
        alpha.last_details("run_test")["shared_with"],
        json!([{ "project": "beta", "target": "test" }])
    );
}

#[test]
fn a_direct_test_changed_takes_the_peak_of_the_last_selected_test_run() {
    let project = Project::named("needs", PhaseKind::Test);
    let needs = || last_run_needs(&project.store(), Target::TestChanged);
    let record = |action: &str, details: Value| {
        let entry = JournalEntry::new("orchestrator", action, details);
        project
            .store()
            .mutate_locked_with_journal(entry, |_| Ok(()))
            .unwrap();
    };
    let run = |peak: u64| {
        json!({
            "outcome": "pass",
            "duration_ms": 4_000,
            "peak_memory_bytes": peak,
            "selection": {},
        })
    };

    project.seed_run("run_test", "pass", 4_000, 111);
    assert_eq!(needs(), (None, None), "a run without a selection");

    record("run_test", run(222));
    assert_eq!(needs(), (None, Some(222)));

    let mut plain = run(333);
    plain["target"] = json!("test");
    record("plain_run", plain);
    project.seed_run("run_test", "pass", 4_000, 444);
    assert_eq!(needs(), (None, Some(333)));
}

#[cfg(windows)]
#[test]
fn three_runs_share_the_pc_and_alone_and_baseline_wait_for_all() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::Test);
    let beta = Project::named("beta", PhaseKind::Test);
    let gamma = Project::named("gamma", PhaseKind::Test);
    let delta = Project::named("delta", PhaseKind::Test);
    let epsilon = Project::named("epsilon", PhaseKind::Code);
    for project in [&alpha, &beta, &gamma] {
        project.seed_run("run_test", "pass", 60_000, 1_000_000);
    }
    gamma.clear_test_stamp();
    gamma.fail_on_release();

    let alpha_run = alpha.spawn_live(queue.path(), &["run", "test"]);
    alpha.wait_for_start();
    let beta_run = beta.spawn_live(queue.path(), &["run", "test"]);
    beta.wait_for_start();
    let gamma_run = gamma.spawn_live(queue.path(), &["run", "test"]);
    gamma.wait_for_start();
    assert!(!alpha.has("end") && !beta.has("end"));
    assert_eq!(Queue::at(queue.path()).snapshot().compute.holders.len(), 3);

    let delta_run = delta.spawn_live(queue.path(), &["run", "test", "--alone"]);
    delta_run.wait_for_stdout("delta alone wait reason", |line| {
        line.contains("Waiting because one of the runs must run alone.")
    });
    let baseline_run = epsilon.spawn_live(queue.path(), &["baseline"]);
    wait_for_queue(queue.path(), "--alone and baseline in line", |s| {
        s.compute.waiting.len() == 2
    });

    gamma.release();
    let (_, gamma_err) = gamma_run.fail_with(EXIT_REFUSED);
    assert!(
        gamma_err.contains(
            "alpha (test), beta (test) ran beside this test. If the failure looks like a timeout, repeat it with: phase run test --alone."
        ),
        "{gamma_err}"
    );
    assert!(
        gamma_err.contains("  - phase run test --alone"),
        "{gamma_err}"
    );
    alpha.release();
    alpha_run.succeed();
    assert!(!delta.has("start"), "--alone must wait for beta");
    assert!(!epsilon.has("start"));

    beta.release();
    beta_run.succeed();
    delta.wait_for_start();
    assert!(!epsilon.has("start"), "baseline must wait for delta");
    delta.release();
    delta_run.succeed();
    epsilon.wait_for_start();
    epsilon.release();
    baseline_run.succeed();

    for (project, neighbours) in [
        (&alpha, ["beta", "gamma"]),
        (&beta, ["alpha", "gamma"]),
        (&gamma, ["alpha", "beta"]),
    ] {
        assert_eq!(
            project.last_details("run_test")["shared_with"],
            json!(neighbours.map(|name| json!({ "project": name, "target": "test" })))
        );
    }
    assert_eq!(delta.last_details("run_test")["shared_with"], json!([]));
}

#[test]
fn a_plain_live_check_holds_the_live_lane_but_claims_no_screen() {
    let queue = TempDir::new().unwrap();
    let project = Project::new(PhaseKind::Done);
    let run = project.spawn(queue.path(), &["run", "live-check"]);
    project.wait_for_start();
    let live = Queue::at(queue.path()).snapshot().live;
    assert_eq!(live.holders.len(), 1);
    assert_eq!(live.claim, None);

    project.release();
    run.succeed();
    let live = Queue::at(queue.path()).snapshot().live;
    assert!(live.holders.is_empty());
    assert_eq!(live.claim, None);
    let details = project.last_details("plain_run");
    assert_eq!(details["target"], "live-check");
    assert_eq!(details["outcome"], "pass");
    assert_eq!(project.phase(), PhaseKind::Done);
}

#[test]
fn a_plain_test_records_its_neighbour_and_usage_and_alone_waits() {
    let queue = TempDir::new().unwrap();
    let first = Project::named("first", PhaseKind::Done);
    let first_run = first.spawn(queue.path(), &["run", "test", "--alone"]);
    first.wait_for_start();

    let second = Project::named("second", PhaseKind::Off);
    let second_run = second.spawn(queue.path(), &["run", "test"]);
    wait_for_queue(queue.path(), "the second run", |s| {
        s.compute.waiting.len() == 1
    });
    assert!(!second.has("start"));

    second.release();
    first.release();
    first_run.succeed();
    second_run.succeed();
    for project in [&first, &second] {
        let details = project.last_details("plain_run");
        assert_eq!(details["target"], "test");
        assert_eq!(details["shared_with"], json!([]));
        #[cfg(windows)]
        {
            assert!(details["cpu_ms"].is_u64(), "{details}");
            assert!(details["peak_memory_bytes"].is_u64(), "{details}");
        }
        assert!(project.state().after_cycle.test.is_some());
    }
}

#[test]
fn a_cycle_that_starts_during_a_plain_run_does_not_get_its_result() {
    let queue = TempDir::new().unwrap();
    // The cycle starts while the command runs: the run is only in the journal.
    let project = Project::new(PhaseKind::Done);
    let run = project.spawn(queue.path(), &["run", "build"]);
    project.wait_for_start();
    project.set_phase(PhaseKind::Code);

    // The cycle starts while the plain run waits: it does not run at all.
    let waiting = Project::new(PhaseKind::Done);
    let waiting_run = waiting.spawn(queue.path(), &["run", "test", "--alone"]);
    wait_for_queue(queue.path(), "the waiting run", |s| {
        s.compute.waiting.len() == 1
    });
    waiting.set_phase(PhaseKind::Code);

    project.release();
    let text = run.succeed();
    assert!(text.contains("only in the journal"), "{text}");
    assert_eq!(project.last_details("plain_run")["target"], "build");
    assert!(project.state().after_cycle.is_empty());
    assert_eq!(project.phase(), PhaseKind::Code);

    let text = waiting_run.fail_with(EXIT_REFUSED);
    assert!(text.contains("in phase CODE"), "{text}");
    assert!(!waiting.has("start"));
    integrity::verify(&project.store()).unwrap();
}

/// Runs a failing test of `alpha` while `beta` waits in line. The failed step of
/// `alpha` then waits for `beta`; `during_wait` runs in that wait. Returns the
/// ended run of `alpha`.
fn retry_behind_beta(alpha: &Project, during_wait: impl FnOnce()) -> (ExitStatus, String, String) {
    let queue = TempDir::new().unwrap();
    let beta = Project::named("beta", PhaseKind::Test);
    alpha.retry_failed_alone();
    alpha.fail_on_release();

    let alpha_run = alpha.spawn_live(queue.path(), &["run", "test", "--json"]);
    alpha.wait_for_start();
    let beta_run = beta.spawn(queue.path(), &["run", "test"]);
    wait_for_queue(queue.path(), "beta in line", |s| {
        s.compute.waiting.len() == 1
    });

    // Alpha gives its seat back, or beta could not start.
    alpha.release();
    beta.wait_for_start();
    wait_for_queue(queue.path(), "the second run in line", |s| {
        let holder = s.compute.holder.as_ref();
        holder.is_some_and(|entry| entry.project == "beta")
            && s.compute
                .waiting
                .first()
                .is_some_and(|entry| entry.project == "alpha" && entry.alone)
    });
    during_wait();
    assert!(!alpha.has("retry_start"), "alpha must wait for beta");

    alpha.release_retry();
    beta.release();
    beta_run.succeed();
    alpha_run.finish()
}

#[test]
fn a_second_run_gives_its_seat_back_and_waits_in_line() {
    let alpha = Project::named("alpha", PhaseKind::Test);
    let (status, stdout, stderr) = retry_behind_beta(&alpha, || {});
    assert!(status.success(), "{stdout}{stderr}");

    let body: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(body["data"]["passed_only_alone"], json!(["helper"]));
    assert!(alpha.state().test_stamp.is_some());
    assert!(
        stderr.contains("1 failed step runs once more, alone: helper"),
        "{stderr}"
    );
    assert!(stderr.contains("Your turn after "), "{stderr}");

    let details = alpha.last_details("run_test");
    let waited = details["retry_alone"]["waited_ms"].as_u64();
    assert!(waited > Some(0), "{details}");
    assert_eq!(details["waited_ms"].as_u64(), waited);
    // One Job Object measures both runs.
    #[cfg(windows)]
    assert!(details["cpu_ms"].is_u64(), "{details}");
    integrity::verify(&alpha.store()).unwrap();
}

#[test]
fn a_file_or_phase_changed_during_the_wait_stops_the_second_run() {
    let edited = Project::named("alpha", PhaseKind::Test);
    edited.commit_change("app.txt", "one\n", "add app.txt");
    let edit = || fs::write(edited.repo.root().join("app.txt"), "two\n").unwrap();
    let returned = Project::named("alpha", PhaseKind::Test);
    let go_back = || returned.set_phase(PhaseKind::Code);

    let edited_run = retry_behind_beta(&edited, edit);
    let returned_run = retry_behind_beta(&returned, go_back);

    for (project, (status, stdout, stderr), reason) in [
        (&edited, edited_run, "since the first run started: app.txt"),
        (
            &returned,
            returned_run,
            "the cycle or its accepted phase.toml",
        ),
    ] {
        assert_eq!(status.code(), Some(EXIT_REFUSED), "{stdout}{stderr}");
        let body: Value = serde_json::from_str(&stdout).unwrap();
        let message = body["error"]["message"].as_str().unwrap();
        assert!(message.contains(reason), "{message}");
        assert!(!project.has("retry_start"), "{message}");
        let details = project.last_details("run_test");
        assert_eq!(details["outcome"], "fail");
        assert_eq!(details["passed_only_alone"], json!([]));
    }
    assert!(edited.state().test_stamp.is_none());
}

#[test]
fn a_second_run_that_calls_phase_does_not_wait_for_itself() {
    let queue = TempDir::new().unwrap();
    let phase = env!("CARGO_BIN_EXE_phase");
    let cmd = if cfg!(windows) {
        format!(
            "\"{phase}\" test-changed && (if defined PHASE_RETRY_ALONE (echo PHASE-STEP own ok 1) else (echo PHASE-STEP own failed 1& exit 1))"
        )
    } else {
        format!(
            "\"{phase}\" test-changed && if [ -n \"$PHASE_RETRY_ALONE\" ]; then echo PHASE-STEP own ok 1; else echo PHASE-STEP own failed 1; exit 1; fi"
        )
    };
    let project = Project::with_cmd(PhaseKind::Test, &cmd);
    project.retry_failed_alone();

    let text = project.spawn(queue.path(), &["run", "test"]).succeed();

    assert!(text.contains("No test units found."), "{text}");
    assert!(!text.contains("Waiting for"), "{text}");
    assert!(text.contains("Passed only when alone: own"), "{text}");
}

#[cfg(windows)]
#[test]
fn two_neighbours_that_both_retry_alone_both_finish() {
    let queue = TempDir::new().unwrap();
    let alpha = Project::named("alpha", PhaseKind::Test);
    let beta = Project::named("beta", PhaseKind::Test);
    for project in [&alpha, &beta] {
        project.seed_run("run_test", "pass", 60_000, 1_000_000);
        project.retry_failed_alone();
        project.fail_on_release();
    }

    let alpha_run = alpha.spawn_live(queue.path(), &["run", "test"]);
    alpha.wait_for_start();
    let beta_run = beta.spawn_live(queue.path(), &["run", "test"]);
    beta.wait_for_start();
    assert_eq!(Queue::at(queue.path()).snapshot().compute.holders.len(), 2);

    // Both fail at the same time, and both want to be alone.
    alpha.release();
    beta.release();
    wait_until("one second run", || {
        alpha.has("retry_start") || beta.has("retry_start")
    });
    wait_for_queue(queue.path(), "the other one in line", |s| {
        s.compute.holders.len() == 1
            && s.compute.holders[0].alone
            && s.compute.waiting.len() == 1
            && s.compute.waiting[0].alone
    });
    assert_ne!(alpha.has("retry_start"), beta.has("retry_start"));

    alpha.release_retry();
    beta.release_retry();
    alpha_run.succeed();
    beta_run.succeed();
    for (project, neighbour) in [(&alpha, "beta"), (&beta, "alpha")] {
        let details = project.last_details("run_test");
        assert_eq!(details["outcome"], "pass", "{details}");
        assert_eq!(details["passed_only_alone"], json!(["helper"]));
        // The neighbour of the first run stays in the record.
        assert_eq!(
            details["shared_with"],
            json!([{ "project": neighbour, "target": "test" }])
        );
        assert!(project.state().test_stamp.is_some());
    }
}
