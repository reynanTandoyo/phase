//! Shared helpers of the `state_*` tests.

#![allow(dead_code)]

use phase::state::{RunRecord, StampOutcome};

pub fn run_record(sha: &str, outcome: StampOutcome, duration_ms: u64) -> RunRecord {
    RunRecord {
        sha: sha.to_string(),
        at: "2026-12-16T09:00:00Z".to_string(),
        duration_ms,
        exit_code: if outcome == StampOutcome::Pass { 0 } else { 1 },
        outcome,
        steps: Vec::new(),
        selection: None,
    }
}
