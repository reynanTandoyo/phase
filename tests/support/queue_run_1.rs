//! Shared helpers of the `queue_run_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use super::support2::*;
use phase::accepted;
use phase::config::AgentSpec;
use phase::git::Repo;
use phase::state::{CycleState, JournalEntry, PhaseKind, Stamp, StampOutcome, StateStore};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

#[path = "queue_run_helpers.rs"]
mod helpers;

/// The folder where `helper_process` puts its marks.
pub const MARKS_ENV: &str = "PHASE_QUEUE_RUN_TEST_MARKS";

/// Optional file containing the highest todo task ID for `FAKE_TOOL`.
pub const MAX_TASK_ID_ENV: &str = "PHASE_QUEUE_RUN_MAX_TASK_ID_FILE";

/// Executable that `FAKE_TOOL` runs during `todo verify --wave`, when set.
pub const CHECK_EXE_ENV: &str = "PHASE_QUEUE_RUN_CHECK_EXE";

/// Triggers `busy_mem_check_helper` when set.
pub const BUSY_MEM_ENV: &str = "PHASE_QUEUE_RUN_BUSY_MEM";

/// Memory allocated by `busy_mem_check_helper` (200 MiB).
pub const CHECK_MEMORY_BYTES: usize = 200 * 1024 * 1024;

/// Only a hanging run gets here: generous, because the PC may be busy.
pub const DEADLINE: Duration = Duration::from_secs(300);

/// Claude guard hook installed in each fixture so `phase advance` gates pass.
pub const CLAUDE_HOOK: &str = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"phase guard"}]}]}}"#;

/// Hint printed once when a wait is caused by another project's screen claim.
pub const FREE_SCREEN_HINT: &str =
    "Free the screen with: phase queue free-screen --reason \"<why>\"";

/// Stands in for `todo` and `dossier`, which phase needs in every repository:
/// ready, and without any open task. Reads `PHASE_QUEUE_RUN_MAX_TASK_ID_FILE`
/// when set so tests can verify `live_start_max_task_id` is read after a wait.
/// When `PHASE_QUEUE_RUN_CHECK_EXE` is set, `todo verify --wave` runs that
/// executable's `busy_mem_check_helper` as a real task check child process.
pub const FAKE_TOOL: &str = r#"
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
                    .args(["--exact", "support1::helpers::busy_mem_check_helper"])
                    .args(["--ignored", "--nocapture"])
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
pub fn fake_tools() -> &'static Path {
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

pub fn wait_until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < DEADLINE, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

pub fn helper_cmd() -> String {
    let exe = std::env::current_exe().unwrap();
    format!(
        "\"{}\" --exact {} --ignored --nocapture",
        exe.to_str().unwrap(),
        helpers::helper_name("helper_process")
    )
}

pub fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

/// A repository in the middle of a cycle, with its marks beside it.
pub struct Project {
    pub dir: TempDir,
    pub repo: Repo,
    pub cycle_id: String,
    pub agent_levels: BTreeMap<u8, Vec<AgentSpec>>,
}

impl Project {
    /// `phase` with fresh stamps, so every run of that phase is allowed.
    pub fn new(phase: PhaseKind) -> Self {
        Self::named("project", phase)
    }

    pub fn named(name: &str, phase: PhaseKind) -> Self {
        Self::named_with_cmd(name, phase, &helper_cmd())
    }

    pub fn with_cmd(phase: PhaseKind, cmd: &str) -> Self {
        Self::named_with_cmd("project", phase, cmd)
    }

    pub fn named_with_cmd(name: &str, phase: PhaseKind, cmd: &str) -> Self {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join(name);
        fs::create_dir(&root).unwrap();
        fs::create_dir(dir.path().join("marks")).unwrap();
        fs::write(dir.path().join("free_pc"), "").unwrap();
        new_repo(
            &root,
            &[
                ("user.email", "test@example.com"),
                ("user.name", "Test User"),
            ],
        );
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

    pub fn store(&self) -> StateStore {
        StateStore::from_repo(&self.repo)
    }

    pub fn state(&self) -> CycleState {
        self.store().read_unlocked().unwrap()
    }

    pub fn phase(&self) -> PhaseKind {
        self.state().phase
    }

    pub fn set_phase(&self, phase: PhaseKind) {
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

    pub fn clear_build_stamp(&self) {
        let entry = JournalEntry::new("test", "clear_build_stamp", json!({}));
        self.store()
            .mutate_locked_with_journal(entry, |state| {
                state.build_stamp = None;
                Ok(())
            })
            .unwrap();
    }

    pub fn clear_test_stamp(&self) {
        let entry = JournalEntry::new("test", "clear_test_stamp", json!({}));
        self.store()
            .mutate_locked_with_journal(entry, |state| {
                state.test_stamp = None;
                Ok(())
            })
            .unwrap();
    }

    pub fn set_open_at_start(&self, ids: &[&str]) {
        let entry = JournalEntry::new("test", "set_open_at_start", json!({ "ids": ids }));
        self.store()
            .mutate_locked_with_journal(entry, |state| {
                state.open_at_start = ids.iter().map(|id| (*id).to_owned()).collect();
                Ok(())
            })
            .unwrap();
    }

    pub fn seed_run(&self, action: &str, outcome: &str, duration_ms: u64, peak_memory_bytes: u64) {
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

    pub fn fail_on_release(&self) {
        fs::write(self.mark("fail"), "").unwrap();
    }

    /// Lets the first repeat of the failed steps fail too.
    pub fn fail_in_place(&self) {
        fs::write(self.mark("fail_in_place"), "").unwrap();
    }

    /// Lets the failed steps run once more and drops the stamp of the setup.
    pub fn retry_failed_alone(&self) {
        let toml = fs::read_to_string(self.repo.root().join("phase.toml")).unwrap();
        let toml = format!("retry_failed_alone = true\n{toml}");
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
        self.clear_test_stamp();
    }

    pub fn release_retry(&self) {
        fs::write(self.mark("retry_release"), "").unwrap();
    }

    pub fn set_max_task_id(&self, max_id: u32) {
        fs::write(self.dir.path().join("max_task_id"), max_id.to_string()).unwrap();
    }

    pub fn commit_change(&self, rel: &str, content: &str, message: &str) {
        fs::write(self.repo.root().join(rel), content).unwrap();
        git(self.repo.root(), &["add", rel]);
        git(self.repo.root(), &["commit", "-q", "-m", message]);
    }

    pub fn mark(&self, name: &str) -> PathBuf {
        self.dir.path().join("marks").join(name)
    }

    pub fn has(&self, mark: &str) -> bool {
        self.mark(mark).exists()
    }

    pub fn reset_marks(&self) {
        for name in ["start", "release", "end"] {
            let _ = fs::remove_file(self.mark(name));
        }
    }

    /// While this file exists, the PC counts as free for the runs of this
    /// project. A new project has it.
    pub fn free_pc(&self) -> PathBuf {
        self.dir.path().join("free_pc")
    }

    pub fn release(&self) {
        fs::write(self.mark("release"), "").unwrap();
    }

    pub fn wait_for_start(&self) {
        wait_until("the command to start", || {
            fs::read_to_string(self.mark("start")).is_ok_and(|text| !text.is_empty())
        });
    }

    #[cfg(windows)]
    pub fn priority(&self) -> u32 {
        fs::read_to_string(self.mark("start"))
            .unwrap()
            .parse()
            .unwrap()
    }

    pub fn command(&self, queue: &Path, args: &[&str]) -> Command {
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
            .env("PHASE_QUEUE_TEST_FREE_PC", self.free_pc())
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

    pub fn spawn(&self, queue: &Path, args: &[&str]) -> Running {
        Running(Some(self.command(queue, args).spawn().unwrap()))
    }

    pub fn spawn_live(&self, queue: &Path, args: &[&str]) -> LiveChild {
        LiveChild::from_child(self.command(queue, args).spawn().unwrap())
    }

    /// A failed live check still ends `phase` with exit 0, so look at its record.
    pub fn assert_live_check_passed(&self) {
        let details = self.last_details("run_live_check");
        assert_eq!(details["exit_code"], 0, "{details}");
    }

    pub fn last_details(&self, action: &str) -> Value {
        let journal = self.store().read_journal().unwrap();
        let entry = journal.iter().rev().find(|entry| entry.action == action);
        entry.expect(action).details.clone()
    }
}

/// A running phase command whose stdout and stderr lines can be watched as
/// events instead of sleeping.
pub struct LiveChild {
    pub child: Option<Child>,
    pub stdout_lines: mpsc::Receiver<String>,
    pub stderr_lines: mpsc::Receiver<String>,
    pub stdout: Option<thread::JoinHandle<String>>,
    pub stderr: Option<thread::JoinHandle<String>>,
}

pub fn spawn_line_reader<R: Read + Send + 'static>(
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

pub fn wait_for_line(rx: &mpsc::Receiver<String>, what: &str, matches: impl Fn(&str) -> bool) {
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
