//! Runs the shell commands configured in `phase.toml` (DEC-011).
//!
//! Every command goes through one fixed shell per platform: `cmd /D /S /C`
//! on Windows, started with `CREATE_NO_WINDOW`, and `/bin/sh -c` on Unix.
//! A phase.toml author who needs PowerShell writes `pwsh -NoProfile -Command
//! ...` inside the command.
//!
//! The child's stdout and stderr are always read through pipes, so the
//! outcome carries both, decoded lossily so non-UTF-8 bytes never fail a run.
//! [`Echo`] chooses whether the output is also streamed live to the terminal.
//!
//! Process trees are contained by default. On Windows the shell is placed in a
//! Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`: when the shell exits,
//! or when `phase` itself dies, closing the job kills every process the command
//! left behind. On Unix the shell leads its own process group, which is killed
//! once the shell exits. Leftover background processes therefore cannot keep
//! the output pipes open or outlive the run.
//!
//! When [`RunOptions::keep_survivors`] is set (used by `phase run live-check`),
//! containment is skipped so processes started by `live_check_cmd` keep running
//! after the shell exits; stop them yourself (or in the next `live_check_cmd`).
//! Because a survivor may still hold stdout or stderr open, pipe readers are
//! waited on for at most two seconds after the shell exits and then detached.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::error::PhaseError;

/// Exit code `cmd.exe` reports when a command is not found.
#[cfg(windows)]
const NOT_FOUND_EXIT: i32 = 9009;
/// Exit code `sh` reports when a command is not found.
#[cfg(not(windows))]
const NOT_FOUND_EXIT: i32 = 127;

/// How long to wait for stdout/stderr readers to reach EOF after the shell
/// exits when [`RunOptions::keep_survivors`] is enabled.
const SURVIVOR_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

/// Where the child's output goes while it runs, in addition to being captured.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Echo {
    /// Capture only; nothing is printed.
    #[default]
    Silent,
    /// Stream the child's stdout to our stdout and its stderr to our stderr.
    Split,
    /// Stream both of the child's streams to our stderr, keeping our stdout
    /// free for machine-readable output such as `--json`.
    Stderr,
}

/// How to run one command.
#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    /// Working directory; the current directory when `None`.
    pub cwd: Option<PathBuf>,
    /// Whether to stream the output live while capturing it.
    pub echo: Echo,
    /// Extra environment variables, added to the inherited environment.
    pub env: Vec<(OsString, OsString)>,
    /// Inherited environment variables removed before `env` is applied.
    pub unset: Vec<OsString>,
    /// Keep processes the command started alive after the shell exits.
    ///
    /// When `false` (the default), the command's whole process tree is killed
    /// when the shell exits. When `true`, survivors are left running and pipe
    /// readers are waited on for at most two seconds after the shell exits.
    pub keep_survivors: bool,
}

impl RunOptions {
    /// Options that capture silently in the current directory.
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs the command in `cwd`.
    #[must_use]
    pub fn cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// Streams the output as chosen while still capturing it.
    #[must_use]
    pub fn echo(mut self, echo: Echo) -> Self {
        self.echo = echo;
        self
    }

    /// Sets one extra environment variable for the command.
    #[must_use]
    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Removes one inherited environment variable for the command.
    #[must_use]
    pub fn unset(mut self, key: impl Into<OsString>) -> Self {
        self.unset.push(key.into());
        self
    }

    /// Keeps processes the command started alive after the shell exits.
    #[must_use]
    pub fn keep_survivors(mut self, keep: bool) -> Self {
        self.keep_survivors = keep;
        self
    }
}

/// The result of a command that started and ran to completion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunOutcome {
    /// The shell's exit code. On Unix a command killed by signal `n`
    /// reports `128 + n`, as shells do.
    pub exit_code: i32,
    /// Everything the command wrote to stdout, decoded lossily as UTF-8.
    pub stdout: String,
    /// Everything the command wrote to stderr, decoded lossily as UTF-8.
    pub stderr: String,
    /// Wall-clock time from start until the output was fully read.
    pub duration_ms: u64,
}

impl RunOutcome {
    /// True when the command exited with code 0.
    pub fn success(&self) -> bool {
        self.exit_code == 0
    }

    /// True when the shell reported that the command does not exist: 127
    /// from `sh`; 9009 from `cmd.exe`, or exit 1 with cmd's "is not
    /// recognized as an internal or external command" message, which is
    /// what `cmd /D /S /C` reports on some Windows machines.
    pub fn command_not_found(&self) -> bool {
        if self.exit_code == NOT_FOUND_EXIT {
            return true;
        }
        cfg!(windows) && self.exit_code == 1 && cmd_reported_not_found(&self.stderr)
    }
}

/// The text `cmd.exe` prints for an unknown command, per display language.
const CMD_NOT_FOUND_MESSAGES: [&str; 2] = [
    "is not recognized as an internal or external command",
    "wird nicht als interner oder externer Befehl",
];

fn cmd_reported_not_found(stderr: &str) -> bool {
    CMD_NOT_FOUND_MESSAGES
        .iter()
        .any(|message| stderr.contains(message))
}

/// Runs `command` silently in the current directory and captures its output.
pub fn capture(command: &str) -> Result<RunOutcome, PhaseError> {
    run_shell(command, &RunOptions::default())
}

/// Runs `command` through the platform shell per DEC-011.
///
/// A non-zero exit, including a command the shell cannot find, is an `Ok`
/// outcome; check [`RunOutcome::success`]. An `Err` means the command could
/// not be run at all: it is empty, it spans several lines on Windows, or the
/// shell could not be started (for example a missing working directory).
pub fn run_shell(command: &str, options: &RunOptions) -> Result<RunOutcome, PhaseError> {
    validate(command)?;

    let mut cmd = shell_command(command);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = &options.cwd {
        cmd.current_dir(cwd);
    }
    for key in &options.unset {
        cmd.env_remove(key);
    }
    for (key, value) in &options.env {
        cmd.env(key, value);
    }

    let started = Instant::now();
    let mut child = cmd
        .spawn()
        .map_err(|err| spawn_error(command, options, &err))?;
    let tree = (!options.keep_survivors).then(|| ProcessTree::attach(&child));

    let (out_sink, err_sink) = match options.echo {
        Echo::Silent => (Sink::None, Sink::None),
        Echo::Split => (Sink::Stdout, Sink::Stderr),
        Echo::Stderr => (Sink::Stderr, Sink::Stderr),
    };
    let stdout_reader = child.stdout.take().map(|pipe| pump(pipe, out_sink));
    let stderr_reader = child.stderr.take().map(|pipe| pump(pipe, err_sink));

    let status = wait(&mut child);
    if let Some(tree) = tree {
        // Kill whatever the command left behind before draining the pipes, so a
        // background grandchild holding them open cannot hang the run.
        tree.kill();
    }
    let deadline = options
        .keep_survivors
        .then(|| Instant::now() + SURVIVOR_DRAIN_TIMEOUT);
    let stdout = collect(stdout_reader, deadline, command, "stdout");
    let stderr = collect(stderr_reader, deadline, command, "stderr");
    let status = status?;

    Ok(RunOutcome {
        exit_code: exit_code(status),
        stdout: String::from_utf8_lossy(&stdout?).into_owned(),
        stderr: String::from_utf8_lossy(&stderr?).into_owned(),
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    })
}

/// The shell command line used on this platform, for messages.
pub fn shell_display() -> &'static str {
    if cfg!(windows) {
        "cmd /D /S /C"
    } else {
        "/bin/sh -c"
    }
}

fn validate(command: &str) -> Result<(), PhaseError> {
    if command.trim().is_empty() {
        return Err(PhaseError::config_error("the command to run is empty")
            .with_hint("set the command in phase.toml"));
    }
    if cfg!(windows) && command.contains(['\r', '\n']) {
        return Err(PhaseError::config_error(format!(
            "the command `{}` spans several lines; cmd /C runs only the first",
            command.lines().next().unwrap_or_default()
        ))
        .with_hint("join the steps on one line with && or move them into a script"));
    }
    Ok(())
}

#[cfg(windows)]
fn shell_command(command: &str) -> Command {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    let shell = std::env::var_os("ComSpec")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| OsString::from("cmd.exe"));
    let mut cmd = Command::new(shell);
    // /D skips AutoRun hooks; /S strips exactly the outer quotes added here,
    // so the command reaches cmd.exe verbatim with its own quoting intact.
    cmd.args(["/D", "/S", "/C"])
        .raw_arg(format!("\"{command}\""))
        .creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(not(windows))]
fn shell_command(command: &str) -> Command {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c").arg(command);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // The shell leads a new process group so the whole tree can be killed.
        cmd.process_group(0);
    }
    cmd
}

fn spawn_error(command: &str, options: &RunOptions, err: &io::Error) -> PhaseError {
    let error = PhaseError::command_failed(format!(
        "could not start `{}` for `{command}`: {err}",
        shell_display()
    ));
    match &options.cwd {
        Some(cwd) if !cwd.is_dir() => error.with_hint(format!(
            "the working directory {} does not exist",
            cwd.display()
        )),
        _ => error.with_hint("check that the shell is installed and the command is valid"),
    }
}

fn wait(child: &mut Child) -> Result<ExitStatus, PhaseError> {
    child.wait().map_err(PhaseError::from)
}

#[cfg(unix)]
fn exit_code(status: ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal))
        .unwrap_or(-1)
}

#[cfg(not(unix))]
fn exit_code(status: ExitStatus) -> i32 {
    status.code().unwrap_or(-1)
}

/// Where a pump copies the bytes it reads, besides the capture buffer.
#[derive(Debug, Clone, Copy)]
enum Sink {
    None,
    Stdout,
    Stderr,
}

impl Sink {
    fn write(self, bytes: &[u8]) {
        // Echo is best effort: a closed terminal must not abort the run.
        let _ = match self {
            Self::None => Ok(()),
            Self::Stdout => {
                let mut out = io::stdout().lock();
                out.write_all(bytes).and_then(|()| out.flush())
            }
            Self::Stderr => {
                let mut err = io::stderr().lock();
                err.write_all(bytes).and_then(|()| err.flush())
            }
        };
    }
}

struct PumpState {
    captured: Vec<u8>,
    done: bool,
    detached: bool,
    error: Option<io::Error>,
}

struct Pump {
    handle: JoinHandle<()>,
    shared: Arc<(Mutex<PumpState>, Condvar)>,
}

/// Reads `source` to its end on a thread, echoing each chunk to `sink`.
fn pump<R: Read + Send + 'static>(mut source: R, sink: Sink) -> Pump {
    let shared = Arc::new((
        Mutex::new(PumpState {
            captured: Vec::new(),
            done: false,
            detached: false,
            error: None,
        }),
        Condvar::new(),
    ));
    let thread_shared = Arc::clone(&shared);
    let handle = thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        let error = loop {
            match source.read(&mut chunk) {
                Ok(0) => break None,
                Ok(read) => {
                    let bytes = chunk.get(..read).unwrap_or_default();
                    let mut state = thread_shared
                        .0
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if !state.detached {
                        state.captured.extend_from_slice(bytes);
                        drop(state);
                        sink.write(bytes);
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(err) => break Some(err),
            }
        };
        let mut state = thread_shared
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.error = error;
        state.done = true;
        thread_shared.1.notify_all();
    });
    Pump { handle, shared }
}

fn collect(
    reader: Option<Pump>,
    deadline: Option<Instant>,
    command: &str,
    stream: &str,
) -> Result<Vec<u8>, PhaseError> {
    let Some(reader) = reader else {
        return Ok(Vec::new());
    };
    let (lock, cvar) = &*reader.shared;
    if let Some(deadline) = deadline {
        let mut state = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while !state.done {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            if remaining.is_zero() {
                break;
            }
            let (guard, wait_result) = cvar
                .wait_timeout(state, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = guard;
            if wait_result.timed_out() {
                break;
            }
        }
        let finished = state.done;
        let captured = std::mem::take(&mut state.captured);
        let error = state.error.take();
        if !finished {
            state.detached = true;
        }
        drop(state);
        if finished {
            if reader.handle.join().is_err() {
                return Err(PhaseError::command_failed(format!(
                    "reading the {stream} of `{command}` failed unexpectedly"
                )));
            }
            if let Some(err) = error {
                return Err(PhaseError::from(err));
            }
        }
        // When not finished, `reader.handle` is dropped here, leaving the
        // reader thread detached until the survivor closes the pipe.
        Ok(captured)
    } else {
        if reader.handle.join().is_err() {
            return Err(PhaseError::command_failed(format!(
                "reading the {stream} of `{command}` failed unexpectedly"
            )));
        }
        let mut state = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(err) = state.error.take() {
            return Err(PhaseError::from(err));
        }
        Ok(std::mem::take(&mut state.captured))
    }
}

/// Keeps the command's whole process tree killable.
struct ProcessTree {
    #[cfg(windows)]
    job: Option<job::Job>,
    #[cfg(unix)]
    group: u32,
}

impl ProcessTree {
    #[cfg(windows)]
    fn attach(child: &Child) -> Self {
        // Containment is best effort: if the job cannot be set up the command
        // still runs, it just is not cleaned up as thoroughly.
        let job = job::Job::new().ok().filter(|job| job.assign(child).is_ok());
        Self { job }
    }

    #[cfg(unix)]
    fn attach(child: &Child) -> Self {
        Self { group: child.id() }
    }

    #[cfg(not(any(unix, windows)))]
    fn attach(_child: &Child) -> Self {
        Self {}
    }

    /// Kills every process still in the tree; the shell itself has exited.
    #[cfg(windows)]
    fn kill(self) {
        // Closing the last handle of a KILL_ON_JOB_CLOSE job kills its members.
        drop(self.job);
    }

    #[cfg(unix)]
    fn kill(self) {
        let Ok(group) = libc::pid_t::try_from(self.group) else {
            return;
        };
        // SAFETY: killpg only sends a signal. The group id is the reaped
        // shell's pid, which the kernel does not reuse while the group still
        // has members; when it has none, killpg fails with ESRCH, ignored here.
        unsafe {
            libc::killpg(group, libc::SIGKILL);
        }
    }

    #[cfg(not(any(unix, windows)))]
    fn kill(self) {}
}

#[cfg(windows)]
mod job {
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    /// An anonymous Job Object whose members die when it is dropped.
    pub(super) struct Job(HANDLE);

    impl Job {
        pub(super) fn new() -> io::Result<Self> {
            // SAFETY: null attributes and a null name create an anonymous job
            // with a default security descriptor; the handle is owned by Job.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = Self(handle);

            // SAFETY: the structure is plain data for which all zeroes is valid.
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                .map_err(io::Error::other)?;
            // SAFETY: the pointer and size describe `info`, which outlives the call.
            let ok = unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast::<c_void>(),
                    size,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }

        pub(super) fn assign(&self, child: &Child) -> io::Result<()> {
            // SAFETY: both handles are valid for the duration of the call; the
            // child's handle stays owned by `child`.
            let ok = unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle came from CreateJobObjectW and is closed once.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}
