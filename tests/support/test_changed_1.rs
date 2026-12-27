//! Shared helpers of the `test_changed_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
pub use new_repo::new_repo;

use phase::cli::TestChangedArgs;
use phase::cmd::test_changed::run_with_tracer;
use phase::cmd::{Ctx, Report};
use phase::error::PhaseError;
use phase::git::Repo;
use phase::select::store::PassStore;
use phase::select::trace::{NoTracer, Tracer};
use phase::state::{JournalEntry, PhaseKind, StateStore};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::TempDir;

pub const A_TEST: &str = "rust:demo:test:a_test";

pub const B_TEST: &str = "rust:demo:test:b_test";

pub const LIB_REST: &str = "rust:demo:lib";

pub const LIB_A: &str = "rust:demo:lib:a::tests";

pub const LIB_B: &str = "rust:demo:lib:b::tests";

pub const DOC: &str = "rust:demo:doc";

pub fn git(dir: &Path, args: &[&str]) {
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

pub fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, content).expect("write file");
}

pub fn module(value: i32) -> String {
    format!(
        "pub fn run() -> i32 {{\n    {value}\n}}\n\n#[cfg(test)]\nmod tests {{\n    use super::*;\n\n    #[test]\n    fn is_positive() {{\n        assert!(run() > 0);\n    }}\n}}\n"
    )
}

/// A temporary git repository with a small Cargo package: modules `a` and
/// `b`, and one integration test for each.
pub struct Project {
    pub dir: TempDir,
    pub repo: Repo,
}

impl Project {
    pub fn new() -> Self {
        let dir = TempDir::new().expect("tempdir");
        let root = dir.path();
        new_repo(
            root,
            &[
                ("user.email", "test@example.com"),
                ("user.name", "Test User"),
            ],
        );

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

    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    pub fn ctx(&self) -> Ctx {
        Ctx {
            json: true,
            dir: self.root().to_path_buf(),
            quiet: true,
        }
    }

    /// Runs without a tracer: every unit runs, untraced.
    pub fn run(&self, args: &TestChangedArgs) -> Result<Report, PhaseError> {
        run_with_tracer(args, &self.ctx(), &no_tracer)
    }

    pub fn run_traced(
        &self,
        args: &TestChangedArgs,
        tracer: &FakeTracer,
    ) -> Result<Report, PhaseError> {
        run_with_tracer(args, &self.ctx(), &tracer.factory())
    }

    pub fn set_phase(&self, phase: PhaseKind) {
        let entry = JournalEntry::new("test", "setup", json!({ "phase": phase }));
        StateStore::from_repo(&self.repo)
            .mutate_locked_with_journal(entry, |state| {
                state.phase = phase;
                Ok(())
            })
            .expect("set state");
    }

    pub fn store_path(&self) -> std::path::PathBuf {
        PassStore::path_in(&self.repo.phase_dir())
    }
}

pub fn ids(report: &Report, key: &str) -> Vec<String> {
    report.data[key]
        .as_array()
        .unwrap_or_else(|| panic!("data.{key} is not an array: {}", report.data))
        .iter()
        .map(|item| item["id"].as_str().expect("unit id").to_string())
        .collect()
}

pub fn reason_of(report: &Report, key: &str, id: &str) -> String {
    report.data[key]
        .as_array()
        .expect("array")
        .iter()
        .find(|item| item["id"] == id)
        .and_then(|item| item["reason"].as_str())
        .unwrap_or_else(|| panic!("no unit {id} in data.{key}: {}", report.data))
        .to_string()
}

pub fn args() -> TestChangedArgs {
    TestChangedArgs::default()
}

pub fn dry_run() -> TestChangedArgs {
    TestChangedArgs {
        dry_run: true,
        ..TestChangedArgs::default()
    }
}

pub fn explain(paths: &[&str]) -> TestChangedArgs {
    TestChangedArgs {
        explain: paths.iter().map(ToString::to_string).collect(),
        ..TestChangedArgs::default()
    }
}

pub fn all_units() -> [&'static str; 6] {
    [A_TEST, B_TEST, LIB_REST, LIB_A, LIB_B, DOC]
}

pub fn results_passed(report: &Report, id: &str) -> bool {
    report.data["results"]
        .as_array()
        .expect("results")
        .iter()
        .find(|item| item["id"] == id)
        .and_then(|item| item["passed"].as_bool())
        .unwrap_or_else(|| panic!("no result for {id}: {}", report.data))
}

// ---------------------------------------------------------------- traced runs

/// A tracer for [`Project::run`] whose check fails: every unit runs.
pub fn no_tracer() -> Box<dyn Tracer> {
    Box::new(NoTracer)
}

/// One run the fake tracer was asked for.
#[derive(Debug, Clone)]
pub struct Call {
    pub command: String,
    pub cwd: PathBuf,
    pub log_dir: PathBuf,
    pub log_dir_existed: bool,
    /// True when another unit was running at the same time.
    pub concurrent: bool,
}

/// What every copy of one fake tracer shares.
#[derive(Default)]
pub struct FakeState {
    /// The work tree root the trace paths are made absolute against.
    pub root: PathBuf,
    /// The error of the check, `None` when the check passes.
    pub check_error: Option<String>,
    /// Test file (repository-relative) -> other repository files it reads.
    pub reads: BTreeMap<String, Vec<String>>,
    /// Test file -> repository files its own process reads while it runs, also
    /// Dart sources.
    pub runtime_reads: BTreeMap<String, Vec<String>>,
    /// Test file -> repository paths it writes.
    pub written: BTreeMap<String, Vec<String>>,
    /// Test file -> raw absolute paths it reads (e.g. under temp dir).
    pub raw_reads: BTreeMap<String, Vec<String>>,
    /// Test file -> raw absolute paths it writes (e.g. under temp dir).
    pub raw_written: BTreeMap<String, Vec<String>>,
    /// Test file -> repository folders it lists.
    pub listed: BTreeMap<String, Vec<String>>,
    /// Test file -> repository paths it looks up that do not exist.
    pub absent: BTreeMap<String, Vec<String>>,
    /// Test files whose run fails.
    pub failing: BTreeSet<String>,
    /// A command that holds this text fails.
    pub failing_command: Option<String>,
    /// A command that holds the text writes this repository file, for real when
    /// it does not exist.
    pub creates: Option<(String, String)>,
    /// Test files whose command cannot be started, alone or in a call.
    pub not_startable: BTreeSet<String>,
    /// A call with several test files cannot be started.
    pub shared_not_startable: bool,
    /// Test files whose run ends with another error, as when the disk is full.
    pub broken: BTreeSet<String>,
    /// Test files whose run fails only when another unit runs concurrently.
    pub fail_when_concurrent: BTreeSet<String>,
    /// Test files that fail only in a call with other test files.
    pub fail_when_shared: BTreeSet<String>,
    /// Test files without a process of their own: they do not compile when
    /// they are in `failing` too, else they are skipped as a whole.
    pub without_process: BTreeSet<String>,
    /// Repository paths the tool and the compiler read in every call.
    pub shared_reads: Vec<String>,
    /// Repository paths the tool writes in every call.
    pub shared_written: Vec<String>,
    /// A call with several test files ends before it is done.
    pub dies_when_shared: bool,
    /// Why no call can be split by test file.
    pub split_error: Option<String>,
    /// With `split_error`: the tracer does not know the test programs either.
    pub testers_unknown: bool,
    /// A test file that a process of every call ran, although no call names it.
    pub stray_file: Option<String>,
    /// How long each run takes.
    pub delay: Duration,
    /// This many first runs wait for each other, so they overlap for certain,
    /// however slowly a busy PC starts them.
    pub meet_first: usize,
    pub started: AtomicUsize,
    pub calls: Mutex<Vec<Call>>,
    pub active: AtomicUsize,
    pub peak: AtomicUsize,
}

/// A tracer that runs nothing: it writes the pytest JUnit or Vitest JSON
/// report the command asks for and returns a fixed trace log (the test file
/// and the files listed in `reads`).
#[derive(Clone)]
pub struct FakeTracer(pub Arc<FakeState>);

impl FakeTracer {
    pub fn new(state: FakeState) -> Self {
        Self(Arc::new(state))
    }

    pub fn factory(&self) -> impl Fn() -> Box<dyn Tracer> + Sync + use<> {
        let tracer = self.clone();
        move || Box::new(tracer.clone()) as Box<dyn Tracer>
    }

    pub fn calls(&self) -> Vec<Call> {
        self.0.calls.lock().unwrap().clone()
    }

    pub fn peak(&self) -> usize {
        self.0.peak.load(Ordering::SeqCst)
    }

    /// The test files of one command (the arguments ending in a test file
    /// extension), as written in the command.
    pub fn test_files(command: &str) -> Vec<String> {
        command
            .split_whitespace()
            .map(unquote)
            .filter(|arg| arg.ends_with(".py") || arg.ends_with(".js") || arg.ends_with(".dart"))
            .collect()
    }
}

pub fn unquote(arg: &str) -> String {
    arg.trim_matches('"').trim_matches('\'').to_string()
}

/// `root` joined with the `/`-separated relative path `rel`.
pub fn under(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}
