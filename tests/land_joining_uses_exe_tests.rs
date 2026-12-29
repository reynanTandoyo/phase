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
fn under_lock_rust_check_uses_shared_target_dir_and_waits_on_land_check_line() {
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
    let expected_dir = shared_land_check_target_dir(env.root());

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
        assert_eq!(parse_cargo_events(&log).len(), 2);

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

        let deadline = Instant::now();
        while !check_line
            .snapshot()
            .waiting
            .iter()
            .any(|entry| entry.task == "T-001")
        {
            assert!(
                deadline.elapsed() < Duration::from_secs(120),
                "T-001 under-lock check never joined land-check line"
            );
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(300));
        assert_eq!(
            land_line
                .snapshot()
                .holder
                .as_ref()
                .map(|h| h.task.as_str()),
            Some("T-001")
        );
        assert_eq!(
            parse_cargo_events(&log).len(),
            2,
            "under-lock check must wait while another process holds LandCheckLine"
        );
        assert!(
            !expected_dir.join("tree/crates/app/src/other.rs").exists(),
            "under-lock check must wait before preparing target/phase-land-check/tree"
        );

        drop(check_holder);
        t1.join().unwrap()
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
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("waiting for the land check, held by T-008 (pid "),
        "{stderr}"
    );
    assert!(expected_dir.join("tree/crates/app/src/other.rs").is_file());
    assert!(expected_dir.join("tree.index").is_file());
    assert!(!check_line.snapshot().busy);
    assert!(check_line.snapshot().waiting.is_empty());
}
