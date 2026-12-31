#![cfg(windows)]

#[path = "support/select_trace_windows.rs"]
mod support;

use phase::select::FileUniverse;
use phase::select::trace::{DigestContext, Observation, TraceRoots, digest_all, normalize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use support::*;
use tempfile::TempDir;

// ---- where.exe lists whole folders and compares the names itself (GitHub #88)

/// The where.exe of Windows by its full path, because the tests change PATH.
fn where_exe() -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    format!("{}\\System32\\where.exe", root.trim_end_matches('\\'))
}

/// A folder `tools` with a `tool.cmd` and a `phase.exe`.
fn tools_folder(parent: &TempDir) -> PathBuf {
    let folder = parent.path().join("tools");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("tool.cmd"), "").unwrap();
    fs::write(folder.join("phase.exe"), "").unwrap();
    folder
}

/// Runs where.exe with `arguments` and PATH set to `folder`; it must find
/// tool.cmd. Returns what it observed of the parent of `folder`.
fn observed_by_where(work: &Path, folder: &Path, arguments: &str) -> BTreeSet<Observation> {
    let command = format!(
        "set \"PATH={}\" && {} {arguments}",
        folder.display(),
        where_exe()
    );
    let (stdout, parsed) = run_traced(work, &command);
    assert!(stdout.contains("tool.cmd"), "{arguments}: {stdout}");

    let universe = FileUniverse::from_entries(Vec::<(&str, &str)>::new());
    let roots = TraceRoots::new(work).with_repo_alias(fs::canonicalize(work).unwrap());
    let observed = normalize(&parsed.log, &roots, &universe);
    assert_eq!(observed.untraceable, None);
    let parent = folder.parent().unwrap().file_name().unwrap();
    let parent = parent.to_string_lossy();
    let all = observed.observations.into_iter();
    all.filter(|seen| seen.is_outside_repo() && seen.path().contains(&*parent))
        .collect()
}

fn digests_now(work: &Path, all: &BTreeSet<Observation>) -> BTreeMap<Observation, String> {
    let universe = FileUniverse::from_entries(Vec::<(&str, &str)>::new());
    digest_all(all, &DigestContext::new(work, &universe)).unwrap()
}

/// The patterns with which the folder `tools` was searched.
fn patterns(all: &BTreeSet<Observation>) -> BTreeSet<String> {
    all.iter()
        .filter(|seen| seen.path().ends_with("tools"))
        .filter_map(|seen| match seen {
            Observation::Searched { pattern, .. } => Some(pattern.clone()),
            _ => None,
        })
        .collect()
}

fn lists_tools(all: &BTreeSet<Observation>) -> bool {
    all.iter()
        .any(|seen| matches!(seen, Observation::Listed(path) if path.ends_with("tools")))
}

#[test]
fn traced_where_depends_only_on_the_names_it_looks_for() {
    let work = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let folder = tools_folder(&outside);

    let all = observed_by_where(work.path(), &folder, "tool");
    assert!(!lists_tools(&all), "{all:?}");
    assert_eq!(patterns(&all), paths(&["tool", "tool.*"]), "{all:?}");

    let before = digests_now(work.path(), &all);
    // Another program in the folder, as during an update of phase.
    fs::write(folder.join("phase.old.exe"), "").unwrap();
    fs::write(folder.join("tools.cmd"), "").unwrap();
    assert_eq!(digests_now(work.path(), &all), before);
    // One more program that where.exe would print.
    fs::write(folder.join("tool.exe"), "").unwrap();
    assert_ne!(digests_now(work.path(), &all), before);
}

#[test]
fn traced_where_sees_a_new_cmd_file_of_a_name_it_did_not_find() {
    let work = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let folder = tools_folder(&outside);

    // The switches change only the output; each name counts.
    let all = observed_by_where(work.path(), &folder, "/f /T tool \"other\" & exit /b 0");
    assert!(!lists_tools(&all), "{all:?}");
    assert_eq!(
        patterns(&all),
        paths(&["other", "other.*", "tool", "tool.*"]),
        "{all:?}"
    );

    let before = digests_now(work.path(), &all);
    fs::write(folder.join("another.cmd"), "").unwrap();
    assert_eq!(digests_now(work.path(), &all), before);
    fs::write(folder.join("other.cmd"), "").unwrap();
    assert_ne!(digests_now(work.path(), &all), before);
}

#[test]
fn traced_where_with_a_folder_or_a_wildcard_depends_on_the_whole_folder() {
    let work = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let folder = tools_folder(&outside);
    let shown = folder.display();

    for arguments in [
        format!("/R \"{shown}\" tool.cmd"),
        format!("\"{shown}\":tool.cmd"),
        "tool*".to_string(),
        "$PATH:tool.cmd".to_string(),
    ] {
        let all = observed_by_where(work.path(), &folder, &arguments);
        assert!(lists_tools(&all), "{arguments}: {all:?}");
    }
}
