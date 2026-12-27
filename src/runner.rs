//! Runs the shell commands configured in `phase.toml` (DEC-011).
//!
//! Every command goes through one fixed shell per platform: `cmd /D /S /C`
//! on Windows and `/bin/sh -c` on Unix. On Windows the shell shares phase's
//! console when phase has one, so the command runs as from a terminal; only
//! when phase has no console (started from a GUI host or detached) is the shell
//! started with `CREATE_NO_WINDOW`, so no window pops up (DEC-060). stdin is
//! always null.
//! A phase.toml author who needs PowerShell writes `pwsh -NoProfile -Command
//! ...` inside the command.
//!
//! By default the child's stdout and stderr are read through pipes, so the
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
//! The shell's stdout and stderr then both go to one log file in a temp folder
//! instead of pipes. `phase` tails that file while the shell runs, reads the
//! rest once the shell exits and returns the whole text as stdout (stderr is
//! empty). Survivors keep writing to the log file, which phase no longer
//! reads: a write never blocks and never breaks when phase exits. The file is
//! deleted only when no survivor still holds it.
//!
//! On Windows every run first clears the inherit flag of phase's own standard
//! input, output and error handles, so no started process inherits them: a
//! survivor never keeps the caller's output pipe (an agent's shell tool, a
//! PowerShell capture) open after phase exits.

use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{Details, PhaseError};

/// Exit code `cmd.exe` reports when a command is not found.
#[cfg(windows)]
const NOT_FOUND_EXIT: i32 = 9009;
/// Exit code `sh` reports when a command is not found.
#[cfg(not(windows))]
const NOT_FOUND_EXIT: i32 = 127;

/// Exit code reported when a command is stopped at its [`RunOptions::time_limit`].
const TIMEOUT_EXIT: i32 = 124;

/// How often the log file of a [`RunOptions::keep_survivors`] run is polled
/// for new output while the shell runs.
const TAIL_INTERVAL: Duration = Duration::from_millis(50);

/// The temp subfolder that holds the log files of keep-survivors runs.
const LOG_DIR: &str = "phase-run";

/// Makes every log file name of this process unique.
static LOG_COUNTER: AtomicU64 = AtomicU64::new(0);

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
    /// when the shell exits. When `true`, survivors are left running, the
    /// shell's stdout and stderr both go to a log file instead of pipes, and
    /// the outcome carries that whole text as stdout with an empty stderr.
    pub keep_survivors: bool,
    /// Hard wall-clock time limit for the command; `None` means no limit.
    ///
    /// When the limit is reached, the whole process tree is terminated and the
    /// outcome reports `timed_out = true` with a failing exit code.
    pub time_limit: Option<Duration>,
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

    /// Sets a hard wall-clock time limit for the command.
    #[must_use]
    pub fn time_limit(mut self, limit: Duration) -> Self {
        self.time_limit = Some(limit);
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
    /// CPU time (user plus kernel) of the command's whole process tree,
    /// including processes that already ended. `None` when it is not known:
    /// no Job Object (Unix, keep-survivors runs) or a failed query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_ms: Option<u64>,
    /// The most memory the whole process tree had committed at one time.
    /// `None` in the same cases as `cpu_ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_memory_bytes: Option<u64>,
    /// True when the command was stopped because it reached [`RunOptions::time_limit`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timed_out: bool,
}

impl RunOutcome {
    /// True when the command exited with code 0 and did not time out.
    pub fn success(&self) -> bool {
        self.exit_code == 0 && !self.timed_out
    }

    /// True when the shell reported that the command does not exist: 127
    /// from `sh`; 9009 from `cmd.exe`, or exit 1 with cmd's "is not
    /// recognized as an internal or external command" message, which is
    /// what `cmd /D /S /C` reports on some Windows machines. A keep-survivors
    /// run has its stderr in stdout, so stdout is checked when stderr is empty.
    pub fn command_not_found(&self) -> bool {
        if self.exit_code == NOT_FOUND_EXIT {
            return true;
        }
        let message = if self.stderr.is_empty() {
            &self.stdout
        } else {
            &self.stderr
        };
        cfg!(windows) && self.exit_code == 1 && cmd_reported_not_found(message)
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
/// shell could not be started (for example a missing working directory or a
/// command that is too long, which [`start_failure`] tells from the others).
pub fn run_shell(command: &str, options: &RunOptions) -> Result<RunOutcome, PhaseError> {
    validate(command)?;

    let mut cmd = shell_command(command);
    cmd.stdin(Stdio::null());
    if let Some(cwd) = &options.cwd {
        cmd.current_dir(cwd);
    }
    for key in &options.unset {
        cmd.env_remove(key);
    }
    for (key, value) in &options.env {
        cmd.env(key, value);
    }

    let (out_sink, err_sink) = match options.echo {
        Echo::Silent => (Sink::None, Sink::None),
        Echo::Split => (Sink::Stdout, Sink::Stderr),
        Echo::Stderr => (Sink::Stderr, Sink::Stderr),
    };
    keep_own_std_handles_private();
    if options.keep_survivors {
        run_keeping_survivors(cmd, command, options, out_sink)
    } else {
        run_contained(cmd, command, options, out_sink, err_sink)
    }
}

/// Runs the shell with piped output and kills its whole tree when it exits.
fn run_contained(
    mut cmd: Command,
    command: &str,
    options: &RunOptions,
    out_sink: Sink,
    err_sink: Sink,
) -> Result<RunOutcome, PhaseError> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let started = Instant::now();
    let mut child = cmd
        .spawn()
        .map_err(|err| spawn_error(command, options, &err))?;
    let tree = ProcessTree::attach(&child);

    let stdout_reader = child.stdout.take().map(|pipe| pump(pipe, out_sink));
    let stderr_reader = child.stderr.take().map(|pipe| pump(pipe, err_sink));

    let waited = wait_with_limit(&mut child, started, options.time_limit);
    let timed_out = matches!(waited, Ok(WaitResult::TimedOut));
    if !matches!(waited, Ok(WaitResult::Exited(_))) {
        // End the whole process tree through the Job Object (or process group
        // on Unix) while keeping the job handle open so usage accounting can
        // still be read before closing it.
        tree.terminate(&mut child);
    }
    // Closing the job discards its accounting, so read it first.
    let (cpu_ms, peak_memory_bytes) = tree.usage();
    // Kill whatever the command left behind before draining the pipes, so a
    // background grandchild holding them open cannot hang the run.
    tree.kill();
    let stdout = collect(stdout_reader, command, "stdout");
    let stderr = collect(stderr_reader, command, "stderr");
    let exit_code = match waited? {
        WaitResult::Exited(status) => exit_code(status),
        WaitResult::TimedOut => TIMEOUT_EXIT,
    };

    Ok(RunOutcome {
        exit_code,
        stdout: String::from_utf8_lossy(&stdout?).into_owned(),
        stderr: String::from_utf8_lossy(&stderr?).into_owned(),
        duration_ms: elapsed_ms(started),
        cpu_ms,
        peak_memory_bytes,
        timed_out,
    })
}

/// Runs the shell with its stdout and stderr in a log file and leaves the
/// processes it started running when it exits.
fn run_keeping_survivors(
    mut cmd: Command,
    command: &str,
    options: &RunOptions,
    sink: Sink,
) -> Result<RunOutcome, PhaseError> {
    let log_error = |err: io::Error| {
        PhaseError::command_failed(format!(
            "could not create the output log file for `{command}`: {err}"
        ))
        .with_hint("check that the temp folder exists and is writable")
    };
    let (log, writer) = OutputLog::create().map_err(log_error)?;
    let opened = writer
        .try_clone()
        .and_then(|second| log.reader().map(|reader| (second, reader)));
    let (second_writer, reader) = match opened {
        Ok(handles) => handles,
        Err(err) => {
            drop(writer);
            log.remove_if_unused(None);
            return Err(log_error(err));
        }
    };
    cmd.stdout(Stdio::from(writer))
        .stderr(Stdio::from(second_writer));

    let started = Instant::now();
    let spawned = cmd.spawn();
    // The command holds phase's two write handles of the log file: close them
    // now, so only the shell and its survivors keep the file open.
    drop(cmd);
    let mut child = match spawned {
        Ok(child) => child,
        Err(err) => {
            drop(reader);
            log.remove_if_unused(None);
            return Err(spawn_error(command, options, &err));
        }
    };
    let shell_id = child.id();

    let (stop, tail) = tail(reader, sink);
    let waited = wait_with_limit(&mut child, started, options.time_limit);
    let timed_out = matches!(waited, Ok(WaitResult::TimedOut));
    if !matches!(waited, Ok(WaitResult::Exited(_))) {
        let _ = child.kill();
        let _ = child.wait();
    }
    // A failed send means the tail thread already ended on a read error,
    // which `collect` reports.
    let _ = stop.send(());
    let output = collect(Some(tail), command, "output log");
    log.remove_if_unused(Some(shell_id));
    let exit_code = match waited? {
        WaitResult::Exited(status) => exit_code(status),
        WaitResult::TimedOut => TIMEOUT_EXIT,
    };

    Ok(RunOutcome {
        exit_code,
        stdout: String::from_utf8_lossy(&output?).into_owned(),
        stderr: String::new(),
        duration_ms: elapsed_ms(started),
        cpu_ms: None,
        peak_memory_bytes: None,
        timed_out,
    })
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Clears the inherit flag of phase's own standard handles, so a started
/// process never inherits them. The child's own stdio is unaffected: the
/// runner always sets it explicitly, and `Stdio::inherit` duplicates the
/// handle as inheritable anyway. Best effort: errors are ignored.
#[cfg(windows)]
fn keep_own_std_handles_private() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{
        HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
    };

    let handles = [
        io::stdin().as_raw_handle(),
        io::stdout().as_raw_handle(),
        io::stderr().as_raw_handle(),
    ];
    for handle in handles {
        let handle = handle as HANDLE;
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            continue;
        }
        // SAFETY: the handle is one of this process's standard handles, as
        // GetStdHandle returns it; SetHandleInformation only changes its flag
        // and fails harmlessly on a handle that does not support it.
        unsafe {
            SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
        }
    }
}

/// On Unix the child's standard descriptors replace phase's own, so nothing
/// leaks.
#[cfg(not(windows))]
fn keep_own_std_handles_private() {}

/// The log file a keep-survivors run writes its output to.
struct OutputLog {
    path: PathBuf,
}

impl OutputLog {
    /// Creates a new, empty log file in the temp folder and returns the
    /// write handle for the shell.
    fn create() -> io::Result<(Self, File)> {
        let dir = std::env::temp_dir().join(LOG_DIR);
        std::fs::create_dir_all(&dir)?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        let count = LOG_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("run-{}-{nanos}-{count}.log", std::process::id()));
        // std opens files with read, write and delete sharing on Windows, so
        // phase's reader and every survivor can use the file at once.
        // Open with `write(true)` rather than `append(true)`: Git for Windows
        // bash fails on its first write to an append-only handle (GitHub #31).
        // stdout, stderr (via `try_clone`) and every child share this one
        // handle and its file position, and nothing else opens the file for
        // writing, so writes never overwrite one another.
        let writer = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok((Self { path }, writer))
    }

    /// Opens a separate handle that reads the log from its start.
    fn reader(&self) -> io::Result<File> {
        File::open(&self.path)
    }

    /// Deletes the log file unless a survivor still holds it. `shell_id` is
    /// the exited shell's process id, `None` when the shell never started.
    /// Failures are ignored: a leftover file in the temp folder is harmless.
    fn remove_if_unused(self, shell_id: Option<u32>) {
        remove_log_if_unused(&self.path, shell_id);
    }
}

#[cfg(windows)]
fn remove_log_if_unused(path: &Path, _shell_id: Option<u32>) {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_DELETE_ON_CLOSE};

    // Opening without any sharing fails while a survivor still holds the
    // file. When it succeeds, nobody else can open the file any more and
    // dropping the delete-on-close handle removes it.
    let _ = OpenOptions::new()
        .access_mode(DELETE)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(path);
}

#[cfg(unix)]
fn remove_log_if_unused(path: &Path, shell_id: Option<u32>) {
    if let Some(group) = shell_id.and_then(|id| libc::pid_t::try_from(id).ok()) {
        // SAFETY: signal 0 sends nothing; it only asks whether the shell's
        // process group, which survivors stay in, still has members.
        let alive = unsafe { libc::killpg(group, 0) } == 0
            || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH);
        if alive {
            return;
        }
    }
    let _ = std::fs::remove_file(path);
}

#[cfg(not(any(unix, windows)))]
fn remove_log_if_unused(path: &Path, _shell_id: Option<u32>) {
    let _ = std::fs::remove_file(path);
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

/// Whether this process is attached to a console (DEC-060). Decided once per
/// process: a console is attached when `GetConsoleProcessList` reports at least
/// one process on it or `GetConsoleWindow` returns a window.
#[cfg(windows)]
pub fn has_console() -> bool {
    use std::sync::OnceLock;
    use windows_sys::Win32::System::Console::{GetConsoleProcessList, GetConsoleWindow};

    static HAS_CONSOLE: OnceLock<bool> = OnceLock::new();
    *HAS_CONSOLE.get_or_init(|| {
        let mut processes = [0u32; 4];
        // SAFETY: the pointer and length describe the live `processes` array.
        let listed =
            unsafe { GetConsoleProcessList(processes.as_mut_ptr(), processes.len() as u32) };
        // SAFETY: GetConsoleWindow takes no arguments and only returns a handle.
        listed > 0 || !unsafe { GetConsoleWindow() }.is_null()
    })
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
        .raw_arg(format!("\"{command}\""));
    // With a console, the shell and its children share it as from a terminal
    // (DEC-060); only without one is CREATE_NO_WINDOW set so no window pops up.
    if !has_console() {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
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
    let message = format!(
        "could not start `{}` for `{command}`: {err}",
        shell_display()
    );
    // Not the command is wrong here but its folder, so this is no StartError.
    if let Some(cwd) = &options.cwd
        && !cwd.is_dir()
    {
        return PhaseError::command_failed(message).with_hint(format!(
            "the working directory {} does not exist",
            cwd.display()
        ));
    }
    PhaseError::Io {
        details: Details {
            message,
            hint: Some("check that the shell is installed and the command is valid".to_string()),
            fixes: Vec::new(),
        },
        source: io::Error::new(
            err.kind(),
            StartError {
                command: command.to_string(),
                reason: err.to_string(),
            },
        ),
    }
}

/// The source of the error [`run_shell`] returns when the system could not
/// start the command, for example because it is too long. [`start_failure`]
/// finds it.
#[derive(Debug)]
struct StartError {
    command: String,
    reason: String,
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}

impl Error for StartError {}

/// Why a command could not be started, see [`start_failure`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartFailure {
    /// The text of the system with the error number.
    pub reason: String,
    /// The command, when the error knows it.
    pub command: Option<String>,
}

/// Windows error 206, `ERROR_FILENAME_EXCED_RANGE`: the command line is too long.
const COMMAND_TOO_LONG: i32 = 206;

/// Tells the error of a command that could not be started from every other
/// one; `None` for the others, also for a missing working directory. Programs that phase starts without
/// [`run_shell`] (cargo) are known by the Windows error for a too long command.
pub fn start_failure(error: &PhaseError) -> Option<StartFailure> {
    let PhaseError::Io { source, .. } = error else {
        return None;
    };
    let start = source
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<StartError>());
    if let Some(start) = start {
        return Some(StartFailure {
            reason: start.reason.clone(),
            command: Some(start.command.clone()),
        });
    }
    (cfg!(windows) && source.raw_os_error() == Some(COMMAND_TOO_LONG)).then(|| StartFailure {
        reason: source.to_string(),
        command: None,
    })
}

enum WaitResult {
    Exited(ExitStatus),
    TimedOut,
}

fn wait_with_limit(
    child: &mut Child,
    started: Instant,
    limit: Option<Duration>,
) -> Result<WaitResult, PhaseError> {
    let Some(limit) = limit else {
        return child
            .wait()
            .map(WaitResult::Exited)
            .map_err(PhaseError::from);
    };
    match started.checked_add(limit) {
        Some(deadline) => wait_until(child, deadline),
        None => child
            .wait()
            .map(WaitResult::Exited)
            .map_err(PhaseError::from),
    }
}

#[cfg(windows)]
fn wait_until(child: &mut Child, deadline: Instant) -> Result<WaitResult, PhaseError> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return match child.try_wait().map_err(PhaseError::from)? {
                Some(status) => Ok(WaitResult::Exited(status)),
                None => Ok(WaitResult::TimedOut),
            };
        }
        // WaitForSingleObject takes u32 milliseconds; stay below INFINITE (u32::MAX).
        let millis = u32::try_from(remaining.as_millis())
            .unwrap_or(u32::MAX - 1)
            .clamp(1, u32::MAX - 1);
        // SAFETY: the handle is owned by `child` and remains valid for the call.
        let waited = unsafe { WaitForSingleObject(child.as_raw_handle() as HANDLE, millis) };
        match waited {
            WAIT_OBJECT_0 => {
                return child
                    .wait()
                    .map(WaitResult::Exited)
                    .map_err(PhaseError::from);
            }
            WAIT_TIMEOUT => {
                if Instant::now() >= deadline {
                    return match child.try_wait().map_err(PhaseError::from)? {
                        Some(status) => Ok(WaitResult::Exited(status)),
                        None => Ok(WaitResult::TimedOut),
                    };
                }
            }
            WAIT_FAILED => return Err(PhaseError::from(io::Error::last_os_error())),
            _ => {
                return match child.try_wait().map_err(PhaseError::from)? {
                    Some(status) => Ok(WaitResult::Exited(status)),
                    None => Ok(WaitResult::TimedOut),
                };
            }
        }
    }
}

#[cfg(not(windows))]
fn wait_until(child: &mut Child, deadline: Instant) -> Result<WaitResult, PhaseError> {
    const POLL_INTERVAL: Duration = Duration::from_millis(20);
    loop {
        if let Some(status) = child.try_wait().map_err(PhaseError::from)? {
            return Ok(WaitResult::Exited(status));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(WaitResult::TimedOut);
        }
        thread::sleep(remaining.min(POLL_INTERVAL));
    }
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

/// A reader thread that returns everything it captured.
type Pump = JoinHandle<io::Result<Vec<u8>>>;

/// Reads `source` until it reports no more bytes, appending each chunk to
/// `captured` and echoing it to `sink`.
fn drain<R: Read>(source: &mut R, captured: &mut Vec<u8>, sink: Sink) -> io::Result<()> {
    let mut chunk = [0u8; 8192];
    loop {
        match source.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(read) => {
                let bytes = chunk.get(..read).unwrap_or_default();
                captured.extend_from_slice(bytes);
                sink.write(bytes);
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
}

/// Reads the pipe `source` to its end on a thread, echoing each chunk to `sink`.
fn pump<R: Read + Send + 'static>(mut source: R, sink: Sink) -> Pump {
    thread::spawn(move || {
        let mut captured = Vec::new();
        drain(&mut source, &mut captured, sink).map(|()| captured)
    })
}

/// Follows the growing log file `file` on a thread, echoing new bytes to
/// `sink`, until a message (or a hang-up) arrives on the returned sender;
/// then reads the rest once and closes the file.
fn tail(mut file: File, sink: Sink) -> (mpsc::Sender<()>, Pump) {
    let (stop, stopped) = mpsc::channel::<()>();
    let handle = thread::spawn(move || {
        let mut captured = Vec::new();
        loop {
            drain(&mut file, &mut captured, sink)?;
            match stopped.recv_timeout(TAIL_INTERVAL) {
                Err(RecvTimeoutError::Timeout) => {}
                Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        // The shell has exited: everything it wrote is in the file now.
        drain(&mut file, &mut captured, sink)?;
        Ok(captured)
    });
    (stop, handle)
}

fn collect(reader: Option<Pump>, command: &str, stream: &str) -> Result<Vec<u8>, PhaseError> {
    let Some(reader) = reader else {
        return Ok(Vec::new());
    };
    match reader.join() {
        Ok(result) => result.map_err(PhaseError::from),
        Err(_) => Err(PhaseError::command_failed(format!(
            "reading the {stream} of `{command}` failed unexpectedly"
        ))),
    }
}

/// Measures CPU time and peak memory of this process and every child it starts
/// (nested Job Objects included), without killing survivors when dropped.
#[derive(Debug)]
pub struct RunMeter {
    #[cfg(windows)]
    job: job::Job,
}

impl RunMeter {
    /// Places the current process in a new accounting Job Object (without
    /// kill-on-close). Returns `None` outside Windows or if the OS refuses to
    /// create or assign the job.
    #[cfg(windows)]
    pub fn attach_current() -> Option<Self> {
        let job = job::Job::accounting().ok()?;
        job.assign_current().ok()?;
        Some(Self { job })
    }

    /// Job Objects exist only on Windows.
    #[cfg(not(windows))]
    pub fn attach_current() -> Option<Self> {
        None
    }

    /// CPU time in milliseconds (user plus kernel) and peak committed memory
    /// in bytes of this process and all its descendants so far.
    #[cfg(windows)]
    pub fn usage(&self) -> (Option<u64>, Option<u64>) {
        (self.job.cpu_ms(), self.job.peak_memory_bytes())
    }

    /// Job Objects exist only on Windows.
    #[cfg(not(windows))]
    pub fn usage(&self) -> (Option<u64>, Option<u64>) {
        (None, None)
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

    /// The CPU time in milliseconds and the peak memory in bytes of the tree
    /// so far. Each is `None` when it cannot be read.
    #[cfg(windows)]
    fn usage(&self) -> (Option<u64>, Option<u64>) {
        match &self.job {
            Some(job) => (job.cpu_ms(), job.peak_memory_bytes()),
            None => (None, None),
        }
    }

    #[cfg(not(windows))]
    fn usage(&self) -> (Option<u64>, Option<u64>) {
        (None, None)
    }

    /// Terminates every process in the tree while keeping the job handle open
    /// so [`Self::usage`] can still be queried before [`Self::kill`] closes it.
    #[cfg(windows)]
    fn terminate(&self, child: &mut Child) {
        let terminated = self
            .job
            .as_ref()
            .is_some_and(|job| job.terminate(TIMEOUT_EXIT.cast_unsigned()).is_ok());
        if !terminated {
            let _ = child.kill();
        }
        let _ = child.wait();
    }

    #[cfg(unix)]
    fn terminate(&self, child: &mut Child) {
        if let Ok(group) = libc::pid_t::try_from(self.group) {
            // SAFETY: killpg only sends a signal to the shell's process group.
            unsafe {
                libc::killpg(group, libc::SIGKILL);
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    }

    #[cfg(not(any(unix, windows)))]
    fn terminate(&self, child: &mut Child) {
        let _ = child.kill();
        let _ = child.wait();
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
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
        QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    /// Job Object times count in units of 100 ns.
    const TIME_UNITS_PER_MS: u64 = 10_000;

    /// An anonymous Job Object. [`Self::new`] kills its members on drop;
    /// [`Self::accounting`] only tracks their usage so survivors live on.
    #[derive(Debug)]
    pub(super) struct Job(HANDLE);

    impl Job {
        /// Creates a Job Object whose members die when it is dropped.
        pub(super) fn new() -> io::Result<Self> {
            let job = Self::create()?;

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

        /// Creates a Job Object without kill-on-close, for whole-run usage
        /// accounting.
        pub(super) fn accounting() -> io::Result<Self> {
            Self::create()
        }

        fn create() -> io::Result<Self> {
            // SAFETY: null attributes and a null name create an anonymous job
            // with a default security descriptor; the handle is owned by Job.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(handle))
        }

        pub(super) fn assign(&self, child: &Child) -> io::Result<()> {
            // SAFETY: both handles are valid for the duration of the call; the
            // child's handle stays owned by `child`.
            self.assign_handle(child.as_raw_handle() as HANDLE)
        }

        pub(super) fn assign_current(&self) -> io::Result<()> {
            // SAFETY: GetCurrentProcess returns a pseudo handle that is always
            // valid and needs no closing.
            self.assign_handle(unsafe { GetCurrentProcess() })
        }

        fn assign_handle(&self, process: HANDLE) -> io::Result<()> {
            // SAFETY: both handles are valid for the duration of the call.
            let ok = unsafe { AssignProcessToJobObject(self.0, process) };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        /// Terminates every process currently in the job with `exit_code`,
        /// leaving the job handle open so accounting can still be read.
        pub(super) fn terminate(&self, exit_code: u32) -> io::Result<()> {
            // SAFETY: `self.0` is a live Job Object handle owned by `Job`.
            let ok = unsafe { TerminateJobObject(self.0, exit_code) };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        /// User plus kernel time of every process that is or was in the job.
        pub(super) fn cpu_ms(&self) -> Option<u64> {
            // SAFETY: the structure is plain data for which all zeroes is valid.
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
            let size = u32::try_from(size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>()).ok()?;
            // SAFETY: the pointer and size describe `info`, which outlives the
            // call; a null return length is allowed.
            let ok = unsafe {
                QueryInformationJobObject(
                    self.0,
                    JobObjectBasicAccountingInformation,
                    (&raw mut info).cast::<c_void>(),
                    size,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return None;
            }
            let user = u64::try_from(info.TotalUserTime).ok()?;
            let kernel = u64::try_from(info.TotalKernelTime).ok()?;
            Some(user.saturating_add(kernel) / TIME_UNITS_PER_MS)
        }

        /// The most memory all processes of the job had committed at one time.
        pub(super) fn peak_memory_bytes(&self) -> Option<u64> {
            // SAFETY: the structure is plain data for which all zeroes is valid.
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            let size = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()).ok()?;
            // SAFETY: the pointer and size describe `info`, which outlives the
            // call; a null return length is allowed.
            let ok = unsafe {
                QueryInformationJobObject(
                    self.0,
                    JobObjectExtendedLimitInformation,
                    (&raw mut info).cast::<c_void>(),
                    size,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return None;
            }
            u64::try_from(info.PeakJobMemoryUsed).ok()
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
