//! Flutter's notes about build hooks are no input of a test (T-441, GitHub #72).

#[path = "support/select_trace.rs"]
mod support;

use phase::select::FileUniverse;
use phase::select::trace::{DigestContext, TraceLog, TraceRoots, digest_matches, normalize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use support::*;

const NOTES: [&str; 4] = [
    ".lock",
    "stdout.txt",
    "stderr.txt",
    "dependencies.dependencies_hash_file.json",
];

fn runner(base: &Path) -> PathBuf {
    base.join(".dart_tool").join("hooks_runner")
}

fn abs(path: &Path) -> String {
    format!("abs:{}", path.display())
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
    // The package folder lies outside the repository.
    let hooks = runner(&tmp.path().join("package"));
    let hash = hooks.join("sqlite3").join("4b2e9d01");
    let mut notes: Vec<PathBuf> = NOTES.iter().map(|name| hash.join(name)).collect();
    notes.push(hooks.join("shared").join("sqlite3").join(".lock"));
    if cfg!(windows) {
        notes.push(
            tmp.path()
                .join("app")
                .join(".Dart_Tool")
                .join("Hooks_Runner")
                .join("pkg")
                .join("ab")
                .join("STDOUT.TXT"),
        );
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
    assert!(observed.observations.is_empty(), "{observed:?}");
}

#[test]
fn the_same_names_elsewhere_stay() {
    let tmp = tempfile::tempdir().unwrap();
    let hooks = runner(tmp.path());
    let hash = hooks.join("sqlite3").join("4b2e9d01");
    let shared = hooks.join("shared").join("sqlite3");
    let kept = [
        tmp.path().join("other").join("stdout.txt"),
        tmp.path().join("hooks_runner/p/h/stderr.txt"),
        hooks.join("sqlite3").join("stdout.txt"),
        hash.join("out").join("stdout.txt"),
        hash.join("out").join(".lock"),
        hash.join("input.json"),
        hash.join("output.json"),
        hash.join("hook.dill"),
        hash.join("hook.dill.d"),
        hash.join("hook.dependencies_hash_file.json"),
        shared.join("stdout.txt"),
        shared.join("build").join(".lock"),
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
fn output_json_counts_without_its_time_stamp() {
    let tmp = repo();
    let outside = tempfile::tempdir().unwrap();
    let hash = runner(outside.path()).join("sqlite3").join("4b2e9d01");
    fs::create_dir_all(&hash).unwrap();
    let output = hash.join("output.json");
    let json =
        |time: &str, asset: &str| format!(r#"{{"assets":["{asset}"],"timestamp":"{time}"}}"#);
    fs::write(&output, json("2026-12-27 10:00:00.000000", "a.dll")).unwrap();
    let path = abs(&output);
    let recorded = digest_of(tmp.path(), &read(&path));

    rewrite(&output, &json("2026-12-28 11:22:33.444444", "a.dll"));
    assert!(matches_now(tmp.path(), &recorded, &path));
    rewrite(&output, &json("2026-12-28 11:22:33.444444", "b.dll"));
    assert!(!matches_now(tmp.path(), &recorded, &path));
}

#[test]
fn a_changed_library_in_the_shared_build_folder_does_not_match() {
    let tmp = repo();
    let outside = tempfile::tempdir().unwrap();
    let build = runner(outside.path())
        .join("shared")
        .join("sqlite3")
        .join("build");
    fs::create_dir_all(&build).unwrap();
    let library = build.join("sqlite3.dll");
    fs::write(&library, "one").unwrap();
    let path = abs(&library);
    let recorded = digest_of(tmp.path(), &read(&path));
    rewrite(&library, "two");
    assert!(!matches_now(tmp.path(), &recorded, &path));
}

#[test]
fn an_old_record_of_a_note_matches_after_it_changed() {
    let tmp = repo();
    let outside = tempfile::tempdir().unwrap();
    let hash = runner(outside.path()).join("sqlite3").join("4b2e9d01");
    fs::create_dir_all(&hash).unwrap();
    let note = hash.join("dependencies.dependencies_hash_file.json");
    fs::write(&note, "{}").unwrap();
    let path = abs(&note);
    // What an older phase recorded for the file as it was.
    let recorded = "len:2:mtime:1";
    rewrite(&note, r#"{"PATH":"other"}"#);
    assert!(matches_now(tmp.path(), recorded, &path));
}

#[test]
fn a_folder_listing_does_not_change_when_a_note_appears() {
    let tmp = repo();
    let outside = tempfile::tempdir().unwrap();
    let hooks = runner(outside.path());
    let hash = hooks.join("sqlite3").join("4b2e9d01");
    let shared = hooks.join("shared").join("sqlite3");
    fs::create_dir_all(&hash).unwrap();
    fs::create_dir_all(&shared).unwrap();
    let hash_dir = listed(&abs(&hash));
    let shared_dir = listed(&abs(&shared));
    let hash_before = digest_of(tmp.path(), &hash_dir);
    let shared_before = digest_of(tmp.path(), &shared_dir);
    for name in NOTES {
        fs::write(hash.join(name), "x").unwrap();
    }
    fs::write(shared.join(".lock"), "x").unwrap();
    assert_eq!(digest_of(tmp.path(), &hash_dir), hash_before);
    assert_eq!(digest_of(tmp.path(), &shared_dir), shared_before);
    fs::write(hash.join("input.json"), "{}").unwrap();
    assert_ne!(digest_of(tmp.path(), &hash_dir), hash_before);
}
