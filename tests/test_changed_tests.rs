//! Integration tests for `phase test-changed` (T-185): selection, running,
//! the pass store, `--dry-run`, `--explain`, `--all` and the CODE refusal,
//! against a temporary Cargo project.

use std::fs;
use std::path::Path;
use std::process::Command;

use phase::cli::TestChangedArgs;
use phase::cmd::test_changed::run;
use phase::cmd::{Ctx, Report};
use phase::error::PhaseError;
use phase::git::Repo;
use phase::select::store::PassStore;
use phase::state::{JournalEntry, PhaseKind, StateStore};
use serde_json::json;
use tempfile::TempDir;

const A_TEST: &str = "rust:demo:test:a_test";
const B_TEST: &str = "rust:demo:test:b_test";
const LIB_A: &str = "rust:demo:lib:a::tests";
const LIB_B: &str = "rust:demo:lib:b::tests";
const DOC: &str = "rust:demo:doc";

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, content).expect("write file");
}

fn module(value: i32) -> String {
    format!(
        "pub fn run() -> i32 {{\n    {value}\n}}\n\n#[cfg(test)]\nmod tests {{\n    use super::*;\n\n    #[test]\n    fn is_positive() {{\n        assert!(run() > 0);\n    }}\n}}\n"
    )
}

/// A temporary git repository with a small Cargo package: modules `a` and
/// `b`, and one integration test for each.
struct Project {
    dir: TempDir,
    repo: Repo,
}

impl Project {
    fn new() -> Self {
        let dir = TempDir::new().expect("tempdir");
        let root = dir.path();
        git(root, &["init", "-b", "main"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "Test User"]);

        write(
            root,
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        );
        write(root, ".gitignore", "target/\n");
        write(root, "src/lib.rs", "pub mod a;\npub mod b;\n");
        write(root, "src/a.rs", &module(1));
        write(root, "src/b.rs", &module(1));
        write(
            root,
            "tests/a_test.rs",
            "#[test]\nfn uses_a() {\n    assert!(demo::a::run() > 0);\n}\n",
        );
        write(
            root,
            "tests/b_test.rs",
            "#[test]\nfn uses_b() {\n    assert!(demo::b::run() > 0);\n}\n",
        );

        // Cargo writes Cargo.lock on first use; make it exist up front so it
        // is not a change between two runs.
        let output = Command::new("cargo")
            .arg("generate-lockfile")
            .current_dir(root)
            .output()
            .expect("run cargo");
        assert!(
            output.status.success(),
            "cargo generate-lockfile failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        git(root, &["add", "."]);
        git(root, &["commit", "-m", "initial commit"]);
        let repo = Repo::discover(root).expect("discover repo");
        Self { dir, repo }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn ctx(&self) -> Ctx {
        Ctx {
            json: true,
            dir: self.root().to_path_buf(),
            quiet: true,
        }
    }

    fn run(&self, args: &TestChangedArgs) -> Result<Report, PhaseError> {
        run(args, &self.ctx())
    }

    fn set_phase(&self, phase: PhaseKind) {
        let entry = JournalEntry::new("test", "setup", json!({ "phase": phase }));
        StateStore::from_repo(&self.repo)
            .mutate_locked_with_journal(entry, |state| {
                state.phase = phase;
                Ok(())
            })
            .expect("set state");
    }

    fn store_path(&self) -> std::path::PathBuf {
        PassStore::path_in(&self.repo.phase_dir())
    }
}

fn ids(report: &Report, key: &str) -> Vec<String> {
    report.data[key]
        .as_array()
        .unwrap_or_else(|| panic!("data.{key} is not an array: {}", report.data))
        .iter()
        .map(|item| item["id"].as_str().expect("unit id").to_string())
        .collect()
}

fn reason_of(report: &Report, key: &str, id: &str) -> String {
    report.data[key]
        .as_array()
        .expect("array")
        .iter()
        .find(|item| item["id"] == id)
        .and_then(|item| item["reason"].as_str())
        .unwrap_or_else(|| panic!("no unit {id} in data.{key}: {}", report.data))
        .to_string()
}

fn args() -> TestChangedArgs {
    TestChangedArgs::default()
}

fn dry_run() -> TestChangedArgs {
    TestChangedArgs {
        dry_run: true,
        ..TestChangedArgs::default()
    }
}

fn explain(paths: &[&str]) -> TestChangedArgs {
    TestChangedArgs {
        explain: paths.iter().map(ToString::to_string).collect(),
        ..TestChangedArgs::default()
    }
}

fn all_units() -> [&'static str; 5] {
    [A_TEST, B_TEST, LIB_A, LIB_B, DOC]
}

fn results_passed(report: &Report, id: &str) -> bool {
    report.data["results"]
        .as_array()
        .expect("results")
        .iter()
        .find(|item| item["id"] == id)
        .and_then(|item| item["passed"].as_bool())
        .unwrap_or_else(|| panic!("no result for {id}: {}", report.data))
}

#[test]
fn first_run_selects_all_and_second_run_selects_none() {
    let project = Project::new();

    let first = project.run(&args()).expect("first run");
    assert_eq!(first.command, "test-changed");
    assert!(first.failed.is_none(), "{}", first.human);
    let selected = ids(&first, "selected");
    for id in all_units() {
        assert!(
            selected.iter().any(|s| s == id),
            "{id} missing: {selected:?}"
        );
        assert!(results_passed(&first, id), "{id} did not pass");
        assert_eq!(reason_of(&first, "selected", id), "new");
    }
    assert!(ids(&first, "skipped").is_empty());
    assert_eq!(first.data["ok"], true);
    assert!(project.store_path().is_file(), "pass store was not written");

    let second = project.run(&args()).expect("second run");
    assert!(second.failed.is_none(), "{}", second.human);
    assert!(
        ids(&second, "selected").is_empty(),
        "selected: {:?}",
        ids(&second, "selected")
    );
    assert_eq!(ids(&second, "skipped").len(), selected.len());
    assert!(
        second.data["results"]
            .as_array()
            .expect("results")
            .is_empty()
    );
    assert!(
        reason_of(&second, "skipped", A_TEST).starts_with("unchanged since it passed at "),
        "{}",
        reason_of(&second, "skipped", A_TEST)
    );
}

#[test]
fn editing_one_module_selects_only_its_units() {
    let project = Project::new();
    project.run(&args()).expect("first run");

    write(project.root(), "src/a.rs", &module(2));
    let report = project.run(&args()).expect("run after the edit");
    assert!(report.failed.is_none(), "{}", report.human);

    let selected = ids(&report, "selected");
    for id in [A_TEST, LIB_A] {
        assert!(
            selected.iter().any(|s| s == id),
            "{id} missing: {selected:?}"
        );
        assert!(
            reason_of(&report, "selected", id).contains("src/a.rs"),
            "{}",
            reason_of(&report, "selected", id)
        );
    }
    for id in [B_TEST, LIB_B] {
        assert!(
            !selected.iter().any(|s| s == id),
            "{id} selected: {selected:?}"
        );
    }
    let skipped = ids(&report, "skipped");
    assert!(skipped.iter().any(|s| s == B_TEST), "{skipped:?}");
    assert!(skipped.iter().any(|s| s == LIB_B), "{skipped:?}");

    // The new passes are recorded: nothing is left to run.
    let again = project.run(&args()).expect("run again");
    assert!(
        ids(&again, "selected").is_empty(),
        "{:?}",
        ids(&again, "selected")
    );
}

#[test]
fn explain_lists_the_units_with_the_path_and_why() {
    let project = Project::new();
    project.run(&args()).expect("first run");
    write(project.root(), "src/a.rs", &module(2));

    let report = project
        .run(&explain(&["src/a.rs", "src\\b.rs"]))
        .expect("explain");
    let entries = report.data["explain"].as_array().expect("explain array");
    assert_eq!(entries.len(), 2);

    let a = &entries[0];
    assert_eq!(a["path"], "src/a.rs");
    let units: Vec<&str> = a["units"]
        .as_array()
        .expect("units")
        .iter()
        .map(|unit| unit["id"].as_str().expect("id"))
        .collect();
    for id in [A_TEST, LIB_A] {
        assert!(units.contains(&id), "{id} missing: {units:?}");
    }
    for id in [B_TEST, LIB_B] {
        assert!(!units.contains(&id), "{id} listed: {units:?}");
    }
    let a_unit = a["units"]
        .as_array()
        .expect("units")
        .iter()
        .find(|unit| unit["id"] == A_TEST)
        .expect("a_test entry");
    assert_eq!(a_unit["selected"], true);
    assert!(a_unit["why"].as_str().is_some_and(|why| !why.is_empty()));

    // The backslash path is normalized and names the other module's units.
    assert_eq!(entries[1]["path"], "src/b.rs");
    let b_units: Vec<&str> = entries[1]["units"]
        .as_array()
        .expect("units")
        .iter()
        .map(|unit| unit["id"].as_str().expect("id"))
        .collect();
    assert!(b_units.contains(&B_TEST), "{b_units:?}");
    assert!(!b_units.contains(&A_TEST), "{b_units:?}");

    assert!(report.human.contains("src/a.rs"), "{}", report.human);
    assert!(report.human.contains(A_TEST), "{}", report.human);

    // A path no unit reads says so.
    let none = project
        .run(&explain(&["no/such/file.txt"]))
        .expect("explain");
    assert!(
        none.data["explain"][0]["units"]
            .as_array()
            .expect("units")
            .is_empty()
    );
    assert_eq!(none.data["explain"][0]["in_repository"], false);

    // Explaining ran nothing: the edit is still selected afterwards.
    let report = project.run(&dry_run()).expect("dry run");
    assert!(ids(&report, "selected").iter().any(|id| id == A_TEST));
}

#[test]
fn dry_run_prints_the_selection_and_runs_nothing() {
    let project = Project::new();

    let report = project.run(&dry_run()).expect("dry run");
    assert_eq!(report.data["dry_run"], true);
    let selected = ids(&report, "selected");
    for id in all_units() {
        assert!(
            selected.iter().any(|s| s == id),
            "{id} missing: {selected:?}"
        );
    }
    assert!(
        report.data["results"]
            .as_array()
            .expect("results")
            .is_empty()
    );
    assert!(report.human.contains(A_TEST), "{}", report.human);
    assert!(report.human.contains("new"), "{}", report.human);
    assert!(
        !project.store_path().exists(),
        "a dry run wrote the pass store"
    );

    // Nothing passed, so a real run still selects everything.
    let run = project.run(&args()).expect("run");
    assert_eq!(ids(&run, "selected").len(), selected.len());
}

#[test]
fn all_selects_every_unit_even_when_unchanged() {
    let project = Project::new();
    project.run(&args()).expect("first run");

    let report = project
        .run(&TestChangedArgs {
            all: true,
            dry_run: true,
            ..TestChangedArgs::default()
        })
        .expect("dry run with --all");
    let selected = ids(&report, "selected");
    for id in all_units() {
        assert!(
            selected.iter().any(|s| s == id),
            "{id} missing: {selected:?}"
        );
    }
    assert!(ids(&report, "skipped").is_empty());
    assert_eq!(
        reason_of(&report, "selected", A_TEST),
        "all tests requested"
    );
}

#[test]
fn a_failing_unit_fails_the_run_and_stays_selected() {
    let project = Project::new();
    project.run(&args()).expect("first run");

    write(
        project.root(),
        "tests/b_test.rs",
        "#[test]\nfn uses_b() {\n    assert_eq!(demo::b::run(), 100);\n}\n",
    );
    let report = project.run(&args()).expect("report of a failed run");
    let failure = report.failed.as_deref().expect("the run is marked failed");
    assert!(failure.contains(B_TEST), "{failure}");
    assert_eq!(report.data["ok"], false);
    assert_eq!(report.data["failed"], 1);
    assert!(!results_passed(&report, B_TEST));
    assert_eq!(ids(&report, "selected"), [B_TEST]);

    // The failure removed the pass record and recorded the failure:
    // the unit is selected again as failed last run.
    let again = project.run(&dry_run()).expect("dry run");
    assert_eq!(ids(&again, "selected"), [B_TEST]);
    assert_eq!(reason_of(&again, "selected", B_TEST), "failed last run");

    // Fixed, it passes and is recorded.
    write(
        project.root(),
        "tests/b_test.rs",
        "#[test]\nfn uses_b() {\n    assert_eq!(demo::b::run(), 1);\n}\n",
    );
    let fixed = project.run(&args()).expect("run after the fix");
    assert!(fixed.failed.is_none(), "{}", fixed.human);
    assert!(results_passed(&fixed, B_TEST));
    let last = project.run(&args()).expect("last run");
    assert!(ids(&last, "selected").is_empty());
}

#[test]
fn code_phase_refuses_to_run_tests_but_allows_dry_run_and_explain() {
    let project = Project::new();
    project.set_phase(PhaseKind::Code);

    let error = project.run(&args()).expect_err("refused in CODE");
    assert_eq!(error.exit_code(), 1);
    assert_eq!(error.code(), "gate_refused");
    assert!(error.to_string().contains("CODE"), "{error}");
    assert!(
        error.fixes().iter().any(|fix| fix == "phase advance"),
        "{:?}",
        error.fixes()
    );
    assert!(
        !project.store_path().exists(),
        "a refused run wrote the pass store"
    );

    let report = project.run(&dry_run()).expect("dry run is allowed in CODE");
    assert!(ids(&report, "selected").iter().any(|id| id == A_TEST));
    let report = project
        .run(&explain(&["src/a.rs"]))
        .expect("explain is allowed in CODE");
    assert!(
        report.data["explain"][0]["units"]
            .as_array()
            .expect("units")
            .iter()
            .any(|unit| unit["id"] == A_TEST)
    );

    // From TEST on, tests run.
    project.set_phase(PhaseKind::Test);
    let report = project.run(&args()).expect("run in TEST");
    assert!(report.failed.is_none(), "{}", report.human);
    assert!(ids(&report, "selected").iter().any(|id| id == A_TEST));
}

#[test]
fn a_repository_without_test_units_runs_nothing_and_passes() {
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test User"]);
    write(root, "notes.txt", "nothing to test\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial commit"]);

    let ctx = Ctx {
        json: true,
        dir: root.to_path_buf(),
        quiet: true,
    };
    let report = run(&args(), &ctx).expect("run");
    assert!(report.failed.is_none());
    assert_eq!(report.data["units"], 0);
    assert!(report.human.contains("No test units"), "{}", report.human);
}

#[test]
fn v1_pass_store_selects_every_unit_as_new() {
    let project = Project::new();
    let first = project.run(&args()).expect("first run");
    assert!(first.failed.is_none(), "{}", first.human);

    // Overwrite the v2 store with a v1 store; every unit must be selected as new.
    let v1 = r#"{
  "version": 1,
  "units": {
    "rust:demo:test:a_test": {
      "digest": "d",
      "toolchain": "t",
      "inputs": {},
      "at": "2026-12-16T20:00:00Z",
      "sha": "aaaaaaaa11111111aaaaaaaa11111111aaaaaaaa"
    }
  }
}
"#;
    fs::write(project.store_path(), v1).expect("write v1 store");

    let report = project.run(&dry_run()).expect("dry run");
    let selected = ids(&report, "selected");
    for id in all_units() {
        assert!(
            selected.iter().any(|s| s == id),
            "{id} missing: {selected:?}"
        );
        assert_eq!(reason_of(&report, "selected", id), "new");
    }
    assert!(ids(&report, "skipped").is_empty());
}
