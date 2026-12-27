#![cfg(windows)]

#[path = "support/select_trace_windows.rs"]
mod support;

use phase::select::trace_windows::{ParsedTrace, parse_log_dir};
use std::collections::BTreeSet;
use std::fs;
use support::*;
use tempfile::TempDir;

/// Parses a run in which cmd 100 has the line `child` for one more program,
/// which has no log, and the launcher the line `job`.
fn parse_without_log(child: &str, job: &str) -> ParsedTrace {
    let cmd = r"C:\Windows\System32\cmd.exe";
    let launch = format!("C 100@1 ready {cmd}\nJ 100@1 exit:0 {cmd}\n{job}\n");
    let first = format!("P 100@1 1 {cmd}\n{child}\nE 100\n");
    let logs = [("launch.log", launch.as_str()), ("100.log", first.as_str())];
    parse_log_dir(write_logs(&logs).path()).unwrap()
}

#[test]
fn parse_log_dir_names_a_lost_program_from_its_c_line_or_its_j_line() {
    let log_dir = write_logs(&[
        (
            "launch.log",
            "C 100 C:\\Windows\\System32\\cmd.exe\nJ 100\nJ 301\nJ 302 C:\\my tools\\j.exe\nJ 303\n",
        ),
        (
            "100.log",
            "P 100 1 C:\\Windows\\System32\\cmd.exe\nC 301 C:\\my tools\\c.exe\nC 302\nC 303\nE 100\n",
        ),
    ]);

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert_eq!(image_of(&parsed.children, 301), Some("C:\\my tools\\c.exe"));
    assert_eq!(
        line_pids(&parsed.children),
        BTreeSet::from([100, 301, 302, 303])
    );
    let reasons = parsed.log.untraceable.as_deref().unwrap();
    for reason in [
        "child 301 (C:\\my tools\\c.exe) was not traced",
        "child 302 (C:\\my tools\\j.exe) was not traced",
        "child 303 was not traced",
        "process 301 (C:\\my tools\\c.exe) was started outside the traced path",
        "process 302 (C:\\my tools\\j.exe) was started outside the traced path",
        "process 303 was started outside the traced path",
    ] {
        assert!(reasons.contains(reason), "{reason}: {reasons}");
    }
}

#[test]
fn parse_log_dir_notices_a_lost_child_whose_id_a_traced_process_got() {
    // cmd starts a.exe and then b.exe, and both get the ID 200.
    let parse = |a: &str, b: &str, traced: &[&str]| {
        let first = format!(
            "P 100@1 1 C:\\Windows\\System32\\cmd.exe\n\
             C {a} C:\\tools\\a.exe\nC {b} C:\\tools\\b.exe\nE 100\n"
        );
        let second: String = traced
            .iter()
            .map(|id| format!("P {id} 100@1 C:\\tools\\x.exe\nE 200\n"))
            .collect();
        let logs = [
            ("launch.log", "C 100@1\nJ 100@1\n"),
            ("100.log", first.as_str()),
            ("200.log", second.as_str()),
        ];
        parse_log_dir(write_logs(&logs).path()).unwrap()
    };

    // The creation times tell which of the two was lost.
    let parsed = parse("200@10", "200@20", &["200@20"]);
    assert_eq!(
        parsed.log.untraceable.as_deref(),
        Some("child 200 (C:\\tools\\a.exe) was not traced")
    );
    assert!(parsed.reused_pids.is_empty());
    // Without them it is only known that one of them was.
    let parsed = parse("200", "200", &["200"]);
    assert_eq!(
        parsed.log.untraceable.as_deref(),
        Some("child 200 was not traced")
    );
    assert_eq!(parsed.reused_pids, BTreeSet::from([200]));
    // Both were traced, one after the other.
    for (a, b) in [("200@10", "200@20"), ("200", "200")] {
        let parsed = parse(a, b, &[a, b]);
        assert_eq!(parsed.log.untraceable, None, "{a} {b}");
        assert!(parsed.reused_pids.is_empty(), "{a} {b}");
    }
}

#[test]
fn parse_log_dir_matches_job_lines_by_creation_time() {
    let untraceable = |job: &str, second: &str| {
        let launch = format!("C 100@1\nJ 100@1\n{job}");
        let logs = [
            ("launch.log", launch.as_str()),
            (
                "100.log",
                "P 100@1 1 C:\\Windows\\System32\\cmd.exe\nE 100\n",
            ),
            ("200.log", second),
        ];
        parse_log_dir(write_logs(&logs).path())
            .unwrap()
            .log
            .untraceable
    };
    let one = "P 200@20 100@1 C:\\tools\\b.exe\nE 200\n";
    let two = format!("P 200@10 100@1 C:\\tools\\a.exe\nE 200\n{one}");
    let conhost = system_conhost();

    // The first process with the ID had ended before the launcher opened it.
    assert_eq!(untraceable("J 200\nJ 200@20\n", &two), None);
    assert_eq!(
        untraceable("J 200\nJ 200@20\n", one).as_deref(),
        Some("process 200 was started outside the traced path")
    );
    assert_eq!(
        untraceable("J 200@10 C:\\tools\\odd.exe\nJ 200@20\n", one).as_deref(),
        Some("process 200 (C:\\tools\\odd.exe) was started outside the traced path")
    );
    // A conhost.exe had the ID before, or a Detours helper.
    assert_eq!(
        untraceable(&format!("J 200@10 {conhost}\nJ 200@20\n"), one),
        None
    );
    assert_eq!(
        untraceable("J 200@10\nJ 200@20\n", &format!("H 200@10\n{one}")),
        None
    );
}

#[test]
fn parse_log_dir_reads_two_headers_of_one_process_as_one_process() {
    // Two tracer DLLs are in a process when a traced test uses the tracer.
    let logs = [(
        "100.log",
        "P 100@1 1 C:\\a.exe\nP 100@1 1 C:\\a.exe\nO C:\\repo\\a.txt\nE 100\nE 100\n\
         P 100@2 1 C:\\b.exe\nO C:\\repo\\b.txt\nE 100\n",
    )];
    let parsed = parse_log_dir(write_logs(&logs).path()).unwrap();
    let opened: Vec<&BTreeSet<String>> = parsed
        .processes
        .iter()
        .map(|process| &process.log.opened)
        .collect();
    assert_eq!(
        opened,
        [
            &paths(&[r"C:\a.exe", r"C:\repo\a.txt"]),
            &paths(&[r"C:\b.exe", r"C:\repo\b.txt"]),
        ]
    );
}

#[test]
fn parse_log_dir_keeps_process_without_end_marker() {
    let log_dir = TempDir::new().unwrap();
    fs::write(log_dir.path().join("launch.log"), "C 100\nJ 100\n").unwrap();
    fs::write(
        log_dir.path().join("100.log"),
        "P 100 1 C:\\Windows\\System32\\cmd.exe\nO C:\\repo\\a.txt\n",
    )
    .unwrap();

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert_eq!(
        parsed.log.untraceable, None,
        "a killed process keeps a valid trace, got untraceable: {:?}",
        parsed.log.untraceable
    );
    assert!(parsed.log.opened.contains("C:\\repo\\a.txt"));
    assert_eq!(ended_pids(&parsed, false), BTreeSet::from([100]));
}

#[test]
fn parse_log_dir_takes_a_ready_child_without_a_log_as_ended_before_it_began() {
    let tool = r"C:\my tools\ffmpeg.exe";
    // Python and Rust end a program with 1, .NET with -1, a closed job with 0.
    for code in ["1", "4294967295", "0"] {
        let parsed = parse_without_log(
            &format!("C 200@2 ready {tool}"),
            &format!("J 200@2 exit:{code} {tool}"),
        );
        assert_eq!(parsed.log.untraceable, None, "{code}");
        assert_eq!(image_of(&parsed.children, 200), Some(tool));
        assert_eq!(image_of(&parsed.job, 200), Some(tool));
        // All it observed is its program file, for the process that started it.
        assert_eq!(parsed.processes.len(), 1);
        assert_eq!(
            parsed.processes[0].log.opened,
            paths(&[r"C:\Windows\System32\cmd.exe", tool])
        );
    }
}

#[test]
fn parse_log_dir_believes_the_starter_that_a_child_ended() {
    // It was gone before the launcher could open it (T-413).
    for job in ["J 200", r"J 200@2 C:\a.exe"] {
        let parsed = parse_without_log("C 200@2 ready C:\\a.exe\nX 200@2 1", job);
        assert_eq!(parsed.log.untraceable, None, "{job}");
        assert!(parsed.log.opened.contains(r"C:\a.exe"));
    }
    for (child, job) in [
        // Windows could not load it, or the line is about another process.
        ("C 200@2 ready C:\\a.exe\nX 200@2 3221225781", "J 200"),
        ("C 200@2 ready C:\\a.exe\nX 200@1 1", "J 200"),
        // It did not get the tracer DLL.
        ("C 200@2 C:\\a.exe\nX 200@2 1", "J 200"),
        // A second process with this number that nobody knows.
        ("C 200@2 ready C:\\a.exe\nX 200@2 1", "J 200\nJ 200"),
    ] {
        let parsed = parse_without_log(child, job);
        assert!(parsed.log.untraceable.is_some(), "{child} / {job}");
    }
}

#[test]
fn parse_log_dir_keeps_every_other_child_without_a_log_untraceable() {
    let not_traced = r"child 200 (C:\a.exe) was not traced";
    let outside = r"process 200 (C:\a.exe) was started outside the traced path";
    for (child, job, reason) in [
        // It did not get the tracer DLL or its settings.
        (r"C 200@2 C:\a.exe", r"J 200@2 exit:1 C:\a.exe", not_traced),
        // It still ran at the end, or the launcher could not read the code.
        (r"C 200@2 ready C:\a.exe", r"J 200@2 C:\a.exe", not_traced),
        // Windows could not load it: STATUS_DLL_NOT_FOUND.
        (
            r"C 200@2 ready C:\a.exe",
            r"J 200@2 exit:3221225781 C:\a.exe",
            not_traced,
        ),
        // The launcher did not see it, or only a process that may be another.
        (r"C 200@2 ready C:\a.exe", "", not_traced),
        (r"C 200@2 ready C:\a.exe", "J 200 exit:1", not_traced),
        (r"C 200 ready C:\a.exe", "J 200 exit:1", not_traced),
        // Nothing names the program file it depends on.
        (
            "C 200@2 ready",
            "J 200@2 exit:1",
            "child 200 was not traced",
        ),
        // Windows started it another way.
        ("", r"J 200@2 exit:1 C:\a.exe", outside),
    ] {
        let parsed = parse_without_log(child, job);
        let reasons = parsed.log.untraceable.unwrap_or_default();
        assert!(reasons.contains(reason), "{child} / {job}: {reasons:?}");
    }
}

#[test]
fn parse_log_dir_tells_an_ended_child_from_a_traced_one_with_the_same_id() {
    let logs = [
        (
            "launch.log",
            "C 100@1 ready C:\\cmd.exe\nJ 100@1 exit:0 C:\\cmd.exe\n\
             J 200@10 exit:1 C:\\a.exe\nJ 200@20 exit:0 C:\\b.exe\n",
        ),
        (
            "100.log",
            "P 100@1 1 C:\\cmd.exe\nC 200@10 ready C:\\a.exe\nC 200@20 ready C:\\b.exe\nE 100\n",
        ),
        ("200.log", "P 200@20 100@1 C:\\b.exe\nE 200\n"),
    ];
    let parsed = parse_log_dir(write_logs(&logs).path()).unwrap();
    assert_eq!(parsed.log.untraceable, None);
    assert!(parsed.reused_pids.is_empty());
    let opened: Vec<&BTreeSet<String>> = parsed
        .processes
        .iter()
        .map(|process| &process.log.opened)
        .collect();
    assert_eq!(
        opened,
        [
            &paths(&[r"C:\cmd.exe", r"C:\a.exe"]),
            &paths(&[r"C:\b.exe"])
        ]
    );
}

#[test]
fn parse_log_dir_keeps_the_launchers_reason_for_a_lost_log() {
    let parsed = parse_without_log(
        r"C 200@2 ready C:\a.exe",
        "J 200@2 exit:0 C:\\a.exe\nU a traced process could not write its log",
    );
    assert_eq!(
        parsed.log.untraceable.as_deref(),
        Some("a traced process could not write its log")
    );
    assert_eq!(parsed.unplaced.untraceable, parsed.log.untraceable);
}

#[test]
fn parse_log_dir_marks_untracked_job_pid_untraceable() {
    let log_dir = TempDir::new().unwrap();
    fs::write(log_dir.path().join("launch.log"), "J 100\nJ 555\n").unwrap();
    fs::write(
        log_dir.path().join("100.log"),
        "P 100 1 C:\\Windows\\System32\\cmd.exe\nE 100\n",
    )
    .unwrap();

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert!(
        parsed.log.untraceable.as_deref().is_some_and(
            |reason| reason.contains("process 555 was started outside the traced path")
        ),
        "unexpected untraceable: {:?}",
        parsed.log.untraceable
    );
}

#[test]
fn parse_log_dir_names_the_unresolved_path_in_the_untraceable_reason() {
    // The hook writes `U unresolved path: <API> <raw name>` (T-230); the reason
    // keeps the whole text after `U `.
    let log_dir = TempDir::new().unwrap();
    fs::write(
        log_dir.path().join("100.log"),
        concat!(
            "P 100 1 C:\\Windows\\System32\\cmd.exe\n",
            r"U unresolved path: NtCreateFile \\?\GLOBALROOT\x",
            "\n",
            "E 100\n",
        ),
    )
    .unwrap();

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert_eq!(
        parsed.log.untraceable.as_deref(),
        Some(r"unresolved path: NtCreateFile \\?\GLOBALROOT\x"),
        "unexpected untraceable: {:?}",
        parsed.log.untraceable
    );
}

#[test]
fn parse_log_dir_ignores_conhost_job_pid_without_p_line() {
    let log_dir = TempDir::new().unwrap();
    let image = system_conhost();
    write_traced_cmd_and_one_job_line(log_dir.path(), &format!("J 555 {image}"));

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert_eq!(parsed.log.untraceable, None);
    assert_eq!(line_pids(&parsed.job), BTreeSet::from([100, 555]));
    assert_eq!(image_of(&parsed.job, 555), Some(image.as_str()));
}

#[test]
fn parse_log_dir_compares_the_conhost_path_case_insensitively() {
    let log_dir = TempDir::new().unwrap();
    let image = system_conhost().to_ascii_uppercase();
    write_traced_cmd_and_one_job_line(log_dir.path(), &format!("J 555 {image}"));

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert_eq!(parsed.log.untraceable, None);
}

#[test]
fn parse_log_dir_marks_other_job_image_without_p_line_untraceable() {
    let log_dir = TempDir::new().unwrap();
    write_traced_cmd_and_one_job_line(
        log_dir.path(),
        "J 555 C:\\Users\\someone\\AppData\\conhost.exe",
    );

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert!(
        parsed.log.untraceable.as_deref().is_some_and(
            |reason| reason.contains("process 555 (C:\\Users\\someone\\AppData\\conhost.exe)")
        ),
        "unexpected untraceable: {:?}",
        parsed.log.untraceable
    );
}

#[test]
fn parse_log_dir_marks_job_line_without_image_untraceable() {
    let log_dir = TempDir::new().unwrap();
    write_traced_cmd_and_one_job_line(log_dir.path(), "J 555");

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert_eq!(line_pids(&parsed.job), BTreeSet::from([100, 555]));
    assert_eq!(image_of(&parsed.job, 555), None);
    assert!(
        parsed.log.untraceable.as_deref().is_some_and(
            |reason| reason.contains("process 555 was started outside the traced path")
        ),
        "unexpected untraceable: {:?}",
        parsed.log.untraceable
    );
}

#[test]
fn parse_log_dir_keeps_job_image_with_spaces() {
    let log_dir = TempDir::new().unwrap();
    write_traced_cmd_and_one_job_line(log_dir.path(), "J 555 C:\\Program Files\\x y\\tool.exe");

    let parsed = parse_log_dir(log_dir.path()).unwrap();
    assert_eq!(
        image_of(&parsed.job, 555),
        Some("C:\\Program Files\\x y\\tool.exe")
    );
}
