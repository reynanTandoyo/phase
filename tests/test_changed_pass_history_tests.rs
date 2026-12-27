//! Integration tests for `phase test-changed` (T-185): selection, running,

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cli::TestChangedArgs;
use phase::cmd::Report;

use phase::state::{JournalEntry, PhaseKind, StateStore};
use serde_json::json;
use std::process::Command;
use std::time::Duration;
use support1::*;
use support2::*;
use support3::*;

// ------------------------------------------- no pass history (DEC-054)

/// The first 8 characters of a commit id, as the reports show it.
fn short(sha: &str) -> String {
    sha.chars().take(8).collect()
}

#[test]
fn outside_a_cycle_the_base_is_the_merge_base_with_the_target_branch() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&[], Duration::ZERO);
    let root = project.root();

    // On the target branch itself there is no base: every unit is new.
    let on_main = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert!(
        on_main.data["no_history"]["base"].is_null(),
        "{}",
        on_main.data
    );
    assert_eq!(reason_of(&on_main, "selected", PY_A), "new");
    assert_eq!(reason_of(&on_main, "selected", PY_B), "new");
    assert!(
        !on_main.human.contains("without history"),
        "{}",
        on_main.human
    );

    // On a feature branch the merge-base with main is the base, and only the
    // units whose inputs changed since then run.
    let fork = project.repo.head_sha().expect("head");
    git(root, &["checkout", "-b", "feature"]);
    write(
        root,
        "tests/test_a.py",
        "def test_it():\n    assert 1 == 1\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "change test a"]);

    let report = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    let short = short(&fork);
    assert_eq!(ids(&report, "selected"), [PY_A]);
    assert_eq!(ids(&report, "skipped"), [PY_B]);
    assert_eq!(
        reason_of(&report, "selected", PY_A),
        format!("new, changed since {short}")
    );
    assert_eq!(
        reason_of(&report, "skipped", PY_B),
        format!("no history, unchanged since {short}")
    );
    assert_eq!(report.data["no_history"]["base"], fork.as_str());
    assert_eq!(report.data["no_history"]["selected"], 1);
    assert_eq!(report.data["no_history"]["skipped"], 1);
    assert!(
        report.human.contains(&format!(
            "2 without history: 1 selected (changed since {short}), 1 skipped (unchanged)"
        )),
        "{}",
        report.human
    );

    // A skipped unit gets no pass record; a selected one gets the normal one.
    let run = project.run(&args(), &tracer.factory()).expect("run");
    assert!(run.failed.is_none(), "{}", run.human);
    assert_eq!(ids(&run, "selected"), [PY_A]);
    assert!(results_passed(&run, PY_A));
    let store = project.store();
    assert!(store.get(PY_A).is_some_and(|record| record.trace.is_some()));
    assert!(store.get(PY_B).is_none());
    assert!(
        run.human.contains("2 without history"),
        "the run summary says it: {}",
        run.human
    );
    assert_eq!(run.data["no_history"]["selected"], 1);

    // The unit with a record is decided by it (DEC-044) and stays skipped; the
    // other one has still no record and is judged by the base again.
    write(
        root,
        "tests/test_b.py",
        "def test_it():\n    assert 2 == 2\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "change test b"]);
    let later = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&later, "selected"), [PY_B]);
    assert_eq!(ids(&later, "skipped"), [PY_A]);
    assert!(
        reason_of(&later, "selected", PY_B).starts_with("new, changed since"),
        "{}",
        later.data
    );
}

#[test]
fn in_a_cycle_the_base_is_the_start_commit_and_the_dirty_files_count() {
    let project = PyProject::new(&[], None);
    let tracer = project.tracer(&[], Duration::ZERO);
    let start = project.repo.head_sha().expect("head");
    let entry = JournalEntry::new("test", "setup", json!({ "phase": PhaseKind::Test }));
    StateStore::from_repo(&project.repo)
        .mutate_locked_with_journal(entry, |state| {
            state.phase = PhaseKind::Test;
            state.start_sha = Some(start.clone());
            Ok(())
        })
        .expect("set state");

    // Nothing changed since the cycle start: no unit without history runs.
    let clean = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert!(ids(&clean, "selected").is_empty(), "{}", clean.data);
    assert_eq!(ids(&clean, "skipped"), [PY_A, PY_B]);
    assert_eq!(clean.data["no_history"]["base"], start.as_str());
    assert_eq!(clean.data["no_history"]["skipped"], 2);

    // A dirty (uncommitted) change to a unit's own test file selects it.
    write(
        project.root(),
        "tests/test_b.py",
        "def test_it():\n    assert 3 == 3\n",
    );
    let dirty = project.run(&dry_run(), &tracer.factory()).expect("dry run");
    assert_eq!(ids(&dirty, "selected"), [PY_B]);
    assert_eq!(ids(&dirty, "skipped"), [PY_A]);
    assert_eq!(
        reason_of(&dirty, "selected", PY_B),
        format!("new, changed since {}", short(&start))
    );

    // --all still selects every unit.
    let all = project
        .run(
            &TestChangedArgs {
                dry_run: true,
                ..all_args()
            },
            &tracer.factory(),
        )
        .expect("dry run --all");
    assert_eq!(ids(&all, "selected"), [PY_A, PY_B]);
}

#[test]
fn rust_args_find_run_and_record_the_tests_of_a_feature() {
    const EXTRA: &str = "rust:demo:lib:extra::tests";
    const X_TEST: &str = "rust:demo:test:x_test";
    let project = Project::new();
    let root = project.root();
    write(
        root,
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\nx = []\n",
    );
    write(
        root,
        "src/lib.rs",
        "pub mod a;\npub mod b;\n#[cfg(feature = \"x\")]\npub mod extra;\n",
    );
    write(root, "src/extra.rs", &module(1));
    write(
        root,
        "tests/x_test.rs",
        "#[cfg(feature = \"x\")]\n#[test]\nfn uses_extra() {\n    assert!(demo::extra::run() > 0);\n}\n",
    );
    write(root, "phase.toml", "live_check_cmd = \"true\"\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add a feature"]);
    let tracer = FakeTracer::new(FakeState {
        root: root.to_path_buf(),
        ..FakeState::default()
    });
    let run = |args: &TestChangedArgs| project.run_traced(args, &tracer).expect("run");
    let skipped = |report: &Report, id: &str| ids(report, "skipped").iter().any(|s| s == id);

    // Without the option the feature's tests are not built: units pass empty.
    let first = run(&args());
    assert!(first.failed.is_none(), "{}", first.human);
    let again = run(&dry_run());
    for id in [A_TEST, LIB_A, EXTRA, X_TEST] {
        assert!(skipped(&again, id), "{id}: {}", again.data);
    }

    // A changed rust_args selects every unit.
    write(
        root,
        "phase.toml",
        "live_check_cmd = \"true\"\n\n[test_select]\nrust_args = [\"--all-features\"]\n",
    );
    let changed = run(&args());
    assert!(changed.failed.is_none(), "{}", changed.human);
    assert!(ids(&changed, "skipped").is_empty(), "{}", changed.data);
    for id in [A_TEST, B_TEST, LIB_A, LIB_B, EXTRA, X_TEST] {
        assert_eq!(reason_of(&changed, "selected", id), "toolchain changed");
        assert!(results_passed(&changed, id), "{id}");
    }
    let again = run(&dry_run());
    for id in [A_TEST, LIB_A, EXTRA, X_TEST] {
        assert!(skipped(&again, id), "{id}: {}", again.data);
    }

    // A change of the feature's source selects its tests.
    write(root, "src/extra.rs", &module(2));
    let edited = run(&dry_run());
    let selected = ids(&edited, "selected");
    for id in [EXTRA, X_TEST] {
        assert!(selected.iter().any(|s| s == id), "{id}: {}", edited.data);
    }
}

#[test]
fn a_test_whose_feature_a_dev_dependency_on_itself_turns_on_runs() {
    const X_TEST: &str = "rust:demo:test:x_test";
    let project = Project::new();
    let root = project.root();
    write(
        root,
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\nx = []\n\n[dev-dependencies]\ndemo = { path = \".\", features = [\"x\"] }\n\n[[test]]\nname = \"x_test\"\nrequired-features = [\"x\"]\n",
    );
    write(root, "tests/x_test.rs", "#[test]\nfn runs() {}\n");
    // The package now depends on itself, which Cargo.lock records.
    let lock = Command::new("cargo")
        .args(["generate-lockfile", "--offline"])
        .current_dir(root)
        .output()
        .expect("cargo generate-lockfile");
    assert!(lock.status.success(), "{lock:?}");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add a gated test"]);
    let tracer = FakeTracer::new(FakeState {
        root: root.to_path_buf(),
        ..FakeState::default()
    });

    let first = project.run_traced(&args(), &tracer).expect("run");
    assert!(first.failed.is_none(), "{}", first.human);
    assert!(results_passed(&first, X_TEST), "{}", first.data);
}
