//! Cross-platform exclusive OS file lock with jittered retry and bounded timeout.
//!
//! Uses `LockFileEx` on Windows and `flock` on Unix so multiple `phase`
//! processes or subagents serialize access to shared state (DEC-003).

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::atomic::write_atomic;
use crate::error::PhaseError;

/// Default maximum time to wait for a contended lock before returning
/// [`PhaseError::LockBusy`].
pub const DEFAULT_LOCK_TIMEOUT: Duration = Duration::from_secs(5);

/// Minimum base backoff between retry attempts.
const MIN_RETRY_DELAY_MS: u64 = 10;
/// Maximum base backoff between retry attempts.
const MAX_RETRY_DELAY_MS: u64 = 50;

static JITTER_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Metadata recorded beside a held [`FileLock`] so waiting processes can report
/// who holds the lock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockHolder {
    pub pid: u32,
    pub command: String,
    pub cwd: PathBuf,
    pub acquired_at: String,
}

impl LockHolder {
    fn current() -> Self {
        let command = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
        let cwd = std::env::current_dir().unwrap_or_default();
        Self {
            pid: std::process::id(),
            command,
            cwd,
            acquired_at: Utc::now().to_rfc3339(),
        }
    }

    /// Formats a one-line human description of the lock holder at `now`.
    pub fn describe(&self, now: DateTime<Utc>) -> String {
        let cmd = if self.command.is_empty() {
            "phase".to_owned()
        } else {
            format!("phase {}", self.command)
        };
        if !is_process_running(self.pid) {
            return format!(
                "an unknown process (the last recorded holder, pid {} ({cmd}), is no longer running)",
                self.pid
            );
        }
        let mut line = format!("pid {} ({cmd})", self.pid);
        if !self.cwd.as_os_str().is_empty() {
            line.push_str(&format!(" in {}", self.cwd.display()));
        }
        if let Ok(acquired) = DateTime::parse_from_rfc3339(&self.acquired_at) {
            let secs = now
                .signed_duration_since(acquired.with_timezone(&Utc))
                .num_seconds()
                .max(0);
            line.push_str(&format!(", held for {}", format_duration(secs)));
        }
        line
    }
}

/// Returns the sibling holder-file path for `lock_path` (`<lock_path>.holder`).
pub fn holder_path(lock_path: impl AsRef<Path>) -> PathBuf {
    let mut os = lock_path.as_ref().as_os_str().to_os_string();
    os.push(".holder");
    PathBuf::from(os)
}

/// Reads and parses the holder file beside `path`, returning `None` if it is
/// missing, unreadable, or invalid JSON.
pub fn holder(path: impl AsRef<Path>) -> Option<LockHolder> {
    let raw = fs::read_to_string(holder_path(path)).ok()?;
    serde_json::from_str(&raw).ok()
}

fn format_duration(total_secs: i64) -> String {
    let secs = total_secs.max(0);
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{}h {}m {}s", secs / 3600, (secs % 3600) / 60, secs % 60)
    }
}

#[cfg(windows)]
fn is_process_running(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if pid == 0 {
        return false;
    }
    // SAFETY: `OpenProcess` is safe to call with any PID; a null handle means
    // the process does not exist or cannot be opened.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let mut exit_code: u32 = 0;
    // SAFETY: `handle` is a valid non-null process handle, and `exit_code`
    // points to valid writable memory.
    let ok = unsafe { GetExitCodeProcess(handle, &mut exit_code) };
    // SAFETY: `handle` was returned by `OpenProcess` and is closed once.
    unsafe {
        CloseHandle(handle);
    }
    ok != 0 && exit_code == STILL_ACTIVE as u32
}

#[cfg(not(windows))]
fn is_process_running(_pid: u32) -> bool {
    true
}

/// An exclusive OS-level file lock that is automatically released on [`Drop`].
#[derive(Debug)]
pub struct FileLock {
    file: File,
    path: PathBuf,
}

impl FileLock {
    /// Acquires an exclusive lock on `path`, retrying with short jittered
    /// backoffs up to [`DEFAULT_LOCK_TIMEOUT`].
    pub fn acquire(path: impl AsRef<Path>) -> Result<Self, PhaseError> {
        Self::acquire_with_timeout(path, DEFAULT_LOCK_TIMEOUT)
    }

    /// Attempts a single non-blocking acquisition of the exclusive lock.
    pub fn try_acquire(path: impl AsRef<Path>) -> Result<Self, PhaseError> {
        Self::acquire_with_timeout(path, Duration::ZERO)
    }

    /// Acquires an exclusive lock on `path`, retrying with short jittered
    /// backoffs until `timeout` elapses, then returning [`PhaseError::LockBusy`].
    pub fn acquire_with_timeout(
        path: impl AsRef<Path>,
        timeout: Duration,
    ) -> Result<Self, PhaseError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }

        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;

        let start = Instant::now();
        let mut attempt: u64 = 0;

        loop {
            match try_lock_exclusive(&file)? {
                LockAttempt::Acquired => {
                    let info = LockHolder::current();
                    if let Ok(bytes) = serde_json::to_vec(&info) {
                        let _ = write_atomic(holder_path(&path), &bytes);
                    }
                    return Ok(Self { file, path });
                }
                LockAttempt::Busy => {
                    let elapsed = start.elapsed();
                    if elapsed >= timeout {
                        let message = match holder(&path) {
                            Some(h) => format!(
                                "lock '{}' is busy (timed out after {}ms); held by {}",
                                path.display(),
                                timeout.as_millis(),
                                h.describe(Utc::now())
                            ),
                            None => format!(
                                "lock '{}' is busy (timed out after {}ms)",
                                path.display(),
                                timeout.as_millis()
                            ),
                        };
                        return Err(PhaseError::lock_busy(message).with_hint(
                            "another phase process holds the lock; retry the command shortly",
                        ));
                    }

                    let remaining = timeout.saturating_sub(elapsed);
                    let delay = jittered_delay(attempt).min(remaining);
                    if !delay.is_zero() {
                        thread::sleep(delay);
                    }
                    attempt = attempt.saturating_add(1);
                }
            }
        }
    }

    /// Returns the path of the locked file.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        if let Some(h) = holder(&self.path)
            && h.pid == std::process::id()
        {
            let _ = fs::remove_file(holder_path(&self.path));
        }
        let _ = unlock_file(&self.file);
    }
}

/// Reports whether another handle holds the exclusive lock on `path`, without
/// taking the lock or changing the file. A missing file is not locked.
///
/// On Windows the file must hold at least one byte: the probe reads it, and a
/// `LockFileEx` range refuses reads through every other handle.
pub fn is_locked(path: impl AsRef<Path>) -> io::Result<bool> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err),
    };
    probe_locked(&mut file)
}

#[cfg(windows)]
fn probe_locked(file: &mut File) -> io::Result<bool> {
    use std::io::Read;
    use windows_sys::Win32::Foundation::ERROR_LOCK_VIOLATION;

    match file.read(&mut [0u8; 1]) {
        Ok(_) => Ok(false),
        Err(err) if err.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) => Ok(true),
        Err(err) => Err(err),
    }
}

#[cfg(unix)]
fn probe_locked(file: &mut File) -> io::Result<bool> {
    match try_lock_exclusive(file)? {
        LockAttempt::Acquired => unlock_file(file).map(|()| false),
        LockAttempt::Busy => Ok(true),
    }
}

enum LockAttempt {
    Acquired,
    Busy,
}

/// Computes a short jittered backoff in `[MIN_RETRY_DELAY_MS, MAX_RETRY_DELAY_MS]`
/// without requiring an external RNG crate.
fn jittered_delay(attempt: u64) -> Duration {
    let seq = JITTER_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = u64::from(std::process::id());
    // SplitMix64 mixing step for lightweight, well-distributed jitter.
    let mut x = seq
        .wrapping_add(attempt.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add(pid.wrapping_mul(0xBF58_476D_1CE4_E5B9));
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;

    let span = MAX_RETRY_DELAY_MS - MIN_RETRY_DELAY_MS + 1;
    let ms = MIN_RETRY_DELAY_MS + (x % span);
    Duration::from_millis(ms)
}

#[cfg(windows)]
fn try_lock_exclusive(file: &File) -> Result<LockAttempt, io::Error> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, HANDLE};
    use windows_sys::Win32::Storage::FileSystem::{
        LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    let handle = file.as_raw_handle() as HANDLE;
    // SAFETY: `OVERLAPPED` is a plain C struct; zero-initialization is valid
    // and specifies offset 0 with no event handle.
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    // SAFETY: `handle` is a valid open file handle owned by `file`, and
    // `overlapped` points to valid writable memory for the duration of the call.
    let ok = unsafe {
        LockFileEx(
            handle,
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            u32::MAX,
            u32::MAX,
            &mut overlapped,
        )
    };

    if ok != 0 {
        return Ok(LockAttempt::Acquired);
    }

    let err = io::Error::last_os_error();
    match err.raw_os_error() {
        Some(code) if code == ERROR_LOCK_VIOLATION as i32 => Ok(LockAttempt::Busy),
        Some(code) if code == ERROR_SHARING_VIOLATION as i32 => Ok(LockAttempt::Busy),
        _ => Err(err),
    }
}

#[cfg(windows)]
fn unlock_file(file: &File) -> Result<(), io::Error> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::UnlockFileEx;
    use windows_sys::Win32::System::IO::OVERLAPPED;

    let handle = file.as_raw_handle() as HANDLE;
    // SAFETY: `OVERLAPPED` is a plain C struct; zero-initialization is valid.
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    // SAFETY: `handle` is a valid open file handle owned by `file`.
    let ok = unsafe { UnlockFileEx(handle, 0, u32::MAX, u32::MAX, &mut overlapped) };
    if ok != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(unix)]
fn try_lock_exclusive(file: &File) -> Result<LockAttempt, io::Error> {
    use std::os::unix::io::AsRawFd;

    let fd = file.as_raw_fd();
    // SAFETY: `fd` is a valid open file descriptor owned by `file`.
    let rc = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        return Ok(LockAttempt::Acquired);
    }

    let err = io::Error::last_os_error();
    match err.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted => Ok(LockAttempt::Busy),
        _ => Err(err),
    }
}

#[cfg(unix)]
fn unlock_file(file: &File) -> Result<(), io::Error> {
    use std::os::unix::io::AsRawFd;

    let fd = file.as_raw_fd();
    // SAFETY: `fd` is a valid open file descriptor owned by `file`.
    let rc = unsafe { libc::flock(fd, libc::LOCK_UN) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
