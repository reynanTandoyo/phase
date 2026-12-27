//! Integration tests for `phase land` (T-115, T-116, T-117, T-118, T-119, DEC-037),

#[path = "support/land_1.rs"]
mod support1;
#[path = "support/land_2.rs"]
mod support2;

use phase::cmd::finish::same_path;
use phase::cmd::land::shared_land_check_target_dir;

use phase::queue::{LandCheckLine, LandLine};
use phase::state::PhaseKind;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};
use support1::*;
use support2::*;

#[test]
fn under_lock_rust_check_uses_shared_target_dir_without_joining_land_check_line() {
    let env = TestRepo::new();
    setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
    env.use_builtin_rust_land_check();

    let wt = add_rust_worktree(&env, "t-001", "one.rs");
    assert!(!wt.join("target").exists());
    env.set_state(PhaseKind::Code, vec![record("T-001", &wt, "t-001")]);

    let fake_cargo = install_fake_cargo(env.tmp.path());
    let log = env.tmp.path().join("cargo-events.log");
    let land_line = LandLine::at(env.repo.phase_dir());
    let check_line = LandCheckLine::at(env.repo.phase_dir());

    let out = thread::scope(|scope| {
        let land_holder = land_line.acquire("T-009", |_| {}).unwrap();
        let t1 = scope.spawn(|| {
            run_phase_land_with_fake_cargo(&wt, &fake_cargo, &log, None, None, &["land", "T-001"])
        });
        let deadline = Instant::now();
        while !land_line
            .snapshot()
            .waiting
            .iter()
            .any(|entry| entry.task == "T-001")
        {
            assert!(
                deadline.elapsed() < Duration::from_secs(120),
                "T-001 never joined land line"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !check_line.snapshot().busy,
            "pre-lock check must have released land-check line"
        );

        // Hold the land-check line while forcing T-001 to repeat its check under the land lock.
        let check_holder = check_line
            .acquire("T-008", |wait| panic!("unexpected wait: {wait:?}"))
            .unwrap();
        env.commit_on_main(
            "crates/app/src/other.rs",
            "pub fn other() -> i32 { 2 }\n",
            "T-009: add other.rs",
        );
        drop(land_holder);

        let out = t1.join().unwrap();
        assert_eq!(
            check_line
                .snapshot()
                .holder
                .as_ref()
                .map(|h| h.task.as_str()),
            Some("T-008")
        );
        assert!(check_line.snapshot().waiting.is_empty());
        drop(check_holder);
        out
    });

    assert!(
        out.status.success(),
        "phase land failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let events = parse_cargo_events(&log);
    assert_eq!(events.len(), 4, "{events:?}");
    let (pairs, remainder) = events.as_chunks::<2>();
    assert!(remainder.is_empty(), "{events:?}");
    let expected_dir = shared_land_check_target_dir(env.root());
    for [enter, leave] in pairs {
        assert_eq!(enter.0, "enter", "{events:?}");
        assert_eq!(leave.0, "leave", "{events:?}");
        assert!(
            same_path(Path::new(&enter.2), &expected_dir),
            "expected {}, got {}",
            expected_dir.display(),
            enter.2
        );
    }
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains("waiting for the land check"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
