//! Tests of the comparison of a built test program with the one of the last pass
//! (T-403, DEC-090): what two builds of the same code may differ in, and everything
//! else that has to be the same before a unit is skipped.

#[path = "support/select_rust_run.rs"]
mod support;

#[path = "support/same_program.rs"]
mod same_program;

use phase::runner::Echo;
use phase::select::rust_run::{CargoOutputs, RustBuild};
use phase::select::store::{ADDED_EXTENSION, Observations, PassRecord, PassStore, ProgramPass};
use phase::select::trace::{self, Normalizer, Observation, TraceRoots};
use phase::select::{FileUniverse, UnitCommand};
use same_program::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use support::*;
use tempfile::TempDir;

#[test]
fn only_what_the_linker_makes_new_each_time_does_not_count() {
    let unit = Unit::new();
    let pass = unit.pass(&[]).unwrap();
    assert!(unit.is_same(&pass));
    unit.set_program(&windows_program(2, 7, &[]));
    assert!(unit.is_same(&pass), "linked again");
    unit.set_program(&windows_program(2, 8, &[]));
    assert!(!unit.is_same(&pass), "another code");

    // Every other byte counts, wherever it stands.
    let same = windows_program(1, 7, &[]);
    let marks = [0x88..0x8c, 0x224..0x228, 0x240..0x268];
    for at in (0..same.len()).step_by(3) {
        if marks.iter().any(|mark| mark.contains(&at)) {
            continue;
        }
        let mut other = same.clone();
        other[at] ^= 0x40;
        unit.set_program(&other);
        assert!(!unit.is_same(&pass), "byte {at:#x}");
    }

    // A program of an unknown form is never the same, a missing one neither.
    let mut cut_off = same.clone();
    cut_off.truncate(0x210);
    for unknown in [&cut_off[..], b"MZ"] {
        unit.set_program(unknown);
        assert!(!unit.is_same(&pass));
        assert_eq!(unit.pass(&[]), None);
    }
    fs::remove_file(unit.root().join("out/unit.exe")).unwrap();
    assert!(!unit.is_same(&pass));
    assert_eq!(unit.pass(&[]), None);

    // Of a program for another system the whole content counts.
    unit.set_program(b"\x7fELF one");
    let pass = unit.pass(&[]).unwrap();
    unit.set_program(b"\x7fELF one");
    assert!(unit.is_same(&pass));
    unit.set_program(b"\x7fELF two");
    assert!(!unit.is_same(&pass));
}

#[test]
fn a_program_that_was_read_ahead_is_read_again_when_it_changed() {
    let unit = Unit::new();
    let pass = unit.pass(&[]).unwrap();
    assert!(unit.is_same_after(&pass, || {}));
    let other = windows_program(1, 8, &[]);
    assert!(!unit.is_same_after(&pass, || unit.set_program(&other)));
    // It was read ahead with the change already in it.
    assert!(!unit.is_same_after(&pass, || {}));
}

#[test]
fn the_libraries_that_the_system_loads_with_the_program_count() {
    let unit = Unit::new();
    let library = |link: u8, code: u8, needs: &[&str]| windows_program(link, code, needs);
    // Windows finds a library whatever the letter case of its name.
    let shared = if cfg!(windows) {
        "Shared.dll"
    } else {
        "shared.dll"
    };
    unit.set_program(&windows_program(1, 7, &["KERNEL32.dll", shared]));
    unit.write("libs/shared.dll", &library(1, 1, &["deep.dll"]));
    unit.write("out/deep.dll", &library(1, 1, &["shared.dll"]));
    unit.write("libs/other.dll", &library(1, 1, &[]));
    let pass = unit.pass(&[]).unwrap();
    assert!(unit.is_same(&pass));

    // One that the program is not linked with, and one that was only linked again.
    unit.write("libs/other.dll", &library(1, 2, &[]));
    unit.write("libs/shared.dll", &library(2, 1, &["deep.dll"]));
    assert!(unit.is_same(&pass));

    unit.write("libs/shared.dll", &library(2, 2, &["deep.dll"]));
    assert!(!unit.is_same(&pass), "linked with the program");
    unit.write("libs/shared.dll", &library(2, 1, &["deep.dll"]));
    assert!(unit.is_same(&pass));
    unit.write("out/deep.dll", &library(2, 2, &["shared.dll"]));
    assert!(!unit.is_same(&pass), "linked with the library");
    fs::remove_file(unit.root().join("out/deep.dll")).unwrap();
    assert!(!unit.is_same(&pass), "missing");
}

#[test]
fn how_the_program_starts_counts_but_not_where_the_repository_is() {
    let mut unit = Unit::new();
    let pass = unit.pass(&[]).unwrap();
    let start = unit.command.clone();
    let with = |change: &dyn Fn(&mut UnitCommand)| {
        let mut command = start.clone();
        change(&mut command);
        command
    };
    let libs = unit.root().join("libs");
    for other in [
        with(&|it| it.command.push_str(" two")),
        with(&|it| it.cwd = libs.clone()),
        with(&|it| it.env[0].1 = "1.0.1".into()),
        with(&|it| it.env.clear()),
        with(&|it| it.env.push(("NEW".into(), "1".into()))),
    ] {
        unit.command = other;
        assert!(!unit.is_same(&pass), "{:?}", unit.command);
    }
    unit.command = start;
    assert!(unit.is_same(&pass));

    // Another worktree, with the root itself and a path in it as a value.
    let with_paths = |mut unit: Unit| {
        let root = unit.root().components().collect::<PathBuf>();
        let file = root.join("out");
        let env = &mut unit.command.env;
        env.push(("ROOT".into(), root.into_os_string()));
        env.push(("OUT_DIR".into(), file.into_os_string()));
        unit
    };
    let (one, other) = (with_paths(Unit::new()), with_paths(Unit::new()));
    assert_ne!(one.root(), other.root());
    assert!(other.is_same(&one.pass(&[]).unwrap()));
}

#[test]
fn a_file_that_the_run_read_is_left_to_compare_and_its_own_output_is_no_input() {
    let unit = Unit::new();
    let written = Observation::Written("log.txt".to_string());
    let missing = Observation::Absent("later.txt".to_string());
    let ran = [
        (read("data.txt"), "blob"),
        (written.clone(), trace::OUTPUT),
        (missing.clone(), trace::ABSENT),
    ];
    let pass = unit.pass(&ran).unwrap();
    assert_eq!(pass.scripts, None);
    let left = unit.left(&pass).unwrap();
    assert_eq!(left, ["data.txt", "later.txt", "log.txt"]);

    let outputs = CargoOutputs::new(unit.root(), &[], &unit.universe, &[]);
    let judge = |ran: &[Observation], recorded: &[(Observation, &str)], ignore: &[&str]| {
        let ran: BTreeSet<Observation> = ran.iter().cloned().collect();
        let recorded = recorded.iter();
        let recorded = recorded
            .map(|(it, digest)| (it.clone(), digest.to_string()))
            .collect();
        let ignore: Vec<String> = ignore.iter().map(ToString::to_string).collect();
        outputs.program_pass(&unit.inputs, &unit.command, &ran, &recorded, &ignore)
    };
    // What only the build read does not count.
    let pass = judge(
        &[read("data.txt")],
        &[(read("data.txt"), "1"), (read("src/lib.rs"), "2")],
        &[],
    );
    let expected: Observations = [(read("data.txt"), "1".to_string())].into_iter().collect();
    assert_eq!(pass.unwrap().observations, expected);
    // A source that the run also wrote stays an input.
    let source = [(read("log.txt"), "1"), (written.clone(), trace::OUTPUT)];
    let pass = judge(std::slice::from_ref(&written), &source, &[]).unwrap();
    assert_eq!(pass.observations.get(&read("log.txt")).unwrap(), "1");
    // Something that the record does not know cannot be compared later, unless the
    // owner ignores it.
    assert_eq!(judge(&[read("data.txt")], &[], &[]), None);
    let ignored = judge(&[read("data.txt")], &[], &["data.txt"]).unwrap();
    assert_eq!(ignored.observations, Observations::default());
    // A program that no build of this run made may be older than its sources.
    assert_eq!(
        judge(
            &[read("tool.exe")],
            &[(read("tool.exe"), trace::OUTPUT)],
            &[]
        ),
        None
    );
}

#[test]
fn a_new_name_that_git_ignores_and_a_build_script_that_ran_again_count() {
    let mut unit = Unit::new();
    let script = unit.root().join("target/debug/build/app-1/out");
    fs::create_dir_all(&script).unwrap();
    unit.write(
        "target/debug/build/app-1/output",
        b"cargo:rerun-if-changed=x\n",
    );
    unit.inputs.out_dirs.insert(script);
    unit.write("package/a.txt", b"1");

    // A search shows only what it finds, so all names count.
    let found = Observation::Searched {
        folder: "package".to_string(),
        pattern: "*.txt".to_string(),
    };
    let pass = unit
        .pass(&[(found, "names without the ignored ones")])
        .unwrap();
    assert_eq!((&pass.scripts, unit.left(&pass)), (&None, Some(Vec::new())));
    unit.write("package/b.log", b"1");
    assert!(unit.is_same(&pass));
    unit.write("package/b.txt", b"1");
    assert!(!unit.is_same(&pass));

    // Other tests may write into a folder that the unit listed as a whole. There only
    // a build script that ran again counts.
    let listed = Observation::Listed("package".to_string());
    let pass = unit.pass(&[(listed, "names")]).unwrap();
    unit.write("package/c.txt", b"1");
    assert_eq!(unit.left(&pass).unwrap(), ["package"]);
    unit.write(
        "target/debug/build/app-1/output",
        b"cargo:rerun-if-changed=x\n",
    );
    assert!(!unit.is_same(&pass));
}

/// The package `demo` with the modules `a` and `b`, a program that uses `b`, a build
/// script that writes one file for each line of `names.txt`, and a test for each
/// module.
fn write_demo(root: &Path) {
    let test = |module: &str| {
        format!("#[test]\nfn uses_{module}() {{\n    assert!(demo::{module}::run() > 0);\n}}\n")
    };
    for (path, content) in [
        (
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
        ),
        (
            "build.rs",
            r#"fn main() {
    println!("cargo:rerun-if-changed=names.txt");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("made");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    for name in std::fs::read_to_string("names.txt").unwrap().lines() {
        std::fs::write(out.join(name), name).unwrap();
    }
}
"#,
        ),
        ("names.txt", "one\n"),
        ("src/lib.rs", "pub mod a;\npub mod b;\n"),
        ("src/a.rs", "pub fn run() -> i32 {\n    1\n}\n"),
        ("src/b.rs", "pub fn run() -> i32 {\n    1\n}\n"),
        (
            "src/main.rs",
            "fn main() {\n    println!(\"{}\", demo::b::run());\n}\n",
        ),
        ("tests/a_test.rs", &test("a")),
        ("tests/b_test.rs", &test("b")),
    ] {
        write_file(root, path, content);
    }
}

#[test]
fn a_real_build_keeps_the_program_of_a_test_that_does_not_use_the_change() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_demo(root);
    let universe = FileUniverse::default();
    let normalizer = Normalizer::new(&TraceRoots::new(root), &universe);
    let units = ["a_test", "b_test"]
        .map(|name| make_unit(&format!("rust:demo:test:{name}"), "test", "demo", name));
    let projects = [demo_project(units.to_vec())];
    let build = || {
        let [a, b] = &units;
        let build = RustBuild::build(root, &projects[0], &[a, b], &universe, &[], Echo::Silent);
        let build = build.unwrap();
        assert_eq!((build.failed(a), build.failed(b)), (None, None));
        let mut outputs = CargoOutputs::new(root, &projects, &universe, &[]);
        outputs.add(&normalizer, &projects[0], &build);
        (build, outputs)
    };
    let program = read(&format!(
        "target/debug/demo{}",
        std::env::consts::EXE_SUFFIX
    ));
    let (first, outputs) = build();
    let made = first.unit_inputs(&units[0]).out_dirs;
    let made = made.first().unwrap().join("made");
    let below = |name: &str| {
        let path = made.join(name);
        let path = path.strip_prefix(root).unwrap().to_string_lossy();
        path.replace('\\', "/").trim_end_matches('/').to_string()
    };
    // The passes of `a_test`: it saw nothing, it started the program, it listed what
    // the build script made, it read a file of it.
    let seen = [
        None,
        Some(program),
        Some(Observation::Listed(below(""))),
        Some(read(&below("one"))),
    ];
    let pass =
        |build: &RustBuild, outputs: &CargoOutputs<'_>, unit: usize, seen: &Option<Observation>| {
            let unit = &units[unit];
            let ran: BTreeSet<Observation> = seen.iter().cloned().collect();
            let recorded = ran.iter().map(|it| (it.clone(), trace::OUTPUT.to_string()));
            let command = build.unit_command(unit).unwrap();
            let recorded = recorded.collect();
            outputs
                .program_pass(&build.unit_inputs(unit), &command, &ran, &recorded, &[])
                .unwrap()
        };
    let of_a = seen.each_ref().map(|seen| pass(&first, &outputs, 0, seen));
    let of_b = pass(&first, &outputs, 1, &None);
    let same = |passes: &[&ProgramPass], unit: usize| -> Vec<bool> {
        let (build, outputs) = build();
        let (inputs, command) = (
            build.unit_inputs(&units[unit]),
            build.unit_command(&units[unit]).unwrap(),
        );
        let passes = passes.iter();
        passes
            .map(|pass| outputs.still_same(pass, &inputs, &command).is_some())
            .collect()
    };
    let of_a: Vec<&ProgramPass> = of_a.iter().collect();
    assert_eq!(same(&of_a, 0), [true, true, true, true]);

    // The program that `a_test` started uses `b`, the test itself does not.
    write_file(root, "src/b.rs", "pub fn run() -> i32 {\n    2\n}\n");
    assert_eq!(same(&of_a, 0), [true, false, true, true]);
    assert_eq!(same(&[&of_b], 1), [false]);

    // Another file from the build script, then other names only.
    write_file(root, "src/b.rs", "pub fn run() -> i32 {\n    1\n}\n");
    write_file(root, "names.txt", "one\ntwo\n");
    assert_eq!(same(&of_a, 0), [true, true, false, true]);
    write_file(root, "names.txt", "two\n");
    assert_eq!(same(&of_a, 0), [true, true, false, false]);
}

#[test]
fn the_store_keeps_the_program_of_a_pass_until_the_next_result() {
    let dir = TempDir::new().unwrap();
    let record = PassRecord {
        digest: "d".to_string(),
        toolchain: "t".to_string(),
        inputs: BTreeMap::new(),
        trace: None,
        at: "2026-01-01T00:00:00Z".to_string(),
        sha: "a".repeat(40),
    };
    let seen = |path: &str| -> Observations {
        let observations = [
            (read(path), "1"),
            (Observation::Listed("data".to_string()), "2"),
        ];
        let observations = observations.into_iter();
        observations
            .map(|(it, digest)| (it, digest.to_string()))
            .collect()
    };
    let program = ProgramPass {
        start: "start".to_string(),
        scripts: Some("1 2".to_string()),
        observations: seen("a.txt"),
    };
    let load = || PassStore::load(dir.path()).unwrap();
    let mut store = load();
    // Without a pass there is nothing it could belong to.
    store.record_program("x", program.clone());
    assert_eq!(store.program("x"), None);
    for id in ["x", "passes", "fails"] {
        store.record_pass(id, record.clone());
        store.record_program(id, program.clone());
    }
    // So much that a change goes to the second file.
    let paths = (0..2000).map(|n| (format!("src/file-{n}.rs"), format!("{n:040}")));
    let large = PassRecord {
        inputs: paths.collect(),
        ..record.clone()
    };
    store.record_pass("large", large);
    store.save().unwrap();
    let second = store.path().with_extension(ADDED_EXTENSION);
    assert!(!second.exists());
    assert_eq!(load().program("x"), Some(&program));
    assert!(load() == store);

    // For a record that was written before, too.
    let other = ProgramPass {
        scripts: None,
        observations: seen("b.txt"),
        ..program.clone()
    };
    store.record_program("x", other.clone());
    store.record_pass("passes", record.clone());
    store.record_fail("fails");
    store.add().unwrap();
    assert!(second.exists());
    for store in [&store, &load()] {
        assert_eq!(store.program("x"), Some(&other));
        assert_eq!(store.get("x"), Some(&record));
        assert_eq!(
            (store.program("passes"), store.program("fails")),
            (None, None)
        );
    }

    // A store that knew nothing of these results keeps them.
    let mut late = load();
    store.record_program("passes", program.clone());
    store.save().unwrap();
    late.record_pass("late", record.clone());
    late.save().unwrap();
    assert_eq!(load().program("passes"), Some(&program));
    assert_eq!(load().program("x"), Some(&other));
}
