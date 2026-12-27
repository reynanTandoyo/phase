//! Tests of the heavy commands in the machine-wide queue (DEC-074), with the

#[path = "support/queue_run_1.rs"]
mod support1;
#[path = "support/queue_run_2.rs"]
mod support2;

use phase::queue::{Entry, Target, WaitStatus, spoken_duration};
use std::fs;
use std::path::PathBuf;
use support1::*;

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
