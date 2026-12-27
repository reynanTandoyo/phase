//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::select::store::PassStore;
use phase::select::trace::Observation;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;
use support1::*;
use support2::*;

const DOC_TEST: &str = "```\nassert_eq!(1 + 1, 2);\n```\n";

/// Runs under the tracer and returns why the doc unit was selected.
fn run_doc_unit(project: &Project, tracer: &FakeTracer) -> String {
    let report = project.run_traced(&args(), tracer).expect("traced run");
    assert!(report.failed.is_none(), "{}", report.human);
    assert!(results_passed(&report, DOC));
    reason_of(&report, "selected", DOC)
}

#[test]
fn traced_run_runs_each_unit_alone_and_records_what_it_observed() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&[], Duration::ZERO);

    let first = project.run(&args(), &tracer.factory()).expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);
    assert_eq!(first.data["traced"], true);
    assert!(first.data["warning"].is_null(), "{}", first.data);
    assert_eq!(ids(&first, "selected"), [PY_A, PY_B]);
    assert!(results_passed(&first, PY_A));
    assert!(results_passed(&first, PY_B));
    assert!(!first.human.contains("no tracer"), "{}", first.human);

    // One traced run per unit, each with only its own test file, its own
    // report and its own fresh log folder under test-select/trace.
    let calls = tracer.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    let mut files: Vec<Vec<String>> = calls
        .iter()
        .map(|call| FakeTracer::test_files(&call.command))
        .collect();
    files.sort();
    assert_eq!(
        files,
        [
            vec!["tests/test_a.py".to_string()],
            vec!["tests/test_b.py".to_string()]
        ]
    );
    let trace_dir = project.trace_dir();
    for call in &calls {
        assert!(call.command.contains("--junitxml="), "{}", call.command);
        assert_eq!(call.cwd, project.repo.root());
        assert!(call.log_dir_existed, "{:?} did not exist", call.log_dir);
        assert!(call.log_dir.starts_with(&trace_dir), "{:?}", call.log_dir);
    }
    assert_ne!(calls[0].log_dir, calls[1].log_dir);
    assert_ne!(
        calls[0].command.split("--junitxml=").nth(1),
        calls[1].command.split("--junitxml=").nth(1)
    );
    // The folders of the runs are cleaned up.
    for call in &calls {
        assert!(!call.log_dir.exists(), "{:?} was left behind", call.log_dir);
    }

    // Each pass records what its own run observed, with digests.
    let store = project.store();
    let record = store.get(PY_A).expect("test_a passed");
    let traced = record.trace.as_ref().expect("a traced pass");
    assert_eq!(traced.untraceable, None);
    assert!(!traced.env.is_empty());
    let observed: Vec<&Observation> = traced.observations.keys().collect();
    assert!(
        observed.contains(&&Observation::Read("tests/test_a.py".to_string())),
        "{observed:?}"
    );
    assert!(
        observed.contains(&&Observation::Read("src/a.py".to_string())),
        "{observed:?}"
    );
    assert!(
        !observed.contains(&&Observation::Read("src/b.py".to_string())),
        "{observed:?}"
    );
    assert!(
        traced
            .observations
            .values()
            .all(|digest| !digest.is_empty())
    );

    // Nothing changed: nothing runs.
    let second = project.run(&args(), &tracer.factory()).expect("second run");
    assert!(second.failed.is_none(), "{}", second.human);
    assert!(ids(&second, "selected").is_empty(), "{}", second.data);
    assert_eq!(ids(&second, "skipped"), [PY_A, PY_B]);
    assert!(
        reason_of(&second, "skipped", PY_A).starts_with("unchanged since it passed at "),
        "{}",
        reason_of(&second, "skipped", PY_A)
    );
    assert_eq!(tracer.calls().len(), 2);

    // A file only test_a observed changed: only test_a runs, and the reason
    // names the file.
    write(project.root(), "src/a.py", "def value():\n    return 2\n");
    let third = project.run(&args(), &tracer.factory()).expect("third run");
    assert!(third.failed.is_none(), "{}", third.human);
    assert_eq!(ids(&third, "selected"), [PY_A]);
    assert!(
        reason_of(&third, "selected", PY_A).contains("src/a.py"),
        "{}",
        reason_of(&third, "selected", PY_A)
    );
    assert_eq!(ids(&third, "skipped"), [PY_B]);
    assert_eq!(tracer.calls().len(), 3);

    // The new pass is recorded: nothing is left to run.
    let last = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert!(ids(&last, "selected").is_empty(), "{}", last.data);
}

#[test]
fn a_failing_traced_unit_is_recorded_and_runs_again() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&["tests/test_b.py"], Duration::ZERO);
    let untraced = FakeUntraced::new(&["tests/test_b.py"]);

    let report = project
        .run_with(&args(), &tracer.factory(), &untraced.runner())
        .expect("report of a failed run");
    let failure = report.failed.as_deref().expect("the run is marked failed");
    assert!(failure.contains(PY_B), "{failure}");
    assert!(results_passed(&report, PY_A));
    assert!(!results_passed(&report, PY_B));
    assert_eq!(report.data["failed"], 1);

    let store = project.store();
    assert!(store.get(PY_A).is_some_and(|record| record.trace.is_some()));
    assert!(store.get(PY_B).is_none());
    assert!(store.is_failed(PY_B));

    let again = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&again, "selected"), [PY_B]);
    assert_eq!(reason_of(&again, "selected", PY_B), "failed last run");
}

#[test]
fn jobs_two_runs_two_units_at_a_time() {
    let project = PyProject::new(
        &["c", "d"],
        Some("live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\n"),
    );
    let tracer = project.tracer(&[], Duration::from_millis(400));

    let report = project.run(&args(), &tracer.factory()).expect("run");
    assert!(report.failed.is_none(), "{}", report.human);
    assert_eq!(ids(&report, "selected").len(), 4);
    let calls = tracer.calls();
    assert_eq!(calls.len(), 4, "{calls:?}");
    // Every unit ran alone in its own folder, two at a time and never more.
    let dirs: BTreeSet<&PathBuf> = calls.iter().map(|call| &call.log_dir).collect();
    assert_eq!(dirs.len(), 4);
    assert_eq!(tracer.peak(), 2);
    for id in ids(&report, "selected") {
        assert!(results_passed(&report, &id), "{id}");
        assert!(
            project.store().get(&id).is_some_and(|r| r.trace.is_some()),
            "{id}"
        );
    }
}

#[test]
fn a_tracer_whose_check_fails_runs_every_unit_with_the_warning() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&[], Duration::ZERO);
    project.run(&args(), &tracer.factory()).expect("traced run");

    let broken = FakeTracer::new(FakeState {
        check_error: Some("broken for the test".to_string()),
        ..FakeState::default()
    });
    let report = project.run(&dry_run(), &broken.factory()).expect("dry run");
    let warning = "warning: no tracer (broken for the test): every unit runs";
    assert_eq!(report.data["warning"], warning);
    assert_eq!(report.data["traced"], false);
    assert!(report.human.starts_with(warning), "{}", report.human);
    // The traced passes do not skip anything without a tracer.
    assert_eq!(ids(&report, "selected"), [PY_A, PY_B]);
    assert!(ids(&report, "skipped").is_empty());
    assert_eq!(
        reason_of(&report, "selected", PY_A),
        "always runs: no tracer (broken for the test)"
    );
    assert!(broken.calls().is_empty());
}

#[test]
fn tracer_off_runs_every_unit_even_with_a_working_tracer() {
    let project = PyProject::new(
        &[],
        Some("live_check_cmd = \"true\"\n\n[test_select]\ntracer = \"off\"\n"),
    );
    let tracer = project.tracer(&[], Duration::ZERO);

    let report = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(
        report.data["warning"],
        "warning: no tracer (tracer = off): every unit runs"
    );
    assert_eq!(report.data["traced"], false);
    assert_eq!(ids(&report, "selected"), [PY_A, PY_B]);
    assert!(tracer.calls().is_empty());
}

#[test]
fn a_doc_unit_without_doc_tests_runs_untraced_once() {
    let project = Project::new();
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        ..FakeState::default()
    });

    // Passes recorded without a tracer do not skip a unit under the tracer.
    project.run(&args()).expect("untraced run");
    let report = project.run_traced(&dry_run(), &tracer).expect("dry run");
    assert_eq!(report.data["traced"], true);
    assert!(ids(&report, "skipped").is_empty(), "{}", report.data);
    assert_eq!(
        reason_of(&report, "selected", A_TEST),
        "always runs: its last pass was not traced"
    );

    // Rust test executables run alone under the tracer (T-205). Doc tests
    // cannot: they run untraced through the stack's runner. This crate has
    // none, so the unit is recorded with its files (T-357).
    let run = project.run_traced(&args(), &tracer).expect("traced run");
    assert!(run.failed.is_none(), "{}", run.human);
    for id in all_units() {
        assert!(results_passed(&run, id), "{id}");
    }
    let calls = tracer.calls();
    assert_eq!(calls.len(), 5, "{calls:?}");
    assert!(
        calls.iter().all(|call| !call.command.contains("--doc")),
        "{calls:?}"
    );
    let store = PassStore::load(&project.repo.phase_dir()).expect("load store");
    let trace = store
        .get(DOC)
        .and_then(|record| record.trace.as_ref())
        .expect("a pass with inputs");
    assert_eq!(trace.untraceable, None);

    let again = project.run_traced(&args(), &tracer).expect("second run");
    assert!(
        ids(&again, "skipped").contains(&DOC.to_string()),
        "{}",
        again.data
    );

    // A new file may be a module that a macro declares.
    write(project.root(), "src/c.rs", "");
    let added = project.run_traced(&dry_run(), &tracer).expect("dry run");
    assert_eq!(reason_of(&added, "selected", DOC), "changed: src");
}

#[test]
fn a_change_in_todo_or_dossier_does_not_run_a_doc_unit_without_doc_tests() {
    let project = Project::new();
    let root = project.root();
    write(root, "TODO.md", "# Tasks\n");
    write(root, "DOSSIER/findings/a.md", "a\n");
    write(root, "NOTES.md", "notes\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "documents"]);
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        ..FakeState::default()
    });
    project.run_traced(&args(), &tracer).expect("traced run");

    write(root, "TODO.md", "# Tasks\n\n- one more\n");
    write(root, "DOSSIER/findings/a.md", "changed\n");
    write(root, "DOSSIER/findings/b.md", "new\n");
    let same = project.run_traced(&dry_run(), &tracer).expect("dry run");
    assert!(
        ids(&same, "skipped").contains(&DOC.to_string()),
        "{}",
        same.data
    );
    write(root, "NOTES.md", "changed\n");
    let changed = project.run_traced(&dry_run(), &tracer).expect("dry run");
    assert_eq!(reason_of(&changed, "selected", DOC), "changed: NOTES.md");
}

#[test]
fn a_new_doc_test_is_found_in_a_source_file_and_in_an_included_document() {
    let new_source = module(1).replace("pub fn", "/// ```\n/// assert!(true);\n/// ```\npub fn");
    for (path, content) in [
        ("src/a.rs", new_source.as_str()),
        ("docs/guide.md", DOC_TEST),
    ] {
        let project = Project::new();
        let root = project.root();
        write(root, "docs/guide.md", "No test yet.\n");
        write(
            root,
            "src/lib.rs",
            "#![doc = include_str!(\"../docs/guide.md\")]\npub mod a;\npub mod b;\n",
        );
        let tracer = FakeTracer::new(FakeState {
            root: project.repo.root().to_path_buf(),
            ..FakeState::default()
        });
        run_doc_unit(&project, &tracer);
        let same = project.run_traced(&dry_run(), &tracer).expect("dry run");
        assert!(ids(&same, "skipped").contains(&DOC.to_string()), "{path}");

        write(root, path, content);
        assert_eq!(run_doc_unit(&project, &tracer), format!("changed: {path}"));
        // Now it has a doc test, so it runs every time.
        let after = project.run_traced(&dry_run(), &tracer).expect("dry run");
        assert_eq!(
            reason_of(&after, "selected", DOC),
            "always runs: it ran 1 doc test, and rustdoc cannot be traced"
        );
    }
}

#[test]
fn the_doc_unit_of_a_crate_with_a_build_script_always_runs() {
    let project = Project::new();
    write(project.root(), "build.rs", "fn main() {}\n");
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        ..FakeState::default()
    });
    run_doc_unit(&project, &tracer);
    assert_eq!(
        run_doc_unit(&project, &tracer),
        "always runs: the build script of `demo` may change its docs"
    );
}
