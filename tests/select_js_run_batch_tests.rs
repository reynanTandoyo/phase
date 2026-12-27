//! One Vitest call for several test files (T-364, DEC-084): how the JS runner
//! builds it, and how it splits it by test file.

#[path = "support/select_js_run.rs"]
mod support;

use phase::runner::{Echo, RunOutcome};
use phase::select::js::NODE_KIND;
use phase::select::js_run::{JsRunner, MAX_COMMAND_CHARS};
use phase::select::trace::{SplitTrace, TraceLog};
use phase::select::{Project, SharedSplit, Stack, StackRunner, TestUnit, UnitCommand};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::{MAIN_SEPARATOR_STR, Path};
use support::*;
use tempfile::TempDir;

const NAMES: [&str; 3] = ["a", "b", "c"];

/// The files that Vitest loads, each with the numbers of those it imports.
const MODULES: [(&str, &[usize]); 8] = [
    ("src/a.test.js", &[3, 4]),
    ("src/b.test.js", &[4]),
    ("src/c.test.js", &[]),
    ("src/a.js", &[]),
    ("src/shared.js", &[5]),
    ("src/deep.js", &[]),
    // `c` imports it by a name that it computes, which Vitest does not list.
    ("src/computed.js", &[]),
    ("setup/global.js", &[]),
];

/// The modules whose copy each worker process reads, from worker 1 on.
const WORKERS: [&[usize]; 3] = [&[0, 3, 4, 5], &[1, 4, 5], &[2, 6]];

const ALL_DIVIDED: [&str; 7] = [
    "a.js",
    "a.test.js",
    "b.test.js",
    "c.test.js",
    "computed.js",
    "deep.js",
    "shared.js",
];

fn runner() -> JsRunner {
    JsRunner::new(Some("vitest".to_string())).with_shared_calls(true)
}

fn units(names: &[&str]) -> Vec<TestUnit> {
    let unit = |name: &&str| make_unit("web", &format!("src/{name}.test.js"));
    names.iter().map(unit).collect()
}

fn project(units: &[TestUnit]) -> Project {
    Project {
        dir: "web".to_string(),
        stack: Stack::Js,
        units: units.to_vec(),
        global_files: BTreeSet::new(),
        toolchain: String::new(),
        left_out_targets: Vec::new(),
        workspace_features: Default::default(),
        workspace_features_unknown: None,
    }
}

/// The shared commands for `units` of the project in `web`, each with the
/// number of its units.
fn shared_calls(runner: &JsRunner, root: &Path, units: &[TestUnit]) -> Vec<(String, usize)> {
    let project = project(units);
    let units: Vec<&TestUnit> = units.iter().collect();
    let calls = runner.shared_commands(root, &project, &units).unwrap();
    calls
        .into_iter()
        .map(|call| {
            assert_eq!(call.command.cwd, root.join("web"));
            (call.command.command, call.units.len())
        })
        .collect()
}

/// A Vitest call of the three test files as Vitest, the reporter of phase and
/// the tracer describe it.
struct Call {
    tmp: TempDir,
    /// What the reporter writes; nothing when it is null.
    report: Value,
    trace: SplitTrace,
    /// The test files that fail.
    failing: Vec<&'static str>,
    exit_code: i32,
}

impl Call {
    fn new() -> Self {
        let mut call = Self {
            tmp: TempDir::new().unwrap(),
            report: Value::Null,
            trace: SplitTrace::default(),
            failing: Vec::new(),
            exit_code: 0,
        };
        let modules: Vec<Value> = (0..MODULES.len())
            .map(|number| {
                let (file, imports) = MODULES[number];
                json!([call.path(file), call.copy(number), imports])
            })
            .collect();
        let tests = [0, 1, 2].map(|number| {
            let file = call.path(MODULES[number].0);
            json!({ "file": file, "worker": number + 1, "modules": [number] })
        });
        call.report = json!({
            "end": "passed", "errors": 0, "alone": [], "tests": tests, "modules": modules,
            "config": [call.path("vitest.config.js")],
        });
        for (index, copies) in WORKERS.iter().enumerate() {
            call.add_worker(&(index + 1).to_string(), copies);
        }
        let sources = MODULES.iter().map(|(file, _)| call.path(file));
        call.trace.shared.opened = sources.collect();
        call
    }

    /// `rel` in the project as Vitest writes it.
    fn path(&self, rel: &str) -> String {
        let root = self.tmp.path().to_string_lossy().replace('\\', "/");
        format!("{root}/web/{rel}")
    }

    fn copy(&self, number: usize) -> String {
        self.path(&format!("../tmp/run/ssr/copy{number}"))
    }

    /// Worker process `number` reads the copies of `modules` and a file of its own.
    fn add_worker(&mut self, number: &str, modules: &[usize]) {
        let copies = modules.iter().map(|&module| {
            // The tracer names the folders in its own way.
            let copy = self.copy(module);
            let name = copy.rsplit_once("/tmp/").unwrap().1;
            format!("X:/other/{name}").replace('/', MAIN_SEPARATOR_STR)
        });
        let opened = copies.chain([self.path(&format!("data/{number}.json"))]);
        let log = TraceLog {
            opened: opened.collect(),
            ..TraceLog::default()
        };
        self.trace.files.insert(number.to_string(), log);
    }

    fn split(&self) -> SharedSplit {
        let dir = self.tmp.path().join("call");
        fs::create_dir_all(&dir).unwrap();
        let mut command = UnitCommand {
            command: "vitest run".to_string(),
            cwd: self.tmp.path().join("web"),
            report: None,
            env: Vec::new(),
        };
        let runner = runner();
        runner.shared_files(&mut command, &dir);
        let left_out = self.report["alone"].to_string();
        let suites: Vec<Value> = NAMES
            .iter()
            .map(|name| (name, self.path(&format!("src/{name}.test.js"))))
            .filter(|(_, file)| !left_out.contains(file.as_str()))
            .map(|(name, file)| {
                let failed = self.failing.contains(name);
                let status = if failed { "failed" } else { "passed" };
                json!({ "name": file, "status": status, "startTime": 0, "endTime": 500 })
            })
            .collect();
        let results = json!({ "testResults": suites }).to_string();
        fs::write(dir.join("js.json"), results).unwrap();
        if !self.report.is_null() {
            fs::write(dir.join("vitest-files.json"), self.report.to_string()).unwrap();
        }
        let outcome = RunOutcome {
            exit_code: self.exit_code,
            stdout: String::new(),
            stderr: String::new(),
            duration_ms: 1500,
            cpu_ms: None,
            peak_memory_bytes: None,
            timed_out: false,
        };
        let units = units(&NAMES);
        let units: Vec<&TestUnit> = units.iter().collect();
        let trace = self.trace.clone();
        runner.split_shared(&units, &command, &outcome, trace, Echo::Silent)
    }

    /// Checks that no file of the call has a result because of `reason`.
    fn assert_all_alone(&self, reason: &str) {
        let split = self.split();
        assert!(split.passed.is_empty(), "{reason}: {:?}", split.passed);
        assert!(split.failed.is_empty(), "{reason}: {:?}", split.failed);
        assert_eq!(split.alone.len(), 3, "{reason}: {:?}", split.alone);
        for why in split.alone.values() {
            assert!(why.contains(reason), "{why} instead of {reason}");
        }
    }
}

fn id(name: &str) -> String {
    format!("js:web/src/{name}.test.js")
}

/// The names of the sources in `files`, sorted.
fn sources(files: &BTreeSet<String>) -> Vec<&str> {
    let mut names: Vec<&str> = files
        .iter()
        .filter(|file| file.ends_with(".js"))
        .filter_map(|file| file.rsplit('/').next())
        .collect();
    names.sort_unstable();
    names
}

fn used<'s>(split: &'s SharedSplit, name: &str) -> Vec<&'s str> {
    sources(&split.passed[&id(name)].used)
}

/// Checks the sources of each file in a call that was split as it should.
fn assert_used(split: &SharedSplit) {
    assert_eq!(split.alone.len() + split.failed.len(), 0, "{split:?}");
    let of_a = ["a.js", "a.test.js", "deep.js", "shared.js"];
    assert_eq!(used(split, "a"), of_a);
    assert_eq!(used(split, "b"), ["b.test.js", "deep.js", "shared.js"]);
    assert_eq!(used(split, "c"), ["c.test.js", "computed.js"]);
}

// ---------------------------------------------------------------- the command

#[test]
fn the_vitest_files_of_a_project_share_one_call() {
    let tmp = TempDir::new().unwrap();
    let calls = shared_calls(&runner(), tmp.path(), &units(&NAMES));
    let command =
        "vitest run src/a.test.js src/b.test.js src/c.test.js --bail=0 --reporter=json".to_string();
    assert_eq!(calls, [(command, 3)]);
}

#[test]
fn only_files_that_vitest_can_run_together_share_a_call() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let count = |runner: &JsRunner, units: &[TestUnit]| shared_calls(runner, root, units).len();
    let all = units(&NAMES);
    assert_eq!(count(&runner(), &all), 1);
    assert_eq!(count(&runner(), &all[..1]), 0);
    assert_eq!(count(&runner().with_shared_calls(false), &all), 0);
    let jest = JsRunner::new(Some("jest".to_string())).with_shared_calls(true);
    assert_eq!(count(&jest, &all), 0);

    // Vitest 3 does not write the copies that show what a worker loaded.
    let package = root.join("web").join("node_modules").join("vitest");
    fs::create_dir_all(&package).unwrap();
    for (version, calls) in [("3.2.4", 0), ("4.0.0", 1), ("5.1.2", 1), ("10.0.0", 1)] {
        let text = json!({ "name": "vitest", "version": version }).to_string();
        fs::write(package.join("package.json"), text).unwrap();
        assert_eq!(count(&runner(), &all), calls, "{version}");
    }
}

#[test]
fn a_file_for_nodes_own_runner_stays_out_and_a_missing_vitest_is_one_error() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let web = root.join("web");
    let bin = web.join("node_modules").join(".bin");
    fs::create_dir_all(&bin).unwrap();
    let package = r#"{"devDependencies":{"vitest":"^5.0.0"}}"#;
    fs::write(web.join("package.json"), package).unwrap();
    // Bun looks for the program on this PC only.
    fs::write(web.join("bun.lock"), "").unwrap();
    let found = JsRunner::new(None).with_shared_calls(true);
    let mut mixed = units(&NAMES);
    mixed[0].run.kind = NODE_KIND.to_string();
    mixed[1].run.kind = NODE_KIND.to_string();
    // One Vitest file is left, so Vitest is not even looked for.
    assert_eq!(shared_calls(&found, root, &mixed), []);
    // A configured runner gets every file.
    assert_eq!(shared_calls(&runner(), root, &mixed)[0].1, 3);

    let project = project(&units(&NAMES));
    let all: Vec<&TestUnit> = project.units.iter().collect();
    let error = found.shared_commands(root, &project, &all).unwrap_err();
    assert!(error.to_string().contains("is not installed"), "{error}");
}

#[test]
fn a_long_list_is_split_below_the_limit_of_cmd() {
    let tmp = TempDir::new().unwrap();
    let names: Vec<String> = (0..200)
        .map(|number| format!("some folder/{number:0>60}"))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let calls = shared_calls(&runner(), tmp.path(), &units(&names));
    assert!(calls.len() > 2, "{}", calls.len());
    assert_eq!(calls.iter().map(|(_, count)| count).sum::<usize>(), 200);
    for (command, _) in &calls {
        assert!(command.len() < MAX_COMMAND_CHARS, "{}", command.len());
    }
    for name in names {
        let holds = calls.iter().filter(|(command, _)| command.contains(name));
        assert_eq!(holds.count(), 1, "{name}");
    }
}

#[test]
fn the_call_gets_the_json_report_and_the_reporter_of_phase() {
    let tmp = TempDir::new().unwrap();
    let mut command = UnitCommand {
        command: "vitest run a b --reporter=json".to_string(),
        cwd: tmp.path().to_path_buf(),
        report: None,
        env: Vec::new(),
    };
    let files = runner().shared_files(&mut command, tmp.path());
    assert_eq!(command.report, Some(tmp.path().join("js.json")));
    let [(reporter, text)] = files.as_slice() else {
        panic!("{files:?}");
    };
    assert!(reporter.starts_with(tmp.path()));
    assert!(text.contains("onTestRunEnd"));
    let reporter = reporter.to_string_lossy().replace('\\', "/");
    assert!(
        command.command.contains(&format!("--reporter={reporter}")),
        "{}",
        command.command
    );
}

// ------------------------------------------------------------------ the split

#[test]
fn each_file_gets_its_worker_process_and_the_sources_it_uses() {
    let call = Call::new();
    let split = call.split();
    assert_used(&split);
    assert_eq!(sources(&split.divided), ALL_DIVIDED);
    assert_eq!(split.shared, call.trace.shared);
    for (index, name) in NAMES.iter().enumerate() {
        let pass = &split.passed[&id(name)];
        assert_eq!(pass.own, call.trace.files[&(index + 1).to_string()]);
        assert!(pass.result.passed);
        assert!((pass.result.seconds - 0.5).abs() < 1e-9);
    }
}

#[test]
fn a_source_that_vitest_loads_for_all_files_is_not_divided() {
    // The global setup imports it.
    let mut call = Call::new();
    call.report["modules"][7][2] = json!([5]);
    let split = call.split();
    assert_used(&split);
    assert!(!sources(&split.divided).contains(&"deep.js"));
    assert!(sources(&split.divided).contains(&"shared.js"));

    // The config imports it.
    let mut call = Call::new();
    call.report["config"] = json!([call.path("src/a.js")]);
    assert!(!sources(&call.split().divided).contains(&"a.js"));

    // It is part of a package.
    let mut call = Call::new();
    call.report["modules"][3][0] = json!(call.path("node_modules/pkg/a.js"));
    let split = call.split();
    assert_used(&split);
    assert!(!sources(&split.divided).contains(&"a.js"));
}

#[test]
fn a_file_that_the_reporter_left_out_runs_alone_and_the_others_are_split() {
    let reason = "the pool is threads, not forks";
    let mut call = Call::new();
    let left_out = call.path("src/a.test.js");
    call.report["alone"] = json!([[left_out, reason]]);
    call.report["tests"].as_array_mut().unwrap().remove(0);
    for module in [0, 3] {
        call.report["modules"][module] = json!([null, null, []]);
    }
    call.trace.files.remove("1");
    let split = call.split();
    assert_eq!(
        split.alone.into_iter().collect::<Vec<_>>(),
        [(id("a"), reason.to_string())]
    );
    assert_eq!(split.passed.len(), 2);
    // The other files do not depend on it, although the call may look at it.
    assert!(sources(&split.divided).contains(&"a.test.js"));

    let all = NAMES.map(|name| json!([call.path(&format!("src/{name}.test.js")), reason]));
    call.report["alone"] = json!(all);
    call.exit_code = 1;
    call.assert_all_alone(reason);
}

#[test]
fn a_call_that_is_not_clear_gives_no_file_a_result() {
    type Change = fn(&mut Call);
    let cases: [(&str, Change); 9] = [
        ("left no report", |call| call.report = Value::Null),
        ("left no report", |call| call.report = json!([1])),
        ("failed: no graph", |call| {
            call.report = json!({ "error": "no graph" });
        }),
        ("interrupted", |call| {
            call.report["end"] = json!("interrupted")
        }),
        ("an error that belongs to no test", |call| {
            call.report["errors"] = json!(1);
            call.exit_code = 1;
        }),
        ("failed as a whole", |call| call.exit_code = 1),
        ("the tracer lost a process", |call| {
            let reason = "the tracer lost a process";
            call.trace = SplitTrace::not_split(call.trace.whole(), None, reason);
        }),
        ("1 worker processes ran no known", |call| {
            call.add_worker("4", &[7]);
        }),
        ("ran both", |call| {
            call.trace.files.remove("2");
            call.add_worker("1", &[0, 1, 3, 4, 5]);
            call.report["tests"][1]["worker"] = json!(1);
        }),
    ];
    for (reason, change) in cases {
        let mut call = Call::new();
        change(&mut call);
        call.assert_all_alone(reason);
    }
    // The project lets a run with such an error pass.
    let mut call = Call::new();
    call.report["errors"] = json!(1);
    assert_used(&call.split());
}

#[test]
fn a_failing_file_does_not_touch_the_others() {
    let mut call = Call::new();
    call.failing = vec!["b"];
    call.exit_code = 1;
    let split = call.split();
    assert_eq!(split.failed[&id("b")], call.trace.files["2"]);
    assert_eq!(split.passed.len(), 2);
    assert!(split.alone.is_empty(), "{:?}", split.alone);

    // Its text cannot be compiled: its worker loaded nothing.
    call.report["modules"][1] = json!([call.path("src/b.test.js"), null, []]);
    call.add_worker("2", &[]);
    let split = call.split();
    assert_eq!(split.failed[&id("b")], TraceLog::default());
    assert_eq!(split.passed.len(), 2);
    assert!(split.alone.is_empty(), "{:?}", split.alone);
}

#[test]
fn the_worker_of_a_file_is_the_one_that_loaded_it() {
    // Vitest 4 names no worker.
    let mut call = Call::new();
    for test in 0..3 {
        call.report["tests"][test]["worker"] = Value::Null;
    }
    assert_used(&call.split());

    // The numbers of `a` and `b` are not those of the processes that loaded them.
    let mut call = Call::new();
    call.report["tests"][0]["worker"] = json!(2);
    call.report["tests"][1]["worker"] = json!(1);
    let split = call.split();
    assert_eq!(split.passed.keys().collect::<Vec<_>>(), [&id("c")]);
    for name in ["a", "b"] {
        assert!(split.alone[&id(name)].contains("no worker process is known"));
    }

    // Two Vitest projects have the file `a`.
    let mut call = Call::new();
    let again = json!([call.path("src/a.test.js"), call.copy(8), [6]]);
    call.report["modules"].as_array_mut().unwrap().push(again);
    let test = json!({ "file": call.path("src/a.test.js"), "worker": 4, "modules": [8] });
    call.report["tests"].as_array_mut().unwrap().push(test);
    call.add_worker("4", &[8, 6]);
    let split = call.split();
    let of_a = ["a.js", "a.test.js", "computed.js", "deep.js", "shared.js"];
    assert_eq!(used(&split, "a"), of_a);
    let own = &split.passed[&id("a")].own;
    for number in [1, 4] {
        let data = call.path(&format!("data/{number}.json"));
        assert!(own.opened.contains(&data), "{own:?}");
    }
}
