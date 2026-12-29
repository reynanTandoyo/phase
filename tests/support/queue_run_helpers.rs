//! The helper processes of the `queue_run_*` tests.

use super::*;

/// The name of the helper `name` of this file, for `--exact`. The helpers are
/// in the support file, so every program that starts one also has it.
pub fn helper_name(name: &str) -> String {
    let (_, module) = module_path!().split_once("::").unwrap();
    format!("{module}::{name}")
}

#[cfg(not(windows))]
fn priority_class() -> u32 {
    0
}

#[cfg(windows)]
fn priority_class() -> u32 {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetPriorityClass};
    // SAFETY: the pseudo handle of the current process is always valid.
    unsafe { GetPriorityClass(GetCurrentProcess()) }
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

/// Not a test by itself: the body of `test_cmd`, `build_cmd` and `live_check_cmd`.
/// The repeat of failed steps (DEC-101) has marks of its own and passes, except
/// the first one after `Project::fail_in_place`.
#[test]
#[ignore = "a helper that other tests start"]
fn helper_process() {
    use std::io::Write;

    let Some(marks) = std::env::var_os(MARKS_ENV).map(PathBuf::from) else {
        return;
    };
    if std::env::var_os("PHASE_RETRY_ALONE").is_some() {
        if fs::remove_file(marks.join("fail_in_place")).is_ok() {
            println!("\nPHASE-STEP helper failed 0.1");
            let _ = std::io::stdout().flush();
            std::process::exit(1);
        }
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
#[ignore = "a helper that other tests start"]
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
