//! Whole-machine CPU load and available memory measurement.
//!
//! Used by the compute lane of the machine-wide queue to decide whether the PC
//! has enough headroom to run a second project alongside the first.
//!
//! Arithmetic is kept separate from the Windows API calls so unit tests can
//! drive [`LoadMeter`] and [`MemoryStatus`] with synthetic samples. Outside
//! Windows, the live OS queries return `None`.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Default sliding window over which [`LoadMeter`] averages CPU usage.
pub const DEFAULT_WINDOW: Duration = Duration::from_secs(15);

/// Cumulative system-wide CPU time counters, in arbitrary monotonic ticks
/// (100-nanosecond intervals from `GetSystemTimes` on Windows).
///
/// Following `GetSystemTimes`, `kernel` includes `idle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuTimes {
    pub idle: u64,
    pub kernel: u64,
    pub user: u64,
}

impl CpuTimes {
    /// Computes the average CPU utilization in `[0.0, 1.0]` between `start`
    /// and `end`.
    ///
    /// Returns `None` if any counter went backwards, if `idle` grew faster than
    /// `kernel`, or if no total CPU time elapsed.
    pub fn usage_since(self, start: Self) -> Option<f64> {
        let d_idle = self.idle.checked_sub(start.idle)?;
        let d_kernel = self.kernel.checked_sub(start.kernel)?;
        let d_user = self.user.checked_sub(start.user)?;
        // `kernel` includes `idle`, so non-idle kernel time is `d_kernel - d_idle`.
        let d_kernel_busy = d_kernel.checked_sub(d_idle)?;

        let d_total = u128::from(d_kernel) + u128::from(d_user);
        if d_total == 0 {
            return None;
        }
        let d_busy = u128::from(d_kernel_busy) + u128::from(d_user);
        let share = (d_busy as f64) / (d_total as f64);
        Some(share.clamp(0.0, 1.0))
    }
}

#[derive(Debug, Clone, Copy)]
struct Sample {
    at: Instant,
    times: CpuTimes,
}

/// Sliding-window meter for whole-machine CPU usage.
///
/// Returns `None` until it has collected monotonic samples spanning at least
/// its configured window (15 seconds by default).
#[derive(Debug, Clone)]
pub struct LoadMeter {
    window: Duration,
    samples: VecDeque<Sample>,
}

impl Default for LoadMeter {
    fn default() -> Self {
        Self::new()
    }
}

impl LoadMeter {
    /// Creates a meter averaging CPU usage over [`DEFAULT_WINDOW`] (15 seconds).
    pub fn new() -> Self {
        Self::with_window(DEFAULT_WINDOW)
    }

    /// Creates a meter averaging CPU usage over `window`.
    pub fn with_window(window: Duration) -> Self {
        Self {
            window,
            samples: VecDeque::new(),
        }
    }

    /// The averaging window of this meter.
    pub fn window(&self) -> Duration {
        self.window
    }

    /// Takes a live CPU sample from the OS and returns the average CPU usage
    /// over the window as a share in `0.0..=1.0`, or `None` if unavailable or
    /// the window is not yet full.
    ///
    /// Outside Windows this always returns `None`.
    pub fn sample(&mut self) -> Option<f64> {
        let times = read_cpu_times()?;
        self.record(Instant::now(), times)
    }

    /// Records a CPU sample taken at `at` and returns the average CPU usage
    /// over the window, or `None` if the window is not yet full or a clock or
    /// counter went backwards.
    pub fn record(&mut self, at: Instant, times: CpuTimes) -> Option<f64> {
        if let Some(last) = self.samples.back().copied() {
            let Some(step) = at.checked_duration_since(last.at) else {
                // Clock went backwards: drop the old history and start fresh.
                self.samples.clear();
                self.samples.push_back(Sample { at, times });
                return None;
            };
            if !counters_monotonic(last.times, times) {
                // Counter went backwards: drop the old history and start fresh.
                self.samples.clear();
                self.samples.push_back(Sample { at, times });
                return None;
            }
            if step.is_zero() {
                if let Some(back) = self.samples.back_mut() {
                    back.times = times;
                }
                return self.usage();
            }
        }

        self.samples.push_back(Sample { at, times });

        // Drop samples that are older than the window, while keeping the newest
        // sample that is still at least `self.window` behind `at`.
        while self.samples.len() > 2 {
            let next_at = self.samples[1].at;
            if at.checked_duration_since(next_at) >= Some(self.window) {
                self.samples.pop_front();
            } else {
                break;
            }
        }

        self.usage()
    }

    /// Returns the average CPU usage over the currently buffered samples, or
    /// `None` if they do not span the full window.
    pub fn usage(&self) -> Option<f64> {
        let first = self.samples.front()?;
        let last = self.samples.back()?;
        let span = last.at.checked_duration_since(first.at)?;
        if span < self.window || self.samples.len() < 2 {
            return None;
        }
        last.times.usage_since(first.times)
    }
}

/// Returns true when every counter in `next` is at least `prev` and the
/// non-idle kernel time did not decrease.
fn counters_monotonic(prev: CpuTimes, next: CpuTimes) -> bool {
    let Some(d_idle) = next.idle.checked_sub(prev.idle) else {
        return false;
    };
    let Some(d_kernel) = next.kernel.checked_sub(prev.kernel) else {
        return false;
    };
    if next.user < prev.user {
        return false;
    }
    d_kernel >= d_idle
}

/// Free physical memory and free commit limit reported by the OS, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryStatus {
    /// Available physical memory (`ullAvailPhys` on Windows), in bytes.
    pub avail_phys: u64,
    /// Available commit charge (`ullAvailPageFile` on Windows), in bytes.
    pub avail_page_file: u64,
}

impl MemoryStatus {
    /// Returns available physical memory, limited by the free commit charge.
    pub fn available_bytes(self) -> u64 {
        self.avail_phys.min(self.avail_page_file)
    }
}

/// Returns the free physical memory of the whole PC, limited by the free commit
/// charge (`min(ullAvailPhys, ullAvailPageFile)`), in bytes.
///
/// Returns `None` outside Windows or if the OS query fails.
pub fn available_memory() -> Option<u64> {
    read_memory_status().map(MemoryStatus::available_bytes)
}

#[cfg(windows)]
fn read_cpu_times() -> Option<CpuTimes> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetSystemTimes;

    let mut idle = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut kernel = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut user = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };

    // SAFETY: All three pointers point to valid writable `FILETIME` structs for
    // the duration of the call.
    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    if ok == 0 {
        return None;
    }

    Some(CpuTimes {
        idle: filetime_to_u64(idle),
        kernel: filetime_to_u64(kernel),
        user: filetime_to_u64(user),
    })
}

#[cfg(windows)]
fn filetime_to_u64(ft: windows_sys::Win32::Foundation::FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

#[cfg(not(windows))]
fn read_cpu_times() -> Option<CpuTimes> {
    None
}

#[cfg(windows)]
fn read_memory_status() -> Option<MemoryStatus> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    // SAFETY: `MEMORYSTATUSEX` is a plain C struct; zero-initialization is
    // valid as long as `dwLength` is populated before the call.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = u32::try_from(std::mem::size_of::<MEMORYSTATUSEX>()).ok()?;

    // SAFETY: `status` points to valid writable memory with `dwLength` set to
    // its exact byte size.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    if ok == 0 {
        return None;
    }

    Some(MemoryStatus {
        avail_phys: status.ullAvailPhys,
        avail_page_file: status.ullAvailPageFile,
    })
}

#[cfg(not(windows))]
fn read_memory_status() -> Option<MemoryStatus> {
    None
}
