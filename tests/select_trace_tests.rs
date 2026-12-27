//! Tests for the trace model of traced test selection (T-198): merging trace
//! logs, normalizing raw tracer paths into observations, and the digest of
//! each observation and of the environment.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use phase::error::PhaseError;
use phase::runner::{RunOptions, RunOutcome};
use phase::select::engine::{Reason, TraceContext, select_traced};
use phase::select::store::{PassStore, TracedPassInput};
use phase::select::trace::{
    ABSENT, CANNOT_SPLIT_REASON, DIR, DigestContext, ENV_VALUE_HASH_LEN, MAX_CONTENT_HASH_BYTES,
    NoTracer, Normalizer, OUTPUT, Observation, Observed, SplitTrace, TraceLog, TraceRoots, Tracer,
    changed_env_vars_for, digest, digest_all, digest_matches, env_digest, env_digest_for,
    env_snapshot, env_snapshot_for, env_value_hash, is_run_variable, is_session_variable,
    matches_pattern, normalize, run_state_paths, session_env_names_in,
};
use phase::select::{Deps, FileUniverse, Project, RunSpec, Stack, TestUnit};

fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|p| (*p).to_string()).collect()
}

fn read(path: &str) -> Observation {
    Observation::Read(path.to_string())
}

fn listed(path: &str) -> Observation {
    Observation::Listed(path.to_string())
}

fn searched(folder: &str, pattern: &str) -> Observation {
    Observation::Searched {
        folder: folder.to_string(),
        pattern: pattern.to_string(),
    }
}

fn searches(list: &[(&str, &str)]) -> BTreeSet<(String, String)> {
    list.iter()
        .map(|(folder, pattern)| ((*folder).to_string(), (*pattern).to_string()))
        .collect()
}

/// A log with only these searches: folder and pattern as NT got it.
fn searching(list: &[(&str, &str)]) -> TraceLog {
    TraceLog {
        searched: searches(list),
        ..TraceLog::default()
    }
}

fn absent(path: &str) -> Observation {
    Observation::Absent(path.to_string())
}

fn written(path: &str) -> Observation {
    Observation::Written(path.to_string())
}

/// Windows rules on a fake `C:\Repo` with a temp folder and a git common
/// folder outside it, independent of the system the test runs on.
fn win_roots() -> TraceRoots {
    TraceRoots::new(r"C:\Repo")
        .with_dropped(r"C:\Users\u\AppData\Local\Temp")
        .with_dropped(r"C:\Main\.git")
        .with_windows_rules(true)
}

fn win_universe() -> FileUniverse {
    FileUniverse::from_entries([
        ("src/a.py", "blob-a"),
        ("Src2/Lib/Mod.py", "blob-mod"),
        ("tests/test_a.py", "blob-t"),
    ])
}

fn opened(paths: &[&str]) -> TraceLog {
    TraceLog {
        opened: set(paths),
        ..TraceLog::default()
    }
}

fn observations(observed: &Observed) -> Vec<Observation> {
    observed.observations.iter().cloned().collect()
}

// ---- TraceLog ----------------------------------------------------------

#[test]
fn merge_unions_every_set_and_keeps_each_reason_once() {
    let first = TraceLog {
        opened: set(&["a"]),
        written: set(&["w1"]),
        listed: set(&["d1"]),
        searched: searches(&[("d1", "a*")]),
        absent: set(&["m1"]),
        untraceable: Some("child not traced".to_string()),
    };
    let second = TraceLog {
        opened: set(&["a", "b"]),
        written: set(&["w2"]),
        listed: set(&["d2"]),
        searched: searches(&[("d1", "a*"), ("d1", "b*")]),
        absent: set(&["m2"]),
        untraceable: Some("32-bit child".to_string()),
    };
    let third = TraceLog {
        untraceable: Some("child not traced".to_string()),
        ..TraceLog::default()
    };
    let all = TraceLog::merged([first, second, third]);
    assert_eq!(all.opened, set(&["a", "b"]));
    assert_eq!(all.written, set(&["w1", "w2"]));
    assert_eq!(all.listed, set(&["d1", "d2"]));
    assert_eq!(all.searched, searches(&[("d1", "a*"), ("d1", "b*")]));
    assert_eq!(all.absent, set(&["m1", "m2"]));
    assert_eq!(
        all.untraceable.as_deref(),
        Some("child not traced; 32-bit child")
    );
    assert!(TraceLog::merged(Vec::new()).is_empty());

    let mut log = TraceLog::default();
    log.mark_untraceable("x");
    assert_eq!(log.untraceable.as_deref(), Some("x"));
    assert!(!log.is_empty());
    assert!(!searching(&[("d", "a*")]).is_empty());
}

#[test]
fn add_keeps_each_reason_once_when_both_logs_have_several() {
    let mut log = TraceLog {
        opened: set(&["a"]),
        untraceable: Some("one; two".to_string()),
        ..TraceLog::default()
    };
    log.add(&TraceLog {
        opened: set(&["b"]),
        written: set(&["w"]),
        listed: set(&["d"]),
        searched: searches(&[("d", "a*")]),
        absent: set(&["m"]),
        untraceable: Some("two; three; one".to_string()),
    });
    assert_eq!(
        log,
        TraceLog {
            opened: set(&["a", "b"]),
            written: set(&["w"]),
            listed: set(&["d"]),
            searched: searches(&[("d", "a*")]),
            absent: set(&["m"]),
            untraceable: Some("one; two; three".to_string()),
        }
    );
}

// ---- SplitTrace --------------------------------------------------------

/// A tracer that only knows [`Tracer::run`].
struct WholeRunTracer(TraceLog);

impl Tracer for WholeRunTracer {
    fn check(&self) -> Result<(), String> {
        Ok(())
    }

    fn run(
        &self,
        command: &str,
        _options: &RunOptions,
        _log_dir: &Path,
    ) -> Result<(RunOutcome, TraceLog), PhaseError> {
        let outcome = RunOutcome {
            exit_code: 7,
            stdout: command.to_string(),
            stderr: String::new(),
            duration_ms: 1,
            cpu_ms: None,
            peak_memory_bytes: None,
            timed_out: false,
        };
        Ok((outcome, self.0.clone()))
    }
}

#[test]
fn a_tracer_without_its_own_split_shares_everything_and_says_why() {
    let log = TraceLog {
        opened: set(&["a_test.dart", "b_test.dart"]),
        untraceable: Some("child not traced".to_string()),
        ..TraceLog::default()
    };
    let tracer: Box<dyn Tracer> = Box::new(WholeRunTracer(log.clone()));
    let (outcome, split) = tracer
        .run_split("flutter test", &RunOptions::new(), Path::new("."))
        .unwrap();
    assert_eq!(outcome.exit_code, 7);
    assert_eq!(outcome.stdout, "flutter test");
    assert!(split.files.is_empty());
    assert_eq!(split.shared, log);
    assert_eq!(split.unusable.as_deref(), Some(CANNOT_SPLIT_REASON));
    assert_eq!(split.whole(), log);

    let error = NoTracer
        .run_split("flutter test", &RunOptions::new(), Path::new("."))
        .unwrap_err();
    assert_eq!(error.code(), "command_failed");
}

#[test]
fn the_whole_of_a_split_run_is_the_shared_log_and_every_file() {
    let split = SplitTrace {
        files: [
            ("a_test.dart".to_string(), opened(&["a", "both"])),
            (
                "b_test.dart".to_string(),
                TraceLog {
                    written: set(&["out"]),
                    untraceable: Some("child 7 was not traced".to_string()),
                    ..opened(&["b", "both"])
                },
            ),
        ]
        .into(),
        shared: opened(&["tool"]),
        unusable: None,
    };
    assert_eq!(
        split.whole(),
        TraceLog {
            written: set(&["out"]),
            untraceable: Some("child 7 was not traced".to_string()),
            ..opened(&["a", "b", "both", "tool"])
        }
    );
}

#[test]
fn trace_log_and_observed_round_trip_through_json() {
    let log = TraceLog {
        opened: set(&[r"C:\Repo\src\a.py"]),
        searched: searches(&[(r"C:\Repo\src", "<.py")]),
        ..TraceLog::default()
    };
    let text = serde_json::to_string(&log).unwrap();
    assert_eq!(serde_json::from_str::<TraceLog>(&text).unwrap(), log);
    // Missing sets load as empty.
    assert_eq!(
        serde_json::from_str::<TraceLog>("{}").unwrap(),
        TraceLog::default()
    );

    let observed = normalize(&log, &win_roots(), &win_universe());
    let text = serde_json::to_string(&observed).unwrap();
    assert!(text.contains(r#"{"read":"src/a.py"}"#), "{text}");
    assert_eq!(serde_json::from_str::<Observed>(&text).unwrap(), observed);
}

// ---- normalize ---------------------------------------------------------

#[test]
fn repo_paths_become_relative_with_slashes() {
    let observed = normalize(
        &opened(&[r"C:\Repo\src\a.py", r"C:\Repo\tests\test_a.py"]),
        &win_roots(),
        &win_universe(),
    );
    assert_eq!(
        observations(&observed),
        vec![read("src/a.py"), read("tests/test_a.py")]
    );
    assert_eq!(observed.untraceable, None);
}

#[test]
fn windows_paths_compare_case_insensitively_and_take_the_universe_casing() {
    let observed = normalize(
        &opened(&[
            r"c:\repo\SRC\A.PY",
            r"C:\REPO\src2\lib\mod.py",
            // Not in the universe: the known folder takes the universe's
            // casing, the rest keeps the reported one.
            r"C:\REPO\SRC2\LIB\New.py",
        ]),
        &win_roots(),
        &win_universe(),
    );
    assert_eq!(
        observations(&observed),
        vec![
            read("Src2/Lib/Mod.py"),
            read("Src2/Lib/New.py"),
            read("src/a.py"),
        ]
    );
}

#[test]
fn unix_rules_are_case_sensitive() {
    let roots = TraceRoots::new("/home/u/repo").with_windows_rules(false);
    let observed = normalize(
        &opened(&["/home/u/repo/src/a.py", "/home/u/Repo/src/a.py"]),
        &roots,
        &win_universe(),
    );
    assert_eq!(
        observations(&observed),
        vec![read("abs:/home/u/Repo/src/a.py"), read("src/a.py")]
    );
}

#[test]
fn verbatim_and_nt_prefixes_are_stripped() {
    let observed = normalize(
        &opened(&[
            r"\\?\C:\Repo\src\a.py",
            r"\??\C:\Repo\tests\test_a.py",
            r"\\?\UNC\server\share\data.txt",
            r"\\.\C:\Tools\tool.exe",
        ]),
        &win_roots(),
        &win_universe(),
    );
    assert_eq!(
        observations(&observed),
        vec![
            read(r"abs:C:\Tools\tool.exe"),
            read(r"abs:\\server\share\data.txt"),
            read("src/a.py"),
            read("tests/test_a.py"),
        ]
    );
}

#[test]
fn outside_paths_stay_absolute_with_the_abs_prefix() {
    let observed = normalize(
        &opened(&[
            r"c:\Python313\Lib\os.py",
            "C:/Python313/Lib/json/__init__.py",
            r"C:\Python313\Lib\..\python.exe",
            r"C:\RepoOther\x.txt",
        ]),
        &win_roots(),
        &win_universe(),
    );
    assert_eq!(
        observations(&observed),
        vec![
            read(r"abs:C:\Python313\Lib\json\__init__.py"),
            read(r"abs:C:\Python313\Lib\os.py"),
            read(r"abs:C:\Python313\python.exe"),
            read(r"abs:C:\RepoOther\x.txt"),
        ]
    );
}

#[test]
fn dot_and_dot_dot_are_resolved() {
    let observed = normalize(
        &opened(&[r"C:\Repo\tests\.\..\src\a.py"]),
        &win_roots(),
        &win_universe(),
    );
    assert_eq!(observations(&observed), vec![read("src/a.py")]);
}

#[test]
fn temp_git_common_dir_and_dot_git_are_dropped() {
    let log = TraceLog {
        opened: set(&[
            r"C:\Users\u\AppData\Local\Temp\pytest-1\x.txt",
            r"c:\users\U\appdata\local\temp\y.txt",
            r"C:\Main\.git\objects\ab\cd",
            r"C:\Repo\.git",
            r"C:\Repo\.GIT\HEAD",
            r"C:\Repo\src\a.py",
        ]),
        written: set(&[r"C:\Users\u\AppData\Local\Temp\out.bin"]),
        listed: set(&[r"C:\Main\.git\refs"]),
        absent: set(&[r"C:\Users\u\AppData\Local\Temp\nope"]),
        ..TraceLog::default()
    };
    let observed = normalize(&log, &win_roots(), &win_universe());
    assert_eq!(observations(&observed), vec![read("src/a.py")]);
}

#[test]
fn a_repo_inside_the_temp_folder_keeps_its_paths() {
    // Tests build repositories in the temp folder: the more specific root
    // decides.
    let roots = TraceRoots::new(r"C:\Temp\repo1")
        .with_dropped(r"C:\Temp")
        .with_dropped(r"C:\Temp\repo1\.git")
        .with_windows_rules(true);
    let observed = normalize(
        &opened(&[
            r"C:\Temp\repo1\src\a.py",
            r"C:\Temp\other.txt",
            r"C:\Temp\repo1\.git\index",
        ]),
        &roots,
        &win_universe(),
    );
    assert_eq!(observations(&observed), vec![read("src/a.py")]);
}

#[test]
fn a_repo_alias_is_a_repo_path() {
    let roots = win_roots().with_repo_alias(r"D:\Junction\Repo");
    let observed = normalize(
        &opened(&[r"D:\Junction\Repo\src\a.py"]),
        &roots,
        &win_universe(),
    );
    assert_eq!(observations(&observed), vec![read("src/a.py")]);
}

#[test]
fn pycache_reads_map_to_their_source() {
    let observed = normalize(
        &opened(&[
            r"C:\Repo\src\__pycache__\a.cpython-313.pyc",
            r"C:\Repo\pkg\__pycache__\b.cpython-312.opt-1.pyc",
            r"C:\Repo\pkg\__pycache__\c.cpython-313.opt-2.pyc",
            r"C:\Python313\Lib\__pycache__\os.cpython-313.pyc",
        ]),
        &win_roots(),
        &win_universe(),
    );
    assert_eq!(
        observations(&observed),
        vec![
            read(r"abs:C:\Python313\Lib\os.py"),
            read("pkg/b.py"),
            read("pkg/c.py"),
            read("src/a.py"),
        ]
    );
}

#[test]
fn other_pycache_entries_are_dropped() {
    let log = TraceLog {
        opened: set(&[
            // Not a PEP 3147 name, a nested folder, the folder itself.
            r"C:\Repo\src\__pycache__\a.pyc",
            r"C:\Repo\src\__pycache__\notes.txt",
            r"C:\Repo\src\__pycache__\deep\a.cpython-313.pyc",
            r"C:\Repo\src\__pycache__",
            // A name that only contains `__pycache__` is an ordinary path.
            r"C:\Repo\src\__pycache__backup\keep.txt",
        ]),
        // Python writes the cache and looks up missing cache files.
        written: set(&[r"C:\Repo\src\__pycache__\a.cpython-313.pyc"]),
        listed: set(&[r"C:\Repo\src\__pycache__"]),
        absent: set(&[r"C:\Repo\src\__pycache__\a.cpython-313.pyc"]),
        ..TraceLog::default()
    };
    let observed = normalize(&log, &win_roots(), &win_universe());
    assert_eq!(
        observations(&observed),
        vec![read("src/__pycache__backup/keep.txt")]
    );
}

#[test]
fn written_wins_over_opened_and_absent() {
    let log = TraceLog {
        opened: set(&[r"C:\Repo\out\report.json", r"C:\Repo\src\a.py"]),
        written: set(&[r"C:\Repo\out\report.json", r"C:\Repo\out\new.txt"]),
        listed: set(&[r"C:\Repo\out"]),
        absent: set(&[r"C:\Repo\out\new.txt", r"C:\Repo\missing.cfg"]),
        ..TraceLog::default()
    };
    let observed = normalize(&log, &win_roots(), &win_universe());
    assert_eq!(
        observations(&observed),
        vec![
            read("src/a.py"),
            listed("out"),
            absent("missing.cfg"),
            written("out/new.txt"),
            written("out/report.json"),
        ]
    );
    let after: Vec<&Observation> = observed.after_run().collect();
    assert_eq!(
        after,
        vec![&written("out/new.txt"), &written("out/report.json")]
    );
    assert_eq!(observed.before_run().count(), 3);
}

#[test]
fn a_listed_folder_is_not_also_read_and_the_root_is_only_listed() {
    let log = TraceLog {
        opened: set(&[r"C:\Repo\src", r"C:\Repo", r"C:\Repo\"]),
        listed: set(&[r"C:\Repo\src", r"C:\Repo"]),
        absent: set(&[r"C:\Repo\src"]),
        ..TraceLog::default()
    };
    let observed = normalize(&log, &win_roots(), &win_universe());
    assert_eq!(observations(&observed), vec![listed(""), listed("src")]);
    assert_eq!(listed("").to_string(), "listed .");
    assert_eq!(read("src/a.py").to_string(), "read src/a.py");
}

#[test]
fn a_folder_searched_with_a_pattern_is_kept_with_it() {
    let log = TraceLog {
        opened: set(&[r"C:\tools", r"C:\Repo\src"]),
        absent: set(&[r"C:\Repo\src"]),
        ..searching(&[
            (r"C:\tools", "pnpm\"*"),
            (r"C:\tools", "node\"*"),
            (r"C:\", "pnpm\"*"),
            (r"c:\repo\SRC", "<.py"),
            (r"C:\Repo", "<.txt"),
            // Dropped like any other path there.
            (r"C:\Main\.git", "h*"),
            (r"C:\Repo\src\__pycache__", "<.pyc"),
        ])
    };
    let observed = normalize(&log, &win_roots(), &win_universe());
    assert_eq!(observed.untraceable, None);
    assert_eq!(
        observations(&observed),
        vec![
            searched("", "<.txt"),
            searched(r"abs:C:\", "pnpm\"*"),
            searched(r"abs:C:\tools", "node\"*"),
            searched(r"abs:C:\tools", "pnpm\"*"),
            searched("src", "<.py"),
        ]
    );
    assert!(observed.after_run().next().is_none());

    let relative = normalize(
        &searching(&[("tools", "a*")]),
        &win_roots(),
        &win_universe(),
    );
    assert!(relative.untraceable.is_some());
}

#[test]
fn a_search_is_shown_with_the_pattern_a_person_wrote() {
    let search = searched(r"abs:C:\tools", "pnpm\"*");
    assert_eq!(search.shown(), r"abs:C:\tools (pnpm.*)");
    assert_eq!(search.to_string(), r"searched abs:C:\tools (pnpm.*)");
    assert_eq!(search.path(), r"abs:C:\tools");
    assert_eq!(searched("", "<.txt").shown(), ". (*.txt)");
    assert_eq!(searched("web", ">>\"js*").shown(), "web (??.js*)");
    assert_eq!(listed("web").shown(), "web");
    // What was asked of the entries of the folder.
    assert_eq!(search.pattern(), Some("pnpm\"*"));
    assert_eq!(listed("web").pattern(), Some("*"));
    assert_eq!(read("web").pattern(), None);
}

#[test]
fn a_folder_listed_whole_is_not_also_searched() {
    let log = TraceLog {
        listed: set(&[r"C:\tools"]),
        ..searching(&[(r"C:\tools", "pnpm\"*"), (r"C:\other", "pnpm\"*")])
    };
    let observed = normalize(&log, &win_roots(), &win_universe());
    assert_eq!(
        observations(&observed),
        vec![
            listed(r"abs:C:\tools"),
            searched(r"abs:C:\other", "pnpm\"*")
        ]
    );
}

#[test]
fn a_search_that_cannot_be_judged_counts_as_the_whole_folder() {
    // `*` finds everything; the others hold a sign no file name can have, or
    // one that got lost on the way into the log.
    for pattern in ["*", "", r"sub\*", "sub/*", "a|*", "a\t*", "a\u{FFFD}*"] {
        let log = searching(&[(r"C:\tools", pattern), (r"C:\tools", "pnpm\"*")]);
        let observed = normalize(&log, &win_roots(), &win_universe());
        assert_eq!(
            observations(&observed),
            vec![listed(r"abs:C:\tools")],
            "{pattern:?}"
        );
    }
    // The server of a network share compares by rules of its own.
    let log = searching(&[(r"\\srv\share\bin", "pnpm\"*")]);
    let observed = normalize(&log, &win_roots(), &win_universe());
    assert_eq!(
        observations(&observed),
        vec![listed(r"abs:\\srv\share\bin")]
    );
}

/// Checks which of `names` the pattern finds.
fn assert_finds(pattern: &str, names: &[(&str, bool)]) {
    for (name, found) in names {
        assert_eq!(
            matches_pattern(pattern, name),
            *found,
            "{pattern:?} and {name:?}"
        );
    }
}

#[test]
fn a_pattern_without_the_signs_of_dos_matches_as_written() {
    assert_finds(
        "a*c",
        &[
            ("ac", true),
            ("abc", true),
            ("A.b.C", true),
            ("abcd", false),
        ],
    );
    assert_finds("*", &[("a", true), ("a.b.c", true)]);
    assert_finds("**", &[("a", true), ("a.b.c", true)]);
    // `*.*` as a program gives it to NT itself needs a dot.
    assert_finds("*.*", &[("a.b", true), (".git", true), ("a", false)]);
    // Exactly one character, also a dot.
    assert_finds("a?", &[("ab", true), ("a.", true), ("a", false)]);
    assert_finds("a?c", &[("abc", true), ("a.c", true), ("ac", false)]);
}

#[test]
fn dos_star_takes_everything_up_to_the_last_dot() {
    // `*.txt`
    assert_finds(
        "<.txt",
        &[
            ("a.txt", true),
            ("A.B.TXT", true),
            (".txt", true),
            ("a.txt.bak", false),
            ("a.txts", false),
            ("txt", false),
        ],
    );
    // Alone it takes the last dot too, but nothing behind it.
    assert_finds("<", &[("a", true), ("a.b", false), ("a.b.c", false)]);
    // Another one takes the rest.
    assert_finds("<<", &[("a", true), ("a.b", true), ("a.b.c", true)]);
    assert_finds("<b", &[("a.b", true), ("ab", true), ("a.bc", false)]);
}

#[test]
fn dos_question_mark_takes_one_character_or_none_before_a_dot() {
    // `??.txt`
    assert_finds(
        ">>.txt",
        &[
            ("ab.txt", true),
            ("a.txt", true),
            (".txt", true),
            ("abc.txt", false),
        ],
    );
    // `a??`
    assert_finds(
        "a>>",
        &[("a", true), ("ab", true), ("abc", true), ("abcd", false)],
    );
    assert_finds("a>>", &[("a.b", false)]);
    assert_finds("a>b", &[("acb", true), ("ab", false), ("a.b", false)]);
    // One UTF-16 unit, as in NT: this sign has two.
    assert_finds(">.txt", &[("\u{e4}.txt", true), ("\u{1F600}.txt", false)]);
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

// ---- run state of phase and Dart (DEC-082) -----------------------------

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
    assert_eq!(paths, expected);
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
    assert_eq!(paths, expected);
}

#[test]
fn run_state_paths_with_an_empty_queue_dir_fall_back_to_localappdata() {
    let paths = run_state_paths(env_of(&[
        ("PHASE_QUEUE_DIR", ""),
        ("LOCALAPPDATA", r"C:\Users\u\AppData\Local"),
    ]));
    assert_eq!(
        paths,
        vec![
            Path::new(r"C:\Users\u\AppData\Local")
                .join("phase")
                .join("queue")
        ]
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

// ---- npm's log folder (FND-059) ----------------------------------------

/// The trace path of each of `paths`, as the tracer reports it.
fn trace_set(paths: &[PathBuf]) -> BTreeSet<String> {
    paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

/// The observations of `observed` as `kind path` lines with `/` separators,
/// so a test names a folder outside the repository the same on every system.
fn slashed_lines(observed: &Observed) -> Vec<String> {
    observed
        .observations
        .iter()
        .map(|obs| format!("{} {}", obs.kind(), obs.path().replace('\\', "/")))
        .collect()
}

/// True when `lines` holds a `kind` observation whose path ends with `tail`.
fn names(lines: &[String], kind: &str, tail: &str) -> bool {
    lines
        .iter()
        .any(|line| line.starts_with(kind) && line.ends_with(tail))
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

// ---- cargo's .rustc_info.json (T-371) -----------------------------------

/// Makes `dir` a cargo target folder: it holds `CACHEDIR.TAG`, as cargo writes.
fn cargo_target(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    )
    .unwrap();
}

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

// ---- digest ------------------------------------------------------------

fn git_ok(dir: &Path, args: &[&str]) {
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
fn repo() -> tempfile::TempDir {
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

fn digest_of(root: &Path, observation: &Observation) -> String {
    let universe = FileUniverse::from_git(root).unwrap();
    digest(observation, &DigestContext::new(root, &universe)).unwrap()
}

#[test]
fn a_repo_file_digests_to_its_blob_id_and_a_missing_one_to_absent() {
    let tmp = repo();
    let root = tmp.path();
    let universe = FileUniverse::from_git(root).unwrap();
    let blob = universe.blob("src/a.py").unwrap().to_string();
    assert_eq!(digest_of(root, &read("src/a.py")), blob);
    assert_eq!(digest_of(root, &written("src/a.py")), blob);
    assert_eq!(digest_of(root, &read("src/gone.py")), ABSENT);
    assert_eq!(digest_of(root, &read("src")), DIR);

    fs::write(root.join("src/a.py"), "x = 2\n").unwrap();
    let changed = digest_of(root, &read("src/a.py"));
    assert_ne!(changed, blob);
    assert_eq!(changed.len(), 40, "{changed}");
}

#[test]
fn a_git_ignored_repo_file_digests_by_length_mtime_and_sha256() {
    let tmp = repo();
    let root = tmp.path();
    fs::create_dir_all(root.join("build")).unwrap();
    fs::write(root.join("build/out.bin"), "1234").unwrap();
    let first = digest_of(root, &read("build/out.bin"));
    assert!(first.starts_with("len:4:mtime:"), "{first}");
    let (_, hash1) = first.split_once(":sha256:").expect("sha256 suffix");
    assert_eq!(hash1.len(), 64, "{first}");

    fs::write(root.join("build/out.bin"), "123456").unwrap();
    let second = digest_of(root, &read("build/out.bin"));
    assert!(second.starts_with("len:6:mtime:"), "{second}");
    let (_, hash2) = second.split_once(":sha256:").expect("sha256 suffix");
    assert_eq!(hash2.len(), 64, "{second}");
    assert_ne!(hash1, hash2);
}

#[test]
fn an_outside_file_digests_by_length_mtime_and_sha256_or_absent() {
    let outside = tempfile::tempdir().unwrap();
    let file = outside.path().join("tool.cfg");
    fs::write(&file, "abc").unwrap();
    let tmp = repo();
    let root = tmp.path();
    let obs = read(&format!("abs:{}", file.display()));
    let meta = fs::metadata(&file).unwrap();
    let ns = meta
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    // SHA-256("abc")
    let expected_sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert_eq!(
        digest_of(root, &obs),
        format!("len:3:mtime:{ns}:sha256:{expected_sha}")
    );

    let missing = read(&format!(
        "abs:{}",
        outside.path().join("missing.cfg").display()
    ));
    assert_eq!(digest_of(root, &missing), ABSENT);
    let folder = read(&format!("abs:{}", outside.path().display()));
    assert_eq!(digest_of(root, &folder), DIR);
}

fn bump_mtime(path: &Path, secs: u64) {
    let mtime = fs::metadata(path).unwrap().modified().unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(mtime + Duration::from_secs(secs))
        .unwrap();
}

#[test]
fn digest_matches_compares_ignored_and_outside_files_by_content_when_mtime_changes() {
    let tmp = repo();
    let root = tmp.path();
    fs::create_dir_all(root.join("build")).unwrap();
    let ignored = root.join("build/unit_test_assets.bin");
    fs::write(&ignored, "same").unwrap();

    let outside = tempfile::tempdir().unwrap();
    let ext = outside.path().join("external.cfg");
    fs::write(&ext, "same").unwrap();
    let abs_ext = format!("abs:{}", ext.display());

    let recorded_ignored = digest_of(root, &read("build/unit_test_assets.bin"));
    let recorded_ext = digest_of(root, &read(&abs_ext));
    let universe = FileUniverse::from_git(root).unwrap();

    // Rewritten with the same content and a newer mtime: still matches.
    fs::write(&ignored, "same").unwrap();
    bump_mtime(&ignored, 2);
    fs::write(&ext, "same").unwrap();
    bump_mtime(&ext, 2);
    let ctx = DigestContext::new(root, &universe);
    assert!(digest_matches(
        &recorded_ignored,
        "build/unit_test_assets.bin",
        &ctx
    ));
    assert!(digest_matches(&recorded_ext, &abs_ext, &ctx));

    // Rewritten with different content of the same length: changed.
    fs::write(&ignored, "diff").unwrap();
    bump_mtime(&ignored, 4);
    fs::write(&ext, "diff").unwrap();
    bump_mtime(&ext, 4);
    let ctx = DigestContext::new(root, &universe);
    assert!(!digest_matches(
        &recorded_ignored,
        "build/unit_test_assets.bin",
        &ctx
    ));
    assert!(!digest_matches(&recorded_ext, &abs_ext, &ctx));

    // Rewritten with different length: changed.
    fs::write(&ignored, "longer").unwrap();
    fs::write(&ext, "longer").unwrap();
    let ctx = DigestContext::new(root, &universe);
    assert!(!digest_matches(
        &recorded_ignored,
        "build/unit_test_assets.bin",
        &ctx
    ));
    assert!(!digest_matches(&recorded_ext, &abs_ext, &ctx));
}

#[test]
fn a_path_the_unit_wrote_is_an_output_that_matches_whatever_it_holds_later() {
    let tmp = repo();
    let root = tmp.path();
    let outside = tempfile::tempdir().unwrap();
    let log = outside.path().join("app.log");
    fs::write(&log, "run 1").unwrap();
    let abs_log = format!("abs:{}", log.display());
    let universe = FileUniverse::from_git(root).unwrap();
    let ctx = DigestContext::new(root, &universe);

    // The unit read the old log and overwrote it: the read is dropped and the
    // write stays, so the input digest is the recorded output marker.
    let raw = log.to_string_lossy().into_owned();
    let roots = TraceRoots::new(root);
    let observed = normalize(
        &TraceLog {
            opened: set(&[&raw]),
            written: set(&[&raw]),
            absent: set(&[&raw]),
            ..TraceLog::default()
        },
        &roots,
        &universe,
    );
    let kinds: Vec<&str> = observed
        .observations
        .iter()
        .map(Observation::kind)
        .collect();
    assert_eq!(kinds, ["written"], "{observed:?}");

    // An output matches a changed, a longer and a removed file alike.
    assert!(digest_matches(OUTPUT, &abs_log, &ctx));
    fs::write(&log, "a much longer second run").unwrap();
    let ctx = DigestContext::new(root, &universe);
    assert!(digest_matches(OUTPUT, &abs_log, &ctx));
    fs::remove_file(&log).unwrap();
    let ctx = DigestContext::new(root, &universe);
    assert!(digest_matches(OUTPUT, &abs_log, &ctx));

    // A unit that only reads the file is still changed by it.
    fs::write(&log, "run 1").unwrap();
    let recorded = digest_of(root, &read(&abs_log));
    fs::write(&log, "run 2, longer").unwrap();
    let ctx = DigestContext::new(root, &universe);
    assert!(!digest_matches(&recorded, &abs_log, &ctx));
}

#[test]
fn a_file_above_the_size_limit_keeps_len_and_mtime_only() {
    let tmp = repo();
    let root = tmp.path();
    fs::create_dir_all(root.join("build")).unwrap();
    let huge = root.join("build/huge.bin");
    fs::File::create(&huge)
        .unwrap()
        .set_len(MAX_CONTENT_HASH_BYTES + 1)
        .unwrap();

    let recorded = digest_of(root, &read("build/huge.bin"));
    assert!(
        recorded.starts_with(&format!("len:{}:mtime:", MAX_CONTENT_HASH_BYTES + 1)),
        "{recorded}"
    );
    assert!(!recorded.contains(":sha256:"), "{recorded}");

    let universe = FileUniverse::from_git(root).unwrap();
    let ctx = DigestContext::new(root, &universe);
    assert!(digest_matches(&recorded, "build/huge.bin", &ctx));

    // A new mtime on a file above the size limit counts as changed.
    bump_mtime(&huge, 2);
    let ctx = DigestContext::new(root, &universe);
    assert!(!digest_matches(&recorded, "build/huge.bin", &ctx));
}

#[test]
fn an_absent_path_stays_absent_until_something_is_there() {
    let tmp = repo();
    let root = tmp.path();
    assert_eq!(digest_of(root, &absent("conftest.py")), ABSENT);
    fs::write(root.join("conftest.py"), "import os\n").unwrap();
    let now = digest_of(root, &absent("conftest.py"));
    assert_ne!(now, ABSENT);
    assert_eq!(now, digest_of(root, &read("conftest.py")));

    let outside = tempfile::tempdir().unwrap();
    let path = outside.path().join("site.cfg");
    let obs = absent(&format!("abs:{}", path.display()));
    assert_eq!(digest_of(root, &obs), ABSENT);
    fs::write(&path, "x").unwrap();
    assert!(digest_of(root, &obs).starts_with("len:1:mtime:"));
}

#[test]
fn a_listed_repo_folder_ignores_git_ignored_entries_and_pycache() {
    let tmp = repo();
    let root = tmp.path();
    let before = digest_of(root, &listed("data"));
    assert_eq!(before.len(), 64, "{before}");

    // Ignored by git, or compiled output: the listing does not change.
    fs::write(root.join("data/run.log"), "log").unwrap();
    fs::create_dir_all(root.join("data/build")).unwrap();
    fs::write(root.join("data/build/x"), "x").unwrap();
    fs::create_dir_all(root.join("data/__pycache__")).unwrap();
    fs::write(root.join("data/__pycache__/m.cpython-313.pyc"), "b").unwrap();
    assert_eq!(digest_of(root, &listed("data")), before);

    // Changing a file's content does not change the listing either.
    fs::write(root.join("data/one.txt"), "changed\n").unwrap();
    assert_eq!(digest_of(root, &listed("data")), before);

    // A new untracked file does.
    fs::write(root.join("data/two.txt"), "two\n").unwrap();
    let added = digest_of(root, &listed("data"));
    assert_ne!(added, before);

    // So does a new empty folder: git does not ignore it.
    fs::create_dir_all(root.join("data/empty")).unwrap();
    assert_ne!(digest_of(root, &listed("data")), added);

    // A missing folder is absent; the root can be listed.
    assert_eq!(digest_of(root, &listed("nope")), ABSENT);
    assert_eq!(digest_of(root, &listed("")).len(), 64);
}

#[test]
fn a_listed_outside_folder_hashes_its_sorted_names_without_pycache() {
    let tmp = repo();
    let root = tmp.path();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    // Same names, different content and creation order: same digest.
    for name in ["b.txt", "a.txt"] {
        fs::write(first.path().join(name), "1").unwrap();
    }
    for name in ["a.txt", "b.txt"] {
        fs::write(second.path().join(name), "22").unwrap();
    }
    fs::create_dir_all(second.path().join("__pycache__")).unwrap();
    let one = digest_of(root, &listed(&format!("abs:{}", first.path().display())));
    let two = digest_of(root, &listed(&format!("abs:{}", second.path().display())));
    assert_eq!(one, two);
    // `*.log` is git-ignored in the repo but counts outside it.
    fs::write(first.path().join("c.log"), "").unwrap();
    assert_ne!(
        digest_of(root, &listed(&format!("abs:{}", first.path().display()))),
        one
    );
    let gone = listed(&format!("abs:{}", first.path().join("gone").display()));
    assert_eq!(digest_of(root, &gone), ABSENT);
}

#[test]
fn a_listed_cargo_target_folder_leaves_rustc_info_out_of_its_listing() {
    let tmp = repo();
    let root = tmp.path();
    // Outside the repository: cargo rewrites the file, the listing stays.
    let outside = tempfile::tempdir().unwrap();
    cargo_target(outside.path());
    let outside_dir = listed(&format!("abs:{}", outside.path().display()));
    let before = digest_of(root, &outside_dir);
    fs::write(outside.path().join(".rustc_info.json"), r#"{"rustc":1}"#).unwrap();
    assert_eq!(digest_of(root, &outside_dir), before);
    fs::write(
        outside.path().join(".rustc_info.json"),
        r#"{"rustc":2,"x":3}"#,
    )
    .unwrap();
    assert_eq!(digest_of(root, &outside_dir), before);
    // Any other new entry still changes it.
    fs::write(outside.path().join("output.txt"), "x").unwrap();
    assert_ne!(digest_of(root, &outside_dir), before);

    // Inside the repository, where git does not ignore the file either.
    cargo_target(&root.join("data/target"));
    let inside = listed("data/target");
    let inside_before = digest_of(root, &inside);
    fs::write(root.join("data/target/.rustc_info.json"), "{}").unwrap();
    assert_eq!(digest_of(root, &inside), inside_before);

    // A folder without CACHEDIR.TAG counts the name.
    let plain = tempfile::tempdir().unwrap();
    let plain_dir = listed(&format!("abs:{}", plain.path().display()));
    let plain_before = digest_of(root, &plain_dir);
    fs::write(plain.path().join(".rustc_info.json"), "{}").unwrap();
    assert_ne!(digest_of(root, &plain_dir), plain_before);
}

#[test]
fn a_listed_vitest_folder_leaves_its_manifest_and_results_out_of_its_listing() {
    let tmp = repo();
    let root = tmp.path();
    // Outside the repository: Vitest rewrites the manifest, the listing stays.
    let outside = tempfile::tempdir().unwrap();
    let cache = outside.path().join(".vitest-cache");
    fs::create_dir_all(&cache).unwrap();
    let cache_dir = listed(&format!("abs:{}", cache.display()));
    let before = digest_of(root, &cache_dir);
    fs::write(cache.join("_manifest-v5-30733348.json"), "[]").unwrap();
    assert_eq!(digest_of(root, &cache_dir), before);
    fs::write(cache.join("_manifest-v5-30733348.json"), r#"[["a",1]]"#).unwrap();
    assert_eq!(digest_of(root, &cache_dir), before);
    // Any other new entry, a cached module, still changes it.
    fs::write(cache.join("0f3a9c1e.js"), "export {}").unwrap();
    assert_ne!(digest_of(root, &cache_dir), before);

    // The results folder and the folder below it leave results.json out too.
    let results = outside.path().join(".vite").join("vitest");
    let hashed = results.join("4b2e9d01");
    fs::create_dir_all(&hashed).unwrap();
    let results_dir = listed(&format!("abs:{}", results.display()));
    let hashed_dir = listed(&format!("abs:{}", hashed.display()));
    let results_before = digest_of(root, &results_dir);
    let hashed_before = digest_of(root, &hashed_dir);
    fs::write(results.join("results.json"), "{}").unwrap();
    fs::write(hashed.join("results.json"), "{}").unwrap();
    assert_eq!(digest_of(root, &results_dir), results_before);
    assert_eq!(digest_of(root, &hashed_dir), hashed_before);
    fs::write(hashed.join("output.txt"), "x").unwrap();
    assert_ne!(digest_of(root, &hashed_dir), hashed_before);
}

#[test]
fn digest_all_digests_every_observation_at_once() {
    let tmp = repo();
    let root = tmp.path();
    fs::write(root.join("data/x.log"), "x").unwrap();
    let universe = FileUniverse::from_git(root).unwrap();
    let ctx = DigestContext::new(root, &universe);
    let list = [
        read("src/a.py"),
        listed("data"),
        listed("src"),
        absent("missing.txt"),
        written("out.txt"),
    ];
    let all = digest_all(list.iter(), &ctx).unwrap();
    assert_eq!(all.len(), list.len());
    for observation in &list {
        assert_eq!(all[observation], digest(observation, &ctx).unwrap());
    }
    assert_eq!(all[&absent("missing.txt")], ABSENT);
    assert_eq!(all[&written("out.txt")], ABSENT);
}

#[test]
fn each_path_is_looked_up_once_per_context() {
    let tmp = repo();
    let root = tmp.path();
    let outside = tempfile::tempdir().unwrap();
    let file = outside.path().join("a.cfg");
    fs::write(&file, "one").unwrap();
    let abs_file = format!("abs:{}", file.display());
    let abs_dir = format!("abs:{}", outside.path().display());
    let abs_gone = format!("abs:{}", outside.path().join("gone").display());
    let list = [
        read(&abs_file),
        written(&abs_file),
        read(&abs_dir),
        listed(&abs_dir),
        absent(&abs_gone),
        // Tracked by git: answered by the universe, without a look-up.
        read("src/a.py"),
    ];
    let universe = FileUniverse::from_git(root).unwrap();
    let on_demand = DigestContext::new(root, &universe);
    let digests = digest_all(list.iter(), &on_demand).unwrap();
    assert_eq!(on_demand.lookups(), 3);

    let ahead = DigestContext::new(root, &universe);
    ahead.look_up(list.iter());
    assert_eq!(ahead.lookups(), 3);
    ahead.look_up(list.iter());

    // The context answers from memory: a change on disk is seen by a new one.
    fs::write(&file, "longer").unwrap();
    fs::write(outside.path().join("b.cfg"), "new").unwrap();
    fs::write(outside.path().join("gone"), "back").unwrap();
    for ctx in [&on_demand, &ahead] {
        for _ in 0..3 {
            assert!(digest_matches(&digests[&read(&abs_file)], &abs_file, ctx));
            assert!(digest_matches(ABSENT, &abs_gone, ctx));
            assert_eq!(
                digest(&listed(&abs_dir), ctx).unwrap(),
                digests[&listed(&abs_dir)]
            );
        }
        assert_eq!(ctx.lookups(), 3);
    }
    let fresh = DigestContext::new(root, &universe);
    assert!(!digest_matches(
        &digests[&read(&abs_file)],
        &abs_file,
        &fresh
    ));
    assert!(!digest_matches(ABSENT, &abs_gone, &fresh));
    assert_ne!(
        digest(&listed(&abs_dir), &fresh).unwrap(),
        digests[&listed(&abs_dir)]
    );
}

#[test]
fn looking_up_many_paths_ahead_gives_the_same_digests() {
    let tmp = repo();
    let root = tmp.path();
    let outside = tempfile::tempdir().unwrap();
    let mut list = vec![listed(&format!("abs:{}", outside.path().display()))];
    for index in 0..400 {
        let path = outside.path().join(format!("f{index}"));
        // Every fourth path is missing.
        if index % 4 != 0 {
            fs::write(&path, format!("{index}")).unwrap();
        }
        list.push(read(&format!("abs:{}", path.display())));
    }
    let universe = FileUniverse::from_git(root).unwrap();
    let on_demand = DigestContext::new(root, &universe);
    let ahead = DigestContext::new(root, &universe);
    ahead.look_up(list.iter());
    assert_eq!(ahead.lookups(), list.len());
    assert_eq!(
        digest_all(list.iter(), &ahead).unwrap(),
        digest_all(list.iter(), &on_demand).unwrap()
    );
    assert_eq!(ahead.lookups(), list.len());
}

#[test]
fn a_searched_repo_folder_counts_only_the_names_that_match() {
    let tmp = repo();
    let root = tmp.path();
    let texts = searched("data", "<.txt");
    let logs = searched("data", "<.log");
    let before = digest_of(root, &texts);
    let no_logs = digest_of(root, &logs);
    assert_eq!(before.len(), 64, "{before}");

    // Another kind of file, other content, and a folder for compiled output.
    fs::write(root.join("data/notes.md"), "new\n").unwrap();
    fs::write(root.join("data/one.txt"), "changed\n").unwrap();
    fs::create_dir_all(root.join("data/__pycache__")).unwrap();
    assert_eq!(digest_of(root, &texts), before);
    assert_ne!(digest_of(root, &listed("data")), before);

    // The rules for ignored names are those of a listing.
    fs::write(root.join("data/run.log"), "log").unwrap();
    assert_eq!(digest_of(root, &logs), no_logs);
    git_ok(root, &["add", "-f", "data/run.log"]);
    assert_ne!(digest_of(root, &logs), no_logs);

    // A new file that matches, tracked or not.
    fs::write(root.join("data/TWO.TXT"), "two\n").unwrap();
    let added = digest_of(root, &texts);
    assert_ne!(added, before);
    git_ok(root, &["add", "data/TWO.TXT"]);
    assert_eq!(digest_of(root, &texts), added);
    fs::remove_file(root.join("data/TWO.TXT")).unwrap();
    assert_eq!(digest_of(root, &texts), before);

    // A missing folder is absent; the root can be searched.
    assert_eq!(digest_of(root, &searched("nope", "<.txt")), ABSENT);
    let root_files = searched("", "<.txt");
    let none = digest_of(root, &root_files);
    fs::write(root.join("top.txt"), "").unwrap();
    assert_ne!(digest_of(root, &root_files), none);
}

#[test]
fn a_search_and_a_listing_of_one_folder_share_one_look_up() {
    let tmp = repo();
    let root = tmp.path();
    let outside = tempfile::tempdir().unwrap();
    for name in ["pnpm.cmd", "node.exe"] {
        fs::write(outside.path().join(name), "").unwrap();
    }
    let folder = format!("abs:{}", outside.path().display());
    let list = [
        listed(&folder),
        searched(&folder, "pnpm\"*"),
        searched(&folder, "node\"*"),
        searched(&folder, "yarn\"*"),
        read(&folder),
    ];
    let universe = FileUniverse::from_git(root).unwrap();
    let ctx = DigestContext::new(root, &universe);
    ctx.look_up(list.iter());
    let all = digest_all(list.iter(), &ctx).unwrap();
    assert_eq!(ctx.lookups(), 1);
    let distinct: BTreeSet<&String> = all.values().collect();
    assert_eq!(distinct.len(), list.len(), "{all:?}");

    // The names count, not how they were asked for.
    let either = digest(&searched(&folder, "<"), &ctx).unwrap();
    assert_eq!(either, all[&searched(&folder, "yarn\"*")]);
    let every = digest(&searched(&folder, "<<"), &ctx).unwrap();
    assert_eq!(every, all[&listed(&folder)]);

    let gone = searched(&format!("{folder}-gone"), "pnpm\"*");
    assert_eq!(digest(&gone, &ctx).unwrap(), ABSENT);
}

/// Why the unit that started `pnpm` runs, `None` when it is skipped.
fn reason_to_run(root: &Path, project: &Project, env: &str, store: &PassStore) -> Option<Reason> {
    let selection = select_traced(
        std::slice::from_ref(project),
        &FileUniverse::from_git(root).unwrap(),
        &[],
        &[],
        store,
        false,
        TraceContext::new(root, env),
        &[],
        &[],
    )
    .unwrap();
    assert_eq!(selection.selected.len() + selection.skipped.len(), 1);
    selection.selected.into_iter().next().map(|c| c.reason)
}

/// GitHub #65: phase.old.exe in a `PATH` folder selected every JavaScript test.
#[test]
fn a_new_program_in_a_path_folder_selects_only_a_unit_that_looked_for_its_name() {
    let tmp = repo();
    let root = tmp.path();
    let tools = tempfile::tempdir().unwrap();
    fs::write(tools.path().join("phase.exe"), "1.13").unwrap();
    let folder = tools.path().display().to_string();
    let unit = TestUnit {
        id: "js:src/a.py".to_string(),
        stack: Stack::Js,
        project_dir: String::new(),
        run: RunSpec {
            target: "src/a.py".to_string(),
            ..RunSpec::default()
        },
        deps: Deps::Global,
    };
    let project = Project {
        dir: String::new(),
        stack: Stack::Js,
        units: vec![unit.clone()],
        global_files: BTreeSet::new(),
        toolchain: "node v24".to_string(),
        left_out_targets: Vec::new(),
    };
    let env = env_digest([("MODE", "test")]);
    let universe = FileUniverse::from_git(root).unwrap();

    // Records a pass with this log and reads it back from disk.
    let stores = tempfile::tempdir().unwrap();
    let record = |name: &str, log: TraceLog| -> PassStore {
        let log = TraceLog {
            opened: set(&[&root.join("src/a.py").to_string_lossy()]),
            ..log
        };
        let observed = normalize(&log, &TraceRoots::new(root), &universe);
        assert_eq!(observed.untraceable, None);
        let context = DigestContext::new(root, &universe);
        let observations = digest_all(&observed.observations, &context).unwrap();
        let file = stores.path().join(name);
        let mut store = PassStore::empty(&file);
        store.record_traced_result(
            TracedPassInput {
                unit: &unit,
                toolchain: &project.toolchain,
                universe: &universe,
                observations: observations.clone(),
                env: env.clone(),
                untraceable: None,
                executable: None,
            },
            true,
            "aaaaaaaa11111111aaaaaaaa11111111aaaaaaaa",
            "2026-12-27T06:00:00Z",
        );
        store.save().unwrap();
        let store = PassStore::load_file(&file).unwrap();
        let trace = store.get(&unit.id).and_then(|pass| pass.trace.clone());
        assert_eq!(*trace.unwrap().observations, observations);
        store
    };
    let by_name = record(
        "by_name.json",
        searching(&[(&folder, "pnpm\"*"), (&folder, "npx\"*")]),
    );
    // What an older phase recorded: the whole folder.
    let whole = record(
        "whole.json",
        TraceLog {
            listed: set(&[&folder]),
            ..TraceLog::default()
        },
    );
    let reason = |store: &PassStore| reason_to_run(root, &project, &env, store);
    assert_eq!(reason(&by_name), None);
    assert_eq!(reason(&whole), None);

    fs::write(tools.path().join("phase.old.exe"), "1.12").unwrap();
    assert_eq!(reason(&by_name), None);
    let changed = format!("changed: abs:{folder}");
    assert_eq!(reason(&whole).unwrap().to_string(), changed);

    fs::write(tools.path().join("pnpm.cmd"), "@echo off").unwrap();
    assert_eq!(
        reason(&by_name).unwrap().to_string(),
        format!("{changed} (pnpm.*)")
    );
    fs::remove_file(tools.path().join("pnpm.cmd")).unwrap();
    assert_eq!(reason(&by_name), None);
}

// ---- environment -------------------------------------------------------

#[test]
fn env_digest_sorts_pairs_and_leaves_out_run_variables() {
    let base = env_digest([("PATH", "C:\\bin"), ("LANG", "en")]);
    assert_eq!(base.len(), 64);
    assert_eq!(base, env_digest([("LANG", "en"), ("PATH", "C:\\bin")]));
    assert_eq!(
        base,
        env_digest([
            ("LANG", "en"),
            ("PHASE_CHANGED_FILES", "a.rs"),
            ("phase_step", "test"),
            ("=C:", "C:\\Repo"),
            ("PATH", "C:\\bin"),
        ])
    );
    assert_ne!(base, env_digest([("PATH", "C:\\bin"), ("LANG", "de")]));
    assert_ne!(base, env_digest([("PATH", "C:\\bin")]));
    assert_ne!(
        base,
        env_digest([("PATH", "C:\\bin"), ("LANG", "en"), ("PYTHONPATH", "x")])
    );
    // A name with `=` cannot exist, so `A=B` + `C` cannot collide with
    // `A` + `B=C`: it is left out.
    assert_eq!(
        env_digest([("A=B", "C")]),
        env_digest(Vec::<(&str, &str)>::new())
    );
    assert_ne!(env_digest([("A", "B=C")]), env_digest([("A=B", "C")]));

    assert!(is_run_variable("PHASE_CHANGED_FILES"));
    assert!(is_run_variable("Phase_x"));
    assert!(!is_run_variable("PHASER"));
    assert!(!is_run_variable("MY_PHASE_X"));
}

#[test]
fn session_variables_of_every_group_are_left_out_case_insensitively() {
    let base = env_digest([("PATH", r"C:\bin"), ("LANG", "en")]);

    // One or more representatives for every exact name and prefix in the
    // built-in session/terminal/agent list, including mixed case.
    let session_vars = [
        ("CLAUDE_CODE_SESSION_ID", "s1"),
        ("claude_pid", "1234"),
        ("CLAUDECODE", "1"),
        ("claudecode", "2"),
        ("AI_AGENT", "claude"),
        ("ai_agent", "antigravity"),
        ("ORCA_AGENT_SESSION_ID", "o1"),
        ("orca_worktree", "wt-1"),
        ("ANTIGRAVITY_SESSION_ID", "ag1"),
        ("antigravity_mode", "xhigh"),
        ("GEMINI_CLI", "1"),
        ("GEMINI_CLI_SESSION_ID", "g1"),
        ("gemini_cli_token", "tok"),
        ("CODEX_THREAD_ID", "c1"),
        ("codex_session", "c2"),
        ("TODO_AGENT", "phase-T-340-antigravity"),
        ("todo_session", "ts1"),
        ("DOSSIER_AGENT", "phase-T-340-antigravity"),
        ("SHLVL", "3"),
        ("shlvl", "4"),
        ("PWD", "/repo"),
        ("OLDPWD", "/prev"),
        ("_", "/usr/bin/phase"),
        ("PROMPT", "$P$G"),
        ("SHELL", "C:/Program Files/Git/bin/bash.exe"),
        ("Shell", "C:/Program Files/Git/usr/bin/bash.exe"),
        ("EXEPATH", r"C:\Program Files\Git"),
        ("MSYSTEM", "MINGW64"),
        ("PLINK_PROTOCOL", "ssh"),
        ("TERM", "xterm"),
        ("COLORTERM", "truecolor"),
        ("GIT_ASKPASS", "askpass"),
        ("SSH_ASKPASS", "askpass"),
        ("GCM_INTERACTIVE", "never"),
        ("GIT_TERMINAL_PROMPT", "0"),
        ("POWERSHELL_DISTRIBUTION_CHANNEL", "MSI"),
        ("powershell_telemetry_optout", "1"),
        ("!EXITCODE", "00000000"),
        ("EFC_12345", "1"),
        ("efc_pipe", "p"),
        ("CHROME_CRASHPAD_PIPE_NAME", r"\\.\pipe\crashpad_1"),
        ("WT_SESSION", "wt-guid-1"),
        ("WT_PROFILE_ID", "wt-prof-1"),
        ("TERM_SESSION_ID", "term-1"),
        ("VSCODE_IPC_HOOK_CLI", "/tmp/vscode.sock"),
        ("vscode_git_ipc_handle", "/tmp/git.sock"),
        ("SESSIONNAME", "Console"),
        ("FPS_BROWSER_APP_PROFILE_STRING", "Internet Explorer"),
        ("fps_browser_user_profile_string", "Default"),
        ("PHASE_TEST_ALL", "1"),
        ("phase_test_selection_path", "C:/marks"),
    ];

    for (name, _) in session_vars {
        assert!(is_session_variable(name), "{name} should be a session var");
    }

    // Adding all session variables with one set of values, or changing every
    // single value, keeps the digest identical to the base environment.
    let mut with_first = vec![("PATH", r"C:\bin"), ("LANG", "en")];
    with_first.extend(session_vars);
    assert_eq!(env_digest(with_first), base);

    let mut with_second: Vec<(&str, String)> =
        vec![("PATH", r"C:\bin".to_string()), ("LANG", "en".to_string())];
    for (name, val) in session_vars {
        with_second.push((name, format!("{val}-changed")));
    }
    assert_eq!(env_digest(with_second), base);

    // Non-matching neighbours and PHASE_* are NOT session variables.
    let non_session = [
        "CLAUDE",
        "CLAUDECODE_EXTRA",
        "MY_AI_AGENT",
        "ORCA",
        "ANTIGRAVITY",
        "GEMINI_API_KEY",
        "CODEX",
        "TODO_FILE",
        "DOSSIER_DIR",
        "MY_PWD",
        "_EXTRA",
        "SHELL_X",
        "TERMINFO",
        "HOME",
        "EFC",
        "VSCODE",
        "FPS_BROWSER",
        "PATH",
        "JAVA_HOME",
        "PHASE_CHANGED_FILES",
        "PHASE_QUEUE_TOKEN",
    ];
    for name in non_session {
        assert!(
            !is_session_variable(name),
            "{name} must not be treated as a session var"
        );
    }
    for name in ["GEMINI_API_KEY", "TODO_FILE", "JAVA_HOME"] {
        assert_ne!(
            env_digest([("PATH", r"C:\bin"), ("LANG", "en"), (name, "v1")]),
            base,
            "{name} must affect env_digest"
        );
    }

    // `session_env_names_in` preserves exact OS spelling and keeps `PHASE_*`.
    let input_names = [
        "PATH",
        "PHASE_CHANGED_FILES",
        "PHASE_QUEUE_TOKEN",
        "Claude_Pid",
        "ORCA_AGENT_SESSION_ID",
        "wt_session",
        "GEMINI_API_KEY",
    ]
    .map(OsString::from);
    let stripped = session_env_names_in(input_names);
    assert_eq!(
        stripped,
        ["Claude_Pid", "ORCA_AGENT_SESSION_ID", "wt_session"].map(OsString::from)
    );
}

#[test]
fn env_digest_leaves_out_home_only_when_it_is_the_user_folder() {
    let profile = ("USERPROFILE", r"C:\Users\me");
    let base = env_digest_for([profile], true);
    for home in [
        r"C:\Users\me",
        "C:/Users/me",
        "c:/users/ME/",
        r"C:\Users\me\",
    ] {
        assert_eq!(
            env_digest_for([profile, ("HOME", home)], true),
            base,
            "{home}"
        );
        assert_eq!(
            env_digest_for([("Home", home), profile], true),
            base,
            "{home}"
        );
    }
    for home in [r"C:\Users\other", "C:/Users/me/sub", "/c/Users/me", ""] {
        assert_ne!(
            env_digest_for([profile, ("HOME", home)], true),
            base,
            "{home}"
        );
    }
    // Without USERPROFILE, HOME is an input.
    assert_ne!(
        env_digest_for([("HOME", "/home/me")], false),
        env_digest_for(Vec::<(&str, &str)>::new(), false)
    );
}

#[test]
fn env_digest_compares_names_without_case_on_windows_and_with_case_on_unix() {
    let win_mixed = env_snapshot_for([("Path", r"C:\bin"), ("ComSpec", r"C:\cmd.exe")], true);
    let win_upper = env_snapshot_for([("PATH", r"C:\bin"), ("COMSPEC", r"C:\cmd.exe")], true);
    assert_eq!(win_mixed.digest, win_upper.digest);
    assert_eq!(win_mixed.vars, win_upper.vars);
    assert!(win_mixed.vars.contains_key("PATH"));
    assert!(win_mixed.vars.contains_key("COMSPEC"));

    assert_ne!(
        env_digest_for([("Path", "/bin")], false),
        env_digest_for([("PATH", "/bin")], false)
    );

    if cfg!(windows) {
        assert_eq!(
            env_digest([("Path", r"C:\bin")]),
            env_digest([("PATH", r"C:\bin")])
        );
    }
}

#[test]
fn env_snapshot_hashes_values_and_changed_env_vars_diffs_sorted() {
    let secret = "super-secret-value-12345";
    let snap1 = env_snapshot([
        ("PATH", "/usr/bin"),
        ("SECRET_TOKEN", secret),
        ("REMOVED_VAR", "gone"),
    ]);
    let hashed = snap1.vars.get("SECRET_TOKEN").expect("SECRET_TOKEN entry");
    assert_eq!(hashed.len(), ENV_VALUE_HASH_LEN);
    assert!(hashed.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(hashed, &env_value_hash(secret));
    assert!(!hashed.contains("secret"));

    let snap2 = env_snapshot([
        ("PATH", "/usr/local/bin"),
        ("SECRET_TOKEN", secret),
        ("ADDED_VAR", "new"),
    ]);
    assert_eq!(
        changed_env_vars_for(&snap1.vars, &snap2.vars, false),
        vec!["ADDED_VAR", "PATH", "REMOVED_VAR"]
    );

    // Case-insensitive diff on Windows treats Path and PATH as one variable.
    let old_mixed = BTreeMap::from([
        ("Path".to_string(), env_value_hash(r"C:\a")),
        ("Lang".to_string(), env_value_hash("en")),
    ]);
    let new_upper = BTreeMap::from([
        ("PATH".to_string(), env_value_hash(r"C:\b")),
        ("LANG".to_string(), env_value_hash("en")),
    ]);
    assert_eq!(
        changed_env_vars_for(&old_mixed, &new_upper, true),
        vec!["PATH"]
    );
    assert_eq!(
        changed_env_vars_for(&old_mixed, &new_upper, false),
        vec!["LANG", "Lang", "PATH", "Path"]
    );
}
