#![cfg(windows)]

#[path = "support/select_trace_windows.rs"]
mod support;

use phase::select::trace::SplitTrace;
use phase::select::trace_windows::{ParsedTrace, parse_log_dir};
use std::collections::BTreeSet;
use support::*;

/// Parses a `vitest run` call: cmd 100 starts node 110, the vitest process,
/// which starts what `logs` holds.
fn parse_vitest(logs: &[(&str, String)]) -> ParsedTrace {
    let vitest = format!("P 110@2 100@1 {NODE}\nO C:\\repo\\vitest.config.js\n");
    let mut all = vec![
        ("launch.log", "C 100@1\nJ 100@1\nJ 110@2\n"),
        (
            "100.log",
            "P 100@1 1 C:\\Windows\\System32\\cmd.exe\nC 110@2\n",
        ),
        ("110.log", vitest.as_str()),
    ];
    all.extend(logs.iter().map(|(name, log)| (*name, log.as_str())));
    parse_log_dir(write_logs(&all).path()).unwrap()
}

/// Checks which files of `C:\repo` each worker number and the shared part got,
/// and that nothing was lost.
fn assert_split_by_worker(parsed: &ParsedTrace, numbers: &[(&str, &[&str])], shared: &[&str]) {
    let split = parsed.split_by_worker();
    assert_eq!(split.unusable, None);
    assert_eq!(split.whole(), parsed.log);
    let found: Vec<(&str, BTreeSet<String>)> = split
        .files
        .iter()
        .map(|(number, log)| (number.as_str(), opened_in_repo(log)))
        .collect();
    let expected: Vec<(&str, BTreeSet<String>)> = numbers
        .iter()
        .map(|(number, files)| (*number, paths(files)))
        .collect();
    assert_eq!(found, expected);
    assert_eq!(opened_in_repo(&split.shared), paths(shared), "shared");
}

/// Checks that nothing was split, that nothing was lost, and that the run does
/// not claim to know which processes ran tests.
fn assert_not_split_by_worker(parsed: &ParsedTrace, reason: &str) {
    let split = parsed.split_by_worker();
    assert_eq!(
        split,
        SplitTrace::not_split(parsed.log.clone(), None, reason)
    );
}

#[test]
fn split_by_worker_gives_each_number_its_process_and_all_below_it() {
    let parsed = parse_vitest(&[
        // The compiler, another child of the vitest process.
        ("120.log", tool("120@3", "110@2", "src.ts")),
        (
            "200.log",
            worker("200@10", "110@2", &["1"], "a.json") + "C 210@11\n",
        ),
        ("210.log", tool("210@11", "200@10", "a_child.txt")),
        ("211.log", tool("211@12", "210@11", "a_grandchild.txt")),
        // Vitest sets the number at the start and again for the run.
        ("300.log", worker("300@13", "110@2", &["2", "2"], "b.json")),
        // The worker of a later file got the ID of an ended one.
        (
            "400.log",
            worker("400@14", "110@2", &["3"], "c.json")
                + &worker("400@50", "110@2", &["10"], "d.json"),
        ),
    ]);
    assert_eq!(parsed.log.untraceable, None);
    assert_split_by_worker(
        &parsed,
        &[
            ("1", &["a.json", "a_child.txt", "a_grandchild.txt"]),
            ("10", &["d.json"]),
            ("2", &["b.json"]),
            ("3", &["c.json"]),
        ],
        &["src.ts", "vitest.config.js"],
    );
}

#[test]
fn split_by_worker_keeps_untraceable_reasons_with_their_part() {
    let parsed = parse_vitest(&[
        (
            "200.log",
            worker("200@10", "110@2", &["1"], "a.json") + "U unresolved path: NtCreateFile x\n",
        ),
        ("300.log", worker("300@12", "110@2", &["2"], "b.json")),
    ]);
    let split = parsed.split_by_worker();
    assert_eq!(split.unusable, None);
    assert_eq!(
        split.files["1"].untraceable.as_deref(),
        Some("unresolved path: NtCreateFile x")
    );
    assert_eq!(split.files["2"].untraceable, None);
    assert_eq!(split.shared.untraceable, None);
}

#[test]
fn split_by_worker_refuses_a_worker_with_two_numbers() {
    // Without isolation one process runs several test files.
    let parsed = parse_vitest(&[
        ("200.log", worker("200@10", "110@2", &["1", "3"], "a.json")),
        ("300.log", worker("300@12", "110@2", &["2"], "b.json")),
    ]);
    assert_not_split_by_worker(
        &parsed,
        "worker process 200 has more than one number: 1 and 3",
    );
    // An empty value is one too.
    let parsed = parse_vitest(&[("200.log", worker("200@10", "110@2", &["1", ""], "a.json"))]);
    assert_not_split_by_worker(
        &parsed,
        "worker process 200 has more than one number:  and 1",
    );
}

#[test]
fn split_by_worker_refuses_two_workers_with_one_number() {
    let parsed = parse_vitest(&[
        ("200.log", worker("200@10", "110@2", &["1"], "a.json")),
        ("300.log", worker("300@12", "110@2", &["1"], "b.json")),
    ]);
    assert_not_split_by_worker(
        &parsed,
        "worker processes 200 and 300 have the same number 1",
    );
}

#[test]
fn split_by_worker_counts_a_vitest_call_of_a_test_as_part_of_the_test() {
    // The test of worker 1 runs vitest itself, without isolation: its workers
    // count from 1 again, and one of them gets two numbers.
    let nested = |parent: &str| {
        parse_vitest(&[
            ("200.log", worker("200@10", "110@2", &["1"], "a.json")),
            ("300.log", worker("300@11", "110@2", &["2"], "b.json")),
            ("310.log", tool("310@20", "200@10", "inner.config.js")),
            (
                "320.log",
                worker("320@21", parent, &["1", "2"], "inner_1.json"),
            ),
            (
                "330.log",
                worker("330@22", "310@20", &["2"], "inner_2.json"),
            ),
            ("340.log", tool("340@23", "330@22", "inner_child.txt")),
        ])
    };
    assert_split_by_worker(
        &nested("310@20"),
        &[
            (
                "1",
                &[
                    "a.json",
                    "inner.config.js",
                    "inner_1.json",
                    "inner_2.json",
                    "inner_child.txt",
                ],
            ),
            ("2", &["b.json"]),
        ],
        &["vitest.config.js"],
    );
    // Nothing is known about its parent, so it can be a worker of this call.
    assert_not_split_by_worker(
        &nested("999"),
        "worker process 320 has more than one number: 1 and 2",
    );
}

#[test]
fn split_by_worker_does_not_leave_out_a_worker_that_may_not_be_below_another() {
    // Two processes had the ID 310, one below worker 1 and one not, and no line
    // has their creation times.
    let parsed = |number: &str| {
        parse_vitest(&[
            ("200.log", worker("200@10", "110@2", &["1"], "a.json")),
            (
                "310.log",
                tool("310", "200@10", "below.txt") + &tool("310", "110@2", "tool.txt"),
            ),
            (
                "320.log",
                worker("320@30", "310", &[number], "unclear.json"),
            ),
        ])
    };
    assert_not_split_by_worker(
        &parsed("1"),
        "worker processes 200 and 320 have the same number 1",
    );
    let two = parsed("2");
    assert_eq!(two.reused_pids, BTreeSet::from([310]));
    assert_split_by_worker(
        &two,
        &[
            ("1", &["a.json", "below.txt", "unclear.json"]),
            ("2", &["unclear.json"]),
        ],
        &["tool.txt", "vitest.config.js"],
    );
}

#[test]
fn a_run_is_split_by_test_file_or_by_worker_never_by_both() {
    let parsed = parse_vitest(&[
        ("200.log", tester("200@10", "a", "")),
        ("300.log", worker("300@12", "110@2", &["1"], "b.json")),
    ]);
    assert_split(
        &parsed,
        &[("a", &["a.json"])],
        &["b.json", "vitest.config.js"],
    );
    assert_split_by_worker(
        &parsed,
        &[("1", &["b.json"])],
        &["a.json", "vitest.config.js"],
    );
}

#[test]
fn by_test_file_gives_each_file_the_logs_of_its_workers() {
    let parsed = parse_vitest(&[
        ("200.log", worker("200@10", "110@2", &["1"], "a.json")),
        ("300.log", worker("300@12", "110@2", &["2"], "b.json")),
        // The same file in another Vitest project.
        ("400.log", worker("400@14", "110@2", &["3"], "a_dom.json")),
    ]);
    let by_worker = parsed.split_by_worker();
    let split = by_worker.clone().by_test_file(&workers_of(&[
        (r"C:\repo\a.test.js", &["1", "3"]),
        (r"C:\repo\b.test.js", &["2"]),
    ]));
    assert_eq!(split.unusable, None);
    assert_eq!(split.shared, by_worker.shared);
    assert_eq!(split.whole(), parsed.log);
    let files: Vec<(&str, BTreeSet<String>)> = split
        .files
        .iter()
        .map(|(file, log)| (file.as_str(), opened_in_repo(log)))
        .collect();
    assert_eq!(
        files,
        [
            (r"C:\repo\a.test.js", paths(&["a.json", "a_dom.json"])),
            (r"C:\repo\b.test.js", paths(&["b.json"])),
        ]
    );
}

#[test]
fn by_test_file_refuses_every_file_that_is_not_clear() {
    let parsed = parse_vitest(&[
        ("200.log", worker("200@10", "110@2", &["1"], "a.json")),
        ("300.log", worker("300@12", "110@2", &["2"], "b.json")),
    ]);
    let cases: [(&[FileWorkers], &str); 4] = [
        (
            &[("a.test.js", &["1"]), ("b.test.js", &["3"])],
            "no process has the number 3 of the worker that ran b.test.js",
        ),
        (
            &[("a.test.js", &["1"]), ("b.test.js", &[])],
            "no worker process is known for b.test.js",
        ),
        (
            &[("a.test.js", &["1"]), ("b.test.js", &["1"])],
            "the worker process with the number 1 ran both a.test.js and b.test.js",
        ),
        (
            &[("a.test.js", &["1"])],
            "the worker process with the number 2 ran no test file of the call",
        ),
    ];
    for (files, reason) in cases {
        let split = parsed.split_by_worker().by_test_file(&workers_of(files));
        assert_eq!(
            split,
            SplitTrace::not_split(parsed.log.clone(), None, reason)
        );
    }

    // A run that is not split at all keeps its own reason.
    let not_split = SplitTrace::not_split(parsed.log.clone(), None, "two numbers");
    let files = workers_of(&[("a.test.js", &["1"])]);
    assert_eq!(not_split.clone().by_test_file(&files), not_split);
}
