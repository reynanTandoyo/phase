#![cfg(windows)]

#[path = "support/select_trace_windows.rs"]
mod support;

use phase::select::trace::TraceLog;
use phase::select::trace_windows::ParsedTrace;
use std::collections::BTreeSet;
use support::*;

/// Checks that nothing was split, and which files of `C:\repo` the testers and
/// the processes below them observed together.
fn assert_testers_read(parsed: &ParsedTrace, expected: &[&str]) {
    let split = parsed.split();
    let not_split = split.unusable.expect("not split");
    let testers = not_split.testers.expect("the testers are known");
    assert_eq!(opened_in_repo(&testers), paths(expected));
}

#[test]
fn split_gives_each_test_file_its_tester_and_all_processes_below_it() {
    let parsed = parse_three_testers(|_| {});
    assert_eq!(parsed.log.untraceable, None);
    assert_eq!(parsed.processes.len(), 9);
    let sqlite = parsed.processes.iter().find(|p| p.id.pid == 310).unwrap();
    assert_eq!(sqlite.log.written, paths(&[r"C:\repo\test\b.db"]));

    let split = parsed.split();
    assert_eq!(split.unusable, None);
    let files: Vec<&str> = split.files.keys().map(String::as_str).collect();
    assert_eq!(
        files,
        [
            r"C:\repo\test\a_test.dart",
            r"C:\repo\test\b_test.dart",
            r"C:\repo\test\c_test.dart"
        ]
    );
    assert_eq!(
        split.files[r"C:\repo\test\a_test.dart"],
        TraceLog {
            opened: paths(&[
                TESTER,
                r"C:\repo\test\fixtures\a.json",
                r"C:\flutter\icudtl.dat",
                r"C:\Windows\System32\cmd.exe",
                r"C:\tools\git.exe",
            ]),
            listed: paths(&[r"C:\repo\test\golden"]),
            absent: paths(&[r"C:\repo\missing.txt"]),
            ..TraceLog::default()
        }
    );
    assert_eq!(
        split.files[r"C:\repo\test\b_test.dart"],
        TraceLog {
            opened: paths(&[
                TESTER,
                r"C:\repo\test\fixtures\b.json",
                r"C:\flutter\icudtl.dat",
                r"C:\tools\sqlite.exe",
            ]),
            written: paths(&[r"C:\repo\test\b.db"]),
            ..TraceLog::default()
        }
    );
    assert_eq!(
        split.shared,
        TraceLog {
            opened: paths(&[
                r"C:\Windows\System32\cmd.exe",
                r"C:\flutter\dartvm.exe",
                r"C:\flutter\dartaotruntime.exe",
                r"C:\repo\pubspec.yaml",
                r"C:\repo\lib\a.dart",
            ]),
            written: paths(&[r"C:\repo\build\x.dill"]),
            ..TraceLog::default()
        }
    );
    assert_eq!(split.whole(), parsed.log);
}

#[test]
fn split_keeps_untraceable_reasons_with_their_part() {
    let parsed = parse_three_testers(|logs| {
        // Below tester 200: a path that did not resolve.
        append(logs, "211.log", "U unresolved path: NtCreateFile x\n");
        // Tester 300 started a child that was never traced.
        append(logs, "300.log", "C 320\n");
        append(logs, "launch.log", "J 320 C:\\tools\\odd.exe\n");
    });
    let split = parsed.split();
    assert_eq!(split.unusable, None);
    let reason = |name: &str| {
        split.files[&format!(r"C:\repo\test\{name}_test.dart")]
            .untraceable
            .as_deref()
    };
    assert_eq!(reason("a"), Some("unresolved path: NtCreateFile x"));
    assert_eq!(
        reason("b"),
        Some(
            "child 320 (C:\\tools\\odd.exe) was not traced; \
             process 320 (C:\\tools\\odd.exe) was started outside the traced path"
        )
    );
    assert_eq!(reason("c"), None);
    assert_eq!(split.shared.untraceable, None);
}

#[test]
fn split_shares_what_cannot_be_placed() {
    let parsed = parse_three_testers(|logs| {
        // Nobody started 555; the parent of 600 is not in the trace.
        append(
            logs,
            "launch.log",
            "J 555 C:\\tools\\odd.exe\nU job object unavailable (error 5)\n",
        );
        logs.push((
            "600.log",
            "P 600 599 C:\\tools\\lost.exe\nO C:\\repo\\lost.txt\nU lost\nE 600\n".to_string(),
        ));
    });
    let split = parsed.split();
    assert_eq!(split.unusable, None);
    assert!(split.files.values().all(|log| log.untraceable.is_none()));
    assert!(split.shared.opened.contains(r"C:\repo\lost.txt"));
    let reasons = split.shared.untraceable.as_deref().unwrap();
    for reason in [
        "job object unavailable (error 5)",
        "process 555 (C:\\tools\\odd.exe) was started outside the traced path",
        "lost",
    ] {
        assert!(reasons.contains(reason), "{reason}: {reasons}");
    }
}

#[test]
fn split_accepts_a_killed_tester() {
    // flutter test kills each tester, so there is no E line.
    let parsed = parse_three_testers(|logs| {
        for (_, content) in logs.iter_mut() {
            *content = content.replace("E 300\n", "");
        }
    });
    assert_eq!(ended_pids(&parsed, false), BTreeSet::from([300]));
    let split = parsed.split();
    assert_eq!(split.unusable, None);
    let log = &split.files[r"C:\repo\test\b_test.dart"];
    assert_eq!(log.untraceable, None);
    assert!(log.opened.contains(r"C:\repo\test\fixtures\b.json"));
}

#[test]
fn split_needs_the_test_file_of_every_tester() {
    let parsed = parse_three_testers(|logs| {
        for (_, content) in logs.iter_mut() {
            *content = content.replace("T 300 file:///C:/repo/test/b_test.dart\n", "");
        }
    });
    assert_not_split(&parsed, "tester process 300 does not name its test file");
}

#[test]
fn split_refuses_two_testers_for_one_file() {
    let parsed = parse_three_testers(|logs| {
        for (_, content) in logs.iter_mut() {
            *content = content.replace(
                "T 300 file:///C:/repo/test/b_test.dart",
                "T 300 file:///c:/Repo/test/A_test.dart",
            );
        }
    });
    assert_not_split(
        &parsed,
        r"tester processes 200 and 300 ran the same test file C:\Repo\test\A_test.dart",
    );
}

#[test]
fn a_run_with_two_testers_for_one_file_keeps_what_its_testers_observed() {
    let parsed = parse_three_testers(|logs| {
        for (_, content) in logs.iter_mut() {
            *content = content.replace("b_test.dart", "a_test.dart");
        }
        append(logs, "211.log", "O C:\\repo\\lib\\b.dart\n");
    });
    // Not lib/a.dart of the compiler and pubspec.yaml of the tool.
    assert_testers_read(
        &parsed,
        &[
            r"lib\b.dart",
            r"test\fixtures\a.json",
            r"test\fixtures\b.json",
            r"test\fixtures\c.json",
        ],
    );
    let testers = parsed.split().unusable.unwrap().testers.unwrap();
    assert_eq!(testers.written, paths(&[r"C:\repo\test\b.db"]));
    assert_eq!(testers.listed, paths(&[r"C:\repo\test\golden"]));
    assert_eq!(testers.absent, paths(&[r"C:\repo\missing.txt"]));
}

#[test]
fn a_run_that_is_not_split_counts_an_unclear_process_as_one_of_a_tester() {
    let parsed = parse_reused(&[
        ("200.log", tester("200@10", "a", "")),
        ("300.log", tester("300@12", "a", "")),
        // Two processes had the ID 310, one below a tester and one not.
        (
            "310.log",
            tool("310", "200@10", "below.txt") + &tool("310", "110@2", "tool.txt"),
        ),
        ("320.log", tool("320", "310", "unclear.txt")),
        // The creation times tell these two with the ID 330 apart.
        (
            "330.log",
            tool("330@20", "300@12", "own.txt") + &tool("330@40", "110@2", "compiler.txt"),
        ),
        ("340.log", tool("340@41", "330@40", "below_compiler.txt")),
        // Nothing is known about the parent.
        ("350.log", tool("350@42", "999", "lost.txt")),
    ]);
    assert_eq!(parsed.reused_pids, BTreeSet::from([310]));
    assert_testers_read(
        &parsed,
        &["a.json", "below.txt", "lost.txt", "own.txt", "unclear.txt"],
    );
}

#[test]
fn split_tells_two_testers_with_the_same_id_apart() {
    let parsed = parse_reused(&[
        (
            "200.log",
            tester("200@10", "a", "C 210@11\n") + &tester("200@50", "b", "C 210@51\n"),
        ),
        (
            "210.log",
            tool("210@11", "200@10", "a.txt") + &tool("210@51", "200@50", "b.txt"),
        ),
    ]);
    assert_eq!(parsed.log.untraceable, None);
    assert!(parsed.reused_pids.is_empty());
    assert_split(
        &parsed,
        &[("a", &["a.json", "a.txt"]), ("b", &["b.json", "b.txt"])],
        &["pubspec.yaml"],
    );
}

#[test]
fn split_tells_a_tester_and_a_tool_with_the_same_id_apart() {
    // Dart started a tool with the ID 200, before tester a and after it.
    let parsed = parse_reused(&[(
        "200.log",
        tool("200@10", "110@2", "before.txt")
            + &tester("200@20", "a", "")
            + &tool("200@30", "110@2", "after.txt"),
    )]);
    assert!(parsed.reused_pids.is_empty());
    assert_split(
        &parsed,
        &[("a", &["a.json"])],
        &["after.txt", "before.txt", "pubspec.yaml"],
    );
}

#[test]
fn split_tells_the_tools_of_two_testers_with_the_same_id_apart() {
    let parsed = parse_reused(&[
        ("200.log", tester("200@10", "a", "C 310@20\n")),
        ("300.log", tester("300@12", "b", "C 310@40\n")),
        (
            "310.log",
            tool("310@20", "200@10", "a.txt") + &tool("310@40", "300@12", "b.txt"),
        ),
    ]);
    assert_eq!(parsed.log.untraceable, None);
    assert!(parsed.reused_pids.is_empty());
    assert_split(
        &parsed,
        &[("a", &["a.json", "a.txt"]), ("b", &["b.json", "b.txt"])],
        &["pubspec.yaml"],
    );
}

#[test]
fn split_finds_the_right_parent_when_its_id_was_used_twice() {
    // The tool 310@20 of tester a and the tool 310@40 of tester b each start
    // more programs.
    let parsed = parse_reused(&[
        ("200.log", tester("200@10", "a", "")),
        ("300.log", tester("300@12", "b", "")),
        (
            "310.log",
            tool("310@20", "200@10", "a1.txt") + &tool("310@40", "300@12", "b1.txt"),
        ),
        // The parent still ran.
        ("321.log", tool("321@21", "310@20", "a2.txt")),
        ("341.log", tool("341@41", "310@40", "b2.txt")),
        // It had ended: the last one with the ID that was created before.
        ("322.log", tool("322@22", "310", "a3.txt")),
        ("342.log", tool("342@42", "310", "b3.txt")),
        // It had ended, and the next process already had the ID.
        ("323.log", tool("323@23", "310@40", "a4.txt")),
        // No process with the ID was created before.
        ("319.log", tool("319@19", "310", "lost.txt")),
    ]);
    assert!(parsed.reused_pids.is_empty());
    assert_split(
        &parsed,
        &[
            ("a", &["a.json", "a1.txt", "a2.txt", "a3.txt", "a4.txt"]),
            ("b", &["b.json", "b1.txt", "b2.txt", "b3.txt"]),
        ],
        &["lost.txt", "pubspec.yaml"],
    );
}

#[test]
fn split_gives_an_unclear_process_only_to_the_test_files_it_can_belong_to() {
    // Two processes had the ID 310, and no line has their creation times.
    let logs = |second_parent: &str| {
        parse_reused(&[
            ("200.log", tester("200@10", "a", "")),
            ("300.log", tester("300@12", "b", "")),
            ("400.log", tester("400@14", "c", "")),
            (
                "310.log",
                tool("310", "200@10", "a1.txt") + &tool("310", second_parent, "second.txt"),
            ),
            ("320.log", tool("320", "310", "unclear.txt")),
        ])
    };
    let two_testers = logs("300@12");
    assert_eq!(two_testers.reused_pids, BTreeSet::from([310]));
    assert_split(
        &two_testers,
        &[
            ("a", &["a.json", "a1.txt", "unclear.txt"]),
            ("b", &["b.json", "second.txt", "unclear.txt"]),
            ("c", &["c.json"]),
        ],
        &["pubspec.yaml"],
    );
    // The second one belongs to no test file, so its child may be anybody's.
    let one_tester = logs("110@2");
    assert_eq!(one_tester.reused_pids, BTreeSet::from([310]));
    assert_split(
        &one_tester,
        &[
            ("a", &["a.json", "a1.txt", "unclear.txt"]),
            ("b", &["b.json"]),
            ("c", &["c.json"]),
        ],
        &["pubspec.yaml", "second.txt", "unclear.txt"],
    );
}

#[test]
fn split_gives_a_program_that_was_ended_at_once_to_its_test_file() {
    let parsed = parse_reused(&[
        (
            "launch.log",
            "C 100@1\nJ 100@1\nJ 110@2\nJ 210@11 exit:1 C:\\repo\\tool.exe\n".to_string(),
        ),
        (
            "200.log",
            tester("200@10", "a", "C 210@11 ready C:\\repo\\tool.exe\n"),
        ),
        ("300.log", tester("300@20", "b", "")),
    ]);
    assert_eq!(parsed.log.untraceable, None);
    assert_split(
        &parsed,
        &[("a", &["a.json", "tool.exe"]), ("b", &["b.json"])],
        &["pubspec.yaml"],
    );
}
