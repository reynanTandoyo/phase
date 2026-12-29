//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::select::store::TracedPass;
use phase::select::trace::{Observation, current_env_digest};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;
use support1::*;
use support2::*;
use support3::*;

fn traced_pass(observations: &[Observation], untraceable: Option<&str>) -> TracedPass {
    TracedPass {
        observations: observations
            .iter()
            .map(|observation| (observation.clone(), "digest".to_string()))
            .collect(),
        ignored: BTreeSet::new(),
        env: current_env_digest(),
        untraceable: untraceable.map(ToString::to_string),
        phase_version: None,
        build_inputs: true,
    }
}

#[test]
fn explain_says_a_unit_read_a_path_and_what_the_selection_does_with_it() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&[], Duration::ZERO);
    project.run(&args(), &tracer.factory()).expect("traced run");

    let report = project
        .run(
            &explain(&["src/a.py", "tests/test_a.py", "src/b.py", "pyproject.toml"]),
            &tracer.factory(),
        )
        .expect("explain");

    // A file the run opened but the graph does not name: read it.
    assert_eq!(explained(&report, 0), [pair(PY_A, "read it")]);
    // The unit's own test file is both read and a static import of the graph.
    assert_eq!(
        explained(&report, 1),
        [pair(PY_A, "read it, static import")]
    );
    assert_eq!(explained(&report, 2), [pair(PY_B, "read it")]);
    assert_eq!(
        report.data["explain"][0]["units"][0]["how"],
        json!(["read"])
    );
    assert_eq!(
        report.data["explain"][1]["units"][0]["how"],
        json!(["read", "static-import"])
    );
    assert_eq!(report.data["explain"][0]["units"][0]["selected"], false);
    assert!(
        report.human.contains(&format!(
            "{PY_A}: read it (skipped: unchanged since it passed at "
        )),
        "{}",
        report.human
    );

    // A file no traced run observed is an input of no unit, even though the
    // project holds it.
    assert!(explained(&report, 3).is_empty(), "{}", report.data);
    assert!(
        report.human.contains("no test unit has it as an input"),
        "{}",
        report.human
    );

    // Every unit has a traced pass: none always runs.
    assert_eq!(report.data["always_run"], json!([]));
    assert!(!report.human.contains("always run"), "{}", report.human);

    // After an edit the same line says the unit is selected, and why.
    write(project.root(), "src/a.py", "def value():\n    return 2\n");
    let report = project
        .run(&explain(&["src/a.py"]), &tracer.factory())
        .expect("explain");
    assert_eq!(report.data["explain"][0]["units"][0]["selected"], true);
    assert!(
        report.data["explain"][0]["units"][0]["reason"]
            .as_str()
            .is_some_and(|reason| reason.starts_with("changed: src/a.py")),
        "{}",
        report.data
    );
    assert_eq!(tracer.calls().len(), 2, "explain ran a unit");
}

#[test]
fn explain_says_a_unit_listed_the_folder_of_a_path() {
    let project = PyProject::new(&[], None);
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        reads: BTreeMap::from([
            ("tests/test_a.py".to_string(), vec!["src/a.py".to_string()]),
            ("tests/test_b.py".to_string(), vec!["src/b.py".to_string()]),
        ]),
        listed: BTreeMap::from([("tests/test_a.py".to_string(), vec!["src".to_string()])]),
        ..FakeState::default()
    });
    project.run(&args(), &tracer.factory()).expect("traced run");

    let report = project
        .run(&explain(&["src/b.py", "src"]), &tracer.factory())
        .expect("explain");
    // test_a listed `src`, the folder of the path, and read nothing in it
    // under that name; test_b read the file itself.
    assert_eq!(
        explained(&report, 0),
        [pair(PY_A, "listed its folder"), pair(PY_B, "read it")]
    );
    // The folder itself was listed, not read.
    assert_eq!(explained(&report, 1), [pair(PY_A, "listed it")]);
}

#[test]
fn explain_says_a_unit_looked_for_a_path_while_it_was_missing() {
    let project = PyProject::new(&[], None);
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        absent: BTreeMap::from([(
            "tests/test_a.py".to_string(),
            vec!["conftest.py".to_string()],
        )]),
        ..FakeState::default()
    });
    project.run(&args(), &tracer.factory()).expect("traced run");

    let report = project
        .run(&explain(&["conftest.py"]), &tracer.factory())
        .expect("explain");
    assert_eq!(
        explained(&report, 0),
        [pair(PY_A, "looked for it while it was missing")]
    );
    assert_eq!(
        report.data["explain"][0]["units"][0]["how"],
        json!(["absent"])
    );
    assert_eq!(report.data["explain"][0]["units"][0]["selected"], false);

    // Creating the file shows in the same line: the unit is now selected.
    write(project.root(), "conftest.py", "");
    let report = project
        .run(&explain(&["conftest.py"]), &tracer.factory())
        .expect("explain");
    assert_eq!(report.data["explain"][0]["units"][0]["selected"], true);
}

/// The dry run names files outside the repository as a reason, so `--explain`
/// has to know them too (GitHub #86).
#[test]
fn explain_knows_a_file_outside_the_repository() {
    // Not in the temporary folder, whose files are no inputs.
    let outside = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let outside = outside.to_str().expect("a readable path");
    let project = PyProject::new(&[], None);
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        reads: BTreeMap::from([("tests/test_a.py".to_string(), vec![outside.to_string()])]),
        ..FakeState::default()
    });
    project.run(&args(), &tracer.factory()).expect("traced run");

    let slashes = outside.replace('\\', "/");
    let other = format!("{slashes}.none");
    let report = project
        .run(&explain(&[outside, &slashes, &other]), &tracer.factory())
        .expect("explain");
    assert_eq!(explained(&report, 0), [pair(PY_A, "read it")]);
    assert_eq!(explained(&report, 1), [pair(PY_A, "read it")]);
    assert_eq!(explained(&report, 2), []);
    assert!(
        report.human.contains("no test unit has it as an input"),
        "{}",
        report.human
    );
}

#[test]
fn explain_says_a_rust_unit_compiled_a_source_and_a_unit_wrote_a_path() {
    let project = Project::new();
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        ..FakeState::default()
    });
    record_pass(
        &project,
        A_TEST,
        Some(traced_pass(
            &[
                Observation::Read("src/a.rs".to_string()),
                Observation::Read("Cargo.lock".to_string()),
                Observation::Written("out/result.txt".to_string()),
            ],
            None,
        )),
    );

    let report = project
        .run_traced(
            &explain(&["src/a.rs", "Cargo.lock", "out/result.txt"]),
            &tracer,
        )
        .expect("explain");
    // rustc compiled the source into the test binary: the program never
    // opened it, and the graph names it too.
    let a = explained(&report, 0);
    assert!(
        a.contains(&pair(A_TEST, "compiled it, static import")),
        "{a:?}"
    );
    let a_unit = report.data["explain"][0]["units"]
        .as_array()
        .expect("units")
        .iter()
        .find(|unit| unit["id"] == A_TEST)
        .expect("a_test entry");
    assert_eq!(a_unit["how"], json!(["compiled", "static-import"]));
    // A file outside the unit's module tree stays a plain read.
    let lock = explained(&report, 1);
    assert!(
        lock.iter()
            .any(|(id, why)| id == A_TEST && why.starts_with("read it")),
        "{lock:?}"
    );
    assert_eq!(explained(&report, 2), [pair(A_TEST, "wrote it")]);
}

#[test]
fn explain_lists_the_units_that_always_run() {
    let project = Project::new();
    let tracer = FakeTracer::new(FakeState {
        root: project.repo.root().to_path_buf(),
        ..FakeState::default()
    });
    record_pass(
        &project,
        A_TEST,
        Some(traced_pass(
            &[Observation::Read("tests/a_test.rs".to_string())],
            Some("a child process was not followed"),
        )),
    );
    record_pass(&project, B_TEST, None);
    record_pass(
        &project,
        LIB_A,
        Some(traced_pass(
            &[Observation::Read("src/a.rs".to_string())],
            None,
        )),
    );

    let report = project
        .run_traced(&explain(&["src/a.rs"]), &tracer)
        .expect("explain");
    let always: BTreeMap<String, String> = report.data["always_run"]
        .as_array()
        .expect("always_run")
        .iter()
        .map(|unit| {
            (
                unit["id"].as_str().expect("id").to_string(),
                unit["why"].as_str().expect("why").to_string(),
            )
        })
        .collect();
    assert_eq!(
        always.get(A_TEST).map(String::as_str),
        Some("untraceable: a child process was not followed")
    );
    // A last pass without a trace and no pass at all: no traced pass yet.
    for id in [B_TEST, LIB_B, DOC] {
        assert_eq!(
            always.get(id).map(String::as_str),
            Some("no traced pass yet"),
            "{id}"
        );
    }
    assert!(!always.contains_key(LIB_A), "{always:?}");
    assert!(
        report.human.contains("Units that always run:"),
        "{}",
        report.human
    );
    assert!(
        report.human.contains(&format!(
            "{A_TEST}: untraceable: a child process was not followed"
        )),
        "{}",
        report.human
    );
    assert!(
        report
            .human
            .contains(&format!("{B_TEST}: no traced pass yet")),
        "{}",
        report.human
    );
}

#[test]
fn explain_without_a_tracer_says_every_unit_is_untraceable() {
    let project = Project::new();
    let report = project.run(&explain(&["src/a.rs"])).expect("explain");
    let always = report.data["always_run"].as_array().expect("always_run");
    assert_eq!(always.len(), all_units().len(), "{}", report.data);
    for unit in always {
        let why = unit["why"].as_str().expect("why");
        assert!(why.starts_with("untraceable: no tracer ("), "{why}");
    }
    assert!(
        report.human.contains("Units that always run:"),
        "{}",
        report.human
    );
}
