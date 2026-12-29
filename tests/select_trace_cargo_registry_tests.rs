//! What cargo downloads for every project of the PC is no input of a test
//! (GitHub #86).

#[path = "support/select_trace.rs"]
mod support;

use phase::select::FileUniverse;
use phase::select::trace::{DigestContext, TraceLog, TraceRoots, digest_matches, normalize};
use std::fs;
use std::path::{Path, PathBuf};
use support::*;

const INDEX_FILE: &str = "index/index.crates.io-1949cf8c6b5b557f/.cache/bi/tf/bitflags";

/// Makes the registry folder of the cargo home `home`, as cargo does.
fn registry(home: &Path) -> PathBuf {
    let registry = home.join("registry");
    fs::create_dir_all(&registry).unwrap();
    fs::write(registry.join("CACHEDIR.TAG"), "Signature: ...\n").unwrap();
    registry
}

fn observed(paths: &[PathBuf], root: &Path) -> Vec<String> {
    let log = TraceLog {
        opened: trace_set(paths),
        written: trace_set(paths),
        absent: trace_set(paths),
        listed: trace_set(paths),
        ..TraceLog::default()
    };
    let observed = normalize(&log, &TraceRoots::new(root.join("repo")), &win_universe());
    slashed_lines(&observed)
}

#[test]
fn the_index_and_the_packages_are_dropped() {
    let tmp = tempfile::tempdir().unwrap();
    // The usual home of cargo, and one that `CARGO_HOME` names.
    for home in [".cargo", "own-home"] {
        let registry = registry(&tmp.path().join(home));
        let paths = [
            registry.join("index"),
            registry.join(INDEX_FILE),
            registry.join("cache/index.crates.io-1/bitflags-2.9.0.crate"),
            registry.join("src/index.crates.io-1/bitflags-2.9.0/src/lib.rs"),
        ];
        assert_eq!(observed(&paths, tmp.path()), [""; 0], "{home}");
    }
}

#[test]
fn other_files_of_cargo_and_other_registry_folders_stay() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join(".cargo");
    let registry = registry(&home);
    // No folder of cargo: it has no `CACHEDIR.TAG`.
    let other = tmp.path().join("app/registry");
    fs::create_dir_all(&other).unwrap();
    for path in [
        home.join("config.toml"),
        registry.join("notes.txt"),
        other.join("index/list.json"),
        other.join("src/lib.rs"),
    ] {
        assert!(
            !observed(std::slice::from_ref(&path), tmp.path()).is_empty(),
            "{}",
            path.display()
        );
    }
}

#[test]
fn a_record_of_an_older_phase_matches_after_another_project_updated() {
    let tmp = repo();
    let outside = tempfile::tempdir().unwrap();
    let file = registry(outside.path()).join(INDEX_FILE);
    let universe = FileUniverse::from_git(tmp.path()).unwrap();
    let context = DigestContext::new(tmp.path(), &universe);
    let path = format!("abs:{}", file.display());
    let recorded = format!("len:3:mtime:1:sha256:{}", "0".repeat(64));
    assert!(digest_matches(&recorded, &path, &context));

    let other = outside.path().join("other/index/bitflags");
    let path = format!("abs:{}", other.display());
    assert!(!digest_matches(&recorded, &path, &context));
}
