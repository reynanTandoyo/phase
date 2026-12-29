//! Flutter's version check and lock files in its SDK are no input of a test
//! (GitHub #77).

#[path = "support/select_trace.rs"]
mod support;

use phase::select::FileUniverse;
use phase::select::trace::{DigestContext, TraceLog, TraceRoots, digest_matches, normalize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use support::*;

const NOTES: [&str; 3] = [
    "flutter_version_check.stamp",
    "lockfile",
    "flutter.bat.lock",
];

fn abs(path: &Path) -> String {
    format!("abs:{}", path.display())
}

/// Makes the Flutter SDK folder `sdk` with its `bin` folder, which holds
/// `flutter.bat`, and returns the `bin/cache` folder of it.
fn sdk_cache(sdk: &Path) -> PathBuf {
    let bin = sdk.join("bin");
    fs::create_dir_all(bin.join("cache")).unwrap();
    fs::write(bin.join("flutter.bat"), "@echo off\n").unwrap();
    bin.join("cache")
}

/// Writes `content` with a modification time that differs from the earlier one.
fn rewrite(path: &Path, content: &str) {
    let before = fs::metadata(path).unwrap().modified().unwrap();
    fs::write(path, content).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(before + Duration::from_secs(2))
        .unwrap();
}

fn matches_now(root: &Path, recorded: &str, path: &str) -> bool {
    let universe = FileUniverse::from_git(root).unwrap();
    digest_matches(recorded, path, &DigestContext::new(root, &universe))
}

#[test]
fn the_notes_are_dropped_opened_absent_or_written() {
    let tmp = tempfile::tempdir().unwrap();
    // The SDK folder lies outside the repository.
    let cache = sdk_cache(&tmp.path().join("flutter"));
    let mut notes: Vec<PathBuf> = NOTES.iter().map(|name| cache.join(name)).collect();
    // A second SDK that has the Unix script `flutter` instead of `flutter.bat`.
    let script = tmp.path().join("script").join("bin");
    fs::create_dir_all(script.join("cache")).unwrap();
    fs::write(script.join("flutter"), "#!/bin/sh\n").unwrap();
    notes.extend(NOTES.iter().map(|name| script.join("cache").join(name)));
    if cfg!(windows) {
        // Windows compares names and folders without case.
        let upper = tmp.path().join("FLUTTER").join("BIN").join("CACHE");
        notes.push(upper.join("FLUTTER_VERSION_CHECK.STAMP"));
        notes.push(upper.join("Lockfile"));
        notes.push(upper.join("Flutter.Bat.Lock"));
    }
    let log = TraceLog {
        opened: trace_set(&notes),
        written: trace_set(&notes),
        absent: trace_set(&notes),
        listed: trace_set(&notes),
        ..TraceLog::default()
    };
    let observed = normalize(
        &log,
        &TraceRoots::new(tmp.path().join("repo")),
        &win_universe(),
    );
    assert!(
        observed.observations.is_empty(),
        "{:?}",
        slashed_lines(&observed)
    );
}

#[test]
fn the_version_json_and_engine_stamp_stay() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = sdk_cache(&tmp.path().join("flutter"));
    let kept = [
        cache.join("flutter.version.json"),
        cache.join("engine.stamp"),
        cache.join("flutter_tools.stamp"),
    ];
    let log = TraceLog {
        opened: trace_set(&kept),
        ..TraceLog::default()
    };
    let observed = normalize(
        &log,
        &TraceRoots::new(tmp.path().join("repo")),
        &win_universe(),
    );
    assert_eq!(
        observed.observations.len(),
        kept.len(),
        "{:?}",
        slashed_lines(&observed)
    );
}

#[test]
fn the_same_names_elsewhere_stay() {
    let tmp = tempfile::tempdir().unwrap();
    // A `bin` folder without `flutter.bat` or `flutter` is no SDK.
    let other = tmp.path().join("other").join("bin").join("cache");
    fs::create_dir_all(&other).unwrap();
    // The SDK's own `bin` and `flutter` folders, but not `bin/cache`.
    let cache = sdk_cache(&tmp.path().join("flutter"));
    let bin = cache.parent().unwrap();
    let mut kept: Vec<PathBuf> = NOTES.iter().map(|name| other.join(name)).collect();
    kept.push(bin.join("lockfile"));
    kept.push(cache.join("nested").join("lockfile"));
    kept.push(tmp.path().join("flutter").join("cache").join("lockfile"));
    let log = TraceLog {
        opened: trace_set(&kept),
        ..TraceLog::default()
    };
    let observed = normalize(
        &log,
        &TraceRoots::new(tmp.path().join("repo")),
        &win_universe(),
    );
    assert_eq!(
        observed.observations.len(),
        kept.len(),
        "{:?}",
        slashed_lines(&observed)
    );
}

#[test]
fn a_listing_of_the_cache_folder_does_not_change_when_a_note_appears() {
    let tmp = repo();
    let outside = tempfile::tempdir().unwrap();
    let cache = sdk_cache(&outside.path().join("flutter"));
    fs::write(cache.join("engine.stamp"), "x").unwrap();
    let dir = listed(&abs(&cache));
    let before = digest_of(tmp.path(), &dir);
    for name in NOTES {
        fs::write(cache.join(name), "x").unwrap();
    }
    assert_eq!(digest_of(tmp.path(), &dir), before);
    fs::write(cache.join("flutter.version.json"), "{}").unwrap();
    assert_ne!(digest_of(tmp.path(), &dir), before);
}

#[test]
fn an_old_record_of_the_version_check_matches_after_it_changed() {
    let tmp = repo();
    let outside = tempfile::tempdir().unwrap();
    let cache = sdk_cache(&outside.path().join("flutter"));
    let stamp = cache.join("flutter_version_check.stamp");
    let engine = cache.join("engine.stamp");
    fs::write(&stamp, "2026-12-28").unwrap();
    fs::write(&engine, "2026-12-28").unwrap();
    // What an older phase recorded for the files as they were.
    let recorded = "len:10:mtime:1";
    rewrite(&stamp, "2026-12-29");
    rewrite(&engine, "2026-12-29");
    assert!(matches_now(tmp.path(), recorded, &abs(&stamp)));
    // The same record of a file that is no note still does not match.
    assert!(!matches_now(tmp.path(), recorded, &abs(&engine)));
}
