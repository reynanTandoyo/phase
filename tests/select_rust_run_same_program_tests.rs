//! Tests of the comparison of a built test program with the one of the last pass
//! (T-403, DEC-090): what two builds of the same code may differ in, and everything
//! else that has to be the same before a unit is skipped.

#[path = "support/select_rust_run.rs"]
mod support;

use phase::runner::Echo;
use phase::select::rust_run::{CargoOutputs, RustBuild, UnitInputs};
use phase::select::store::{ADDED_EXTENSION, Observations, PassRecord, PassStore, ProgramPass};
use phase::select::trace::{self, Normalizer, Observation, TraceRoots};
use phase::select::{FileUniverse, UnitCommand};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use support::*;
use tempfile::TempDir;

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    bytes[at..at + value.len()].copy_from_slice(value);
}

/// A 64-bit Windows program with one section: 8 bytes of code, a debug entry for a
/// `.pdb` file and the names of the libraries it is linked with. `link` is what the
/// linker makes new each time.
fn windows_program(link: u8, code: u8, libraries: &[&str]) -> Vec<u8> {
    // The section stands at 0x200 in the file and at 0x1000 in memory.
    let address = |place: u32| (place - 0x200 + 0x1000).to_le_bytes();
    let mut file = vec![0; 0x600];
    put(&mut file, 0, b"MZ");
    put(&mut file, 0x3c, &[0x80]);
    put(&mut file, 0x80, b"PE\0\0");
    put(&mut file, 0x86, &[1]);
    put(&mut file, 0x88, &[link; 4]);
    put(&mut file, 0x94, &240_u16.to_le_bytes());
    put(&mut file, 0x98, &0x20b_u16.to_le_bytes());
    put(&mut file, 0x104, &[16]);
    put(&mut file, 0x194, &0x1000_u32.to_le_bytes());
    put(&mut file, 0x198, &0x400_u32.to_le_bytes());
    put(&mut file, 0x19c, &0x200_u32.to_le_bytes());

    put(&mut file, 0x200, &[code; 8]);
    put(&mut file, 0x138, &address(0x220));
    put(&mut file, 0x13c, &[28]);
    put(&mut file, 0x224, &[link; 4]);
    put(&mut file, 0x22c, &[2]);
    put(&mut file, 0x230, &[40]);
    put(&mut file, 0x238, &0x240_u32.to_le_bytes());
    put(&mut file, 0x240, b"RSDS");
    put(&mut file, 0x244, &[link; 16]);
    put(&mut file, 0x258, b"program.pdb");

    if !libraries.is_empty() {
        put(&mut file, 0x110, &address(0x280));
        put(&mut file, 0x114, &[40]);
    }
    for (index, name) in (0_u32..).zip(libraries) {
        let name_at = 0x400 + 32 * index;
        put(&mut file, 0x28c + 20 * index as usize, &address(name_at));
        put(&mut file, name_at as usize, name.as_bytes());
    }
    file
}

/// A unit in a repository without a build of its own: its program is `unit.exe`, and
/// the build has the folder `libs` in front of the library search path.
struct Unit {
    dir: TempDir,
    universe: FileUniverse,
    inputs: UnitInputs,
    command: UnitCommand,
}

impl Unit {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        for folder in ["package", "libs", "out"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        let executable = root.join("out").join("unit.exe");
        let inputs = UnitInputs {
            executable: Some(executable.clone()),
            library_dirs: vec![root.join("libs")],
            ..UnitInputs::default()
        };
        let command = UnitCommand {
            command: format!("\"{}\" --exact one", executable.display()),
            cwd: root.join("package"),
            report: None,
            env: vec![("CARGO_PKG_VERSION".into(), "1.0.0".into())],
        };
        let unit = Self {
            dir,
            universe: FileUniverse::default(),
            inputs,
            command,
        };
        unit.set_program(&windows_program(1, 7, &[]));
        unit
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn set_program(&self, content: &[u8]) {
        self.write("out/unit.exe", content);
    }

    /// Writes a file and gives it a new time, also within one tick of the clock.
    fn write(&self, path: &str, content: &[u8]) {
        let path = self.root().join(path);
        let before = fs::metadata(&path).and_then(|meta| meta.modified());
        fs::write(&path, content).unwrap();
        let time = before.map_or_else(|_| SystemTime::now(), |time| time + Duration::from_secs(1));
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(time).unwrap();
    }

    /// The pass of a run that observed `ran`, each with its digest in the record.
    fn pass(&self, ran: &[(Observation, &str)]) -> Option<ProgramPass> {
        let recorded: BTreeMap<Observation, String> = ran
            .iter()
            .map(|(observation, digest)| (observation.clone(), digest.to_string()))
            .collect();
        let ran = recorded.keys().cloned().collect();
        let outputs = CargoOutputs::new(self.root(), &[], &self.universe, &[]);
        outputs.program_pass(&self.inputs, &self.command, &ran, &recorded, &[])
    }

    /// What is left to compare of `pass`, by the path of each observation.
    fn left(&self, pass: &ProgramPass) -> Option<Vec<String>> {
        let outputs = CargoOutputs::new(self.root(), &[], &self.universe, &[]);
        let left = outputs.still_same(pass, &self.inputs, &self.command)?;
        Some(left.keys().map(|it| it.path().to_string()).collect())
    }

    fn is_same(&self, pass: &ProgramPass) -> bool {
        self.left(pass).is_some()
    }
}

fn read(path: &str) -> Observation {
    Observation::Read(path.to_string())
}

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
