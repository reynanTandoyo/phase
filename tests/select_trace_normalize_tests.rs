//! Tests for the trace model of traced test selection (T-198): merging trace

#[path = "support/select_trace.rs"]
mod support;

use phase::select::trace::{Observation, TraceLog, TraceRoots, normalize};
use support::*;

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
