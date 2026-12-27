//! The helper processes of the `land_*` tests.

use super::*;
use phase::lock::FileLock;
use std::io::Write;
use std::thread;
use std::time::{Duration, Instant};

/// The name of the helper `name` of this file, for `--exact`. The helpers are
/// in the support file, so every program that starts one also has it.
pub fn helper_name(name: &str) -> String {
    let (_, module) = module_path!().split_once("::").unwrap();
    format!("{module}::{name}")
}

#[cfg(windows)]
fn current_priority_class() -> u32 {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetPriorityClass};
    // SAFETY: the pseudo handle of the current process is always valid.
    unsafe { GetPriorityClass(GetCurrentProcess()) }
}

#[cfg(not(windows))]
fn current_priority_class() -> u32 {
    0
}

fn append_cargo_event(log_path: &Path, kind: &str, task: &str, target_dir: &str) {
    let mut lock_os = log_path.as_os_str().to_os_string();
    lock_os.push(".lock");
    let _lock = FileLock::acquire(PathBuf::from(lock_os)).unwrap();
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
        .unwrap();
    writeln!(file, "{kind}\t{task}\t{target_dir}").unwrap();
}

/// Not a test by itself: invoked as `land_check_cmd` to record its own priority
/// class to `PRIORITY_OUT_ENV`.
#[test]
#[ignore = "a helper that other tests start"]
fn land_priority_helper() {
    let Some(out) = std::env::var_os(PRIORITY_OUT_ENV) else {
        return;
    };
    fs::write(out, current_priority_class().to_string()).unwrap();
}

/// Not a test by itself: invoked by a fake `cargo` wrapper on `PATH` to record
/// `CARGO_TARGET_DIR` and optionally pause on a barrier file.
#[test]
#[ignore = "a helper that other tests start"]
fn fake_cargo_helper() {
    let Some(log_path) = std::env::var_os(FAKE_CARGO_LOG_ENV) else {
        return;
    };
    let log_path = PathBuf::from(log_path);
    let task = std::env::var("PHASE_TASK").unwrap_or_else(|_| "<unknown>".to_owned());
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .filter(|value| !value.is_empty())
        .map_or_else(
            || UNSET_TARGET_DIR.to_owned(),
            |value| value.to_string_lossy().into_owned(),
        );

    append_cargo_event(&log_path, "enter", &task, &target_dir);

    if let Some(barrier_dir) = std::env::var_os(FAKE_CARGO_BARRIER_DIR_ENV) {
        let barrier_dir = PathBuf::from(barrier_dir);
        fs::write(barrier_dir.join(format!("{task}.started")), "started\n").unwrap();
        if barrier_dir.join(format!("{task}.wait")).is_file() {
            let go = barrier_dir.join(format!("{task}.go"));
            let deadline = Instant::now();
            while !go.is_file() {
                assert!(
                    deadline.elapsed() < Duration::from_secs(120),
                    "fake_cargo_helper timed out waiting for {}",
                    go.display()
                );
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    append_cargo_event(&log_path, "leave", &task, &target_dir);
}
