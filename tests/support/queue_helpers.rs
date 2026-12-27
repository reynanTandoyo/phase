//! The helper process of the `queue_*` tests.

use super::*;
use phase::queue::{LandCheckLine, LandLine, lower_priority};

/// The name of the helper `name` of this file, for `--exact`. The helpers are
/// in the support file, so every program that starts one also has it.
pub fn helper_name(name: &str) -> String {
    let (_, module) = module_path!().split_once("::").unwrap();
    format!("{module}::{name}")
}

/// Not a test by itself: the body of the processes that other tests start.
#[test]
#[ignore = "a helper that other tests start"]
fn helper_process() {
    let Ok(role) = std::env::var(ROLE_ENV) else {
        return;
    };
    let path = std::env::var_os(PATH_ENV).unwrap();
    match role.as_str() {
        "acquire" => {
            let _guard = Queue::at(&path)
                .acquire(&request("helper", Target::Test), true, |_| {})
                .unwrap();
            // The parent kills this process long before.
            thread::sleep(DEADLINE);
        }
        "acquire-beside" => {
            let dir = Path::new(&path);
            let _guard = with_load(Queue::at(dir.join("queue")), || ROOM_FOR_FOUR)
                .acquire(&small_run(dir.join("helper")), true, |_| {})
                .unwrap();
            thread::sleep(DEADLINE);
        }
        "land" => {
            let _guard = LandLine::at(&path).acquire("T-099", |_| {}).unwrap();
            thread::sleep(DEADLINE);
        }
        "land-check" => {
            let _guard = LandCheckLine::at(&path).acquire("T-099", |_| {}).unwrap();
            thread::sleep(DEADLINE);
        }
        #[cfg(windows)]
        "lower" => {
            assert_eq!(lower_priority(), None);
            let status = helper("report", Path::new(&path)).status().unwrap();
            assert!(status.success());
        }
        #[cfg(windows)]
        "report" => {
            use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetPriorityClass};
            // SAFETY: the pseudo handle of the current process is always valid.
            let class = unsafe { GetPriorityClass(GetCurrentProcess()) };
            std::fs::write(&path, class.to_string()).unwrap();
        }
        other => panic!("unknown role {other}"),
    }
}
