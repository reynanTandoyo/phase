//! Integration tests for the lifecycle commands (`start`, `advance`, `back`,

#[path = "support/lifecycle.rs"]
mod support;

use phase::queue::{Queue, Request, Target};
use phase::state::PhaseKind;
use std::path::Path;
use std::process::Command;
use support::*;
use tempfile::TempDir;

#[test]
fn in_process_and_quiet_advance_do_not_queue_and_claim_nothing() {
    let exe = std::env::current_exe().unwrap();
    let run_probe = |mode: &str, queue_dir: &Path| {
        let output = Command::new(&exe)
            .args([
                "--exact",
                "quiet_advance_probe_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(QUIET_ADVANCE_PROBE_ENV, mode)
            .env("PHASE_QUEUE_DIR", queue_dir)
            .env_remove("PHASE_QUEUE_TOKEN")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "probe {mode} failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };

    // Empty queue: neither no-Ctx nor quiet-Ctx claims the screen.
    let free_queue = TempDir::new().unwrap();
    for mode in ["no_ctx", "quiet_ctx"] {
        run_probe(mode, free_queue.path());
        assert_eq!(Queue::at(free_queue.path()).snapshot().live.claim, None);
    }

    // Busy queue: another project holds the screen; neither mode waits or fails with --no-wait.
    let busy_queue = TempDir::new().unwrap();
    let holder = Fixture::new();
    start(&holder, &FakeTodo::default(), &[], &[]).unwrap();
    let cycle_id = holder.state().cycle_id.unwrap();
    holder.edit_state(|state| state.phase = PhaseKind::LiveTest);
    let queue = Queue::at(busy_queue.path());
    let guard = queue
        .acquire(
            &Request {
                target: Target::LiveTest,
                repo_root: holder.repo().root().to_path_buf(),
                expected_ms: None,
                alone: false,
                expected_peak_bytes: None,
            },
            false,
            |_| {},
        )
        .unwrap();
    assert!(
        guard
            .claim_screen(holder.repo().common_dir(), &cycle_id)
            .unwrap()
    );
    drop(guard);

    for mode in ["no_ctx", "quiet_ctx"] {
        run_probe(mode, busy_queue.path());
        assert_eq!(
            queue.snapshot().live.claim.unwrap().repo_root,
            holder.repo().root()
        );
    }
}
