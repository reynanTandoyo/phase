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

use crate::error::PhaseError;

/// Default maximum time to wait for a contended lock before returning
/// [`PhaseError::LockBusy`].
pub const DEFAULT_LOCK_TIMEOUT: Duration = Duration::from_secs(5);

/// Minimum base backoff between retry attempts.
const MIN_RETRY_DELAY_MS: u64 = 10;
/// Maximum base backoff between retry attempts.
const MAX_RETRY_DELAY_MS: u64 = 50;

static JITTER_COUNTER: AtomicU64 = AtomicU64::new(1);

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
                LockAttempt::Acquired => return Ok(Self { file, path }),
                LockAttempt::Busy => {
                    let elapsed = start.elapsed();
                    if elapsed >= timeout {
                        return Err(PhaseError::lock_busy(format!(
                            "lock '{}' is busy (timed out after {}ms)",
                            path.display(),
                            timeout.as_millis()
                        ))
                        .with_hint(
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
        let _ = unlock_file(&self.file);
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
