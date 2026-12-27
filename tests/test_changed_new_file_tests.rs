//! Tests of `phase test-changed` for a new Python test file (T-375, DEC-085): it
//! selects itself and the tests that could see its name, and what pytest itself
//! lists makes no two tests clash.
#![cfg(windows)]

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cmd::Report;
use phase::error::PhaseError;
use phase::runner::{RunOptions, RunOutcome};
use phase::select::FileUniverse;
use phase::select::python::WITHOUT_TESTS;
use phase::select::store::{CLASH_RULE, ClashKind, SerialCause};
use phase::select::trace::{self, DigestContext, Observation, SplitTrace, TraceLog, Tracer};
use phase::select::trace_windows::{WindowsTracer, parse_log_dir};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use support1::*;
use support2::*;
use support3::*;

const NEW: &str = "python:tests/test_new.py";
const PLAIN: &str = "def test_it():\n    pass\n";
const LISTS: &str =
    "import os\n\n\ndef names():\n    return os.listdir(os.path.dirname(__file__))\n";

/// Test file -> what a process of its run does, as lines of the raw log with
/// repository paths: `L tests` lists the folder `tests`.
type Lines<'l> = &'l [(&'l str, &'l [&'l str])];

/// A tracer that runs nothing and leaves the raw logs of the real one: cmd
/// searches the project folder for `python.*` and starts pytest, which lists the
/// folders down to the test file, reads that file and writes the report. A test
/// can also start a program.
#[derive(Clone)]
struct LogTracer(Arc<LogState>);

struct LogState {
    root: PathBuf,
    /// More lines of the pytest process.
    pytest: BTreeMap<String, Vec<String>>,
    /// The lines of the program that the test starts.
    program: BTreeMap<String, Vec<String>>,
}

impl LogTracer {
    fn new(project: &PyProject, pytest: Lines<'_>, program: Lines<'_>) -> Self {
        let owned = |lines: Lines<'_>| {
            let lines = lines.iter();
            lines
                .map(|(file, lines)| (file.to_string(), strings(lines)))
                .collect()
        };
        Self(Arc::new(LogState {
            root: project.repo.root().to_path_buf(),
            pytest: owned(pytest),
            program: owned(program),
        }))
    }

    fn factory(&self) -> impl Fn() -> Box<dyn Tracer> + Sync + use<> {
        let tracer = self.clone();
        move || Box::new(tracer.clone()) as Box<dyn Tracer>
    }

    /// `line` with the absolute path; a search has its pattern behind `|`.
    fn absolute(&self, line: &str) -> String {
        let (kind, rest) = line.split_once(' ').expect("a kind and a path");
        let (path, pattern) = match rest.split_once('|') {
            Some((path, pattern)) => (path, format!("|{pattern}")),
            None => (rest, String::new()),
        };
        let path = match path {
            "" => self.0.root.clone(),
            path => under(&self.0.root, path),
        };
        format!("{kind} {}{pattern}\n", path.display())
    }

    fn write_logs(&self, file: &str, report: &str, log_dir: &Path) {
        let lines = |of: &BTreeMap<String, Vec<String>>| -> Option<String> {
            Some(
                of.get(file)?
                    .iter()
                    .map(|line| self.absolute(line))
                    .collect(),
            )
        };
        let mut cmd = "P 100@1 1 C:\\Windows\\System32\\cmd.exe\n".to_string();
        cmd.push_str(&self.absolute("S |python\"*"));
        cmd.push_str("C 110@2 ready C:\\Python\\python.exe\nE 100\n");

        let mut pytest = "P 110@2 100@1 C:\\Python\\python.exe\n".to_string();
        pytest.push_str(&self.absolute(&format!("O {file}")));
        let folders = file.match_indices('/').map(|(end, _)| &file[..end]);
        for folder in std::iter::once("").chain(folders) {
            pytest.push_str(&self.absolute(&format!("L {folder}")));
        }
        pytest.push_str(&lines(&self.0.pytest).unwrap_or_default());
        if let Some(lines) = lines(&self.0.program) {
            pytest.push_str("C 120@3 ready C:\\tools\\ruff.exe\n");
            let program = format!("P 120@3 110@2 C:\\tools\\ruff.exe\n{lines}E 120\n");
            fs::write(log_dir.join("120.log"), program).unwrap();
        }
        pytest.push_str(&format!("W {report}\nE 110\n"));
        fs::write(log_dir.join("100.log"), cmd).unwrap();
        fs::write(log_dir.join("110.log"), pytest).unwrap();
    }
}

impl Tracer for LogTracer {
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
        log_dir: &Path,
    ) -> Result<(RunOutcome, SplitTrace), PhaseError> {
        let files = FakeTracer::test_files(command);
        write_fake_report(command, &files, &|_| false);
        let report = command
            .split_whitespace()
            .map(unquote)
            .find_map(|arg| arg.strip_prefix("--junitxml=").map(str::to_string))
            .expect("a report");
        self.write_logs(&files[0], &report, log_dir);
        let outcome = RunOutcome {
            exit_code: 0,
            stdout: String::new(),
            stderr: String::new(),
            duration_ms: 10,
            cpu_ms: None,
            peak_memory_bytes: None,
            timed_out: false,
        };
        Ok((outcome, parse_log_dir(log_dir)?.split()))
    }
}

fn run_all(project: &PyProject, tracer: &LogTracer) -> Report {
    let report = project
        .run_with(
            &all_args(),
            &tracer.factory(),
            &FakeUntraced::new(&[]).runner(),
        )
        .expect("run");
    assert!(report.failed.is_none(), "{}", report.human);
    report
}

/// The units that a run would select now.
fn selected(project: &PyProject, tracer: &LogTracer) -> Vec<String> {
    let report = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    ids(&report, "selected")
}

fn remove(project: &PyProject, path: &str) {
    fs::remove_file(under(project.root(), path)).expect("remove a file");
}

fn listed(folder: &str) -> Observation {
    Observation::Listed(folder.to_string())
}

// -------------------------------------------------------------- selection

#[test]
fn a_new_test_file_selects_only_itself() {
    let project = PyProject::new(&["c"], None);
    let tracer = LogTracer::new(&project, &[], &[]);
    run_all(&project, &tracer);
    assert!(selected(&project, &tracer).is_empty());

    write(project.root(), "tests/test_new.py", PLAIN);
    assert_eq!(selected(&project, &tracer), [NEW]);
    let report = project.run(&args(), &tracer.factory()).expect("run");
    assert!(report.failed.is_none(), "{}", report.human);
    assert_eq!(ids(&report, "selected"), [NEW]);
    assert!(selected(&project, &tracer).is_empty());

    remove(&project, "tests/test_new.py");
    assert!(selected(&project, &tracer).is_empty());
}

#[test]
fn a_new_test_file_selects_the_tests_that_could_see_its_name() {
    let project = PyProject::new(&["ruff", "search", "other"], None);
    let root = project.root();
    let globs = "import pathlib\n\n\ndef test_it():\n    assert list(pathlib.Path(__file__).parent.glob('*.py'))\n";
    write(root, "tests/test_glob.py", globs);
    write(root, "tests/helpers.py", LISTS);
    write(
        root,
        "tests/test_helper.py",
        "import helpers\n\n\ndef test_it():\n    assert helpers.names()\n",
    );
    let names = "try:\n    import test_new\nexcept ImportError:\n    test_new = None\n\n\ndef test_it():\n    pass\n";
    write(root, "tests/test_names.py", names);
    write(root, "tests/sub/conftest.py", LISTS);
    write(root, "tests/sub/test_c.py", PLAIN);

    let tracer = LogTracer::new(
        &project,
        &[("tests/test_helper.py", &["O tests/helpers.py"])],
        &[
            ("tests/test_ruff.py", &["L tests"]),
            // `test_*.py` finds the new file, `*.txt` does not.
            ("tests/test_search.py", &["S tests|test_<.py"]),
            ("tests/test_other.py", &["S tests|<.txt", "L src"]),
        ],
    );
    run_all(&project, &tracer);
    assert!(selected(&project, &tracer).is_empty());

    write(root, "tests/test_new.py", PLAIN);
    let expected = [
        "python:tests/sub/test_c.py",
        "python:tests/test_glob.py",
        "python:tests/test_helper.py",
        "python:tests/test_names.py",
        NEW,
        "python:tests/test_ruff.py",
        "python:tests/test_search.py",
    ];
    assert_eq!(selected(&project, &tracer), expected);
}

#[test]
fn a_new_conftest_and_a_new_module_select_every_test() {
    let project = PyProject::new(&[], None);
    let tracer = LogTracer::new(&project, &[], &[]);
    run_all(&project, &tracer);
    for path in ["tests/conftest.py", "tests/helpers.py", "json.py"] {
        write(project.root(), path, "X = 1\n");
        assert_eq!(selected(&project, &tracer), [PY_A, PY_B], "{path}");
        remove(&project, path);
        assert!(selected(&project, &tracer).is_empty(), "{path}");
    }
}

#[test]
fn explain_names_only_the_tests_that_the_new_file_can_change() {
    let project = PyProject::new(&[], None);
    write(project.root(), "tests/test_b.py", LISTS);
    let tracer = LogTracer::new(&project, &[], &[]);
    run_all(&project, &tracer);
    write(project.root(), "tests/test_new.py", PLAIN);
    write(project.root(), "tests/helpers.py", "X = 1\n");
    let paths = ["tests/test_new.py", "tests/helpers.py"];
    let report = project
        .run(&explain(&paths), &tracer.factory())
        .expect("explain");
    let listing = "listed its folder";
    let of_tests = |index| -> Vec<(String, String)> {
        let mut units = explained(&report, index);
        units.retain(|(id, _)| id != NEW);
        units
    };
    assert_eq!(of_tests(0), [pair(PY_B, listing)]);
    assert_eq!(of_tests(1), [pair(PY_A, listing), pair(PY_B, listing)]);
}

#[test]
fn a_record_with_the_digest_of_the_whole_listing_keeps_its_meaning() {
    let project = PyProject::new(&[], None);
    let tracer = LogTracer::new(&project, &[], &[]);
    run_all(&project, &tracer);

    let mut store = project.store();
    let mut record = store.get(PY_A).expect("a record").clone();
    let traced = record.trace.as_mut().expect("a trace");
    let universe = FileUniverse::from_git(project.repo.root()).expect("universe");
    let context = DigestContext::new(project.repo.root(), &universe);
    let mut observations = BTreeMap::clone(&traced.observations);
    for folder in ["", "tests"] {
        let whole = trace::digest(&listed(folder), &context).expect("digest");
        let new = observations.insert(listed(folder), whole).expect("listed");
        assert!(new.starts_with(WITHOUT_TESTS), "{folder}: {new}");
    }
    traced.observations = observations.into();
    store.record_pass(PY_A, record);
    store.save().expect("save");
    assert!(selected(&project, &tracer).is_empty());

    write(project.root(), "tests/test_new.py", PLAIN);
    assert_eq!(selected(&project, &tracer), [PY_A, NEW]);
}

#[test]
fn without_logs_of_each_process_every_name_counts() {
    let project = PyProject::new(&[], None);
    let lists = |name: &str| (format!("tests/test_{name}.py"), strings(&["tests"]));
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        listed: ["a", "b"].map(lists).into(),
        ..FakeState::default()
    });
    let report = project.run(&all_args(), &tracer.factory()).expect("run");
    assert!(report.failed.is_none(), "{}", report.human);
    write(project.root(), "tests/test_new.py", PLAIN);
    let report = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&report, "selected"), [PY_A, PY_B, NEW]);
}

// ---------------------------------------------------------------- clashes

/// A project whose units run beside each other.
fn parallel_project() -> PyProject {
    PyProject::new(
        &[],
        Some("live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\n"),
    )
}

/// Why `test_b.py` runs one at a time after a run in which the pytest process of
/// `test_a.py` did `a`, that of `test_b.py` `b` and a program that
/// `test_b.py` started `program`.
fn cause_of_b(
    project: &PyProject,
    a: &[&str],
    b: &[&str],
    program: &[&str],
) -> Option<SerialCause> {
    let programs: &[(&str, &[&str])] = &[("tests/test_b.py", program)];
    let tracer = LogTracer::new(
        project,
        &[("tests/test_a.py", a), ("tests/test_b.py", b)],
        if program.is_empty() { &[] } else { programs },
    );
    let report = run_all(project, &tracer);
    let store = project.store();
    let cause = store.serial_cause(PY_B).cloned();
    assert_eq!(store.is_serial(PY_A), cause.is_some(), "{}", report.human);
    let warns = report.human.contains("one at a time from now on");
    assert_eq!(warns, cause.is_some(), "{}", report.human);
    cause
}

fn clash(path: &str, kind: ClashKind) -> Option<SerialCause> {
    let path = path.to_string();
    Some(SerialCause::Clash {
        path,
        kind,
        rule: CLASH_RULE,
        own_call: true,
        more: Vec::new(),
    })
}

#[test]
fn a_new_entry_in_a_folder_that_only_pytest_lists_is_no_clash() {
    for made in ["W out", "W out.txt", "W tests/out.txt"] {
        assert_eq!(cause_of_b(&parallel_project(), &[made], &[], &[]), None);
    }
}

#[test]
fn a_new_entry_is_a_clash_for_a_test_that_could_look_into_the_folder() {
    let project = parallel_project();
    write(project.root(), "tests/test_b.py", LISTS);
    assert_eq!(
        cause_of_b(&project, &["W out"], &[], &[]),
        clash("out", ClashKind::Listed)
    );
}

#[test]
fn a_new_entry_is_a_clash_for_a_program_that_lists_the_folder() {
    let cause =
        |made: &str, program: &str| cause_of_b(&parallel_project(), &[made], &[], &[program]);
    assert_eq!(cause("W out", "L "), clash("out", ClashKind::Listed));
    // A search counts only for the names that it finds.
    let listed = clash("out.txt", ClashKind::Listed);
    assert_eq!(cause("W out.txt", "S |<.txt"), listed);
    assert_eq!(cause("W out.txt", "S |<.json"), None);
}

#[test]
fn an_entry_that_the_search_for_python_finds_or_the_test_uses_is_a_clash() {
    assert_eq!(
        cause_of_b(&parallel_project(), &["W python.cmd"], &[], &[]),
        clash("python.cmd", ClashKind::Listed)
    );
    assert_eq!(
        cause_of_b(&parallel_project(), &["W out"], &["O out"], &[]),
        clash("out", ClashKind::Read)
    );
}

#[test]
fn a_mark_of_an_older_phase_for_a_listing_of_pytest_is_lifted() {
    let project = parallel_project();
    assert_eq!(cause_of_b(&project, &["W out"], &[], &[]), None);
    let mut store = project.store();
    let mut record = store.get(PY_B).expect("a record").clone();
    let traced = record.trace.as_mut().expect("a trace");
    let observations = traced.observations.iter();
    // An older phase did not keep the search of cmd in a listed folder.
    traced.observations = observations
        .filter(|(it, _)| !matches!(it, Observation::Searched { .. }))
        .map(|(it, digest)| (it.clone(), digest.clone()))
        .collect();
    store.record_pass(PY_B, record);
    store.mark_serial_because(PY_B, clash("out", ClashKind::Listed).expect("a cause"));
    store.save().expect("save");
    assert!(project.store().is_serial(PY_B));

    run_all(&project, &LogTracer::new(&project, &[], &[]));
    assert!(!project.store().is_serial(PY_B));
}

// ------------------------------------------- real pytest, real tracer

#[test]
fn with_real_pytest_a_new_file_selects_itself_and_a_new_folder_marks_no_test() {
    let project = parallel_project();
    let phase_dir = project.repo.phase_dir();
    let tracer = move || Box::new(WindowsTracer::in_dir(&phase_dir)) as Box<dyn Tracer>;
    let mut pytest = Command::new("python");
    let pytest = pytest.args(["-m", "pytest", "--version"]).output();
    if !pytest.is_ok_and(|out| out.status.success()) || tracer().check().is_err() {
        eprintln!("skipping: needs `python -m pytest` and the tracer");
        return;
    }
    let root = project.root();
    write(root, ".gitignore", "__pycache__/\nout/\n");
    let makes =
        "import pathlib\n\n\ndef test_it():\n    pathlib.Path('out').mkdir(exist_ok=True)\n";
    write(root, "tests/test_a.py", makes);
    let lists = "\n\ndef test_it():\n    assert names()\n";
    write(root, "tests/test_glob.py", &format!("{LISTS}{lists}"));

    let report = project.run(&all_args(), &tracer).expect("run");
    assert!(report.failed.is_none(), "{}", report.human);
    let store = project.store();
    assert!(!store.is_serial(PY_B), "{}", report.human);
    let dry = project.run(&dry_run(), &tracer).expect("dry run");
    assert!(ids(&dry, "selected").is_empty(), "{}", dry.human);

    write(root, "tests/test_new.py", PLAIN);
    let dry = project.run(&dry_run(), &tracer).expect("dry run");
    let expected = ["python:tests/test_glob.py", NEW];
    assert_eq!(ids(&dry, "selected"), expected, "{}", dry.human);
}
