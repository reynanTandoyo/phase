//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cmd::Ctx;
use phase::cmd::test_changed::run_with_tracer;
use phase::git::Repo;
use phase::select::trace::Observation;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use support1::*;
use support2::*;
use support3::*;
use tempfile::TempDir;

// ------------------------------- outputs are not inputs (T-228)

/// A file outside the repository (and outside the temp folder, which the
/// trace drops) that belongs to one test of this project, created with
/// `content`.
fn outside_log(project: &PyProject, content: &str) -> PathBuf {
    let name = project
        .root()
        .file_name()
        .expect("project folder name")
        .to_string_lossy()
        .into_owned();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("t228-{name}"));
    fs::create_dir_all(&dir).expect("create the log folder");
    let log = dir.join("app.log");
    fs::write(&log, content).expect("write the log");
    log
}

/// A `phase.toml` whose `[test_select] ignore` has `entries`.
fn ignoring(entries: &[&str]) -> String {
    format!("live_check_cmd = \"true\"\n\n[test_select]\nignore = {entries:?}\n")
}

/// A project that ignores `node_modules/`, whose `test_a` reads a file there.
fn project_with_packages() -> (PyProject, FakeTracer) {
    let project = PyProject::new(&[], Some(&ignoring(&["node_modules/"])));
    write(project.root(), ".gitignore", "node_modules/\n");
    write(project.root(), PACKAGE_FILE, "one\n");
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        reads: BTreeMap::from([(
            "tests/test_a.py".to_string(),
            vec!["src/a.py".to_string(), PACKAGE_FILE.to_string()],
        )]),
        ..FakeState::default()
    });
    let first = project.run(&args(), &tracer.factory()).expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);
    (project, tracer)
}

const PACKAGE_FILE: &str = "node_modules/pkg/index.js";

#[test]
fn a_file_a_unit_reads_and_writes_is_its_output_and_does_not_select_it() {
    let project = PyProject::new(&[], None);
    let log = outside_log(&project, "run 1\n");
    let raw = log.to_string_lossy().into_owned();
    let state = |project: &PyProject| FakeState {
        root: project.repo.root().to_path_buf(),
        reads: BTreeMap::from([
            ("tests/test_a.py".to_string(), vec!["src/a.py".to_string()]),
            ("tests/test_b.py".to_string(), vec!["src/b.py".to_string()]),
        ]),
        // test_a reads and rewrites the log on every run; test_b only reads it.
        raw_reads: BTreeMap::from([
            ("tests/test_a.py".to_string(), vec![raw.clone()]),
            ("tests/test_b.py".to_string(), vec![raw.clone()]),
        ]),
        raw_written: BTreeMap::from([("tests/test_a.py".to_string(), vec![raw.clone()])]),
        ..FakeState::default()
    };
    let tracer = FakeTracer::new(state(&project));

    let first = project.run(&args(), &tracer.factory()).expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);
    assert!(results_passed(&first, PY_A));
    assert!(results_passed(&first, PY_B));

    // The log changes after the runs (another unit, the app, a later run).
    fs::write(&log, "a much longer second line of log text\n").expect("rewrite the log");
    let second = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&second, "skipped"), [PY_A], "{}", second.human);
    assert_eq!(ids(&second, "selected"), [PY_B], "{}", second.human);
    let _ = fs::remove_dir_all(log.parent().expect("log folder"));
}

#[test]
fn a_unit_keeps_its_own_test_file_as_a_read_even_when_the_run_writes_it() {
    let project = PyProject::new(&[], None);
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        reads: BTreeMap::from([("tests/test_a.py".to_string(), vec!["src/a.py".to_string()])]),
        written: BTreeMap::from([(
            "tests/test_a.py".to_string(),
            vec!["tests/test_a.py".to_string()],
        )]),
        ..FakeState::default()
    });

    let first = project.run(&args(), &tracer.factory()).expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);

    let store = project.store();
    let record = store.get(PY_A).expect("a pass record");
    let traced = record.trace.as_ref().expect("a traced record");
    assert_eq!(traced.untraceable, None, "{traced:?}");
    let own = "tests/test_a.py".to_string();
    assert!(
        traced
            .observations
            .contains_key(&Observation::Read(own.clone())),
        "{:?}",
        traced.observations
    );
    // The write itself stays recorded, as an output.
    assert_eq!(
        traced.observations.get(&Observation::Written(own)),
        Some(&phase::select::trace::OUTPUT.to_string())
    );
}

#[test]
fn a_project_in_an_ignored_folder_is_not_discovered() {
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test User"]);
    for project in ["app", "vendor/lib"] {
        write(
            root,
            &format!("{project}/pyproject.toml"),
            "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        );
        write(
            root,
            &format!("{project}/tests/test_x.py"),
            "def test_it():\n    assert True\n",
        );
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial commit"]);
    let repo = Repo::discover(root).expect("discover repo");
    let ctx = Ctx {
        json: true,
        dir: repo.root().to_path_buf(),
        quiet: true,
    };

    let report = run_with_tracer(&dry_run(), &ctx, &no_tracer).expect("dry run");
    assert_eq!(
        ids(&report, "selected"),
        [
            "python:app/tests/test_x.py",
            "python:vendor/lib/tests/test_x.py"
        ]
    );

    write(
        root,
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\nignore = [\"vendor/\"]\n",
    );
    let report = run_with_tracer(&dry_run(), &ctx, &no_tracer).expect("dry run");
    assert_eq!(ids(&report, "selected"), ["python:app/tests/test_x.py"]);
    assert!(ids(&report, "skipped").is_empty());
}

#[test]
fn an_ignored_file_is_not_stored_and_a_removed_entry_runs_the_unit_again() {
    let (project, tracer) = project_with_packages();
    let stored = |project: &PyProject| {
        let store = project.store();
        let trace = store.get(PY_A).and_then(|record| record.trace.clone());
        let trace = trace.expect("a traced pass");
        let file = Observation::Read(PACKAGE_FILE.to_string());
        (trace.observations.contains_key(&file), trace.ignored)
    };
    let entry = BTreeSet::from(["node_modules/".to_string()]);
    assert_eq!(stored(&project), (false, entry));

    // A change there selects nothing, and neither does a new entry.
    write(project.root(), PACKAGE_FILE, "one and two\n");
    write(
        project.root(),
        "phase.toml",
        &ignoring(&["docs/", "node_modules/"]),
    );
    let same = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&same, "skipped"), [PY_A, PY_B], "{}", same.human);

    // Only the unit that the entry left something out of runs again.
    write(project.root(), "phase.toml", &ignoring(&["docs/"]));
    let removed = project.run(&args(), &tracer.factory()).expect("run");
    assert_eq!(ids(&removed, "selected"), [PY_A], "{}", removed.human);
    assert_eq!(
        reason_of(&removed, "selected", PY_A),
        "ignore no longer has node_modules/"
    );
    assert_eq!(stored(&project), (true, BTreeSet::new()));
    let after = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&after, "skipped"), [PY_A, PY_B], "{}", after.human);

    // Now the file counts, until an entry matches it again.
    write(project.root(), PACKAGE_FILE, "one, two and three\n");
    let changed = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(
        reason_of(&changed, "selected", PY_A),
        format!("changed: {PACKAGE_FILE}")
    );
    write(project.root(), "phase.toml", &ignoring(&["node_modules/"]));
    let added = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&added, "skipped"), [PY_A, PY_B], "{}", added.human);
}

#[test]
fn explain_says_that_ignore_leaves_a_path_out() {
    let (project, tracer) = project_with_packages();
    let report = project
        .run(&explain(&[PACKAGE_FILE, "src/a.py"]), &tracer.factory())
        .expect("explain");
    assert!(explained(&report, 0).is_empty(), "{}", report.data);
    assert_eq!(report.data["explain"][0]["ignored_by"], "node_modules/");
    assert!(
        report.human.contains(&format!(
            "{PACKAGE_FILE}\n  [test_select] ignore leaves it out: `node_modules/` matches it\n"
        )),
        "{}",
        report.human
    );
    assert_eq!(explained(&report, 1), [pair(PY_A, "read it")]);
    assert!(report.data["explain"][1]["ignored_by"].is_null());
}
