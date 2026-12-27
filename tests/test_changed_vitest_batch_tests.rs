//! Shared Vitest calls of `phase test-changed` (T-364, DEC-084): the selected
//! files of a project run in one traced call, and each has its own record.

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;
#[path = "support/test_changed_3.rs"]
mod support3;
#[path = "support/vitest.rs"]
mod vitest;

use phase::runner::{RunOptions, run_shell};
use phase::select::js_run::MAX_COMMAND_CHARS;
use phase::select::store::PassStore;
use phase::select::trace::Observation;
use serde_json::{Value, json};
use std::fs;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use support1::*;
use support2::*;
use support3::*;
use tempfile::TempDir;
use vitest::*;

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
