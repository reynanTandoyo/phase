//! Shared helpers of the `select_store_*` tests.

#![allow(dead_code)]

use phase::select::store::{Observations, PassRecord, PassStore, TestList, TracedPass};
use phase::select::trace::Observation;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;

pub const AT: &str = "2026-12-27T00:00:00Z";

pub const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

/// A folder with a pass store.
pub struct Folder(pub TempDir);

impl Folder {
    pub fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    /// A folder whose store has the unit `base`. It observed so many files that
    /// the lines of a few units stay below a quarter of the main file.
    pub fn with_large_store() -> Self {
        let folder = Self::new();
        let mut store = folder.load();
        store.record_pass("base", record(shared_files(2000).into()));
        store.save().unwrap();
        folder
    }

    pub fn main(&self) -> PathBuf {
        self.0.path().join("passes.json")
    }

    pub fn second(&self) -> PathBuf {
        self.0.path().join("passes.added.jsonl")
    }

    pub fn load(&self) -> PassStore {
        PassStore::load_file(self.main()).unwrap()
    }

    pub fn main_json(&self) -> Value {
        serde_json::from_slice(&fs::read(self.main()).unwrap()).unwrap()
    }
}

/// `count` package files that every unit reads.
pub fn shared_files(count: usize) -> BTreeMap<Observation, String> {
    (0..count)
        .map(|n| {
            (
                Observation::Read(format!("abs:C:/web/node_modules/package-{n:04}/index.js")),
                format!("len:{n}:mtime:1766800000000000000:sha256:{n:064x}"),
            )
        })
        .collect()
}

/// A traced pass with `observations`.
pub fn record(observations: Observations) -> PassRecord {
    PassRecord {
        digest: "digest of the inputs".to_string(),
        toolchain: "node v24.1.0".to_string(),
        inputs: BTreeMap::from([("package.json".to_string(), "p1".to_string())]),
        trace: Some(TracedPass {
            observations,
            ignored: BTreeSet::new(),
            env: "env-1".to_string(),
            untraceable: None,
            phase_version: None,
            build_inputs: false,
        }),
        at: AT.to_string(),
        sha: SHA.to_string(),
    }
}

/// A traced pass that read only `path`, with the digest `digest`.
pub fn read(path: &str, digest: &str) -> PassRecord {
    let observation = Observation::Read(path.to_string());
    record(Observations::from_iter([(observation, digest.to_string())]))
}

/// The pass of the unit `id`, which read a file of its own.
pub fn own(id: &str) -> PassRecord {
    read(&format!("src/{id}.js"), &format!("blob of {id}"))
}

pub fn units(store: &PassStore) -> Vec<&str> {
    store.records().keys().map(String::as_str).collect()
}

pub fn list(file: &str) -> TestList {
    TestList {
        digest: "d".to_string(),
        files: BTreeSet::from([file.to_string()]),
        at: AT.to_string(),
        ..TestList::default()
    }
}
