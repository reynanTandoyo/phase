#![cfg(windows)]

#[path = "support/select_trace_windows.rs"]
mod support;

use phase::runner::RunOptions;
use phase::select::trace::{TraceLog, Tracer};
use phase::select::trace_windows::{ParsedTrace, ProcessId, WindowsTracer, parse_log_dir};
use std::collections::BTreeSet;
use std::fs;
use support::*;
use tempfile::TempDir;

fn split_one_tester(uri: &str) -> ParsedTrace {
    let log = format!("P 200 1 {TESTER}\nT 200 {uri}\nE 200\n");
    parse_log_dir(write_logs(&[("200.log", &log)]).path()).unwrap()
}

/// Starts 40 short programs that read `<name>.txt`. With an `ids.txt` of an
/// earlier call it goes on until one of them has an ID from there: threads take
/// their IDs from the same list as processes, so many short threads bring the
/// old IDs back to its front.
const MANY_PROCESSES: &str = r#"
import os, subprocess, sys, threading, time

name = sys.argv[1]

def process_id():
    child = subprocess.Popen(['cmd', '/d', '/c', 'type', name + '.txt'], stdout=subprocess.DEVNULL)
    if child.wait() != 0:
        sys.exit(1)
    return child.pid

def thread_id():
    ids = []
    thread = threading.Thread(target=lambda: ids.append(threading.get_native_id()))
    thread.start()
    thread.join()
    return ids[0]

earlier = set()
if os.path.exists('ids.txt'):
    with open('ids.txt') as file:
        earlier = set(map(int, file.read().split()))
ids = [process_id() for _ in range(40)]
end = time.monotonic() + 20
while earlier and earlier.isdisjoint(ids) and time.monotonic() < end:
    while thread_id() not in earlier and time.monotonic() < end:
        pass
    ids += [process_id() for _ in range(10)]
with open('ids.txt', 'w') as file:
    file.write(' '.join(map(str, ids)))
"#;

#[test]
fn split_blames_the_tester_that_lost_a_child_whose_id_was_used_twice() {
    let reasons = |a_child: &str, b_child: &str, traced: &str, job: &str| {
        let parsed = parse_reused(&[
            ("200.log", tester("200@10", "a", a_child)),
            ("300.log", tester("300@12", "b", b_child)),
            ("400.log", tester("400@14", "c", "")),
            ("310.log", tool(traced, "300@12", "b.txt")),
            ("job.log", job.to_string()),
        ]);
        let split = parsed.split();
        assert_eq!(split.unusable, None);
        let mut reasons: Vec<Option<String>> = split
            .files
            .values()
            .map(|log| log.untraceable.clone())
            .collect();
        reasons.push(split.shared.untraceable);
        reasons
    };
    let some = |reason: &str| Some(reason.to_string());

    assert_eq!(
        reasons(
            "C 310@20 C:\\tools\\odd.exe\n",
            "C 310@40 C:\\tools\\tool.exe\n",
            "310@40",
            "J 310@20 C:\\tools\\odd.exe\nJ 310@40 C:\\tools\\tool.exe\n",
        ),
        [
            some(
                "child 310 (C:\\tools\\odd.exe) was not traced; \
                 process 310 (C:\\tools\\odd.exe) was started outside the traced path"
            ),
            None,
            None,
            None,
        ]
    );
    // Without creation times it can be the child of a or of b, but not of c.
    let unclear = some("child 310 was not traced");
    assert_eq!(
        reasons(
            "C 310 C:\\tools\\odd.exe\n",
            "C 310 C:\\tools\\tool.exe\n",
            "310",
            "",
        ),
        [unclear.clone(), unclear, None, None]
    );
}

#[test]
fn split_gives_a_nested_tester_to_both_files() {
    // The test in a_test.dart runs `flutter test` itself.
    let parsed = parse_three_testers(|logs| {
        logs.push((
            "220.log",
            format!(
                "P 220 211 {TESTER}\nT 220 file:///C:/repo/test/inner_test.dart\nO C:\\repo\\inner.txt\nE 220\n"
            ),
        ));
    });
    let split = parsed.split();
    assert_eq!(split.unusable, None);
    for name in ["a", "inner"] {
        let log = &split.files[&format!(r"C:\repo\test\{name}_test.dart")];
        assert!(log.opened.contains(r"C:\repo\inner.txt"), "{name}");
    }
    assert!(!split.shared.opened.contains(r"C:\repo\inner.txt"));
}

#[test]
fn split_decodes_the_uri_of_the_test_file() {
    for (uri, path) in [
        (
            "file:///C:/Users/J%C3%B6rg%20M/my%20app/test/%C3%BC%20b_test.dart",
            "C:\\Users\\J\u{f6}rg M\\my app\\test\\\u{fc} b_test.dart",
        ),
        (
            "file:///d:/app/a%23b%25_test.dart",
            r"D:\app\a#b%_test.dart",
        ),
        (
            "file://server/share/app/a_test.dart",
            r"\\server\share\app\a_test.dart",
        ),
    ] {
        let split = split_one_tester(uri).split();
        assert_eq!(split.unusable, None, "{uri}");
        let files: Vec<&str> = split.files.keys().map(String::as_str).collect();
        assert_eq!(files, [path]);
    }
}

#[test]
fn split_refuses_a_uri_that_names_no_file() {
    for uri in [
        "package:app/a_test.dart",
        "file:///home/u/a_test.dart",
        "file:///C:/a%2_test.dart",
        "file:///C:/%FF_test.dart",
        "file://",
    ] {
        assert_not_split(
            &split_one_tester(uri),
            &format!("tester process 200 names a test file that is not a file URI: {uri}"),
        );
    }
}

#[test]
fn traced_testers_name_their_test_files_and_split_the_run() {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let logs = TempDir::new().unwrap();
    let log_dir = logs.path().join("log");
    install_fake_tester(work.path());
    for name in ["a", "a_child", "b", "tool"] {
        fs::write(work.path().join(format!("{name}.txt")), "x\r\n").unwrap();
    }
    fs::write(
        work.path().join("a.cmd"),
        "@type a.txt\r\n@cmd /d /c type a_child.txt\r\n",
    )
    .unwrap();
    fs::write(work.path().join("b.cmd"), "@type b.txt\r\n").unwrap();
    let a = write_listener(
        work.path(),
        "listener \u{fc} a",
        "import 'file:///C:/my%20app/test/%C3%BC_test.dart' as test;\n\
         import 'file:///C:/my%20app/test/flutter_test_config.dart' as test_config;\n",
    );
    let b = write_listener(
        work.path(),
        "listener_b",
        "import 'file:///C:/my%20app/test/b_test.dart' as test;\r\n",
    );

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");
    let command = format!(
        ".\\flutter_tester.exe /d /c .\\a.cmd {a} & .\\flutter_tester.exe /d /c .\\b.cmd {b} & type tool.txt"
    );
    let (outcome, split) = tracer
        .run_split(&command, &RunOptions::new().cwd(work.path()), &log_dir)
        .expect("traced run should succeed");

    assert!(outcome.success(), "stderr={}", outcome.stderr);
    assert_eq!(split.unusable, None);
    assert_eq!(split.whole().untraceable, None);
    let files: Vec<&str> = split.files.keys().map(String::as_str).collect();
    let a_test = "C:\\my app\\test\\\u{fc}_test.dart";
    let b_test = r"C:\my app\test\b_test.dart";
    assert_eq!(files, [b_test, a_test]);

    let has = |log: &TraceLog, name: &str| contains_path_ending_with(&log.opened, name);
    for (log, own) in [
        (&split.files[a_test], &["a.txt", "a_child.txt"][..]),
        (&split.files[b_test], &["b.txt"][..]),
        (&split.shared, &["tool.txt"][..]),
    ] {
        for name in ["a.txt", "a_child.txt", "b.txt", "tool.txt"] {
            assert_eq!(has(log, name), own.contains(&name), "{name}: {log:?}");
        }
    }

    // The hook's own read is not an observation.
    let raw = raw_logs(&log_dir);
    assert!(!raw.contains("listener.dart"), "{raw}");
}

#[test]
fn traced_short_processes_with_a_reused_id_stay_with_their_test_file() {
    let Some(python) = find_working_python() else {
        return;
    };
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let logs = TempDir::new().unwrap();
    let log_dir = logs.path().join("log");
    install_fake_tester(work.path());
    fs::write(work.path().join("many.py"), MANY_PROCESSES).unwrap();
    let mut testers = Vec::new();
    for name in ["a", "b"] {
        fs::write(work.path().join(format!("{name}.txt")), "x\r\n").unwrap();
        let script = format!("@{python} many.py {name}\r\n");
        fs::write(work.path().join(format!("{name}.cmd")), script).unwrap();
        let listener = write_listener(
            work.path(),
            &format!("listener_{name}"),
            &format!("import 'file:///C:/app/test/{name}_test.dart' as test;\n"),
        );
        testers.push(format!(
            ".\\flutter_tester.exe /d /c .\\{name}.cmd {listener}"
        ));
    }

    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");
    let (outcome, split) = tracer
        .run_split(
            &testers.join(" && "),
            &RunOptions::new().cwd(work.path()),
            &log_dir,
        )
        .expect("traced run should succeed");

    assert!(outcome.success(), "stderr={}", outcome.stderr);
    assert_eq!(split.unusable, None);
    assert_eq!(split.whole().untraceable, None);
    let a = &split.files[r"C:\app\test\a_test.dart"];
    let b = &split.files[r"C:\app\test\b_test.dart"];
    for (log, reads_a, reads_b) in [
        (a, true, false),
        (b, false, true),
        (&split.shared, false, false),
    ] {
        assert_eq!(contains_path_ending_with(&log.opened, "a.txt"), reads_a);
        assert_eq!(contains_path_ending_with(&log.opened, "b.txt"), reads_b);
    }

    // The process itself and the one that started it name it alike.
    let parsed = parse_log_dir(&log_dir).unwrap();
    assert!(parsed.reused_pids.is_empty(), "{:?}", parsed.reused_pids);
    let ids: BTreeSet<ProcessId> = parsed.processes.iter().map(|p| p.id).collect();
    assert!(ids.iter().all(|id| id.created.is_some()), "{ids:?}");
    assert_eq!(ids.len(), parsed.processes.len());
    let children: BTreeSet<ProcessId> = parsed.children.iter().map(|line| line.id).collect();
    assert_eq!(children, ids);

    let pids: BTreeSet<u32> = ids.iter().map(|id| id.pid).collect();
    if pids.len() == ids.len() {
        eprintln!(
            "not checked: Windows gave none of {} process IDs away again",
            ids.len()
        );
    }
}

#[test]
fn traced_tester_without_a_readable_listener_runs_and_names_no_file() {
    let work = TempDir::new().unwrap();
    let phase_dir = TempDir::new().unwrap();
    let logs = TempDir::new().unwrap();
    let log_dir = logs.path().join("log");
    install_fake_tester(work.path());
    fs::write(work.path().join("ok.cmd"), "@echo ran\r\n").unwrap();
    let import = "import 'file:///C:/app/test/a_test.dart' as test;\n";
    let two = write_listener(work.path(), "two", &import.repeat(2));
    let none = write_listener(
        work.path(),
        "none",
        "import 'file:///C:/app/test/flutter_test_config.dart' as test_config;\n",
    );
    let big = write_listener(
        work.path(),
        "big",
        &format!("{import}// {}\n", "x".repeat(64 * 1024)),
    );
    let one = write_listener(work.path(), "one", import);
    let not_a_dill = one.replace(".dill", "");
    let invalid = write_listener(work.path(), "invalid", import);
    let mut bytes = fs::read(work.path().join("invalid").join("listener.dart")).unwrap();
    bytes.push(0xFF);
    fs::write(work.path().join("invalid").join("listener.dart"), bytes).unwrap();

    let arguments = [
        two.as_str(),
        none.as_str(),
        big.as_str(),
        invalid.as_str(),
        not_a_dill.as_str(),
        r".\missing\listener.dart.dill",
        "",
    ];
    let command = arguments
        .map(|argument| format!(".\\flutter_tester.exe /d /c .\\ok.cmd {argument}"))
        .join(" & ");
    let tracer = WindowsTracer::in_dir(phase_dir.path());
    tracer.check().expect("tracer binaries should extract");
    let (outcome, split) = tracer
        .run_split(&command, &RunOptions::new().cwd(work.path()), &log_dir)
        .expect("traced run should succeed");

    assert!(outcome.success(), "stderr={}", outcome.stderr);
    assert_eq!(outcome.stdout.matches("ran").count(), arguments.len());
    let parsed = parse_log_dir(&log_dir).unwrap();
    assert!(parsed.processes.iter().all(|p| p.test_uris.is_empty()));
    assert_eq!(parsed.log.untraceable, None);
    assert!(split.files.is_empty());
    assert!(
        split
            .unusable
            .as_deref()
            .is_some_and(|reason| reason.contains("does not name its test file")),
        "{:?}",
        split.unusable
    );
    assert_eq!(split.shared, parsed.log);
}
