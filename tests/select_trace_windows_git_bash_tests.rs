#![cfg(windows)]

#[path = "support/select_trace_windows.rs"]
mod support;

use phase::select::trace_windows::{ParsedTrace, ProcessLine, TracedProcess, WindowsTracer};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use support::*;
use tempfile::TempDir;

// ---- Git Bash (GitHub #47, FND-056) --------------------------------------

/// `usr\bin\bash.exe` of Git for Windows, the program itself: the
/// `bin\bash.exe` next to it only starts it. Never WSL's `bash.exe`.
fn find_git_bash() -> Option<PathBuf> {
    let out = Command::new("git").arg("--exec-path").output().ok()?;
    let exec_path = String::from_utf8(out.stdout).ok()?;
    Path::new(exec_path.trim())
        .ancestors()
        .map(|dir| dir.join("usr").join("bin").join("bash.exe"))
        .find(|bash| bash.is_file())
}

/// The traced processes that opened a file with this name.
fn readers<'a>(parsed: &'a ParsedTrace, file: &str) -> Vec<&'a TracedProcess> {
    parsed
        .processes
        .iter()
        .filter(|process| contains_path_ending_with(&process.log.opened, file))
        .collect()
}

/// True when Detours gives up on this program, see
/// `reserve_block_detours_stops_at` in `hook.cpp`.
fn detours_gives_up_on(exe: &Path) -> bool {
    let bytes = fs::read(exe).unwrap();
    let number = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let optional_header = number(0x3c) as usize + 24;
    // The sizes of code, initialized and uninitialized data, and the code base.
    let end = [4, 8, 12, 20]
        .map(|field| number(optional_header + field))
        .into_iter()
        .fold(0, u32::wrapping_add);
    (1..0x1000).contains(&(end % 0x1_0000))
}

#[test]
fn traced_git_bash_reports_the_file_it_reads() {
    let Some(bash) = find_git_bash() else {
        eprintln!("skipped: Git for Windows is not installed");
        return;
    };
    let work = TempDir::new().unwrap();
    fs::write(work.path().join("a.txt"), "read by bash\n").unwrap();

    let (stdout, parsed) = run_traced(
        work.path(),
        &format!("\"{}\" -c \"read x < a.txt; echo $x\"", bash.display()),
    );
    assert_eq!(stdout.trim(), "read by bash");
    assert_eq!(parsed.log.untraceable, None);
    let readers = readers(&parsed, "a.txt");
    assert!(
        readers
            .iter()
            .any(|process| is_program(process, "bash.exe")),
        "{readers:?}"
    );
}

#[test]
fn traced_git_bash_subshell_reports_the_file_it_reads() {
    let Some(bash) = find_git_bash() else {
        eprintln!("skipped: Git for Windows is not installed");
        return;
    };
    let work = TempDir::new().unwrap();
    fs::write(work.path().join("b.txt"), "read by a copy\n").unwrap();
    fs::write(work.path().join("c.txt"), "read by cat\n").unwrap();

    // The subshell is a copy of bash (fork), and so is what becomes cat.
    let (stdout, parsed) = run_traced(
        work.path(),
        &format!(
            "\"{}\" -c \"(read x < b.txt; echo $x; cat c.txt); echo end\"",
            bash.display()
        ),
    );
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        ["read by a copy", "read by cat", "end"]
    );
    assert_eq!(parsed.log.untraceable, None);

    let bash_pids: BTreeSet<u32> = parsed
        .processes
        .iter()
        .filter(|process| is_program(process, "bash.exe"))
        .map(|process| process.id.pid)
        .collect();
    let b_readers = readers(&parsed, "b.txt");
    assert!(
        b_readers
            .iter()
            .any(|process| is_program(process, "bash.exe")
                && bash_pids.contains(&process.parent.pid)),
        "expected a bash started by bash to read b.txt: {b_readers:?}"
    );
    let c_readers = readers(&parsed, "c.txt");
    assert!(
        c_readers
            .iter()
            .any(|process| is_program(process, "cat.exe")),
        "{c_readers:?}"
    );
}

#[test]
fn traced_git_commit_reports_the_file_its_hook_reads() {
    if find_git_bash().is_none() {
        eprintln!("skipped: Git for Windows is not installed");
        return;
    }
    let work = TempDir::new().unwrap();
    fs::write(work.path().join("a.txt"), "committed\n").unwrap();
    fs::write(work.path().join("rules.txt"), "read by the hook\n").unwrap();
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "test@example.com"],
        &["config", "user.name", "Test User"],
        &["config", "commit.gpgsign", "false"],
        &["config", "core.hooksPath", "hooks"],
        &["add", "a.txt"],
    ] {
        let out = Command::new("git")
            .args(args)
            .current_dir(work.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }
    fs::create_dir(work.path().join("hooks")).unwrap();
    fs::write(
        work.path().join("hooks").join("pre-commit"),
        "#!/bin/sh\nread x < rules.txt\necho \"$x\" > seen.txt\n",
    )
    .unwrap();

    let (_, parsed) = run_traced(work.path(), "git commit -m one");
    assert_eq!(
        fs::read_to_string(work.path().join("seen.txt")).unwrap(),
        "read by the hook\n",
        "the hook should have run"
    );
    assert_eq!(parsed.log.untraceable, None);
    assert!(
        !readers(&parsed, "rules.txt").is_empty(),
        "expected rules.txt in opened, got: {:?}",
        parsed.log.opened
    );
}

#[test]
fn traced_run_names_the_program_it_lost() {
    // The 64-bit tracer DLL knows how to enter bash.exe, the 32-bit one does
    // not. So a bash.exe that a 32-bit program starts runs without the DLL.
    let Some(bash) = find_git_bash().filter(|bash| detours_gives_up_on(bash)) else {
        eprintln!("skipped: no bash.exe of Git for Windows that Detours gives up on");
        return;
    };
    let phase_dir = TempDir::new().unwrap();
    let bins = WindowsTracer::in_dir(phase_dir.path())
        .ensure_extracted()
        .unwrap();
    if bins.dll32.is_none() {
        eprintln!("skipped: this phase has no 32-bit tracer DLL");
        return;
    }
    let work = TempDir::new().unwrap();
    let root = std::env::var("SystemRoot").unwrap();
    let (stdout, parsed) = run_traced(
        work.path(),
        &format!(
            "{root}\\SysWOW64\\cmd.exe /d /s /c \"\"{}\" -c \"echo it ran\"\"",
            bash.display()
        ),
    );
    assert_eq!(stdout.trim(), "it ran");

    let is_bash = |line: &&ProcessLine| {
        let image = line.image.as_deref().unwrap_or_default();
        image.to_lowercase().ends_with("\\bash.exe")
    };
    let lost = parsed.children.iter().find(is_bash).unwrap();
    assert!(!lost.ready, "{lost:?}");
    let reasons = parsed.log.untraceable.clone().unwrap_or_default();
    let name = format!("{} ({})", lost.id.pid, lost.image.as_deref().unwrap());
    for reason in [
        format!("child {name} could not get tracer DLL"),
        format!("child {name} was not traced"),
        format!("process {name} was started outside the traced path"),
    ] {
        assert!(reasons.contains(&reason), "{reason}: {reasons}");
    }
}
