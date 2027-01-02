//! A repository with several `phase land` processes and a fake `cargo` that
//! counts its calls.

#![allow(dead_code)]

use super::support1::*;
use super::support2::*;
use phase::lock::FileLock;
use phase::queue::{LandCheckLine, LandLine};
use phase::state::PhaseKind;
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// The folder in which the fake cargo logs its calls and looks for `.wait` files.
pub const CARGO_DIR_ENV: &str = "PHASE_LAND_MERGING_CARGO_DIR";
/// Two files that the fake cargo accepts alone but not together.
pub const CLASH: [&str; 2] = ["left.rs", "right.rs"];

/// Not a test by itself: the fake `cargo`. It logs the leading task, waits for
/// `<task>.go` when `<task>.wait` exists, and fails when both files of [`CLASH`]
/// are in the folder it checks.
#[test]
#[ignore = "a helper that other tests start"]
fn counting_cargo_helper() {
    let Some(dir) = std::env::var_os(CARGO_DIR_ENV).map(PathBuf::from) else {
        return;
    };
    let task = std::env::var("PHASE_TASK").unwrap();
    {
        let _lock = FileLock::acquire(dir.join("calls.lock")).unwrap();
        let mut log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("calls.log"))
            .unwrap();
        writeln!(log, "{task}").unwrap();
    }
    if dir.join(format!("{task}.wait")).is_file() {
        let go = dir.join(format!("{task}.go"));
        wait_until("the go file", || go.is_file());
    }
    let clash = CLASH.map(|file| Path::new("crates/app/src").join(file).is_file());
    assert!(clash != [true, true], "left and right clash");
}

pub fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(90), "no {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// A repository with one Rust worktree per task and the fake cargo.
pub struct Lab {
    pub env: TestRepo,
    pub cargo: PathBuf,
}

impl Lab {
    /// `tasks`: the task and the Rust file it adds, or `None` for a text file.
    pub fn new(tasks: &[(&str, Option<&str>)]) -> Self {
        let env = TestRepo::new();
        setup_virtual_rust_workspace(&env, "pub fn ok() -> i32 { 1 }\n");
        env.use_builtin_rust_land_check();
        let records = tasks
            .iter()
            .map(|(task, file)| {
                let name = task.to_lowercase();
                let path = match file {
                    Some(file) => add_rust_worktree(&env, &name, file),
                    None => env.add_worktree(&name),
                };
                record(task, &path, &name)
            })
            .collect();
        env.set_state(PhaseKind::Code, records);

        let cargo = env.tmp.path().join("counting-cargo");
        fs::create_dir_all(&cargo).unwrap();
        install_counting_cargo(&cargo);
        Self { env, cargo }
    }

    pub fn worktree(&self, task: &str) -> PathBuf {
        let worktrees = self.env.tmp.path().join("worktrees");
        worktrees.join(task.to_lowercase())
    }

    pub fn command(&self, dir: &Path, args: &[&str]) -> Command {
        let mut paths = vec![self.cargo.clone(), fake_todo_bin_dir().to_path_buf()];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let mut command = Command::new(env!("CARGO_BIN_EXE_phase"));
        command
            .args(args)
            .arg("--dir")
            .arg(dir)
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env(CARGO_DIR_ENV, &self.cargo)
            .env_remove("PHASE_QUEUE_TOKEN")
            .env_remove("CARGO_TARGET_DIR")
            .stdin(Stdio::null());
        command
    }

    /// Starts `phase land <task>`. Its output goes to a file: a process that a
    /// killed land leaves behind would keep a pipe open.
    pub fn start(&self, task: &str) -> Land {
        let log = self.env.tmp.path().join(format!("{task}.log"));
        let output = fs::File::create(&log).unwrap();
        let child = self
            .command(&self.worktree(task), &["land", task])
            .stdout(output.try_clone().unwrap())
            .stderr(output)
            .spawn()
            .unwrap();
        Land { child, log }
    }

    /// Starts the lands one after the other, each once the one before waits
    /// for the land check.
    pub fn start_in_line(&self, tasks: &[&str]) -> Vec<Land> {
        tasks
            .iter()
            .map(|task| {
                let land = self.start(task);
                wait_until("place in the land-check line", || {
                    let line = self.check_line().snapshot();
                    line.waiting.iter().any(|entry| entry.task == *task)
                });
                land
            })
            .collect()
    }

    pub fn land_line(&self) -> LandLine {
        LandLine::at(self.env.repo.phase_dir())
    }

    pub fn wait_for_land_line(&self, waiting: usize) {
        wait_until("place in the land line", || {
            self.land_line().snapshot().waiting.len() == waiting
        });
    }

    pub fn check_line(&self) -> LandCheckLine {
        LandCheckLine::at(self.env.repo.phase_dir())
    }

    /// The leading task of every cargo call so far.
    pub fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.cargo.join("calls.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    pub fn block(&self, task: &str) {
        fs::write(self.cargo.join(format!("{task}.wait")), "").unwrap();
    }

    pub fn release(&self, task: &str) {
        fs::write(self.cargo.join(format!("{task}.go")), "").unwrap();
    }

    /// Makes the next check that `task` leads wait for [`Self::release`] again.
    pub fn block_again(&self, task: &str) {
        fs::remove_file(self.cargo.join(format!("{task}.go"))).unwrap();
    }

    /// The details of the `land` journal entry of `task`.
    pub fn journal(&self, task: &str) -> Value {
        fs::read_to_string(self.env.store.journal_path())
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|entry| entry["action"] == "land" && entry["details"]["task"] == task)
            .unwrap_or_else(|| panic!("{task} has not landed"))["details"]
            .clone()
    }

    pub fn landed(&self) -> Vec<String> {
        let state = self.env.store.read_unlocked().unwrap();
        state
            .lands
            .iter()
            .map(|land| land.task_id.clone())
            .collect()
    }

    /// Starts `task` while the main checkout has a file in its way, and waits
    /// until it has passed its check and waits for a clean main checkout.
    pub fn start_behind_dirty_main(&self, task: &str, file: &str) -> Land {
        fs::write(self.main_file(file), "// in the way\n").unwrap();
        let land = self.start(task);
        wait_until("wait for a clean main checkout", || {
            land.output().contains("Waiting for a clean main checkout")
                && self.marker(task).is_some_and(|m| m["is_waiting"] == true)
        });
        land
    }

    pub fn main_file(&self, file: &str) -> PathBuf {
        self.env.root().join("crates/app/src").join(file)
    }

    pub fn marker_path(&self, task: &str) -> PathBuf {
        let run = self.env.repo.phase_dir().join("run");
        run.join("land-merging").join(format!("{task}.json"))
    }

    pub fn marker(&self, task: &str) -> Option<Value> {
        serde_json::from_slice(&fs::read(self.marker_path(task)).ok()?).ok()
    }

    /// Writes the marker of a task that passed and waits for a clean main
    /// checkout. Its process is this test. `waiter` waits for the land check; its
    /// entry names the check command.
    pub fn write_waiting_marker(&self, task: &str, base: &str, waiter: &str) {
        let run = self.env.repo.phase_dir().join("run");
        let ready = fs::read(run.join("land-ready").join(format!("{waiter}.json"))).unwrap();
        let ready: Value = serde_json::from_slice(&ready).unwrap();
        let marker = serde_json::json!({
            "task": task,
            "pid": std::process::id(),
            "commit": git_stdout(&self.worktree(task), &["rev-parse", "HEAD"]),
            "base": base,
            "command": ready["command"],
            "is_waiting": true,
        });
        fs::create_dir_all(run.join("land-merging")).unwrap();
        fs::write(self.marker_path(task), marker.to_string()).unwrap();
    }

    /// Commits `content` as `file` in the worktree of `task`.
    pub fn commit(&self, task: &str, file: &str, content: &str) {
        let worktree = self.worktree(task);
        fs::write(worktree.join("crates/app/src").join(file), content).unwrap();
        git(&worktree, &["add", "."]);
        git(&worktree, &["commit", "-m", &format!("{task}: {file}")]);
    }

    /// No entry, result or marker may stay behind when all lands have ended.
    pub fn assert_no_leftovers(&self) {
        for folder in ["land-ready", "land-result", "land-merging"] {
            let path = self.env.repo.phase_dir().join("run").join(folder);
            let left: Vec<_> = fs::read_dir(path)
                .into_iter()
                .flatten()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            assert!(left.is_empty(), "{folder}: {left:?}");
        }
    }
}

pub struct Land {
    pub child: Child,
    pub log: PathBuf,
}

impl Land {
    /// Waits for the end and returns whether it landed, and its output.
    pub fn finish(mut self) -> (bool, String) {
        let mut status = None;
        wait_until("end of the land", || {
            status = self.child.try_wait().unwrap();
            status.is_some()
        });
        (status.unwrap().success(), self.output())
    }

    pub fn landed(self) -> String {
        let (ok, stderr) = self.finish();
        assert!(ok, "{stderr}");
        stderr
    }

    pub fn output(&self) -> String {
        String::from_utf8_lossy(&fs::read(&self.log).unwrap()).into_owned()
    }
}

/// A failed assertion must not leave a land behind that waits for its turn.
impl Drop for Land {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn install_counting_cargo(dir: &Path) {
    let exe = std::env::current_exe().unwrap();
    let (_, module) = module_path!().split_once("::").unwrap();
    let args = format!("--exact {module}::counting_cargo_helper --ignored --nocapture");
    #[cfg(windows)]
    fs::write(
        dir.join("cargo.cmd"),
        format!(
            "@echo off\r\n\"{}\" {args}\r\nexit /b %errorlevel%\r\n",
            exe.display()
        ),
    )
    .unwrap();
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("cargo");
        let content = format!("#!/bin/sh\nexec \"{}\" {args}\n", exe.display());
        fs::write(&script, content).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
}
