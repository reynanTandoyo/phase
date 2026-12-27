//! Tests of `phase test-changed` without a target folder (T-376, DEC-086): after
//! `cargo clean` and in a new worktree no Rust test runs for that alone, and a
//! change of what a started program was built from still selects its tests.

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cmd::test_changed::{TracerFactory, run_with_tracer};
use phase::cmd::{Ctx, Report};
use phase::error::PhaseError;
use phase::git::Repo;
use phase::runner::{RunOptions, RunOutcome};
use phase::select::trace::{SplitTrace, TraceLog, Tracer};
use std::collections::{BTreeMap, BTreeSet};
use std::env::consts::{DLL_PREFIX, DLL_SUFFIX, EXE_SUFFIX};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use support1::*;
use support2::*;
use support3::*;
use tempfile::TempDir;

const STARTS_OWN: &str = "rust:app:test:starts_own";
const STARTS_TOOL: &str = "rust:app:test:starts_tool";

fn manifest(name: &str, rest: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{rest}")
}

fn commit(root: &Path) {
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add files"]);
}

fn cargo(dir: &Path, args: &[&str]) {
    let output = Command::new("cargo").args(args).current_dir(dir).output();
    let output = output.expect("run cargo");
    assert!(output.status.success(), "{output:?}");
}

/// A repository with the packages `app` and `tool`, each with a program. The
/// program `tool` uses the library `helper` and a source that its build script
/// writes from `tool/gen.txt`. The test `starts_tool` of `app` starts it, although
/// `app` does not depend on `tool`. No package has a doc unit.
struct TargetProject {
    dir: TempDir,
    repo: Repo,
}

impl TargetProject {
    fn new() -> Self {
        let dir = TempDir::new().expect("tempdir");
        let root = dir.path().join("repo");
        let library = "\n[lib]\ndoctest = false\n";
        let uses_helper = "\n[dependencies]\nhelper = { path = \"../helper\" }\n";
        for (path, content) in [
            (
                "Cargo.toml",
                "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"helper\", \"tool\"]\n",
            ),
            (".gitignore", "target/\n"),
            (
                "phase.toml",
                "live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\n",
            ),
            ("app/Cargo.toml", &manifest("app", "")),
            ("app/src/main.rs", "fn main() {}\n"),
            (
                "app/tests/starts_own.rs",
                r#"use std::process::Command;

#[test]
fn starts() {
    let own = Command::new(env!("CARGO_BIN_EXE_app")).status().unwrap();
    assert!(own.success());
    // The shell searches the folders of the build for this program.
    let shell = if cfg!(windows) { ["cmd", "/C"] } else { ["sh", "-c"] };
    let missing = Command::new(shell[0]).args([shell[1], "no-such-program-376"]).output();
    assert!(!missing.unwrap().status.success());
    let folder = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(folder.join("made.txt"), "1").unwrap();
}
"#,
            ),
            (
                "app/tests/starts_tool.rs",
                r#"#[test]
fn starts() {
    let name = format!("../target/debug/tool{}", std::env::consts::EXE_SUFFIX);
    let tool = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(name);
    assert!(std::process::Command::new(tool).status().unwrap().success());
}
"#,
            ),
            ("helper/Cargo.toml", &manifest("helper", library)),
            ("helper/src/lib.rs", "pub fn two() -> i32 {\n    2\n}\n"),
            ("tool/Cargo.toml", &manifest("tool", uses_helper)),
            (
                "tool/build.rs",
                r#"fn main() {
    let out = std::env::var("OUT_DIR").unwrap();
    let value = std::fs::read_to_string("gen.txt").unwrap();
    let source = format!("pub const VALUE: i32 = {};\n", value.trim());
    std::fs::write(std::path::Path::new(&out).join("gen.rs"), source).unwrap();
    println!("cargo:rerun-if-changed=gen.txt");
}
"#,
            ),
            ("tool/gen.txt", "1\n"),
            (
                "tool/src/main.rs",
                "include!(concat!(env!(\"OUT_DIR\"), \"/gen.rs\"));\n\nfn main() {\n    println!(\"{}\", helper::two() + VALUE);\n}\n",
            ),
            (
                "tool/tests/reads_generated.rs",
                "#[test]\nfn reads() {\n    let path = concat!(env!(\"OUT_DIR\"), \"/gen.rs\");\n    assert!(!std::fs::read_to_string(path).unwrap().is_empty());\n}\n",
            ),
        ] {
            write(&root, path, content);
        }
        new_repo(
            &root,
            &[
                ("user.email", "test@example.com"),
                ("user.name", "Test User"),
            ],
        );
        cargo(&root, &["generate-lockfile", "--offline"]);
        commit(&root);
        let repo = Repo::discover(&root).expect("discover repo");
        Self { dir, repo }
    }

    fn root(&self) -> &Path {
        self.repo.root()
    }

    fn run(&self, args: &phase::cli::TestChangedArgs, tracer: &TracerFactory) -> Report {
        run_in(self.root(), args, tracer)
    }

    /// Runs every unit; returns their ids by package.
    fn pass_all(&self, tracer: &TracerFactory) -> BTreeMap<String, BTreeSet<String>> {
        let report = self.run(&all_args(), tracer);
        assert!(report.failed.is_none(), "{}", report.human);
        let mut units: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for id in ids(&report, "selected") {
            let package = id.split(':').nth(1).expect("a package").to_string();
            units.entry(package).or_default().insert(id);
        }
        for id in [STARTS_OWN, STARTS_TOOL] {
            assert!(units["app"].contains(id), "{units:?}");
        }
        units
    }

    fn remove_target(&self) {
        fs::remove_dir_all(self.root().join("target")).expect("remove target");
    }
}

fn run_in(root: &Path, args: &phase::cli::TestChangedArgs, tracer: &TracerFactory) -> Report {
    let ctx = Ctx {
        json: true,
        dir: root.to_path_buf(),
        quiet: true,
    };
    run_with_tracer(args, &ctx, tracer).expect("run")
}

/// The units a run in `root` would select now, each with the reason.
fn selected_in(root: &Path, tracer: &TracerFactory) -> BTreeMap<String, String> {
    let report = run_in(root, &dry_run(), tracer);
    ids(&report, "selected")
        .into_iter()
        .map(|id| (id.clone(), reason_of(&report, "selected", &id)))
        .collect()
}

/// `units` and `more`, each selected because `path` changed.
fn changed(units: &BTreeSet<String>, more: &[&str], path: &str) -> BTreeMap<String, String> {
    let mut all: Vec<String> = units.iter().cloned().collect();
    all.extend(strings(more));
    each(&all, &format!("changed: {path}"))
}

/// A tracer that runs nothing: a program whose command holds the name observes the
/// repository paths given for it.
#[derive(Clone)]
struct NamedTracer(Arc<(PathBuf, Vec<(&'static str, NamedPaths)>)>);

#[derive(Debug, Clone, Default)]
struct NamedPaths {
    opened: Vec<String>,
    listed: Vec<String>,
    /// Folders with the pattern they are searched for.
    searched: Vec<(String, String)>,
    absent: Vec<String>,
}

impl NamedTracer {
    fn new(root: &Path, programs: Vec<(&'static str, NamedPaths)>) -> Self {
        Self(Arc::new((root.to_path_buf(), programs)))
    }

    fn factory(&self) -> impl Fn() -> Box<dyn Tracer> + Sync + use<> {
        let tracer = self.clone();
        move || Box::new(tracer.clone()) as Box<dyn Tracer>
    }
}

impl Tracer for NamedTracer {
    fn check(&self) -> Result<(), String> {
        Ok(())
    }

    fn run(
        &self,
        command: &str,
        options: &RunOptions,
        log_dir: &Path,
    ) -> Result<(RunOutcome, TraceLog), PhaseError> {
        let (outcome, split) = self.run_split(command, options, log_dir)?;
        Ok((outcome, split.whole()))
    }

    fn run_split(
        &self,
        command: &str,
        _options: &RunOptions,
        _log_dir: &Path,
    ) -> Result<(RunOutcome, SplitTrace), PhaseError> {
        let (root, programs) = &*self.0;
        let absolute = |path: &String| under(root, path).to_string_lossy().into_owned();
        let mut shared = TraceLog::default();
        for (_, paths) in programs.iter().filter(|(name, _)| command.contains(name)) {
            shared.opened.extend(paths.opened.iter().map(absolute));
            shared.listed.extend(paths.listed.iter().map(absolute));
            shared.absent.extend(paths.absent.iter().map(absolute));
            let searched = paths.searched.iter();
            shared
                .searched
                .extend(searched.map(|(folder, pattern)| (absolute(folder), pattern.clone())));
        }
        let outcome = RunOutcome {
            exit_code: 0,
            stdout: String::new(),
            stderr: String::new(),
            duration_ms: 10,
            cpu_ms: None,
            peak_memory_bytes: None,
            timed_out: false,
        };
        let split = SplitTrace {
            shared,
            ..SplitTrace::default()
        };
        Ok((outcome, split))
    }
}

fn program(name: &str) -> String {
    format!("target/debug/{name}{EXE_SUFFIX}")
}

/// What the tests of [`TargetProject`] observe in the target folder.
fn target_paths() -> Vec<(&'static str, NamedPaths)> {
    let own = NamedPaths {
        opened: vec![program("app"), "target/debug".to_string()],
        listed: strings(&["target", "target/tmp"]),
        searched: vec![("target/debug".to_string(), "git\"*".to_string())],
        absent: strings(&["target/debug/git.exe"]),
    };
    let tool = NamedPaths {
        opened: vec![program("tool")],
        ..NamedPaths::default()
    };
    vec![("starts_own", own), ("starts_tool", tool)]
}

#[test]
fn a_missing_target_folder_selects_nothing_and_a_changed_source_its_tests() {
    let project = TargetProject::new();
    let root = project.root();
    let tracer = NamedTracer::new(root, target_paths());
    let units = project.pass_all(&tracer.factory());
    let selected = || selected_in(root, &tracer.factory());
    assert_eq!(selected(), BTreeMap::new());

    project.remove_target();
    assert_eq!(selected(), BTreeMap::new());

    // What the started program was built from, also by its build script.
    let of_tool = &units["tool"];
    let of_both: BTreeSet<String> = units["helper"].union(of_tool).cloned().collect();
    for (path, content, units) in [
        (
            "tool/src/main.rs",
            "include!(concat!(env!(\"OUT_DIR\"), \"/gen.rs\"));\n\nfn main() {\n    println!(\"{}\", VALUE);\n}\n",
            of_tool,
        ),
        ("tool/gen.txt", "2\n", of_tool),
        (
            "helper/src/lib.rs",
            "pub fn two() -> i32 {\n    3\n}\n",
            &of_both,
        ),
    ] {
        let before = fs::read_to_string(root.join(path)).expect("read source");
        write(root, path, content);
        assert_eq!(selected(), changed(units, &[STARTS_TOOL], path), "{path}");
        write(root, path, &before);
        assert_eq!(selected(), BTreeMap::new(), "{path}");
    }

    // The own program of the package has its sources in every unit of it.
    write(root, "app/src/main.rs", "fn main() {\n    println!();\n}\n");
    assert_eq!(selected(), changed(&units["app"], &[], "app/src/main.rs"));
}

#[test]
fn a_new_worktree_of_the_same_commit_selects_nothing() {
    let project = TargetProject::new();
    let tracer = NamedTracer::new(project.root(), target_paths());
    project.pass_all(&tracer.factory());

    let other = project.dir.path().join("other");
    let path = other.to_string_lossy();
    git(project.root(), &["worktree", "add", "--detach", &path]);
    assert!(!other.join("target").exists());
    assert_eq!(selected_in(&other, &tracer.factory()), BTreeMap::new());
    write(&other, "tool/gen.txt", "2\n");
    let selected = selected_in(&other, &tracer.factory());
    assert!(selected.contains_key(STARTS_TOOL), "{selected:?}");
    assert!(!selected.contains_key(STARTS_OWN), "{selected:?}");
}

#[test]
fn a_tests_own_file_and_an_unknown_program_in_the_target_folder_count_by_content() {
    let project = TargetProject::new();
    let root = project.root();
    let data = "target/data/own.txt";
    let foreign = program("foreign");
    let opens = |path: &str| NamedPaths {
        opened: strings(&[path]),
        ..NamedPaths::default()
    };
    let programs = vec![
        ("starts_own", opens(data)),
        ("starts_tool", opens(&foreign)),
    ];
    let tracer = NamedTracer::new(root, programs);
    let none = BTreeSet::new();
    write(root, data, "1\n");
    write(root, &foreign, "1\n");
    project.pass_all(&tracer.factory());
    let selected = || selected_in(root, &tracer.factory());
    assert_eq!(selected(), BTreeMap::new());

    for (path, unit) in [(data, STARTS_OWN), (foreign.as_str(), STARTS_TOOL)] {
        write(root, path, "2\n");
        assert_eq!(selected(), changed(&none, &[unit], path));
        write(root, path, "1\n");
        assert_eq!(selected(), BTreeMap::new());
    }
    project.remove_target();
    let mut expected = changed(&none, &[STARTS_OWN], data);
    expected.extend(changed(&none, &[STARTS_TOOL], &foreign));
    assert_eq!(selected(), expected);
}

#[test]
fn a_flutter_test_that_loads_a_rust_library_counts_it_by_its_sources() {
    let project = FlutterProject::new(&["a", "b"], "");
    let root = project.root();
    let library = "\n[lib]\ntest = false\ndoctest = false\n";
    let native = format!(
        "{library}crate-type = [\"cdylib\"]\n\n[dependencies]\nshared = {{ path = \"shared\" }}\n\n[workspace]\n"
    );
    for (path, content) in [
        (".gitignore", "target/\nbuild/\n"),
        ("native/Cargo.toml", manifest("native", &native).as_str()),
        (
            "native/build.rs",
            "fn main() {\n    println!(\"cargo:rerun-if-changed=gen.txt\");\n}\n",
        ),
        ("native/gen.txt", "1\n"),
        (
            "native/src/lib.rs",
            "#[no_mangle]\npub extern \"C\" fn native_value() -> i32 {\n    shared::two()\n}\n",
        ),
        ("native/shared/Cargo.toml", &manifest("shared", library)),
        (
            "native/shared/src/lib.rs",
            "pub fn two() -> i32 {\n    2\n}\n",
        ),
    ] {
        write(root, path, content);
    }
    cargo(&root.join("native"), &["build", "--offline"]);
    commit(root);
    let built = format!("native/target/debug/{DLL_PREFIX}native{DLL_SUFFIX}");
    assert!(root.join(&built).is_file());

    let mut state = project.state(&["a", "b"]);
    state.runtime_reads = BTreeMap::from([(test_file("a"), vec![built.clone()])]);
    let tracer = FakeTracer::new(state);
    let run = || {
        let report = project.run(&all_args(), &tracer, &FakeUntraced::new(&[]));
        assert!(report.failed.is_none(), "{}", report.human);
    };
    let selected = || selected_in(root, &tracer.factory());
    let remove_target = || fs::remove_dir_all(root.join("native/target")).expect("remove target");
    let none = BTreeSet::new();
    let a = dart_id("a");
    run();
    assert_eq!(selected(), BTreeMap::new());

    // Without the target folder only a change of a source counts.
    remove_target();
    assert_eq!(selected(), BTreeMap::new());
    for (path, content) in [
        ("native/src/lib.rs", "// changed\n"),
        ("native/shared/src/lib.rs", "// changed\n"),
        ("native/gen.txt", "2\n"),
        ("native/Cargo.toml", "# changed\n"),
    ] {
        let before = fs::read_to_string(root.join(path)).expect("read source");
        write(root, path, &format!("{before}{content}"));
        assert_eq!(selected(), changed(&none, &[&a], path), "{path}");
        write(root, path, &before);
        assert_eq!(selected(), BTreeMap::new(), "{path}");
    }

    // A library older than its source is not what cargo would build from it now:
    // it counts by content.
    cargo(&root.join("native"), &["build", "--offline"]);
    write(root, "native/src/lib.rs", "// not built yet\n");
    run();
    assert_eq!(selected(), BTreeMap::new());
    remove_target();
    assert_eq!(selected(), changed(&none, &[&a], &built));
}

// ------------------------------------------- the real tracer

#[cfg(windows)]
#[test]
fn with_the_real_tracer_a_missing_target_folder_selects_nothing() {
    use phase::select::trace_windows::WindowsTracer;

    let project = TargetProject::new();
    let phase_dir = project.repo.phase_dir();
    let tracer = move || Box::new(WindowsTracer::in_dir(&phase_dir)) as Box<dyn Tracer>;
    if let Err(reason) = tracer().check() {
        eprintln!("skipping: no tracer ({reason})");
        return;
    }
    let units = project.pass_all(&tracer);
    let selected = || selected_in(project.root(), &tracer);
    assert_eq!(selected(), BTreeMap::new());

    project.remove_target();
    assert_eq!(selected(), BTreeMap::new());

    write(project.root(), "tool/gen.txt", "2\n");
    let expected = changed(&units["tool"], &[STARTS_TOOL], "tool/gen.txt");
    assert_eq!(selected(), expected);
}
