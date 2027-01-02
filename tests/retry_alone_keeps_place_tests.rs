//! Tests of the repeat of failed steps in the place that the run holds
//! (DEC-101). `phase run test` runs in a child process with a queue of its own,
//! so it takes a real seat and can have a neighbour there.

#[path = "support/retry_alone.rs"]
mod support;

use phase::cli::{RunArgs, RunTarget, RunTestArgs};
use phase::cmd::Ctx;
use phase::cmd::run::run_with_verifier;
use phase::queue::{QUEUE_DIR_ENV, QUEUE_TOKEN_ENV, Queue, QueueGuard, Request, Target};
use phase::state::JournalEntry;
use serde_json::json;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use support::*;
use tempfile::TempDir;

const ROOT_VAR: &str = "PHASE_TEST_KEEPS_PLACE_ROOT";

/// What both runs are known to need. Without it phase would not let them share
/// the lane.
const SMALL_RUN_MS: u64 = 60_000;
const SMALL_RUN_BYTES: u64 = 1_000_000;

const ONE_STILL_FAILS: &str = "PHASE-STEP unit ok 0.2\nPHASE-STEP e2e failed 0.3\nexit 1";

/// Not a test by itself: `phase run test` of the repository in [`ROOT_VAR`].
#[test]
#[ignore = "a helper that other tests start"]
fn run_in_child() {
    let Some(root) = std::env::var_os(ROOT_VAR) else {
        return;
    };
    let args = RunArgs {
        target: RunTarget::Test(RunTestArgs::default()),
        no_wait: false,
        priority: None,
    };
    let ctx = Ctx {
        json: true,
        dir: PathBuf::from(root),
        quiet: false,
    };
    // The parent reads the result from the journal.
    let _ = run_with_verifier(&args, &ctx, &Checks::default());
}

struct Pc {
    dir: TempDir,
    queue: Queue,
}

impl Pc {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("free_pc"), "").unwrap();
        // phase asks git whether the neighbour is of the same repository.
        std::fs::create_dir(dir.path().join("other")).unwrap();
        git(&dir.path().join("other"), &["init", "-q"]);
        let queue = Queue::at(dir.path().join("queue"));
        Self { dir, queue }
    }

    /// A run of another project that holds a seat until it is dropped.
    fn neighbour(&self) -> QueueGuard {
        let request = Request {
            target: Target::Test,
            repo_root: self.dir.path().join("other"),
            expected_ms: Some(SMALL_RUN_MS),
            alone: false,
            expected_peak_bytes: Some(SMALL_RUN_BYTES),
        };
        self.queue.acquire(&request, false, |_| {}).unwrap()
    }

    fn spawn(&self, env: &Env) -> Child {
        let earlier = JournalEntry::new(
            "test",
            "run_test",
            json!({
                "outcome": "pass",
                "duration_ms": SMALL_RUN_MS,
                "peak_memory_bytes": SMALL_RUN_BYTES,
            }),
        );
        env.store
            .mutate_locked_with_journal(earlier, |_| Ok(()))
            .unwrap();
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "run_in_child", "--ignored", "--nocapture"])
            .env(ROOT_VAR, env.repo.root())
            .env(QUEUE_DIR_ENV, self.dir.path().join("queue"))
            .env("PHASE_QUEUE_TEST_FREE_PC", self.dir.path().join("free_pc"))
            .env_remove(QUEUE_TOKEN_ENV)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    /// Returns when the run waits in line for a place without neighbours. At its
    /// start it is in line too, for a moment.
    fn wait_for_waiter(&self, child: &mut Child) {
        let start = Instant::now();
        let is_in_line = || {
            let waiting = self.queue.snapshot().compute.waiting;
            waiting.iter().any(|entry| entry.alone)
        };
        while !is_in_line() {
            assert!(child.try_wait().unwrap().is_none(), "the run did not wait");
            assert!(start.elapsed() < Duration::from_secs(60), "no waiter");
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Ends a run that waits for a place it cannot get, instead of hanging.
fn finish(mut child: Child) -> String {
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(60) {
            child.kill().unwrap();
            let output = child.wait_with_output().unwrap();
            panic!("the run did not end: {output:?}");
        }
        thread::sleep(Duration::from_millis(20));
    }
    let output: Output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

const IN_PLACE: &str = "2 failed steps run once more: unit, e2e";
const WITHOUT_NEIGHBOURS: &str = "once more, without other projects beside them";

#[test]
fn a_step_that_passes_in_place_beside_a_neighbour_needs_no_new_wait() {
    let env = Env::new(RETRY_ON, &[TWO_FAIL, BOTH_PASS]);
    let pc = Pc::new();
    let neighbour = pc.neighbour();

    // The neighbour keeps its seat until the run has ended.
    let log = finish(pc.spawn(&env));
    drop(neighbour);

    assert_eq!(env.calls(), 2, "{log}");
    assert!(log.contains(IN_PLACE), "{log}");
    assert!(!log.contains(WITHOUT_NEIGHBOURS), "{log}");
    let details = env.details();
    assert_eq!(details["outcome"], "pass", "{log}");
    assert_eq!(details["retry_alone"]["waited_ms"], 0);
    assert!(env.state().test_stamp.is_some());
}

#[test]
fn a_step_that_fails_twice_without_a_neighbour_is_repeated_once() {
    let env = Env::new(RETRY_ON, &[TWO_FAIL, ONE_STILL_FAILS, BOTH_PASS]);
    let pc = Pc::new();

    let log = finish(pc.spawn(&env));

    assert_eq!(env.calls(), 2, "{log}");
    assert!(!log.contains(WITHOUT_NEIGHBOURS), "{log}");
    let details = env.details();
    assert_eq!(details["outcome"], "fail");
    assert_eq!(details["retry_alone"]["failed_twice"], json!(["e2e"]));
    assert_eq!(details["passed_only_alone"], json!(["unit"]));
}

#[test]
fn a_step_that_fails_beside_a_neighbour_runs_again_without_it() {
    let second = "PHASE-STEP e2e ok 0.4";
    let env = Env::new(RETRY_ON, &[TWO_FAIL, ONE_STILL_FAILS, second]);
    let pc = Pc::new();
    let neighbour = pc.neighbour();

    let mut child = pc.spawn(&env);
    pc.wait_for_waiter(&mut child);
    assert_eq!(env.calls(), 2);
    drop(neighbour);
    let log = finish(child);

    assert_eq!(env.calls(), 3, "{log}");
    assert!(
        log.contains("1 failed step runs once more, without other projects beside them: e2e"),
        "{log}"
    );
    assert_eq!(env.seen(3)["PHASE_RERUN_STEPS"], "e2e");
    let details = env.details();
    assert_eq!(details["outcome"], "pass", "{log}");
    assert_eq!(details["passed_only_alone"], json!(["unit", "e2e"]));
    assert_eq!(details["retry_alone"]["failed_twice"], json!([]));
    let steps = details["retry_alone"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2, "{details}");
    assert!(steps.iter().all(|step| step["status"] == "ok"), "{details}");
}

#[test]
fn a_step_that_fails_each_time_fails_the_run() {
    let env = Env::new(RETRY_ON, &[TWO_FAIL, TWO_FAIL, TWO_FAIL, BOTH_PASS]);
    let pc = Pc::new();
    let neighbour = pc.neighbour();

    let mut child = pc.spawn(&env);
    pc.wait_for_waiter(&mut child);
    drop(neighbour);
    let log = finish(child);

    assert_eq!(env.calls(), 3, "{log}");
    let details = env.details();
    assert_eq!(details["outcome"], "fail");
    assert_eq!(
        details["retry_alone"]["failed_twice"],
        json!(["unit", "e2e"])
    );
    assert!(env.state().test_stamp.is_none());
}

#[test]
fn a_file_changed_between_the_two_repeats_makes_the_result_not_count() {
    let env = Env::new(RETRY_ON, &[TWO_FAIL, ONE_STILL_FAILS, BOTH_PASS]);
    let pc = Pc::new();
    let neighbour = pc.neighbour();

    let mut child = pc.spawn(&env);
    pc.wait_for_waiter(&mut child);
    env.write("app.txt", "changed while the run waited\n");
    drop(neighbour);
    let log = finish(child);

    assert_eq!(env.calls(), 2, "{log}");
    let details = env.details();
    assert_eq!(details["outcome"], "fail");
    let problem = details["retry_alone"]["problem"].as_str().unwrap();
    assert!(problem.contains("app.txt"), "{problem}");
    assert!(env.state().test_stamp.is_none());
}
