//! A fake Vitest for the `test_changed_vitest_*` tests.

#![allow(dead_code)]

use super::support1::*;
use super::support2::*;
use super::support3::*;
use phase::cli::TestChangedArgs;
use phase::cmd::test_changed::run_with_runners;
use phase::cmd::{Ctx, Report};
use phase::error::PhaseError;
use phase::runner::{RunOptions, RunOutcome, run_shell};
use phase::select::store::PassStore;
use phase::select::trace::{SplitTrace, TraceLog, Tracer};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub const SHARED: &str = "vitest_batch = true\njobs = 4";
pub const THREADS: &str = "the pool is threads, not forks";
pub const NONE: [&str; 0] = [];

pub type Traced = Result<(RunOutcome, TraceLog), PhaseError>;
pub type Split = Result<(RunOutcome, SplitTrace), PhaseError>;

/// A [`FakeTracer`] that can also run a shared Vitest call: it writes what the
/// reporter of phase would write and splits the trace by worker process. Of what
/// a test file reads, the `.js` files are the sources it imports.
#[derive(Clone)]
pub struct VitestTracer {
    pub fake: FakeTracer,
    /// The test files that Vitest runs in threads.
    pub threads: BTreeSet<String>,
    /// Whether the reporter of phase writes its file.
    pub reports: bool,
    /// Whether a shared call ran at the same time as anything else.
    pub overlapped: Arc<AtomicBool>,
}

impl VitestTracer {
    pub fn new(state: FakeState) -> Self {
        Self {
            fake: FakeTracer::new(state),
            threads: BTreeSet::new(),
            reports: true,
            overlapped: Arc::default(),
        }
    }

    /// The names of the test files of each call, such as `a b`. The first
    /// `in_order` calls keep their order, the others are sorted.
    pub fn calls(&self, in_order: usize) -> Vec<String> {
        let calls = self.fake.calls();
        let files = |call: &Call| FakeTracer::test_files(&call.command).join(" ");
        let names = |files: String| files.replace("src/", "").replace(".test.js", "");
        let mut calls: Vec<String> = calls.iter().map(files).map(names).collect();
        calls[in_order..].sort();
        calls
    }
}

impl Tracer for VitestTracer {
    fn check(&self) -> Result<(), String> {
        self.fake.check()
    }

    fn run(&self, command: &str, options: &RunOptions, log_dir: &Path) -> Traced {
        self.fake.run(command, options, log_dir)
    }

    fn run_split(&self, command: &str, options: &RunOptions, log_dir: &Path) -> Split {
        self.fake.run_split(command, options, log_dir)
    }

    fn run_split_by_worker(&self, command: &str, options: &RunOptions, log_dir: &Path) -> Split {
        let state = &self.fake.0;
        let was_busy = state.active.fetch_add(1, Ordering::SeqCst) > 0;
        state.calls.lock().unwrap().push(Call {
            command: command.to_string(),
            cwd: options.cwd.clone().unwrap_or_default(),
            log_dir: log_dir.to_path_buf(),
            log_dir_existed: log_dir.is_dir(),
            concurrent: was_busy,
        });
        let argument = |start: &str| -> PathBuf {
            let arguments = command.split_whitespace().map(unquote);
            let mut found = arguments.filter_map(|one| one.strip_prefix(start).map(PathBuf::from));
            found.next_back().unwrap()
        };
        let reporter = fs::read_to_string(argument("--reporter=")).unwrap();
        assert!(reporter.contains("onTestRunEnd"), "{reporter}");

        let files = FakeTracer::test_files(command);
        let in_threads = |file: &String| self.threads.contains(file);
        let (alone, ran): (Vec<_>, Vec<_>) = files.into_iter().partition(in_threads);
        let is_failed =
            |file: &str| state.failing.contains(file) || state.fail_when_shared.contains(file);
        write_fake_report(command, &ran, &is_failed);

        let absolute = |rel: &str| under(&state.root, rel).to_string_lossy().into_owned();
        let reads = |file: &String| state.reads.get(file).into_iter().flatten();
        let imports = |file: &String| -> Vec<&String> {
            reads(file).filter(|read| read.ends_with(".js")).collect()
        };
        let modules: BTreeSet<&String> = ran.iter().chain(ran.iter().flat_map(imports)).collect();
        let number = |file: &String| modules.iter().position(|module| *module == file).unwrap();
        let copy = |file: &String| {
            let copy = log_dir.join(format!("run/ssr/{}", number(file)));
            copy.to_string_lossy().into_owned()
        };
        let mut split = SplitTrace::default();
        let shared = modules.iter().copied().chain(&state.shared_reads);
        split.shared.opened = shared.map(|file| absolute(file)).collect();
        let mut tests = Vec::new();
        for (index, file) in ran.iter().enumerate() {
            let mut log = TraceLog::default();
            let copies = imports(file).into_iter().chain([file]);
            log.opened.extend(copies.map(copy));
            let data = reads(file).filter(|read| !read.ends_with(".js"));
            log.opened.extend(data.map(|read| absolute(read)));
            let written = state.written.get(file).into_iter().flatten();
            log.written.extend(written.map(|path| absolute(path)));
            split.files.insert((index + 1).to_string(), log);
            // Vitest looks for other endings while it resolves an import.
            let missing = file.replace(".test.js", ".ts");
            split.shared.absent.insert(absolute(&missing));
            let modules = [number(file)];
            tests.push(json!({ "file": absolute(file), "worker": index + 1, "modules": modules }));
        }
        let module = |file: &&String| {
            let imports: Vec<usize> = imports(file).into_iter().map(number).collect();
            json!([absolute(file), copy(file), imports])
        };
        let modules: Vec<Value> = modules.iter().map(module).collect();
        let reason = |file: &String| json!([absolute(file), THREADS]);
        let alone: Vec<Value> = alone.iter().map(reason).collect();
        if self.reports {
            let report = json!({
                "end": "passed", "errors": 0, "alone": alone, "tests": tests, "modules": modules,
                "config": [absolute("vitest.config.js")],
            });
            let path = argument("--outputFile=").with_file_name("vitest-files.json");
            fs::write(path, report.to_string()).unwrap();
        }
        let is_failed = ran.is_empty() || ran.iter().any(|file| is_failed(file));
        let outcome = run_shell(&format!("exit {}", i32::from(is_failed)), options)?;
        let busy = state.active.fetch_sub(1, Ordering::SeqCst) > 1 || was_busy;
        self.overlapped.fetch_or(busy, Ordering::SeqCst);
        Ok((outcome, split))
    }
}

pub fn js_test(name: &str) -> String {
    format!("src/{name}.test.js")
}

pub fn js_tests(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| js_test(name)).collect()
}

pub fn js_ids(names: &[&str]) -> Vec<String> {
    let id = |name: &&str| format!("js:src/{name}.test.js");
    names.iter().map(id).collect()
}

/// A Vitest project with the test files `names`. `select` ends its
/// `[test_select]`.
pub fn vitest_project(names: &[&str], select: &str) -> ListProject {
    let project = ListProject::new();
    for name in names {
        project.write(&format!("src/{name}.js"), "export const value = 1;\n");
        project.write(&js_test(name), &format!("import './{name}.js';\n"));
        project.write(&format!("data/{name}.json"), "{}\n");
    }
    project.write("src/shared.js", "export const value = 1;\n");
    let files: Vec<String> = names.iter().map(|name| js_test(name)).collect();
    project.lists(&files.iter().map(String::as_str).collect::<Vec<_>>());
    let config = fs::read_to_string(project.dir.path().join("phase.toml")).unwrap();
    project.write("phase.toml", &format!("{config}{select}\n"));
    project
}

/// The files that a test file uses: its source, its data file, and for `a` and
/// `b` also `src/shared.js`.
pub fn uses(name: &str) -> Vec<String> {
    let mut files = vec![format!("src/{name}.js"), format!("data/{name}.json")];
    if ["a", "b"].contains(&name) {
        files.push("src/shared.js".to_string());
    }
    files
}

pub fn state(project: &ListProject, names: &[&str]) -> FakeState {
    let reads = names.iter().map(|name| (js_test(name), uses(name)));
    FakeState {
        root: project.repo.root().to_path_buf(),
        reads: reads.collect(),
        shared_reads: strings(&["vitest.config.js"]),
        ..FakeState::default()
    }
}

pub fn run(project: &ListProject, args: &TestChangedArgs, tracer: &VitestTracer) -> Report {
    let ctx = Ctx {
        json: true,
        dir: project.dir.path().to_path_buf(),
        quiet: true,
    };
    let failing = tracer.fake.0.failing.iter().map(String::as_str);
    let untraced = FakeUntraced::new(&failing.collect::<Vec<_>>());
    let tracer = tracer.clone();
    let tracers = move || Box::new(tracer.clone()) as Box<dyn Tracer>;
    run_with_runners(args, &ctx, &tracers, &untraced.runner()).expect("run")
}

/// A run in which every file passes.
pub fn passes(project: &ListProject, args: &TestChangedArgs, tracer: &VitestTracer) -> Report {
    let report = run(project, args, tracer);
    assert!(report.failed.is_none(), "{}", report.human);
    report
}

/// The ids that a dry run selects.
pub fn selected(project: &ListProject, tracer: &VitestTracer) -> Vec<String> {
    ids(&run(project, &dry_run(), tracer), "selected")
}

/// The ids of the files that are marked to run one at a time.
pub fn serial(project: &ListProject) -> Vec<String> {
    let store = PassStore::load(&project.repo.phase_dir()).expect("load store");
    store.serial().iter().cloned().collect()
}
