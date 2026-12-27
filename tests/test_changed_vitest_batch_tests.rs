//! Shared Vitest calls of `phase test-changed` (T-364, DEC-084): the selected
//! files of a project run in one traced call, and each has its own record.

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;

use phase::cli::TestChangedArgs;
use phase::cmd::test_changed::run_with_runners;
use phase::cmd::{Ctx, Report};
use phase::error::PhaseError;
use phase::runner::{RunOptions, RunOutcome, run_shell};
use phase::select::js_run::MAX_COMMAND_CHARS;
use phase::select::store::PassStore;
use phase::select::trace::{Observation, SplitTrace, TraceLog, Tracer};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use support1::*;
use support2::*;
use support3::*;
use tempfile::TempDir;

const SHARED: &str = "vitest_batch = true\njobs = 4";
const THREADS: &str = "the pool is threads, not forks";
const NONE: [&str; 0] = [];

type Traced = Result<(RunOutcome, TraceLog), PhaseError>;
type Split = Result<(RunOutcome, SplitTrace), PhaseError>;

/// A [`FakeTracer`] that can also run a shared Vitest call: it writes what the
/// reporter of phase would write and splits the trace by worker process. Of what
/// a test file reads, the `.js` files are the sources it imports.
#[derive(Clone)]
struct VitestTracer {
    fake: FakeTracer,
    /// The test files that Vitest runs in threads.
    threads: BTreeSet<String>,
    /// Whether the reporter of phase writes its file.
    reports: bool,
    /// Whether a shared call ran at the same time as anything else.
    overlapped: Arc<AtomicBool>,
}

impl VitestTracer {
    fn new(state: FakeState) -> Self {
        Self {
            fake: FakeTracer::new(state),
            threads: BTreeSet::new(),
            reports: true,
            overlapped: Arc::default(),
        }
    }

    /// The names of the test files of each call, such as `a b`. The first
    /// `in_order` calls keep their order, the others are sorted.
    fn calls(&self, in_order: usize) -> Vec<String> {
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

fn js_test(name: &str) -> String {
    format!("src/{name}.test.js")
}

fn js_tests(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| js_test(name)).collect()
}

fn js_ids(names: &[&str]) -> Vec<String> {
    let id = |name: &&str| format!("js:src/{name}.test.js");
    names.iter().map(id).collect()
}

/// A Vitest project with the test files `names`. `select` ends its
/// `[test_select]`.
fn vitest_project(names: &[&str], select: &str) -> ListProject {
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
fn uses(name: &str) -> Vec<String> {
    let mut files = vec![format!("src/{name}.js"), format!("data/{name}.json")];
    if ["a", "b"].contains(&name) {
        files.push("src/shared.js".to_string());
    }
    files
}

fn state(project: &ListProject, names: &[&str]) -> FakeState {
    let reads = names.iter().map(|name| (js_test(name), uses(name)));
    FakeState {
        root: project.repo.root().to_path_buf(),
        reads: reads.collect(),
        shared_reads: strings(&["vitest.config.js"]),
        ..FakeState::default()
    }
}

fn run(project: &ListProject, args: &TestChangedArgs, tracer: &VitestTracer) -> Report {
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
fn passes(project: &ListProject, args: &TestChangedArgs, tracer: &VitestTracer) -> Report {
    let report = run(project, args, tracer);
    assert!(report.failed.is_none(), "{}", report.human);
    report
}

/// The ids that a dry run selects.
fn selected(project: &ListProject, tracer: &VitestTracer) -> Vec<String> {
    ids(&run(project, &dry_run(), tracer), "selected")
}

/// The ids of the files that are marked to run one at a time.
fn serial(project: &ListProject) -> Vec<String> {
    let store = PassStore::load(&project.repo.phase_dir()).expect("load store");
    store.serial().iter().cloned().collect()
}

/// Checks that the record of each test file has what the file uses, no file of
/// another one, and that nothing is left to run.
fn assert_recorded(project: &ListProject, tracer: &VitestTracer, names: &[&str]) {
    let store = PassStore::load(&project.repo.phase_dir()).expect("load store");
    for name in names {
        let record = store.get(&js_ids(&[name])[0]).expect("a pass record");
        let traced = record.trace.as_ref().expect("a traced pass");
        assert_eq!(traced.untraceable, None, "{name}");
        let read = traced.observations.keys().filter_map(|one| match one {
            Observation::Read(path) => Some(path.clone()),
            _ => None,
        });
        let mut expected = uses(name);
        expected.extend([js_test(name), "vitest.config.js".to_string()]);
        expected.sort();
        assert_eq!(read.collect::<Vec<_>>(), expected, "{name}");
    }
    assert_eq!(selected(project, tracer), NONE);
}

#[test]
fn vitest_files_share_one_call_and_each_has_its_own_record() {
    let names = ["a", "b", "c"];
    let project = vitest_project(&names, SHARED);
    let tracer = VitestTracer::new(state(&project, &names));

    let first = passes(&project, &args(), &tracer);
    assert!(first.data["warning"].is_null(), "{}", first.data);
    assert_eq!(tracer.calls(1), ["a b c"]);
    assert_eq!(ids(&first, "results"), js_ids(&names));
    assert_recorded(&project, &tracer, &names);

    // Two files use the first one, `c` the second, and `b` reads the last one.
    for (path, users) in [
        ("src/shared.js", &["a", "b"][..]),
        ("src/c.js", &["c"]),
        ("data/b.json", &["b"]),
    ] {
        project.write(path, "// changed\n");
        assert_eq!(selected(&project, &tracer), js_ids(users), "{path}");
        passes(&project, &args(), &tracer);
        assert_eq!(selected(&project, &tracer), NONE);
    }
    assert_eq!(tracer.calls(4), ["a b c", "a b", "c", "b"]);

    // The config belongs to every file, and so does a path that was missing.
    project.write("vitest.config.js", "export default {};\n");
    assert_eq!(selected(&project, &tracer), js_ids(&names));
    run(&project, &args(), &tracer);
    assert_eq!(tracer.calls(5)[4], "a b c");
    project.write("src/a.ts", "export const value = 1;\n");
    assert_eq!(selected(&project, &tracer), js_ids(&names));
}

#[test]
fn files_in_threads_run_side_by_side_in_calls_of_their_own() {
    let names = ["a", "b", "c", "d"];
    let project = vitest_project(&names, SHARED);
    let mut tracer = VitestTracer::new(FakeState {
        meet_first: 2,
        ..state(&project, &names)
    });
    tracer.threads = js_tests(&["a", "b"]);

    let report = passes(&project, &args(), &tracer);
    assert_eq!(tracer.calls(1), ["a b c d", "a", "b"]);
    let warning = format!("warning: 2 Vitest files run in calls of their own: {THREADS}");
    assert_eq!(report.data["warning"], json!(warning));
    assert!(!tracer.overlapped.load(Ordering::SeqCst));
    assert_recorded(&project, &tracer, &names);
    assert_eq!(serial(&project), NONE);
}

#[test]
fn without_the_file_of_the_reporter_each_file_runs_alone() {
    for jobs in [1, 4] {
        let names = ["a", "b", "c"];
        let project = vitest_project(&names, &format!("vitest_batch = true\njobs = {jobs}"));
        let mut tracer = VitestTracer::new(state(&project, &names));
        tracer.reports = false;

        let report = passes(&project, &args(), &tracer);
        assert_eq!(tracer.calls(1), ["a b c", "a", "b", "c"], "{jobs}");
        let warning = report.data["warning"].as_str().expect("a warning");
        let start = "warning: 3 Vitest files run in calls of their own: the reporter of phase left";
        assert!(warning.starts_with(start), "{warning}");
        assert_eq!(warning.lines().count(), 1, "{warning}");
        assert_recorded(&project, &tracer, &names);
    }
}

#[test]
fn a_file_that_fails_in_the_shared_call_runs_again_alone() {
    let names = ["a", "b", "c"];
    let project = vitest_project(&names, SHARED);
    let tracer = VitestTracer::new(FakeState {
        failing: js_tests(&["b"]),
        ..state(&project, &names)
    });
    let report = run(&project, &args(), &tracer);
    let failure = report.failed.as_deref().expect("the run failed");
    assert!(failure.starts_with("1 test unit(s) failed"), "{failure}");
    assert_eq!(tracer.calls(2), ["a b c", "b"]);
    assert_eq!(selected(&project, &tracer), js_ids(&["b"]));

    // It fails only beside the others: from now on it joins no call.
    let tracer = VitestTracer::new(FakeState {
        fail_when_shared: js_tests(&["b"]),
        ..state(&project, &names)
    });
    passes(&project, &all_args(), &tracer);
    assert_eq!(serial(&project), js_ids(&["b"]));
    run(&project, &all_args(), &tracer);
    assert_eq!(tracer.calls(4), ["a b c", "b", "a c", "b"]);
}

#[test]
fn files_that_write_one_path_stay_out_of_the_shared_call() {
    let names = ["a", "b", "c", "d"];
    let project = vitest_project(&names, SHARED);
    let written = ["a", "b"].map(|name| (js_test(name), strings(&["state/out.json"])));
    let tracer = VitestTracer::new(FakeState {
        written: written.into(),
        ..state(&project, &names)
    });
    for _ in 0..3 {
        passes(&project, &all_args(), &tracer);
        // Also after a run alone, which observes less than the shared call.
        assert_eq!(serial(&project), js_ids(&["a", "b"]));
    }
    let calls = tracer.calls(7);
    assert_eq!(calls, ["a b c d", "c d", "a", "b", "c d", "a", "b"]);
}

#[test]
fn a_long_list_is_several_calls_that_never_run_at_the_same_time() {
    let long = (0..100).map(|number| format!("{number:0>90}"));
    let names: Vec<String> = long.chain(["a".to_string()]).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let project = vitest_project(&names, SHARED);
    let tracer = VitestTracer::new(state(&project, &names));
    passes(&project, &args(), &tracer);
    let calls = tracer.fake.calls();
    assert!(calls.len() > 1, "{}", calls.len());
    let fits = |call: &Call| call.command.len() <= MAX_COMMAND_CHARS;
    assert!(calls.iter().all(fits), "{calls:?}");
    assert_eq!(tracer.calls(0).join(" "), names.join(" "));
    assert!(!tracer.overlapped.load(Ordering::SeqCst));
    assert_eq!(selected(&project, &tracer), NONE);
}

#[test]
fn a_configured_runner_gets_one_file_per_call_unless_the_batch_is_on() {
    for select in ["jobs = 1", "vitest_batch = false\njobs = 1"] {
        let names = ["a", "b", "c"];
        let project = vitest_project(&names, select);
        let tracer = VitestTracer::new(state(&project, &names));
        passes(&project, &args(), &tracer);
        assert_eq!(tracer.calls(3), names, "{select}");
    }
}

#[test]
#[ignore = "needs npm and the network and takes some minutes; run it by hand"]
fn real_vitest_files_share_one_call_and_a_source_selects_only_its_tests() {
    // Vitest 4 does not name the worker of a file.
    ["^5.0.0", "^4.0.0"].into_iter().for_each(check_real_vitest);
}

fn check_real_vitest(version: &str) {
    let (work, tools) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let app = work.path();
    // The global setup runs once for each call.
    let log = tools.path().join("calls.txt");
    let setup = format!(
        "import {{ appendFileSync }} from 'node:fs';\n\
         export default () => appendFileSync({:?}, 'call\\n');\n",
        log.to_string_lossy()
    );
    let package = json!({ "type": "module", "devDependencies": { "vitest": version } });
    let shared = "import { expect, test } from 'vitest';\nimport { value } from './shared.js';\n\
                  test('shared', () => expect(value).toBe(1));\n";
    let computed = "import { expect, test } from 'vitest';\n\
                    const name = ['.', 'computed.js'].join('/');\n\
                    test('computed', async () => expect((await import(name)).value).toBe(1));\n";
    let data = "import { readFileSync } from 'node:fs';\nimport { expect, test } from 'vitest';\n\
                test('data', () => expect(readFileSync('data.txt', 'utf8')).toContain('data'));\n";
    let config = "export default { test: { globalSetup: './setup.js' } };\n";
    for (path, text) in [
        ("package.json", package.to_string().as_str()),
        (".gitignore", "node_modules/\n"),
        ("phase.toml", "live_check_cmd = \"exit 0\"\n"),
        ("vitest.config.js", config),
        ("setup.js", &setup),
        ("shared.js", "export const value = 1;\n"),
        ("computed.js", "export const value = 1;\n"),
        ("data.txt", "data\n"),
        ("a.test.js", shared),
        ("b.test.js", shared),
        ("c.test.js", computed),
        ("d.test.js", data),
    ] {
        write(app, path, text);
    }
    let install = run_shell("npm install", &RunOptions::new().cwd(app)).unwrap();
    assert!(install.success(), "{}{}", install.stdout, install.stderr);
    let user = [("user.email", "test@example.com"), ("user.name", "Test")];
    new_repo(app, &user);
    git(app, &["add", "."]);
    git(app, &["commit", "-m", "initial commit"]);

    let phase = |args: &[&str]| -> Value {
        let done = Command::new(env!("CARGO_BIN_EXE_phase"))
            .arg("--dir")
            .arg(app)
            .args(["--json", "test-changed"])
            .args(args)
            .env("PHASE_QUEUE_DIR", tools.path().join("queue"))
            .env_remove("PHASE_QUEUE_TOKEN")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(done.status.success(), "{version}: {done:?}");
        let report: Value = serde_json::from_slice(&done.stdout).unwrap();
        assert!(report["data"]["warning"].is_null(), "{version}: {report}");
        report
    };
    let selected = || -> Vec<String> {
        let dry = phase(&["--dry-run"]);
        let units = dry["data"]["selected"].as_array().unwrap().iter();
        let name = |unit: &Value| unit["id"].as_str().unwrap().replace("js:", "");
        units.map(name).collect()
    };
    let calls = || fs::read_to_string(&log).unwrap().lines().count();
    let all = ["a.test.js", "b.test.js", "c.test.js", "d.test.js"];

    phase(&[]);
    assert_eq!(calls(), 1, "{version}");
    assert_eq!(selected(), NONE, "{version}");
    for (path, text, users) in [
        ("shared.js", "export const value = 1; //\n", &all[..2]),
        ("computed.js", "export const value = 1; //\n", &all[2..3]),
        ("data.txt", "other data\n", &all[3..]),
    ] {
        let before = calls();
        write(app, path, text);
        assert_eq!(selected(), users, "{version}: {path}");
        phase(&[]);
        assert_eq!(calls(), before + 1, "{version}: {path}");
        assert_eq!(selected(), NONE, "{version}: {path}");
    }
    write(app, "setup.js", &format!("{setup}//\n"));
    assert_eq!(selected(), all, "{version}");
}
