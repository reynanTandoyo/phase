//! Pub's cached package version and advisory lists under
//! `<pub cache>/hosted/<server>/.cache/` are no input of a test (T-501).

#[path = "support/select_trace.rs"]
mod support;

use phase::select::FileUniverse;
use phase::select::trace::{DigestContext, TraceLog, TraceRoots, digest_matches, normalize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use support::*;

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
fn versions_and_advisories_lists_are_dropped_opened_absent_or_written() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp
        .path()
        .join("pub-cache")
        .join("hosted")
        .join("pub.dev")
        .join(".cache");
    let upper = tmp
        .path()
        .join("pub-cache")
        .join("HOSTED")
        .join("PUB.DEV")
        .join(".CACHE");
    let lists = [
        cache.join("http-versions.json"),
        cache.join("http-advisories.json"),
        upper.join("PATH-VERSIONS.JSON"),
        upper.join("PATH-ADVISORIES.JSON"),
    ];
    let log = TraceLog {
        opened: trace_set(&lists),
        written: trace_set(&lists),
        absent: trace_set(&lists),
        listed: trace_set(&lists),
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
fn package_files_below_hosted_server_package_stay() {
    let tmp = tempfile::tempdir().unwrap();
    let pkg = tmp
        .path()
        .join("pub-cache")
        .join("hosted")
        .join("pub.dev")
        .join("http-1.2.0");
    let kept = [
        pkg.join("pubspec.yaml"),
        pkg.join("lib").join("http.dart"),
        pkg.join("http-versions.json"),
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
fn same_names_in_another_folder_stay() {
    let tmp = tempfile::tempdir().unwrap();
    let pub_cache = tmp.path().join("pub-cache");
    let kept: Vec<PathBuf> = vec![
        // `.cache` not two levels below `hosted`.
        pub_cache
            .join("git")
            .join("pub.dev")
            .join(".cache")
            .join("http-versions.json"),
        pub_cache
            .join("hosted")
            .join(".cache")
            .join("http-versions.json"),
        // Nested below `.cache`.
        pub_cache
            .join("hosted")
            .join("pub.dev")
            .join(".cache")
            .join("nested")
            .join("http-advisories.json"),
        // Another filename in `.cache`.
        pub_cache
            .join("hosted")
            .join("pub.dev")
            .join(".cache")
            .join("other.json"),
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
fn a_listing_of_the_cache_folder_does_not_change_when_a_list_appears() {
    let tmp = repo();
    let outside = tempfile::tempdir().unwrap();
    let cache = outside
        .path()
        .join("pub-cache")
        .join("hosted")
        .join("pub.dev")
        .join(".cache");
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("keep.json"), "{}").unwrap();
    let dir = listed(&abs(&cache));
    let before = digest_of(tmp.path(), &dir);
    fs::write(cache.join("http-versions.json"), "{}").unwrap();
    fs::write(cache.join("http-advisories.json"), "{}").unwrap();
    assert_eq!(digest_of(tmp.path(), &dir), before);
    fs::write(cache.join("other.json"), "{}").unwrap();
    assert_ne!(digest_of(tmp.path(), &dir), before);
}

#[test]
fn an_old_record_of_a_version_list_matches_after_it_changed() {
    let tmp = repo();
    let outside = tempfile::tempdir().unwrap();
    let hosted = outside
        .path()
        .join("pub-cache")
        .join("hosted")
        .join("pub.dev");
    let cache = hosted.join(".cache");
    let pkg = hosted.join("http-1.2.0");
    fs::create_dir_all(&cache).unwrap();
    fs::create_dir_all(&pkg).unwrap();
    let versions = cache.join("http-versions.json");
    let advisories = cache.join("http-advisories.json");
    let pubspec = pkg.join("pubspec.yaml");
    fs::write(&versions, r#"{"_fetchedAt":"2026-12-28"}"#).unwrap();
    fs::write(&advisories, r#"{"_fetchedAt":"2026-12-28"}"#).unwrap();
    fs::write(&pubspec, "name: http\n").unwrap();
    let recorded = "len:27:mtime:1";
    rewrite(&versions, r#"{"_fetchedAt":"2026-12-29"}"#);
    rewrite(&advisories, r#"{"_fetchedAt":"2026-12-29"}"#);
    rewrite(&pubspec, "name: http\nversion: 1.2.0\n");
    assert!(matches_now(tmp.path(), recorded, &abs(&versions)));
    assert!(matches_now(tmp.path(), recorded, &abs(&advisories)));
    assert!(!matches_now(tmp.path(), recorded, &abs(&pubspec)));
}
