//! Shared helpers of the `select_trace_*` tests.

#![allow(dead_code)]

use phase::select::FileUniverse;
use phase::select::trace::{
    DigestContext, Observation, Observed, TraceLog, TraceRoots, digest, matches_pattern,
};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|p| (*p).to_string()).collect()
}

pub fn read(path: &str) -> Observation {
    Observation::Read(path.to_string())
}

pub fn listed(path: &str) -> Observation {
    Observation::Listed(path.to_string())
}

pub fn searched(folder: &str, pattern: &str) -> Observation {
    Observation::Searched {
        folder: folder.to_string(),
        pattern: pattern.to_string(),
    }
}

pub fn searches(list: &[(&str, &str)]) -> BTreeSet<(String, String)> {
    list.iter()
        .map(|(folder, pattern)| ((*folder).to_string(), (*pattern).to_string()))
        .collect()
}

/// A log with only these searches: folder and pattern as NT got it.
pub fn searching(list: &[(&str, &str)]) -> TraceLog {
    TraceLog {
        searched: searches(list),
        ..TraceLog::default()
    }
}

pub fn absent(path: &str) -> Observation {
    Observation::Absent(path.to_string())
}

pub fn written(path: &str) -> Observation {
    Observation::Written(path.to_string())
}

/// Windows rules on a fake `C:\Repo` with a temp folder and a git common
/// folder outside it, independent of the system the test runs on.
pub fn win_roots() -> TraceRoots {
    TraceRoots::new(r"C:\Repo")
        .with_dropped(r"C:\Users\u\AppData\Local\Temp")
        .with_dropped(r"C:\Main\.git")
        .with_windows_rules(true)
}

pub fn win_universe() -> FileUniverse {
    FileUniverse::from_entries([
        ("src/a.py", "blob-a"),
        ("Src2/Lib/Mod.py", "blob-mod"),
        ("tests/test_a.py", "blob-t"),
    ])
}

pub fn opened(paths: &[&str]) -> TraceLog {
    TraceLog {
        opened: set(paths),
        ..TraceLog::default()
    }
}

pub fn observations(observed: &Observed) -> Vec<Observation> {
    observed.observations.iter().cloned().collect()
}

/// Checks which of `names` the pattern finds.
pub fn assert_finds(pattern: &str, names: &[(&str, bool)]) {
    for (name, found) in names {
        assert_eq!(
            matches_pattern(pattern, name),
            *found,
            "{pattern:?} and {name:?}"
        );
    }
}

// ---- npm's log folder (FND-059) ----------------------------------------

/// The trace path of each of `paths`, as the tracer reports it.
pub fn trace_set(paths: &[PathBuf]) -> BTreeSet<String> {
    paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

/// The observations of `observed` as `kind path` lines with `/` separators,
/// so a test names a folder outside the repository the same on every system.
pub fn slashed_lines(observed: &Observed) -> Vec<String> {
    observed
        .observations
        .iter()
        .map(|obs| format!("{} {}", obs.kind(), obs.path().replace('\\', "/")))
        .collect()
}

/// True when `lines` holds a `kind` observation whose path ends with `tail`.
pub fn names(lines: &[String], kind: &str, tail: &str) -> bool {
    lines
        .iter()
        .any(|line| line.starts_with(kind) && line.ends_with(tail))
}

// ---- cargo's .rustc_info.json (T-371) -----------------------------------

/// Makes `dir` a cargo target folder: it holds `CACHEDIR.TAG`, as cargo writes.
pub fn cargo_target(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    )
    .unwrap();
}

// ---- digest ------------------------------------------------------------

pub fn git_ok(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Phase Test",
            "-c",
            "user.email=phase@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A git repository with `.gitignore` (`build/`, `*.log`), `src/a.py` and
/// `data/one.txt`, committed.
pub fn repo() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git_ok(root, &["init", "-q"]);
    fs::write(root.join(".gitignore"), "build/\n*.log\n").unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/a.py"), "x = 1\n").unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/one.txt"), "one\n").unwrap();
    git_ok(root, &["add", "-A"]);
    git_ok(root, &["commit", "-q", "-m", "init"]);
    tmp
}

pub fn digest_of(root: &Path, observation: &Observation) -> String {
    let universe = FileUniverse::from_git(root).unwrap();
    digest(observation, &DigestContext::new(root, &universe)).unwrap()
}
