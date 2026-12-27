#![cfg(windows)]

#[path = "support/select_trace_windows.rs"]
mod support;

use phase::select::FileUniverse;
use phase::select::trace::{
    DigestContext, Observation, TraceLog, TraceRoots, digest, digest_all, matches_pattern,
    normalize, search_finds,
};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::process::Command;
use support::*;
use tempfile::TempDir;
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY};

// ---- a folder searched with a pattern (GitHub #65) -----------------------

/// `UNICODE_STRING`.
#[repr(C)]
struct NtString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryDirectoryFile(
        file: *mut c_void,
        event: *mut c_void,
        apc_routine: *mut c_void,
        apc_context: *mut c_void,
        io_status: *mut [usize; 2],
        information: *mut c_void,
        length: u32,
        information_class: i32,
        return_single_entry: u8,
        file_name: *const NtString,
        restart_scan: u8,
    ) -> i32;
}

/// The names in `folder` that NT itself finds with `pattern`. Win32 would change
/// some of the signs on the way.
fn nt_finds(folder: &Path, pattern: &str) -> BTreeSet<String> {
    const FILE_NAMES_INFORMATION: i32 = 12;
    let opened = fs::OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)
        .unwrap();
    let units: Vec<u16> = pattern.encode_utf16().collect();
    let bytes = u16::try_from(units.len() * 2).unwrap();
    let name = NtString {
        length: bytes,
        maximum_length: bytes,
        buffer: units.as_ptr(),
    };
    let mut found = BTreeSet::new();
    let mut buffer = vec![0_u64; 8192];
    let mut file_name: *const NtString = &raw const name;
    loop {
        let mut io_status = [0_usize; 2];
        // SAFETY: the handle is open for listing, and every pointer is null or
        // points to a live value of the size given.
        let status = unsafe {
            NtQueryDirectoryFile(
                opened.as_raw_handle(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &raw mut io_status,
                buffer.as_mut_ptr().cast(),
                u32::try_from(buffer.len() * 8).unwrap(),
                FILE_NAMES_INFORMATION,
                0,
                file_name,
                0,
            )
        };
        if status != 0 {
            // STATUS_NO_MORE_FILES or STATUS_NO_SUCH_FILE.
            let status = status.cast_unsigned();
            assert!(
                [0x8000_0006, 0xC000_000F].contains(&status),
                "{pattern:?}: {status:#x}"
            );
            return found;
        }
        let bytes: Vec<u8> = buffer.iter().flat_map(|part| part.to_le_bytes()).collect();
        let number = |at: usize| {
            let four = bytes[at..at + 4].try_into().unwrap();
            usize::try_from(u32::from_le_bytes(four)).unwrap()
        };
        // NextEntryOffset, FileIndex, FileNameLength, FileName.
        let mut at = 0;
        loop {
            let name = &bytes[at + 12..at + 12 + number(at + 8)];
            let (pairs, _) = name.as_chunks();
            let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
            found.insert(String::from_utf16(&units).unwrap());
            if number(at) == 0 {
                break;
            }
            at += number(at);
        }
        found.remove(".");
        found.remove("..");
        file_name = std::ptr::null();
    }
}

/// What `log` observed in the repository `work`, and of the rest the paths that
/// contain `outside`.
fn observed_in(work: &Path, log: &TraceLog, outside: &str) -> BTreeSet<Observation> {
    let universe = FileUniverse::from_entries(Vec::<(&str, &str)>::new());
    let roots = TraceRoots::new(work).with_repo_alias(fs::canonicalize(work).unwrap());
    let observed = normalize(log, &roots, &universe);
    assert_eq!(observed.untraceable, None);
    let all = observed.observations.into_iter();
    all.filter(|seen| !seen.is_outside_repo() || seen.path().contains(outside))
        .collect()
}

fn digests_now(work: &Path, all: &BTreeSet<Observation>) -> BTreeMap<Observation, String> {
    let universe = FileUniverse::from_entries(Vec::<(&str, &str)>::new());
    digest_all(all, &DigestContext::new(work, &universe)).unwrap()
}

/// A name that NT finds and phase does not would leave out a test that must run.
#[test]
fn a_search_finds_every_name_that_nt_finds() {
    let work = TempDir::new().unwrap();
    // In this spelling Win32 takes a name with a dot at the end as it is.
    let folder = fs::canonicalize(work.path()).unwrap().join("d");
    fs::create_dir(&folder).unwrap();
    let names = [
        "pnpm",
        "pnpm.cmd",
        "PNPM.ps1",
        "pnpmx.cmd",
        "phase.exe",
        "phase.old.exe",
        "a",
        "ab",
        "abc",
        "a.b",
        "a.b.c",
        "a..b",
        ".git",
        ".a.b",
        "x.html",
        "y.htm",
        "longer name.html",
        "long-file-name.text",
        "\u{e4}rger.txt",
        "\u{c4}RGER2.txt",
        "\u{43f}.txt",
        "\u{1F600}.txt",
        "a+b,c.txt",
        "abcdefghi.j",
        "end.",
    ];
    for name in names {
        fs::write(folder.join(name), "").unwrap();
    }
    let ours = |pattern: &str| -> BTreeSet<String> {
        let found = names.iter().copied();
        found
            .filter(|name| search_finds(pattern, &folder.join(name)))
            .map(str::to_string)
            .collect()
    };

    // What Win32 makes of `pnpm.*`, `*.txt`, `*.*x`, `a??`, `??.txt` and others.
    for pattern in [
        "pnpm\"*", "phase\"*", "<.txt", "<.htm", "<.html", "*~1*", "<\"*x", "a>>", ">>.txt",
        "\u{c4}*", "\u{e4}*", "\u{41f}*", "a*", "*b*", "**", "<<",
    ] {
        assert_eq!(ours(pattern), nt_finds(&folder, pattern), "{pattern:?}");
    }
    for pattern in [
        "*.*",
        "*\"*",
        "<\"*",
        "\"*",
        "*\"",
        "???",
        "a?",
        "a??",
        "?.txt",
        ">.txt",
        ">>>",
        ">>>\">>>",
        ">>.>",
        "<",
        "<.",
        "<*",
        "*<",
        "<>",
        "<>>",
        "<b",
        "a<b",
        "a<<c",
        "a\"b",
        "a\"\"",
        "end\"",
        "end>",
        "end>>",
        "end<",
        "end?",
        "phase<exe",
        "phase<.exe",
        "p<<<e",
        ">\"<",
        ".*",
        "\"a\"b",
    ] {
        let missing: Vec<String> = nt_finds(&folder, pattern)
            .difference(&ours(pattern))
            .cloned()
            .collect();
        assert!(missing.is_empty(), "{pattern:?} also finds {missing:?}");
    }

    // NT keeps the name of the first query, also one without wildcards.
    assert_eq!(
        nt_finds(&folder, "pnpm.cmd"),
        BTreeSet::from(["pnpm.cmd".to_string()])
    );

    // The digest is made of the same names, those with an 8.3 name included.
    let universe = FileUniverse::from_entries(Vec::<(&str, &str)>::new());
    let context = DigestContext::new(work.path(), &universe);
    let abs = |folder: &Path| format!("abs:{}", folder.display());
    for (index, pattern) in ["pnpm\"*", "<.htm", "*~1*"].into_iter().enumerate() {
        let copy = folder.with_file_name(index.to_string());
        fs::create_dir(&copy).unwrap();
        for name in nt_finds(&folder, pattern) {
            fs::write(copy.join(name), "").unwrap();
        }
        let search = Observation::Searched {
            folder: abs(&folder),
            pattern: pattern.to_string(),
        };
        assert_eq!(
            digest(&search, &context).unwrap(),
            digest(&Observation::Listed(abs(&copy)), &context).unwrap(),
            "{pattern:?}"
        );
        fs::remove_dir_all(&copy).unwrap();
    }
    assert!(!matches_pattern("<.htm", "x.html"));

    fs::remove_file(folder.join("end.")).unwrap();
}

#[test]
fn traced_start_of_a_program_depends_only_on_its_name_in_each_path_folder() {
    let work = TempDir::new().unwrap();
    let tools = TempDir::new().unwrap();
    let first = tools.path().join("first");
    let second = tools.path().join("second");
    for folder in [&first, &second] {
        fs::create_dir(folder).unwrap();
        fs::write(folder.join("phase.exe"), "").unwrap();
    }
    fs::write(second.join("tool.cmd"), "@echo it ran\r\n").unwrap();

    let command = format!(
        "set \"PATH={};{}\" && tool",
        first.display(),
        second.display()
    );
    let (stdout, parsed) = run_traced(work.path(), &command);
    assert!(stdout.contains("it ran"), "{stdout}");
    let own_name = tools.path().file_name().unwrap().to_string_lossy();
    let mut all = observed_in(work.path(), &parsed.log, &own_name);
    all.retain(Observation::is_outside_repo);
    let listed: Vec<&Observation> = all
        .iter()
        .filter(|seen| matches!(seen, Observation::Listed(_)))
        .collect();
    assert!(listed.is_empty(), "{listed:?}");
    let search = all
        .iter()
        .find(|seen| seen.shown().ends_with(r"\first (tool.*)"))
        .unwrap_or_else(|| panic!("no search of the first folder: {all:?}"));

    let before = digests_now(work.path(), &all);
    // Another program in the folder, as after an update of phase.
    fs::write(first.join("phase.old.exe"), "").unwrap();
    fs::write(first.join("tools.cmd"), "").unwrap();
    assert_eq!(digests_now(work.path(), &all), before);
    // A program that would be found before the one that ran.
    fs::write(first.join("tool.exe"), "").unwrap();
    assert_ne!(digests_now(work.path(), &all)[search], before[search]);
}

#[test]
fn traced_dir_with_a_pattern_depends_only_on_the_names_that_match() {
    let work = TempDir::new().unwrap();
    let root = work.path();
    let git_init = Command::new("git")
        .args(["init", "-q"])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(git_init.success());
    fs::write(root.join(".gitignore"), "skip.txt\n").unwrap();
    fs::create_dir(root.join("web")).unwrap();
    fs::write(root.join("web").join("a.txt"), "").unwrap();
    fs::write(root.join("web").join("b.md"), "").unwrap();

    let (stdout, parsed) = run_traced(root, r"dir /b web\*.txt");
    assert_eq!(stdout.trim(), "a.txt");
    let mut all = observed_in(root, &parsed.log, "no folder outside");
    all.retain(|seen| seen.pattern().is_some());
    let search = Observation::Searched {
        folder: "web".to_string(),
        pattern: "<.txt".to_string(),
    };
    assert_eq!(all, BTreeSet::from([search]));

    let before = digests_now(root, &all);
    // Another kind of file, and one that git ignores.
    fs::write(root.join("web").join("c.md"), "").unwrap();
    fs::write(root.join("web").join("skip.txt"), "").unwrap();
    assert_eq!(digests_now(root, &all), before);
    fs::write(root.join("web").join("d.txt"), "").unwrap();
    assert_ne!(digests_now(root, &all), before);

    // The whole folder and a part of it: the whole one counts.
    let (_, parsed) = run_traced(root, r"dir /b web & dir /b web\*.txt");
    let mut all = observed_in(root, &parsed.log, "no folder outside");
    all.retain(|seen| seen.pattern().is_some());
    assert_eq!(
        all,
        BTreeSet::from([Observation::Listed("web".to_string())])
    );
}

#[test]
fn traced_later_queries_of_an_open_folder_keep_the_first_pattern() {
    let Some(python) = find_working_python() else {
        return;
    };
    let work = TempDir::new().unwrap();
    for folder in ["next", "again", "whole", "exact", "all"] {
        fs::create_dir(work.path().join(folder)).unwrap();
        for name in ["a1", "a2", "b1"] {
            fs::write(work.path().join(folder).join(name), "").unwrap();
        }
    }
    fs::write(
        work.path().join("script.py"),
        r"
import ctypes
from ctypes import wintypes

class String(ctypes.Structure):
    _fields_ = [('length', wintypes.USHORT), ('maximum', wintypes.USHORT), ('text', wintypes.LPWSTR)]

kernel32 = ctypes.WinDLL('kernel32')
kernel32.CreateFileW.restype = wintypes.HANDLE
kernel32.CreateFileW.argtypes = [
    wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, ctypes.c_void_p,
    wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE]
query_directory = ctypes.WinDLL('ntdll').NtQueryDirectoryFile
query_directory.argtypes = [
    wintypes.HANDLE, wintypes.HANDLE, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p,
    ctypes.c_void_p, wintypes.ULONG, ctypes.c_int, wintypes.BOOLEAN, ctypes.c_void_p,
    wintypes.BOOLEAN]

def ask(folder, *queries):
    FILE_LIST_DIRECTORY, SYNCHRONIZE, SHARE_ALL, OPEN_EXISTING = 1, 0x100000, 7, 3
    BACKUP_SEMANTICS, FILE_NAMES_INFORMATION = 0x02000000, 12
    handle = kernel32.CreateFileW(
        folder, FILE_LIST_DIRECTORY | SYNCHRONIZE, SHARE_ALL, None, OPEN_EXISTING, BACKUP_SEMANTICS, None)
    buffer = ctypes.create_string_buffer(4096)
    status = (ctypes.c_void_p * 2)()
    for name, restart in queries:
        text = None if name is None else ctypes.byref(String(len(name) * 2, len(name) * 2, name))
        query_directory(
            handle, None, None, None, status, buffer, len(buffer), FILE_NAMES_INFORMATION, True, text, restart)
    kernel32.CloseHandle(wintypes.HANDLE(handle))

ask('next', ('a*', False), (None, False), ('b*', False), (None, False))
ask('again', ('a*', False), (None, False), ('b*', True), (None, False))
ask('whole', ('a*', False), (None, True))
ask('exact', ('a1', False), (None, False))
ask('all', ('*', False), (None, False))
",
    )
    .unwrap();
    let (_, parsed) = run_traced(work.path(), &format!("{python} script.py"));
    let mut all = observed_in(work.path(), &parsed.log, "no folder outside");
    all.retain(|seen| {
        let folders = ["next", "again", "whole", "exact", "all"];
        seen.path()
            .split('/')
            .next()
            .is_some_and(|first| folders.contains(&first))
    });
    let shown: Vec<String> = all.iter().map(ToString::to_string).collect();
    assert_eq!(
        shown,
        [
            // The folder itself was only opened, its one file was asked for.
            "read exact",
            "read exact/a1",
            "listed all",
            "listed whole",
            "searched again (a*)",
            "searched again (b*)",
            "searched next (a*)",
        ]
    );
}
