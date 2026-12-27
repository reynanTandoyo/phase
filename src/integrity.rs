//! Hash-chained integrity verification and owner repair for `state.json` and
//! `journal.jsonl` (DEC-017, DEC-009).
//!
//! Every journal entry records:
//! - `prev_hash`: the `hash` of the preceding journal entry (`None` for the first entry)
//! - `state_hash`: SHA-256 of the canonical JSON of [`CycleState`] without `journal_head`
//! - `hash`: SHA-256 of `prev_hash` concatenated with the canonical JSON of the
//!   [`JournalEntry`] without its hash fields (`prev_hash`, `state_hash`, `hash`)
//!
//! `state.json` records the latest entry's `hash` in `journal_head`.
//!
//! Every gate calls [`verify`] so tampered or corrupted state/journal fails
//! closed until the owner runs `phase repair`. The fast-path guard uses
//! [`StateStore::read_unlocked`] directly and never calls [`verify`], so it
//! continues to fail open (DEC-009).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::atomic::write_atomic_str;
use crate::error::PhaseError;
use crate::lock::FileLock;
use crate::owner::{self, Permit};
use crate::state::{CycleState, JournalEntry, StateStore};

/// Summary returned by [`repair`] and [`repair_store`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairReport {
    /// Human-readable descriptions of every integrity mismatch found before repair.
    pub mismatches: Vec<String>,
    /// Number of existing journal entries whose chain hashes were rebuilt.
    pub entries_rebuilt: usize,
    /// New `journal_head` hash written to `state.json` after appending the repair entry.
    pub new_head: String,
}

/// Computes the SHA-256 hex digest of the canonical JSON of `state` with
/// `journal_head` cleared.
pub fn hash_state(state: &CycleState) -> Result<String, PhaseError> {
    let mut normalized = state.clone();
    normalized.journal_head = None;
    let value = serde_json::to_value(&normalized).map_err(|err| {
        PhaseError::integrity_error(format!("failed to serialize state for hashing: {err}"))
    })?;
    let canonical = canonical_json(&value)?;
    Ok(sha256_hex(canonical.as_bytes()))
}

/// Computes the SHA-256 hex digest of `prev_hash` (empty string when `None`)
/// concatenated with the canonical JSON of `entry` without its hash fields
/// (`prev_hash`, `state_hash`, `hash`).
pub fn hash_entry(prev_hash: Option<&str>, entry: &JournalEntry) -> Result<String, PhaseError> {
    let mut normalized = entry.clone();
    normalized.prev_hash = None;
    normalized.state_hash = None;
    normalized.hash = None;
    let value = serde_json::to_value(&normalized).map_err(|err| {
        PhaseError::integrity_error(format!(
            "failed to serialize journal entry for hashing: {err}"
        ))
    })?;
    let canonical = canonical_json(&value)?;

    let mut hasher = Sha256::new();
    if let Some(prev) = prev_hash {
        hasher.update(prev.as_bytes());
    }
    hasher.update(canonical.as_bytes());
    Ok(hex_encode(&hasher.finalize()))
}

/// Inspects `state.json` and `journal.jsonl` and returns every integrity
/// mismatch found. An empty vector means the chain and state are consistent.
pub fn diagnose(store: &StateStore) -> Result<Vec<String>, PhaseError> {
    let state = store.read_unlocked()?;
    let entries = store.read_journal()?;
    diagnose_parts(&state, &entries)
}

/// Verifies the hash chain of `journal.jsonl` and confirms that `state.json`'s
/// `journal_head` and content hash match the latest journal entry.
///
/// Returns `Err(PhaseError::IntegrityError { .. })` on any mismatch or
/// corruption. Never called by [`StateStore::read_unlocked`].
pub fn verify(store: &StateStore) -> Result<(), PhaseError> {
    let mismatches = diagnose(store)?;
    if let Some(first) = mismatches.first() {
        return Err(integrity_err(first.clone()));
    }
    Ok(())
}

/// Repair entry point for `phase repair`, run from the folder `dir`.
///
/// Requires a reason or a terminal ([`owner::authorize`]), rebuilds the hash
/// chain from the current `state.json` and `journal.jsonl`, and appends a
/// `"repair"` journal entry recording the mismatches that were repaired.
pub fn repair(
    store: &StateStore,
    dir: &Path,
    reason: Option<&str>,
) -> Result<(RepairReport, Permit), PhaseError> {
    let permit = owner::authorize("repair", "phase repair", dir, reason)?;
    let report = repair_as(store, permit.actor, permit.reason.as_deref())?;
    Ok((report, permit))
}

/// Rebuilds the hash chain of `store` under the exclusive OS lock and appends a
/// `"repair"` journal entry attributed to `agent`.
///
/// Callers implementing CLI commands must call [`repair`] instead.
pub fn repair_store(store: &StateStore, agent: &str) -> Result<RepairReport, PhaseError> {
    repair_as(store, agent, None)
}

fn repair_as(
    store: &StateStore,
    agent: &str,
    reason: Option<&str>,
) -> Result<RepairReport, PhaseError> {
    let _lock = FileLock::acquire(store.lock_path())?;
    let mut state = store.read_unlocked()?;
    let mut entries = store.read_journal()?;

    let mismatches = diagnose_parts(&state, &entries)?;
    let entries_rebuilt = entries.len();

    let mut prev_hash: Option<String> = None;
    for entry in &mut entries {
        entry.prev_hash = prev_hash.clone();
        if entry.state_hash.is_none() {
            entry.state_hash = Some(hash_state(&state)?);
        }
        let recomputed = hash_entry(prev_hash.as_deref(), entry)?;
        entry.hash = Some(recomputed.clone());
        prev_hash = Some(recomputed);
    }

    let current_state_hash = hash_state(&state)?;
    let mut repair_entry = JournalEntry::new(
        agent,
        "repair",
        json!({
            "mismatches": mismatches,
            "entries_rebuilt": entries_rebuilt,
            "reason": reason,
        }),
    );
    let repair_hash = hash_entry(prev_hash.as_deref(), &repair_entry)?;
    repair_entry.prev_hash = prev_hash;
    repair_entry.state_hash = Some(current_state_hash);
    repair_entry.hash = Some(repair_hash.clone());
    entries.push(repair_entry);

    state.journal_head = Some(repair_hash.clone());

    fs::create_dir_all(store.phase_dir())?;

    let mut journal_buf = String::new();
    for entry in &entries {
        let line = serde_json::to_string(entry).map_err(|err| {
            PhaseError::integrity_error(format!("failed to serialize journal entry: {err}"))
        })?;
        journal_buf.push_str(&line);
        journal_buf.push('\n');
    }
    write_atomic_str(store.journal_path(), &journal_buf)?;

    let mut state_buf = serde_json::to_string_pretty(&state).map_err(|err| {
        PhaseError::integrity_error(format!("failed to serialize phase state: {err}"))
    })?;
    state_buf.push('\n');
    write_atomic_str(store.state_path(), &state_buf)?;

    Ok(RepairReport {
        mismatches,
        entries_rebuilt,
        new_head: repair_hash,
    })
}

fn diagnose_parts(state: &CycleState, entries: &[JournalEntry]) -> Result<Vec<String>, PhaseError> {
    let mut mismatches = Vec::new();

    if entries.is_empty() {
        if let Some(head) = &state.journal_head {
            mismatches.push(format!(
                "state.json has journal_head '{head}' but journal.jsonl is empty"
            ));
        } else if state != &CycleState::default() {
            mismatches.push(
                "state.json is non-default but journal.jsonl is empty and journal_head is missing"
                    .to_string(),
            );
        }
        return Ok(mismatches);
    }

    let mut expected_prev: Option<String> = None;
    for (idx, entry) in entries.iter().enumerate() {
        let line = idx + 1;
        if entry.prev_hash != expected_prev {
            mismatches.push(format!(
                "journal entry {line}: prev_hash mismatch (expected {:?}, found {:?})",
                expected_prev, entry.prev_hash
            ));
        }

        if entry.state_hash.is_none() {
            mismatches.push(format!("journal entry {line}: missing state_hash"));
        }

        let expected_hash = hash_entry(expected_prev.as_deref(), entry)?;
        match &entry.hash {
            Some(recorded) if recorded == &expected_hash => {
                expected_prev = Some(recorded.clone());
            }
            Some(recorded) => {
                mismatches.push(format!(
                    "journal entry {line}: hash mismatch (expected {expected_hash}, found {recorded})"
                ));
                expected_prev = Some(recorded.clone());
            }
            None => {
                mismatches.push(format!("journal entry {line}: missing hash"));
                expected_prev = Some(expected_hash);
            }
        }
    }

    if let Some(last) = entries.last() {
        if state.journal_head != last.hash {
            mismatches.push(format!(
                "state.json journal_head mismatch (state has {:?}, latest journal entry has {:?})",
                state.journal_head, last.hash
            ));
        }

        let actual_state_hash = hash_state(state)?;
        if last.state_hash.as_deref() != Some(actual_state_hash.as_str()) {
            mismatches.push(format!(
                "state.json content hash mismatch (computed {actual_state_hash}, latest journal entry recorded {:?})",
                last.state_hash
            ));
        }
    }

    Ok(mismatches)
}

fn integrity_err(reason: String) -> PhaseError {
    PhaseError::integrity_error(reason)
        .with_hint(
            "run `phase repair` from an interactive owner terminal to rebuild the hash chain",
        )
        .with_fix("phase repair")
}

fn canonical_json(value: &Value) -> Result<String, PhaseError> {
    let sorted = sort_value(value);
    serde_json::to_string(&sorted).map_err(|err| {
        PhaseError::integrity_error(format!("failed to encode canonical JSON: {err}"))
    })
}

fn sort_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let ordered: BTreeMap<&String, Value> =
                map.iter().map(|(k, v)| (k, sort_value(v))).collect();
            let mut out = Map::new();
            for (k, v) in ordered {
                out.insert(k.clone(), v);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(sort_value).collect()),
        other => other.clone(),
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex_encode(&digest)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}
