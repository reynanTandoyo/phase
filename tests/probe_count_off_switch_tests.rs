//! Integration tests for `phase run probe` (T-319, DEC-076, GitHub #34).

#[path = "support/probe.rs"]
mod support;

use phase::cli::{RunArgs, RunProbeArgs, RunTarget, StartArgs};
use phase::cmd::Ctx;
use phase::cmd::lifecycle::{Lifecycle, run_in};
use phase::cmd::run::run as run_cmd;
use phase::error::{EXIT_REFUSED, PhaseError};
use phase::integrity;
use phase::state::{JournalEntry, PhaseKind};
use serde_json::json;
use std::fs;
use std::sync::{Arc, Barrier};
use std::thread;
use support::*;

// ------------------------------------------------------------------ count & off switch

#[test]
fn sixth_probe_is_refused_and_phase_start_resets_count_to_zero() {
    let env = Env::new(PhaseKind::Code, DEFAULT_TOML);

    for nth in 1..=5 {
        let report = env
            .run(&format!("probe {nth}"), helper_cmd(&["ok"]))
            .expect("probes 1..=5 should succeed");
        assert_eq!(report.data["number"], nth);
        assert_eq!(report.data["limit"], 5);
        assert_eq!(env.state().probes_used, nth);
    }

    let marker = env.repo.root().join("sixth-ran.txt");
    let err = env
        .run(
            "sixth probe",
            helper_cmd(&["touch", &marker.display().to_string()]),
        )
        .expect_err("sixth probe must be refused");
    assert_eq!(err.code(), "gate_refused");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.to_string().contains("5 of 5"), "{err}");
    assert!(!marker.exists(), "sixth probe must not execute");
    assert_eq!(env.state().probes_used, 5);
    assert_eq!(env.probe_entries().len(), 5);

    // Move to DONE and start a fresh cycle: probes_used resets to 0 and is omitted.
    env.store
        .mutate_locked_with_journal(
            JournalEntry::new("owner", "set", json!({"from": "CODE", "to": "DONE"})),
            |state| {
                state.phase = PhaseKind::Done;
                Ok(())
            },
        )
        .unwrap();
    let start_args = StartArgs {
        only: Vec::new(),
        exclude: Vec::new(),
    };
    run_in(&Lifecycle::Start(&start_args), &env.repo, &NoTasks).unwrap();

    let fresh = env.state();
    assert_eq!(fresh.phase, PhaseKind::Code);
    assert_eq!(fresh.probes_used, 0);
    let raw_state = fs::read_to_string(env.store.state_path()).unwrap();
    assert!(!raw_state.contains("probes_used"), "{raw_state}");
    integrity::verify(&env.store).unwrap();

    // A new probe works in the new cycle.
    let report = env
        .run("first probe of next cycle", helper_cmd(&["ok"]))
        .unwrap();
    assert_eq!(report.data["number"], 1);
    assert_eq!(env.state().probes_used, 1);
}

#[test]
fn two_concurrent_workers_cannot_both_take_the_last_probe_slot() {
    let env = Env::new(PhaseKind::Code, DEFAULT_TOML);
    // Use 4 of the 5 probes first so only 1 slot remains.
    env.store
        .mutate_locked_with_journal(JournalEntry::new("test", "setup", json!({})), |state| {
            state.probes_used = 4;
            Ok(())
        })
        .unwrap();

    let barrier = Arc::new(Barrier::new(2));
    let root = env.repo.root().to_path_buf();
    let m1 = root.join("race-1.txt");
    let m2 = root.join("race-2.txt");

    let handles: Vec<_> = [(1, m1.clone()), (2, m2.clone())]
        .into_iter()
        .map(|(id, marker)| {
            let barrier = Arc::clone(&barrier);
            let dir = root.clone();
            thread::spawn(move || {
                barrier.wait();
                let args = RunArgs {
                    target: RunTarget::Probe(RunProbeArgs {
                        reason: format!("race worker {id}"),
                        command: helper_cmd(&["touch", &marker.display().to_string()]),
                    }),
                    no_wait: false,
                    priority: None,
                };
                let ctx = Ctx {
                    json: true,
                    dir,
                    quiet: true,
                };
                run_cmd(&args, &ctx)
            })
        })
        .collect();

    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let ok_count = results.iter().filter(|r| r.is_ok()).count();
    let refused_count = results
        .iter()
        .filter(|r| matches!(r, Err(PhaseError::GateRefused { .. })))
        .count();
    assert_eq!(ok_count, 1, "exactly one worker may take the last probe");
    assert_eq!(refused_count, 1, "the second worker must be refused");
    assert_eq!(
        usize::from(m1.exists()) + usize::from(m2.exists()),
        1,
        "only the winning probe command may execute"
    );
    assert_eq!(env.state().probes_used, 5);
    integrity::verify(&env.store).unwrap();
}

#[test]
fn probe_minutes_zero_and_probes_per_cycle_zero_switch_probes_off() {
    let off_minutes = Env::new(
        PhaseKind::Code,
        &format!("probe_minutes = 0\n{DEFAULT_TOML}"),
    );
    let marker = off_minutes.repo.root().join("should-not-run.txt");
    let err = off_minutes
        .run(
            "probe while off",
            helper_cmd(&["touch", &marker.display().to_string()]),
        )
        .expect_err("probe_minutes = 0 must refuse");
    assert_eq!(err.code(), "gate_refused");
    assert!(err.to_string().contains("probe_minutes = 0"), "{err}");
    assert!(!marker.exists());
    assert_eq!(off_minutes.state().probes_used, 0);

    let off_count = Env::new(
        PhaseKind::Code,
        &format!("probes_per_cycle = 0\n{DEFAULT_TOML}"),
    );
    let err = off_count
        .run("probe while count 0", helper_cmd(&["ok"]))
        .expect_err("probes_per_cycle = 0 must refuse");
    assert_eq!(err.code(), "gate_refused");
    assert!(err.to_string().contains("probes_per_cycle = 0"), "{err}");
    assert_eq!(off_count.state().probes_used, 0);
}
