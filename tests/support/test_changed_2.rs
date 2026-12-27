//! Shared helpers of the `test_changed_*` tests.

#![allow(dead_code)]

use super::support1::*;
use phase::cli::TestChangedArgs;
use phase::cmd::test_changed::{TracerFactory, UntracedRunner, run_with_runners, run_with_tracer};
use phase::cmd::{Ctx, Report};
use phase::error::PhaseError;
use phase::git::Repo;
use phase::runner::{RunOptions, RunOutcome, run_shell, start_failure};
use phase::select::store::PassStore;
use phase::select::trace::{SplitTrace, TraceLog, Tracer};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

impl Tracer for FakeTracer {
    fn check(&self) -> Result<(), String> {
        match &self.0.check_error {
            Some(reason) => Err(reason.clone()),
            None => Ok(()),
        }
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

    /// Only a Flutter run is split. The test files and the Dart sources are in
    /// its shared log, as the compiler reads them; everything else belongs to
    /// its test file.
    fn run_split(
        &self,
        command: &str,
        options: &RunOptions,
        log_dir: &Path,
    ) -> Result<(RunOutcome, SplitTrace), PhaseError> {
        let state = &self.0;
        let now = state.active.fetch_add(1, Ordering::SeqCst) + 1;
        state.peak.fetch_max(now, Ordering::SeqCst);
        let cwd = options.cwd.clone().unwrap_or_default();
        let place = state.started.fetch_add(1, Ordering::SeqCst) + 1;
        let meets = place <= state.meet_first;
        let start = Instant::now();
        while meets && state.started.load(Ordering::SeqCst) < state.meet_first {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "only {} of {} runs started together",
                state.started.load(Ordering::SeqCst),
                state.meet_first
            );
            thread::sleep(Duration::from_millis(5));
        }
        let half = state.delay / 2;
        if !half.is_zero() {
            thread::sleep(half);
        }
        let mut concurrent =
            (meets && state.meet_first > 1) || now > 1 || state.active.load(Ordering::SeqCst) > 1;
        if !half.is_zero() {
            thread::sleep(state.delay - half);
        }
        concurrent |= state.active.load(Ordering::SeqCst) > 1;
        state.calls.lock().unwrap().push(Call {
            command: command.to_string(),
            cwd: cwd.clone(),
            log_dir: log_dir.to_path_buf(),
            log_dir_existed: log_dir.is_dir(),
            concurrent,
        });

        let files = Self::test_files(command);
        let shared = files.len() > 1;
        let has = |set: &BTreeSet<String>| files.iter().any(|file| set.contains(file));
        let error = if (shared && state.shared_not_startable) || has(&state.not_startable) {
            Some(start_error())
        } else if has(&state.broken) {
            Some(disk_full())
        } else {
            None
        };
        if let Some(error) = error {
            state.active.fetch_sub(1, Ordering::SeqCst);
            return Err(error);
        }
        let file_failed = |file: &str| {
            state.failing.contains(file)
                || (concurrent && state.fail_when_concurrent.contains(file))
                || (shared && state.fail_when_shared.contains(file))
        };
        let died = shared && state.dies_when_shared;
        let failed = died
            || files.iter().any(|file| file_failed(file))
            || state
                .failing_command
                .as_ref()
                .is_some_and(|text| command.contains(text));
        write_fake_report(command, &files, &file_failed);

        let absolute = |rel: &str| under(&state.root, rel).to_string_lossy().into_owned();
        let mut split = SplitTrace::default();
        split
            .shared
            .opened
            .extend(state.shared_reads.iter().map(|rel| absolute(rel)));
        split
            .shared
            .written
            .extend(state.shared_written.iter().map(|rel| absolute(rel)));
        for file in &files {
            let test_file = under(&cwd, file).to_string_lossy().into_owned();
            split.shared.opened.insert(test_file.clone());
            let mut log = TraceLog::default();
            for read in state.reads.get(file).into_iter().flatten() {
                if read.ends_with(".dart") {
                    split.shared.opened.insert(absolute(read));
                } else {
                    log.opened.insert(absolute(read));
                }
            }
            for read in state.runtime_reads.get(file).into_iter().flatten() {
                log.opened.insert(absolute(read));
            }
            for write_path in state.written.get(file).into_iter().flatten() {
                log.written.insert(absolute(write_path));
            }
            for raw in state.raw_reads.get(file).into_iter().flatten() {
                log.opened.insert(raw.clone());
            }
            for raw in state.raw_written.get(file).into_iter().flatten() {
                log.written.insert(raw.clone());
            }
            for folder in state.listed.get(file).into_iter().flatten() {
                log.listed.insert(absolute(folder));
            }
            for missing in state.absent.get(file).into_iter().flatten() {
                log.absent.insert(absolute(missing));
            }
            if !state.without_process.contains(file) {
                split.files.insert(test_file, log);
            }
        }
        if let Some((text, file)) = &state.creates
            && command.contains(text)
        {
            if !under(&state.root, file).exists() {
                write(&state.root, file, "made by a test\n");
            }
            split.shared.written.insert(absolute(file));
        }
        if let Some(stray) = &state.stray_file {
            split.files.insert(absolute(stray), TraceLog::default());
        }
        if let Some(reason) = &state.split_error {
            let testers =
                (!state.testers_unknown).then(|| TraceLog::merged(split.files.values().cloned()));
            split = SplitTrace::not_split(split.whole(), testers, reason);
        }
        if !command.starts_with("flutter ") {
            split = SplitTrace {
                shared: split.whole(),
                ..SplitTrace::default()
            };
        }
        state.active.fetch_sub(1, Ordering::SeqCst);
        let mut stdout = fake_stdout(command, &files, &file_failed);
        if died {
            stdout = stdout.replace("\"type\":\"done\"", "\"type\":\"lost\"");
        }
        let outcome = RunOutcome {
            exit_code: i32::from(failed),
            stdout,
            stderr: String::new(),
            duration_ms: 10,
            cpu_ms: None,
            peak_memory_bytes: None,
            timed_out: false,
        };
        Ok((outcome, split))
    }
}

/// The real error of a command that is too long for the system.
pub fn start_error() -> PhaseError {
    let error = run_shell(&"x".repeat(200_000), &RunOptions::new()).expect_err("too long");
    assert!(start_failure(&error).is_some(), "{error:?}");
    error
}

pub fn disk_full() -> PhaseError {
    PhaseError::from(std::io::Error::other("the disk is full"))
}

/// What a run of `files` prints: the JSON event stream of `dart test` and
/// `flutter test`, one line for every other command.
pub fn fake_stdout(command: &str, files: &[String], file_failed: &impl Fn(&str) -> bool) -> String {
    if command.starts_with("dart ") || command.starts_with("flutter ") {
        fake_dart_stdout(files, file_failed)
    } else {
        format!("fake run of {}\n", files.join(" "))
    }
}

pub fn write_fake_report(command: &str, files: &[String], file_failed: &impl Fn(&str) -> bool) {
    let args: Vec<String> = command.split_whitespace().map(unquote).collect();
    if let Some(report) = args.iter().find_map(|arg| arg.strip_prefix("--junitxml=")) {
        let cases: String = files
            .iter()
            .map(|file| {
                let class = file.trim_end_matches(".py").replace('/', ".");
                let body = if file_failed(file) {
                    "<failure message=\"boom\">assert False</failure>"
                } else {
                    ""
                };
                format!(
                    "<testcase classname=\"{class}\" name=\"test_it\" file=\"{file}\" line=\"1\" time=\"0.01\">{body}</testcase>"
                )
            })
            .collect();
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><testsuites><testsuite name=\"pytest\">{cases}</testsuite></testsuites>"
        );
        fs::write(report, xml).unwrap();
    } else if let Some(report) = args
        .iter()
        .find_map(|arg| arg.strip_prefix("--outputFile="))
    {
        let suites: Vec<serde_json::Value> = files
            .iter()
            .map(|file| {
                let status = if file_failed(file) {
                    "failed"
                } else {
                    "passed"
                };
                json!({ "name": file, "status": status, "startTime": 1000, "endTime": 1010 })
            })
            .collect();
        fs::write(report, json!({ "testResults": suites }).to_string()).unwrap();
    }
}

pub fn fake_dart_stdout(files: &[String], file_failed: &impl Fn(&str) -> bool) -> String {
    let mut lines = Vec::new();
    let mut all_ok = true;
    for (idx, file) in files.iter().enumerate() {
        let suite_id = idx as i64;
        let test_id = suite_id + 1;
        lines.push(
            json!({ "type": "suite", "suite": { "id": suite_id, "path": file } }).to_string(),
        );
        lines.push(
            json!({
                "type": "testStart",
                "test": { "id": test_id, "suiteID": suite_id, "name": "test_it" },
                "time": 0
            })
            .to_string(),
        );
        let result = if file_failed(file) {
            all_ok = false;
            "failure"
        } else {
            "success"
        };
        lines.push(
            json!({ "type": "testDone", "testID": test_id, "result": result, "time": 10 })
                .to_string(),
        );
    }
    lines.push(json!({ "type": "done", "success": all_ok, "time": 10 }).to_string());
    lines.join("\n")
}

/// A fake untraced runner for testing the retry ladder without invoking pytest.
#[derive(Clone)]
pub struct FakeUntraced {
    pub failing: Arc<BTreeSet<String>>,
    pub calls: Arc<Mutex<Vec<String>>>,
}

impl FakeUntraced {
    pub fn new(failing: &[&str]) -> Self {
        Self {
            failing: Arc::new(failing.iter().map(ToString::to_string).collect()),
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn runner(
        &self,
    ) -> impl Fn(&str, &RunOptions) -> Result<RunOutcome, PhaseError> + Sync + use<> {
        let failing = Arc::clone(&self.failing);
        let calls = Arc::clone(&self.calls);
        move |command: &str, _options: &RunOptions| {
            calls.lock().unwrap().push(command.to_string());
            let files = FakeTracer::test_files(command);
            let file_failed = |file: &str| failing.contains(file);
            let failed = files.iter().any(|file| file_failed(file));
            write_fake_report(command, &files, &file_failed);
            Ok(RunOutcome {
                exit_code: i32::from(failed),
                stdout: fake_stdout(command, &files, &file_failed),
                stderr: String::new(),
                duration_ms: 10,
                cpu_ms: None,
                peak_memory_bytes: None,
                timed_out: false,
            })
        }
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

pub const PY_A: &str = "python:tests/test_a.py";

pub const PY_B: &str = "python:tests/test_b.py";

/// A temporary git repository with a Python project: `src/a.py`, `src/b.py`
/// and one test file for each (`tests/test_<name>.py`), plus the extra test
/// files in `extra`. `phase_toml` is written as `phase.toml` when given.
pub struct PyProject {
    pub dir: TempDir,
    pub repo: Repo,
}

impl PyProject {
    pub fn new(extra: &[&str], phase_toml: Option<&str>) -> Self {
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
            "pyproject.toml",
            "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        );
        write(root, "src/__init__.py", "");
        write(root, "src/a.py", "def value():\n    return 1\n");
        write(root, "src/b.py", "def value():\n    return 1\n");
        for name in ["a", "b"].iter().chain(extra) {
            write(
                root,
                &format!("tests/test_{name}.py"),
                "def test_it():\n    assert True\n",
            );
        }
        if let Some(text) = phase_toml {
            write(root, "phase.toml", text);
        }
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

    /// A fake tracer for this project: `tests/test_a.py` reads `src/a.py`
    /// and `tests/test_b.py` reads `src/b.py`.
    pub fn tracer(&self, failing: &[&str], delay: Duration) -> FakeTracer {
        FakeTracer::new(FakeState {
            root: self.repo.root().to_path_buf(),
            reads: BTreeMap::from([
                ("tests/test_a.py".to_string(), vec!["src/a.py".to_string()]),
                ("tests/test_b.py".to_string(), vec!["src/b.py".to_string()]),
            ]),
            failing: failing.iter().map(ToString::to_string).collect(),
            delay,
            ..FakeState::default()
        })
    }

    pub fn run(
        &self,
        args: &TestChangedArgs,
        tracers: &TracerFactory,
    ) -> Result<Report, PhaseError> {
        run_with_tracer(args, &self.ctx(), tracers)
    }

    pub fn run_with(
        &self,
        args: &TestChangedArgs,
        tracers: &TracerFactory,
        untraced: &UntracedRunner,
    ) -> Result<Report, PhaseError> {
        run_with_runners(args, &self.ctx(), tracers, untraced)
    }

    pub fn store(&self) -> PassStore {
        PassStore::load(&self.repo.phase_dir()).expect("load store")
    }

    pub fn trace_dir(&self) -> PathBuf {
        self.repo.phase_dir().join("test-select").join("trace")
    }
}

/// A Vitest project with one test file that phase knows by its name
/// (`src/a.test.js`) and one that only the config names (`checks/a.js`). Its
/// Vitest is a script that prints the files of [`ListProject::lists`] and writes
/// down every call; the units run in a fake tracer.
pub struct ListProject {
    pub dir: TempDir,
    pub tools: TempDir,
    pub repo: Repo,
}
