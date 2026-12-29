//! Shared helpers of the `queue_run_*` tests.

#![allow(dead_code)]

use super::support1::*;
use phase::queue::{Queue, Snapshot};
use phase::state::PhaseKind;

use std::path::Path;
use std::process::{Child, ExitStatus, Output};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

impl LiveChild {
    pub fn from_child(mut child: Child) -> Self {
        let out = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        let (out_tx, stdout_lines) = mpsc::channel();
        let (err_tx, stderr_lines) = mpsc::channel();
        Self {
            child: Some(child),
            stdout_lines,
            stderr_lines,
            stdout: Some(spawn_line_reader(out, out_tx)),
            stderr: Some(spawn_line_reader(err, err_tx)),
        }
    }

    pub fn wait_for_stdout(&self, what: &str, matches: impl Fn(&str) -> bool) {
        wait_for_line(&self.stdout_lines, what, matches);
    }

    pub fn wait_for_stderr(&self, what: &str, matches: impl Fn(&str) -> bool) {
        wait_for_line(&self.stderr_lines, what, matches);
    }

    pub fn finish(mut self) -> (ExitStatus, String, String) {
        let mut child = self.child.take().unwrap();
        let start = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if start.elapsed() > DEADLINE {
                let _ = child.kill();
                let _ = child.wait();
                let out = self.stdout.take().map(|h| h.join().unwrap_or_default());
                let err = self.stderr.take().map(|h| h.join().unwrap_or_default());
                panic!("phase did not end: stdout={out:?} stderr={err:?}");
            }
            thread::sleep(Duration::from_millis(10));
        };
        let stdout = self.stdout.take().unwrap().join().unwrap();
        let stderr = self.stderr.take().unwrap().join().unwrap();
        (status, stdout, stderr)
    }

    pub fn succeed(self) -> (String, String) {
        let (status, stdout, stderr) = self.finish();
        assert!(
            status.success(),
            "status={status:?}\nstdout={stdout}\nstderr={stderr}"
        );
        (stdout, stderr)
    }

    pub fn fail_with(self, exit_code: i32) -> (String, String) {
        let (status, stdout, stderr) = self.finish();
        assert_eq!(
            status.code(),
            Some(exit_code),
            "status={status:?}\nstdout={stdout}\nstderr={stderr}"
        );
        (stdout, stderr)
    }

    pub fn kill(mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(handle) = self.stdout.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.stderr.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for LiveChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(handle) = self.stdout.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.stderr.take() {
            let _ = handle.join();
        }
    }
}

/// A running phase command; killed when an assertion fails first.
pub struct Running(pub Option<Child>);

impl Running {
    pub fn finish(mut self) -> Output {
        let mut child = self.0.take().unwrap();
        let start = Instant::now();
        while child.try_wait().unwrap().is_none() {
            if start.elapsed() > DEADLINE {
                let _ = child.kill();
                panic!("phase did not end: {:?}", child.wait_with_output());
            }
            thread::sleep(Duration::from_millis(10));
        }
        child.wait_with_output().unwrap()
    }

    pub fn succeed(self) -> String {
        let output = self.finish();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// Everything a failed run printed.
    pub fn fail_with(self, exit_code: i32) -> String {
        let output = self.finish();
        assert_eq!(output.status.code(), Some(exit_code), "{output:?}");
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub fn wait_for_queue(queue: &Path, what: &str, done: impl Fn(&Snapshot) -> bool) {
    let queue = Queue::at(queue);
    wait_until(what, || done(&queue.snapshot()));
}

/// Runs a failing test of `alpha` while `beta` waits in line. The failed step of
/// `alpha` then waits for `beta`; `during_wait` runs in that wait. Returns the
/// ended run of `alpha`.
pub fn retry_behind_beta(
    alpha: &Project,
    during_wait: impl FnOnce(),
) -> (ExitStatus, String, String) {
    let queue = TempDir::new().unwrap();
    let beta = Project::named("beta", PhaseKind::Test);
    // Both have a record of small runs, so they share the lane.
    for project in [alpha, &beta] {
        project.seed_run("run_test", "pass", 60_000, 1_000_000);
    }
    alpha.retry_failed_alone();
    alpha.fail_on_release();
    alpha.fail_in_place();

    let alpha_run = alpha.spawn_live(queue.path(), &["run", "test", "--json"]);
    alpha.wait_for_start();
    let beta_run = beta.spawn(queue.path(), &["run", "test"]);
    beta.wait_for_start();

    // Alpha fails twice beside beta, gives its seat back and waits.
    alpha.release();
    wait_for_queue(queue.path(), "the second run in line", |s| {
        let holder = s.compute.holder.as_ref();
        holder.is_some_and(|entry| entry.project == "beta")
            && s.compute
                .waiting
                .first()
                .is_some_and(|entry| entry.project == "alpha" && entry.alone)
    });
    during_wait();
    assert!(!alpha.has("retry_start"), "alpha must wait for beta");

    alpha.release_retry();
    beta.release();
    beta_run.succeed();
    alpha_run.finish()
}
