//! Tests of `phase test-changed` for a Rust test whose built program is the same as at
//! its last pass (T-403, DEC-090): it does not run, unless something that it observed
//! while it ran changed, and `--audit` checks it like every skipped test.

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cli::TestChangedArgs;
use phase::cmd::test_changed::{TracerFactory, run_with_runners};
use phase::cmd::{Ctx, Report};
use phase::error::PhaseError;
use phase::git::Repo;
use phase::runner::{RunOptions, RunOutcome};
use phase::select::store::{PassRecord, PassStore};
use phase::select::trace::{Observation, SplitTrace, TraceLog, Tracer};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::env::consts::EXE_SUFFIX;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use support1::*;
use support3::*;
use tempfile::TempDir;

const STARTS: &str = "rust:demo:test:starts";

/// Two tests may run at the same time.
const PHASE_TOML: &str = "live_check_cmd = \"true\"\n\n[test_select]\njobs = 2\n";

fn returns(value: i32) -> String {
    format!("pub fn run() -> i32 {{\n    {value}\n}}\n")
}

/// The package `demo` with the modules `a` and `b`. The tests `a_test` and `b_test`
/// use one each; the test `starts` starts the program of the package, which uses `b`.
/// These three are the only units.
struct DemoProject {
    _dir: TempDir,
    repo: Repo,
}

impl DemoProject {
    fn new() -> Self {
        let dir = TempDir::new().expect("tempdir");
        let root = dir.path().join("repo");
        for (path, content) in [
            (
                "Cargo.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\ntest = false\ndoctest = false\n\n[[bin]]\nname = \"demo\"\npath = \"src/main.rs\"\ntest = false\n\n[workspace]\n",
            ),
            (".gitignore", "target/\n"),
            ("phase.toml", PHASE_TOML),
            ("data/a.txt", "1\n"),
            ("src/lib.rs", "pub mod a;\npub mod b;\n"),
            ("src/a.rs", &returns(1)),
            ("src/b.rs", &returns(1)),
            (
                "src/main.rs",
                "fn main() {\n    println!(\"{}\", demo::b::run());\n}\n",
            ),
            (
                "tests/a_test.rs",
                "#[test]\nfn uses_a() {\n    assert!(demo::a::run() > 0);\n    assert!(!std::fs::read_to_string(\"data/a.txt\").unwrap().is_empty());\n}\n",
            ),
            (
                "tests/b_test.rs",
                "#[test]\nfn uses_b() {\n    assert!(demo::b::run() > 0);\n}\n",
            ),
            (
                "tests/starts.rs",
                "#[test]\nfn starts() {\n    let program = env!(\"CARGO_BIN_EXE_demo\");\n    assert!(std::process::Command::new(program).status().unwrap().success());\n}\n",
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
        let lock = Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(&root)
            .output()
            .expect("run cargo");
        assert!(lock.status.success(), "{lock:?}");
        git(&root, &["add", "."]);
        git(&root, &["commit", "-m", "initial commit"]);
        let repo = Repo::discover(&root).expect("discover repo");
        Self { _dir: dir, repo }
    }

    fn root(&self) -> &Path {
        self.repo.root()
    }

    fn write(&self, path: &str, content: &str) {
        write(self.root(), path, content);
    }

    fn store(&self) -> PassStore {
        PassStore::load(&self.repo.phase_dir()).expect("load store")
    }

    /// What the tests observe while they run.
    fn tracer(&self) -> ProgramTracer {
        let log = |opened: &[&str], listed: &[&str], absent: &[&str]| {
            let absolute = |paths: &[&str]| {
                let paths = paths.iter().map(|path| under(self.root(), path));
                paths
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect()
            };
            TraceLog {
                opened: absolute(opened),
                listed: absolute(listed),
                absent: absolute(absent),
                ..TraceLog::default()
            }
        };
        let program = format!("target/debug/demo{EXE_SUFFIX}");
        ProgramTracer(Arc::new(TracerState {
            seen: vec![
                ("a_test", log(&["data/a.txt"], &["data"], &["later.txt"])),
                ("starts", log(&[&program], &[], &[])),
            ],
            failing: Vec::new(),
            commands: Mutex::default(),
        }))
    }

    fn run_with(&self, args: &TestChangedArgs, tracer: &TracerFactory, failing: &[&str]) -> Report {
        let ctx = Ctx {
            json: true,
            dir: self.root().to_path_buf(),
            quiet: true,
        };
        let failing = strings(failing);
        let untraced = move |command: &str, _: &RunOptions| -> Result<RunOutcome, PhaseError> {
            Ok(outcome(failing.iter().any(|name| command.contains(name))))
        };
        run_with_runners(args, &ctx, tracer, &untraced).expect("run")
    }

    /// Runs `args` with [`DemoProject::tracer`]: the units that ran (by the commands of
    /// the tracer) and the report.
    fn run(&self, args: &TestChangedArgs) -> (Vec<&'static str>, Report) {
        let tracer = self.tracer();
        let report = self.run_with(args, &tracer.factory(), &[]);
        assert!(report.failed.is_none(), "{}", report.human);
        (tracer.ran(), report)
    }

    /// The units that a run would select now, each with the reason.
    fn selected(&self) -> BTreeMap<String, String> {
        let (ran, report) = self.run(&dry_run());
        assert!(ran.is_empty(), "{ran:?}");
        ids(&report, "selected")
            .into_iter()
            .map(|id| (id.clone(), reason_of(&report, "selected", &id)))
            .collect()
    }
}

fn outcome(failed: bool) -> RunOutcome {
    RunOutcome {
        exit_code: i32::from(failed),
        stdout: String::new(),
        stderr: String::new(),
        duration_ms: 10,
        cpu_ms: None,
        peak_memory_bytes: None,
        timed_out: false,
    }
}

struct TracerState {
    /// Name of a test program -> what it observes.
    seen: Vec<(&'static str, TraceLog)>,
    /// The test programs that fail.
    failing: Vec<&'static str>,
    commands: Mutex<Vec<String>>,
}

/// A tracer that runs nothing: it knows a test program by its name in the command.
#[derive(Clone)]
struct ProgramTracer(Arc<TracerState>);

impl ProgramTracer {
    fn factory(&self) -> impl Fn() -> Box<dyn Tracer> + Sync + use<> {
        let tracer = self.clone();
        move || Box::new(tracer.clone()) as Box<dyn Tracer>
    }

    /// The test programs that were started.
    fn ran(&self) -> Vec<&'static str> {
        let commands = self.0.commands.lock().unwrap();
        ["a_test", "b_test", "starts"]
            .into_iter()
            .filter(|name| commands.iter().any(|command| command.contains(name)))
            .collect()
    }
}

impl Tracer for ProgramTracer {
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
        self.0.commands.lock().unwrap().push(command.to_string());
        let mut split = SplitTrace::default();
        for (_, log) in self
            .0
            .seen
            .iter()
            .filter(|(name, _)| command.contains(name))
        {
            split.shared.add(log);
        }
        let failed = self.0.failing.iter().any(|name| command.contains(name));
        Ok((outcome(failed), split))
    }
}

/// The ids in the list `key` of a report.
fn listed(report: &Report, key: &str) -> Value {
    json!(ids(report, key))
}

#[test]
fn a_test_with_the_same_program_is_skipped_after_the_build() {
    let project = DemoProject::new();
    let (ran, first) = project.run(&args());
    assert_eq!(ran, ["a_test", "b_test", "starts"], "{}", first.human);
    assert_eq!(first.data["same_program"], json!([]));
    assert_eq!(project.selected(), BTreeMap::new());
    let passed = project.store().get(A_TEST).cloned().expect("a pass");

    // Every test program was built from the source, and only two of them change.
    project.write("src/b.rs", &returns(2));
    git(project.root(), &["commit", "-am", "change b"]);
    let all = strings(&[A_TEST, B_TEST, STARTS]);
    assert_eq!(project.selected(), each(&all, "changed: src/b.rs"));
    let (ran, report) = project.run(&args());
    assert_eq!(ran, ["b_test", "starts"], "{}", report.human);
    assert_eq!(report.data["same_program"], json!([A_TEST]));
    assert_eq!(listed(&report, "selected"), json!([B_TEST, STARTS]));
    assert_eq!(listed(&report, "skipped"), json!([A_TEST]));
    let reason = format!("unchanged since it passed at {}", &passed.sha[..8]);
    assert_eq!(reason_of(&report, "skipped", A_TEST), reason);
    let line = "Ran 2 of 3 test units: 2 passed, 0 failed, 1 skipped unchanged.";
    assert!(report.human.contains(line), "{}", report.human);

    // Its record fits the new source, but still says when it really passed.
    assert_eq!(project.selected(), BTreeMap::new());
    let store = project.store();
    let renewed = store.get(A_TEST).expect("a record");
    assert_eq!((&renewed.sha, &renewed.at), (&passed.sha, &passed.at));
    let observed = |record: &PassRecord| record.trace.clone().expect("a trace").observations;
    let source = Observation::Read("src/b.rs".to_string());
    let (now, before) = (observed(renewed), observed(&passed));
    assert!(before.contains_key(&source));
    assert_ne!(now.get(&source), before.get(&source));

    // The program that `starts` started does not use `a`.
    project.write("src/a.rs", &returns(2));
    let (ran, report) = project.run(&args());
    assert_eq!(ran, ["a_test"], "{}", report.human);
    assert_eq!(report.data["same_program"], json!([B_TEST, STARTS]));

    // Nothing is left to run when every program is the same.
    let lib = "pub mod a;\npub mod b;\n";
    project.write("src/lib.rs", &format!("{lib}\n// A comment.\n"));
    assert_eq!(project.selected(), each(&all, "changed: src/lib.rs"));
    let (ran, report) = project.run(&args());
    assert!(ran.is_empty(), "{ran:?}");
    assert!(
        report.human.contains("Nothing to run: all 3 test units"),
        "{}",
        report.human
    );
    assert_eq!(project.selected(), BTreeMap::new());

    // `--all` runs them all the same.
    project.write("src/lib.rs", lib);
    let (ran, report) = project.run(&all_args());
    assert_eq!(ran, ["a_test", "b_test", "starts"], "{}", report.human);
    assert_eq!(report.data["same_program"], json!([]));
}

#[test]
fn a_test_runs_when_something_it_observed_changed_too() {
    let project = DemoProject::new();
    project.run(&args());
    // A file it read, a folder it listed, a path it looked for.
    for (value, path) in (2..).zip(["data/a.txt", "data/b.txt", "later.txt"]) {
        project.write("src/b.rs", &returns(value));
        project.write(path, "2\n");
        let (ran, report) = project.run(&args());
        assert_eq!(ran, ["a_test", "b_test", "starts"], "{path}");
        assert_eq!(report.data["same_program"], json!([]), "{path}");
        assert_eq!(project.selected(), BTreeMap::new(), "{path}");
    }
    project.write("src/b.rs", &returns(1));
    let (ran, _) = project.run(&args());
    assert_eq!(ran, ["b_test", "starts"]);
}

#[test]
fn a_changed_variable_or_a_global_file_runs_a_test_with_the_same_program() {
    let project = DemoProject::new();
    project.run(&args());
    // A test program gets the variables of cargo's settings when it starts.
    project.write(".cargo/config.toml", "[env]\nDEMO = \"1\"\n");
    let (ran, report) = project.run(&args());
    assert_eq!(ran, ["a_test", "b_test", "starts"], "{}", report.human);
    project.write(".cargo/config.toml", "# A comment.\n[env]\nDEMO = \"1\"\n");
    let (ran, report) = project.run(&args());
    assert!(ran.is_empty(), "{}", report.human);

    // The owner wants every test to run when such a file changes.
    project.write(
        "phase.toml",
        &format!("{PHASE_TOML}global = [\"src/b.rs\"]\n"),
    );
    project.run(&all_args());
    project.write("src/b.rs", &returns(2));
    let (ran, report) = project.run(&args());
    assert_eq!(ran, ["a_test", "b_test", "starts"], "{}", report.human);
}

#[test]
fn a_record_without_a_program_runs_once() {
    let project = DemoProject::new();
    // One test after the other.
    project.write("phase.toml", &PHASE_TOML.replace("jobs = 2", "jobs = 1"));
    project.run(&args());
    let path = PassStore::path_in(&project.repo.phase_dir());
    let text = fs::read_to_string(&path).expect("read store");
    let mut store: Value = serde_json::from_str(&text).expect("parse store");
    for record in store["units"].as_object_mut().expect("units").values_mut() {
        let record = record.as_object_mut().expect("record");
        assert!(record.remove("program").is_some());
    }
    fs::write(&path, store.to_string()).expect("write store");

    // An older phase wrote it. Nothing changed, so nothing runs for that alone.
    assert_eq!(project.selected(), BTreeMap::new());
    for (value, expected) in [
        (2, vec!["a_test", "b_test", "starts"]),
        (3, vec!["b_test", "starts"]),
    ] {
        project.write("src/b.rs", &returns(value));
        assert_eq!(project.run(&args()).0, expected);
    }
}

#[test]
fn an_audit_runs_a_test_with_the_same_program_and_reports_it_as_missed() {
    let project = DemoProject::new();
    project.run(&args());
    project.write("src/b.rs", &returns(2));
    let (ran, report) = project.run(&audit());
    assert_eq!(ran, ["a_test", "b_test", "starts"], "{}", report.human);
    let line = "audit: no failing unit was outside the selection (2 selected, 1 skipped)";
    assert!(report.human.contains(line), "{}", report.human);
    assert_eq!(report.data["same_program"], json!([A_TEST]));
    assert_eq!(listed(&report, "skipped"), json!([A_TEST]));

    // Both fail now, and the selection would have skipped only one of them.
    project.write("src/b.rs", &returns(3));
    let state = TracerState {
        seen: Vec::new(),
        failing: vec!["a_test", "b_test"],
        commands: Mutex::default(),
    };
    let tracer = ProgramTracer(Arc::new(state));
    let report = project.run_with(&audit(), &tracer.factory(), &["a_test", "b_test"]);
    assert_eq!(report.data["missed"], json!([A_TEST]), "{}", report.human);
    assert_eq!(report.data["failed_selected"], json!([B_TEST]));
    let line = format!("MISSED {A_TEST}");
    assert!(
        report.human.lines().any(|it| it == line),
        "{}",
        report.human
    );

    // A failed test always runs.
    let (ran, report) = project.run(&args());
    assert_eq!(ran, ["a_test", "b_test"], "{}", report.human);
}

// ------------------------------------------- the real tracer

#[cfg(windows)]
#[test]
fn with_the_real_tracer_only_the_tests_with_another_program_run() {
    use phase::select::trace_windows::WindowsTracer;

    let project = DemoProject::new();
    let phase_dir = project.repo.phase_dir();
    let tracer = move || Box::new(WindowsTracer::in_dir(&phase_dir)) as Box<dyn Tracer>;
    if let Err(reason) = tracer().check() {
        eprintln!("skipping: no tracer ({reason})");
        return;
    }
    let run = || {
        let report = project.run_with(&args(), &tracer, &[]);
        assert!(report.failed.is_none(), "{}", report.human);
        let results = report.data["results"].as_array().expect("results").iter();
        let ran = results.map(|result| result["id"].as_str().expect("id").to_string());
        let mut ran: Vec<String> = ran.collect();
        ran.sort();
        (ran, report)
    };
    assert_eq!(run().0, [A_TEST, B_TEST, STARTS]);

    project.write("src/b.rs", &returns(2));
    let (ran, report) = run();
    assert_eq!(ran, [B_TEST, STARTS], "{}", report.human);
    project.write("src/a.rs", &returns(2));
    let (ran, report) = run();
    assert_eq!(ran, [A_TEST], "{}", report.human);

    // The test reads this file, its program does not hold it.
    project.write("src/b.rs", &returns(3));
    project.write("data/a.txt", "2\n");
    assert_eq!(run().0, [A_TEST, B_TEST, STARTS]);
    assert_eq!(run().0, [""; 0]);
}
