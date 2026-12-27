//! Tests for the trace model of traced test selection (T-198): merging trace

#[path = "support/select_trace.rs"]
mod support;

use phase::select::trace::{
    Normalizer, TraceLog, TraceRoots, is_run_state, normalize, run_state_paths,
};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use support::*;

// ---- run state of phase and other programs (DEC-082) -------------------

/// An environment for [`run_state_paths`] with exactly these variables set.
fn env_of(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
    let vars: BTreeMap<String, OsString> = vars
        .iter()
        .map(|(name, value)| ((*name).to_string(), OsString::from(value)))
        .collect();
    move |name| vars.get(name).cloned()
}

/// The two Dart telemetry files under `appdata`.
fn dart_telemetry(appdata: &str) -> Vec<PathBuf> {
    let dart_tool = Path::new(appdata).join(".dart-tool");
    vec![
        dart_tool.join("dart-flutter-telemetry-session.json"),
        dart_tool.join("dart-flutter-telemetry.log"),
    ]
}

/// The start-up profiles of both PowerShells under `localappdata`.
fn powershell_profiles(localappdata: &str) -> Vec<PathBuf> {
    [
        r"PowerShell\StartupProfileData-Interactive",
        r"PowerShell\StartupProfileData-NonInteractive",
        r"Windows\PowerShell\StartupProfileData-Interactive",
        r"Windows\PowerShell\StartupProfileData-NonInteractive",
    ]
    .map(|file| Path::new(localappdata).join("Microsoft").join(file))
    .into()
}

#[test]
fn dos_dot_takes_a_dot_or_the_end_of_the_name() {
    // `pnpm.*`
    assert_finds(
        "pnpm\"*",
        &[
            ("pnpm", true),
            ("pnpm.cmd", true),
            ("PNPM.PS1", true),
            ("pnpm.old.exe", true),
            ("pnpmx.cmd", false),
            ("pnp", false),
            ("phase.old.exe", false),
        ],
    );
    assert_finds("a\"b", &[("a.b", true), ("a", false), ("ab", false)]);
    assert_finds("a\"\"", &[("a", true), ("a.", true), ("a.b", false)]);
}

#[test]
fn letters_of_a_pattern_match_without_case() {
    assert_finds(
        "\u{c4}rger*",
        &[
            ("\u{e4}RGER.txt", true),
            ("\u{c4}rger", true),
            ("arger", false),
        ],
    );
    // Greek has letters with two capital forms and two small ones.
    assert_finds("\u{3c3}*", &[("\u{3a3}", true), ("\u{3c2}", true)]);
    assert_finds("\u{1fb3}*", &[("\u{1fbc}", true)]);
    // Cyrillic, and a letter outside of the first 65536 characters.
    assert_finds("\u{43f}*", &[("\u{41f}.exe", true), ("p.exe", false)]);
    assert_finds(
        "\u{1F600}*",
        &[("\u{1F600}.txt", true), ("\u{1F601}", false)],
    );
}

#[test]
fn a_relative_path_makes_the_trace_untraceable() {
    let log = TraceLog {
        opened: set(&[r"src\a.py", r"C:\Repo\tests\test_a.py", "C:rel.txt"]),
        untraceable: Some("child not traced".to_string()),
        ..TraceLog::default()
    };
    let observed = normalize(&log, &win_roots(), &win_universe());
    assert_eq!(observations(&observed), vec![read("tests/test_a.py")]);
    let reason = observed.untraceable.unwrap();
    assert!(reason.starts_with("child not traced; "), "{reason}");
    assert!(reason.contains(r"not absolute: src\a.py"), "{reason}");
    assert!(reason.contains("not absolute: C:rel.txt"), "{reason}");
}

#[test]
fn device_paths_and_empty_paths_are_dropped() {
    let observed = normalize(
        &opened(&[r"\\.\pipe\x", r"\\.\NUL", r"\\?\Volume{1234}\a", ""]),
        &win_roots(),
        &win_universe(),
    );
    assert!(observed.observations.is_empty());
    assert_eq!(observed.untraceable, None);
}

#[test]
fn only_written_observations_are_digested_after_the_run() {
    assert!(written("a").after_run());
    assert!(!read("a").after_run());
    assert!(!listed("a").after_run());
    assert!(!absent("a").after_run());
    assert!(read(r"abs:C:\x").is_outside_repo());
    assert!(!read("x").is_outside_repo());
    assert_eq!(absent("x").kind(), "absent");
    assert_eq!(absent("x").path(), "x");
}

#[test]
fn run_state_paths_with_both_variables_use_the_localappdata_queue() {
    let paths = run_state_paths(env_of(&[
        ("LOCALAPPDATA", r"C:\Users\u\AppData\Local"),
        ("APPDATA", r"C:\Users\u\AppData\Roaming"),
    ]));
    let mut expected = vec![
        Path::new(r"C:\Users\u\AppData\Local")
            .join("phase")
            .join("queue"),
    ];
    expected.extend(dart_telemetry(r"C:\Users\u\AppData\Roaming"));
    expected.extend(powershell_profiles(r"C:\Users\u\AppData\Local"));
    assert_eq!(paths, expected);
}

#[test]
fn run_state_paths_hold_the_last_use_notes_of_cargo() {
    let names = [
        ".package-cache",
        ".package-cache-mutate",
        ".global-cache",
        ".global-cache-journal",
        ".global-cache-wal",
        ".global-cache-shm",
    ];
    let user = ("USERPROFILE", r"C:\Users\u");
    assert_eq!(
        run_state_paths(env_of(&[user])),
        names.map(|name| Path::new(r"C:\Users\u\.cargo").join(name))
    );
    assert_eq!(
        run_state_paths(env_of(&[user, ("CARGO_HOME", r"D:\cargo")])),
        names.map(|name| Path::new(r"D:\cargo").join(name))
    );
}

#[test]
fn a_mark_of_an_older_phase_with_a_run_state_file_is_recognised() {
    let home = std::env::var("CARGO_HOME")
        .unwrap_or_else(|_| format!(r"{}\.cargo", std::env::var("USERPROFILE").unwrap()));
    let home = home.replace('\\', "/");
    assert!(is_run_state(&format!("{home}/.global-cache")));
    assert!(!is_run_state(&format!("{home}/.global-cache-other")));
    assert!(!is_run_state(&format!("{home}/config.toml")));
}

#[test]
fn run_state_paths_with_phase_queue_dir_replace_the_localappdata_queue() {
    let paths = run_state_paths(env_of(&[
        ("PHASE_QUEUE_DIR", r"D:\phase-queue"),
        ("LOCALAPPDATA", r"C:\Users\u\AppData\Local"),
        ("APPDATA", r"C:\Users\u\AppData\Roaming"),
    ]));
    let mut expected = vec![PathBuf::from(r"D:\phase-queue")];
    expected.extend(dart_telemetry(r"C:\Users\u\AppData\Roaming"));
    expected.extend(powershell_profiles(r"C:\Users\u\AppData\Local"));
    assert_eq!(paths, expected);
}

#[test]
fn run_state_paths_with_an_empty_queue_dir_fall_back_to_localappdata() {
    let paths = run_state_paths(env_of(&[
        ("PHASE_QUEUE_DIR", ""),
        ("LOCALAPPDATA", r"C:\Users\u\AppData\Local"),
    ]));
    assert_eq!(
        paths[0],
        Path::new(r"C:\Users\u\AppData\Local")
            .join("phase")
            .join("queue")
    );
}

#[test]
fn run_state_paths_with_no_variables_is_empty() {
    assert!(run_state_paths(env_of(&[])).is_empty());
}

#[test]
fn run_state_paths_are_dropped_and_other_app_data_is_kept() {
    let mut roots = TraceRoots::new(r"C:\Repo").with_windows_rules(true);
    for path in run_state_paths(env_of(&[
        ("LOCALAPPDATA", r"C:\Users\u\AppData\Local"),
        ("APPDATA", r"C:\Users\u\AppData\Roaming"),
    ])) {
        roots = roots.with_dropped(path);
    }
    let log = opened(&[
        r"C:\Users\u\AppData\Local\phase\queue\1234.ticket",
        r"C:\Users\u\AppData\Roaming\.dart-tool\dart-flutter-telemetry-session.json",
        r"C:\Users\u\AppData\Roaming\.dart-tool\dart-flutter-telemetry.log",
        r"C:\Users\u\AppData\Local\phase\other.txt",
        r"C:\Users\u\AppData\Roaming\.dart-tool\package_config.json",
    ]);
    let observed = Normalizer::new(&roots, &win_universe()).normalize(&log);
    assert_eq!(
        observations(&observed),
        vec![
            read(r"abs:C:\Users\u\AppData\Local\phase\other.txt"),
            read(r"abs:C:\Users\u\AppData\Roaming\.dart-tool\package_config.json"),
        ]
    );
}

#[test]
fn npm_log_folder_and_its_files_are_dropped_next_to_the_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("npm-cache");
    let logs = cache.join("_logs");
    let index = cache.join("_cacache").join("index-v5");
    fs::create_dir_all(&index).unwrap();
    fs::create_dir_all(&logs).unwrap();
    let log = TraceLog {
        opened: trace_set(&[logs.join("run.log"), index.join("abc")]),
        written: trace_set(&[logs.join("write.log")]),
        listed: trace_set(&[logs.clone(), index.clone(), cache.clone()]),
        absent: trace_set(&[logs.join("missing.log")]),
        ..TraceLog::default()
    };
    let observed = normalize(
        &log,
        &TraceRoots::new(tmp.path().join("repo")),
        &win_universe(),
    );
    let lines = slashed_lines(&observed);
    // The log folder and its three files are gone; the other folders and
    // files of the cache stay.
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(names(&lines, "listed", "/npm-cache"), "{lines:?}");
    assert!(
        names(&lines, "listed", "/npm-cache/_cacache/index-v5"),
        "{lines:?}"
    );
    assert!(
        names(&lines, "read", "/npm-cache/_cacache/index-v5/abc"),
        "{lines:?}"
    );
}

#[test]
fn npm_log_folder_is_dropped_wherever_the_cache_is() {
    let tmp = tempfile::tempdir().unwrap();
    // A cache that npm_config_cache put in another folder, not %LOCALAPPDATA%.
    let cache = tmp.path().join("custom").join("npm-data");
    let logs = cache.join("_logs");
    fs::create_dir_all(cache.join("_cacache")).unwrap();
    fs::create_dir_all(&logs).unwrap();
    let log = TraceLog {
        opened: trace_set(&[logs.join("run.log"), cache.join("_cacache").join("x")]),
        written: trace_set(&[logs.join("write.log")]),
        listed: trace_set(std::slice::from_ref(&logs)),
        absent: trace_set(&[logs.join("missing.log")]),
        ..TraceLog::default()
    };
    let observed = normalize(
        &log,
        &TraceRoots::new(tmp.path().join("repo")),
        &win_universe(),
    );
    let lines = slashed_lines(&observed);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(names(&lines, "read", "/npm-data/_cacache/x"), "{lines:?}");
}

#[test]
fn npm_log_folder_stays_without_a_cache_next_to_it() {
    let tmp = tempfile::tempdir().unwrap();
    // `_cacache` one folder above `_logs` is not next to it: the parent of
    // `_logs` must hold it.
    fs::create_dir_all(tmp.path().join("_cacache")).unwrap();
    let logs = tmp.path().join("tool").join("_logs");
    fs::create_dir_all(&logs).unwrap();
    let log = TraceLog {
        opened: trace_set(&[logs.join("run.log")]),
        listed: trace_set(std::slice::from_ref(&logs)),
        ..TraceLog::default()
    };
    let observed = normalize(
        &log,
        &TraceRoots::new(tmp.path().join("repo")),
        &win_universe(),
    );
    let lines = slashed_lines(&observed);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(names(&lines, "read", "/tool/_logs/run.log"), "{lines:?}");
    assert!(names(&lines, "listed", "/tool/_logs"), "{lines:?}");
}
