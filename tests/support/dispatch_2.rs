//! Shared helpers of the `dispatch_*` tests.

#![allow(dead_code)]

use super::support1::*;
use phase::state::LandRecord;

/// Records a landed `id` at the RFC 3339 time `at`, with no `left_at` yet.
pub fn landed_at(fx: &Fixture, id: &str, at: &str) {
    let id = id.to_string();
    let at = at.to_string();
    fx.edit_state(|state| {
        state.lands.push(LandRecord {
            task_id: id,
            sha: "0123456789abcdef0123456789abcdef01234567".to_string(),
            at,
            left_at: None,
        });
    });
}
