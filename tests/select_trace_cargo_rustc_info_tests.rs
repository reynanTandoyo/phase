//! Tests for the trace model of traced test selection (T-198): merging trace

#[path = "support/select_trace.rs"]
mod support;

use phase::select::trace::{TraceLog, TraceRoots, normalize};
use std::fs;
use support::*;

#[test]
fn rustc_info_in_a_cargo_target_folder_is_dropped_and_the_rest_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("target");
    cargo_target(&target);
    let info = target.join(".rustc_info.json");
    fs::write(&info, "{}").unwrap();
    let log = TraceLog {
        opened: trace_set(&[info.clone(), target.join("CACHEDIR.TAG")]),
        written: trace_set(std::slice::from_ref(&info)),
        listed: trace_set(std::slice::from_ref(&target)),
        absent: trace_set(std::slice::from_ref(&info)),
        ..TraceLog::default()
    };
    let observed = normalize(
        &log,
        &TraceRoots::new(tmp.path().join("repo")),
        &win_universe(),
    );
    let lines = slashed_lines(&observed);
    // The file is gone whichever way the run touched it; the tag file and the
    // target folder stay.
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(names(&lines, "read", "/target/CACHEDIR.TAG"), "{lines:?}");
    assert!(names(&lines, "listed", "/target"), "{lines:?}");
}

#[test]
fn rustc_info_in_a_cargo_target_folder_inside_the_repo_is_dropped() {
    let tmp = tempfile::tempdir().unwrap();
    let repo_root = tmp.path().join("repo");
    cargo_target(&repo_root.join("target"));
    let log = TraceLog {
        opened: trace_set(&[
            repo_root.join("target").join(".rustc_info.json"),
            repo_root.join("src").join("a.py"),
        ]),
        ..TraceLog::default()
    };
    let observed = normalize(&log, &TraceRoots::new(&repo_root), &win_universe());
    assert_eq!(observations(&observed), vec![read("src/a.py")]);
}

#[test]
fn rustc_info_in_a_folder_without_cachedir_tag_stays() {
    let tmp = tempfile::tempdir().unwrap();
    let plain = tmp.path().join("plain");
    fs::create_dir_all(&plain).unwrap();
    let info = plain.join(".rustc_info.json");
    fs::write(&info, "{}").unwrap();
    let log = TraceLog {
        opened: trace_set(std::slice::from_ref(&info)),
        listed: trace_set(std::slice::from_ref(&plain)),
        ..TraceLog::default()
    };
    let observed = normalize(
        &log,
        &TraceRoots::new(tmp.path().join("repo")),
        &win_universe(),
    );
    let lines = slashed_lines(&observed);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        names(&lines, "read", "/plain/.rustc_info.json"),
        "{lines:?}"
    );
    assert!(names(&lines, "listed", "/plain"), "{lines:?}");
}

// ---- Vitest's cache manifest and results file (T-398) ------------------

#[test]
fn vitest_manifest_is_dropped_whichever_way_it_is_touched() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("node_modules").join(".vitest-cache");
    fs::create_dir_all(&cache).unwrap();
    let manifest = cache.join("_manifest-v5-30733348.json");
    let module = cache.join("0f3a9c1e.js");
    fs::write(&manifest, "[]").unwrap();
    fs::write(&module, "export {}").unwrap();
    let log = TraceLog {
        opened: trace_set(&[manifest.clone(), module.clone()]),
        written: trace_set(std::slice::from_ref(&manifest)),
        listed: trace_set(&[manifest.clone(), cache.clone()]),
        absent: trace_set(std::slice::from_ref(&manifest)),
        ..TraceLog::default()
    };
    let observed = normalize(
        &log,
        &TraceRoots::new(tmp.path().join("repo")),
        &win_universe(),
    );
    let lines = slashed_lines(&observed);
    // The manifest is gone whichever way the run touched it; the cached module
    // beside it and its folder stay.
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        names(&lines, "read", "/.vitest-cache/0f3a9c1e.js"),
        "{lines:?}"
    );
    assert!(
        names(&lines, "listed", "/node_modules/.vitest-cache"),
        "{lines:?}"
    );
}

#[test]
fn vitest_results_file_is_dropped_in_its_folder_and_one_below() {
    let tmp = tempfile::tempdir().unwrap();
    let vitest = tmp
        .path()
        .join("app")
        .join("node_modules")
        .join(".vite")
        .join("vitest");
    let hashed = vitest.join("4b2e9d01");
    fs::create_dir_all(&hashed).unwrap();
    let flat = vitest.join("results.json");
    let nested = hashed.join("results.json");
    fs::write(&flat, "{}").unwrap();
    fs::write(&nested, "{}").unwrap();
    let log = TraceLog {
        opened: trace_set(&[flat.clone(), nested.clone()]),
        written: trace_set(std::slice::from_ref(&nested)),
        listed: trace_set(&[vitest.clone(), hashed.clone()]),
        absent: trace_set(std::slice::from_ref(&flat)),
        ..TraceLog::default()
    };
    let observed = normalize(
        &log,
        &TraceRoots::new(tmp.path().join("repo")),
        &win_universe(),
    );
    let lines = slashed_lines(&observed);
    // Both results files are gone; the two folders stay as listings.
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(names(&lines, "listed", "/.vite/vitest"), "{lines:?}");
    assert!(
        names(&lines, "listed", "/.vite/vitest/4b2e9d01"),
        "{lines:?}"
    );
}

#[test]
fn a_manifest_or_results_file_outside_those_folders_stays() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    let kept = [
        // A manifest must lie directly in .vitest-cache, and only as .json.
        app.join("other").join("_manifest-v5-30733348.json"),
        app.join(".vitest-cache")
            .join("sub")
            .join("_manifest-v5-1.json"),
        app.join(".vitest-cache").join("_manifest-v5-2.txt"),
        // A results file must lie in .vite/vitest or one folder below it.
        app.join("other").join(".vite").join("results.json"),
        app.join(".vite").join("other").join("results.json"),
        app.join("vitest").join("results.json"),
        app.join(".vite")
            .join("vitest")
            .join("4b2e9d01")
            .join("deep")
            .join("results.json"),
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
    let lines = slashed_lines(&observed);
    assert_eq!(lines.len(), kept.len(), "{lines:?}");
    assert!(
        names(&lines, "read", "/app/.vitest-cache/sub/_manifest-v5-1.json"),
        "{lines:?}"
    );
    assert!(
        names(
            &lines,
            "read",
            "/app/.vite/vitest/4b2e9d01/deep/results.json"
        ),
        "{lines:?}"
    );
}
