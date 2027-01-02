//! The next group check contains tasks that passed but have not landed yet
//! (T-518, GitHub #90).
//!
//! The real `phase` runs with a fake `cargo` that counts its calls. Some tests
//! write the marker of the waiting task themselves, so nothing depends on time.

#[path = "support/land_1.rs"]
mod support1;
#[path = "support/land_2.rs"]
mod support2;

use phase::lock::FileLock;
use phase::queue::LandCheckLine;
use phase::state::PhaseKind;
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use support1::*;
use support2::*;

/// The folder in which the fake cargo logs its calls and looks for `.wait` files.
const CARGO_DIR_ENV: &str = "PHASE_LAND_MERGING_CARGO_DIR";
/// Two files that the fake cargo accepts alone but not together.
const CLASH: [&str; 2] = ["left.rs", "right.rs"];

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

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(90), "no {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// A repository with one Rust worktree per task and the fake cargo.
struct Lab {
    env: TestRepo,
    cargo: PathBuf,
}

impl Lab {
    /// `tasks`: the task and the Rust file it adds, or `None` for a text file.
    fn new(tasks: &[(&str, Option<&str>)]) -> Self {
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

    fn worktree(&self, task: &str) -> PathBuf {
        let worktrees = self.env.tmp.path().join("worktrees");
        worktrees.join(task.to_lowercase())
    }

    fn command(&self, dir: &Path, args: &[&str]) -> Command {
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
    fn start(&self, task: &str) -> Land {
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
    fn start_in_line(&self, tasks: &[&str]) -> Vec<Land> {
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

    fn check_line(&self) -> LandCheckLine {
        LandCheckLine::at(self.env.repo.phase_dir())
    }

    /// The leading task of every cargo call so far.
    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.cargo.join("calls.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn block(&self, task: &str) {
        fs::write(self.cargo.join(format!("{task}.wait")), "").unwrap();
    }

    fn release(&self, task: &str) {
        fs::write(self.cargo.join(format!("{task}.go")), "").unwrap();
    }

    /// The details of the `land` journal entry of `task`.
    fn journal(&self, task: &str) -> Value {
        fs::read_to_string(self.env.store.journal_path())
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|entry| entry["action"] == "land" && entry["details"]["task"] == task)
            .unwrap_or_else(|| panic!("{task} has not landed"))["details"]
            .clone()
    }

    fn landed(&self) -> Vec<String> {
        let state = self.env.store.read_unlocked().unwrap();
        state
            .lands
            .iter()
            .map(|land| land.task_id.clone())
            .collect()
    }

    /// Starts `task` while the main checkout has a file in its way, and waits
    /// until it has passed its check and waits for a clean main checkout.
    fn start_behind_dirty_main(&self, task: &str, file: &str) -> Land {
        fs::write(self.main_file(file), "// in the way\n").unwrap();
        let land = self.start(task);
        wait_until("wait for a clean main checkout", || {
            land.output().contains("Waiting for a clean main checkout")
                && self.marker(task).is_some_and(|m| m["is_waiting"] == true)
        });
        land
    }

    fn main_file(&self, file: &str) -> PathBuf {
        self.env.root().join("crates/app/src").join(file)
    }

    fn marker_path(&self, task: &str) -> PathBuf {
        let run = self.env.repo.phase_dir().join("run");
        run.join("land-merging").join(format!("{task}.json"))
    }

    fn marker(&self, task: &str) -> Option<Value> {
        serde_json::from_slice(&fs::read(self.marker_path(task)).ok()?).ok()
    }

    /// Writes the marker of a task that passed and waits for a clean main
    /// checkout. Its process is this test. `waiter` waits for the land check; its
    /// entry names the check command.
    fn write_waiting_marker(&self, task: &str, base: &str, waiter: &str) {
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
    fn commit(&self, task: &str, file: &str, content: &str) {
        let worktree = self.worktree(task);
        fs::write(worktree.join("crates/app/src").join(file), content).unwrap();
        git(&worktree, &["add", "."]);
        git(&worktree, &["commit", "-m", &format!("{task}: {file}")]);
    }

    /// No entry, result or marker may stay behind when all lands have ended.
    fn assert_no_leftovers(&self) {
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

struct Land {
    child: Child,
    log: PathBuf,
}

impl Land {
    /// Waits for the end and returns whether it landed, and its output.
    fn finish(mut self) -> (bool, String) {
        let mut status = None;
        wait_until("end of the land", || {
            status = self.child.try_wait().unwrap();
            status.is_some()
        });
        (status.unwrap().success(), self.output())
    }

    fn landed(self) -> String {
        let (ok, stderr) = self.finish();
        assert!(ok, "{stderr}");
        stderr
    }

    fn output(&self) -> String {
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
    let args = "--exact counting_cargo_helper --ignored --nocapture";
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

#[test]
fn a_task_that_waits_for_a_clean_main_is_part_of_the_next_group() {
    let lab = Lab::new(&[
        ("T-001", Some("one.rs")),
        ("T-002", Some("two.rs")),
        ("T-003", Some("three.rs")),
    ]);
    lab.block("T-002");
    let first = lab.start_behind_dirty_main("T-001", "one.rs");
    assert_eq!(lab.calls(), ["T-001"]);

    let holder = lab.check_line().acquire("T-009", |_| {}).unwrap();
    let mut group = lab.start_in_line(&["T-002", "T-003"]);
    drop(holder);
    wait_until("check of the group", || lab.calls().len() == 2);

    // The commit on main makes T-001 rebase, so it lands with another SHA than
    // the one that was checked.
    lab.env.commit_on_main("notes.txt", "notes\n", "notes");
    fs::remove_file(lab.main_file("one.rs")).unwrap();
    first.landed();
    lab.release("T-002");
    let leader = group.remove(0).landed();
    assert!(
        leader.contains("Checking T-001, T-002 and T-003 together ("),
        "{leader}"
    );
    group.remove(0).landed();

    assert_eq!(lab.calls(), ["T-001", "T-002"]);
    assert_eq!(lab.landed().first().map(String::as_str), Some("T-001"));
    for task in ["T-002", "T-003"] {
        let details = lab.journal(task);
        assert_eq!(details["land_check"]["status"], "reused", "{task}");
        assert_eq!(
            details["checked_with"],
            serde_json::json!(["T-001", "T-002", "T-003"]),
            "{task}"
        );
    }
    lab.assert_no_leftovers();
}

#[test]
fn a_waiting_task_whose_process_died_is_left_out() {
    let lab = Lab::new(&[("T-001", Some("one.rs")), ("T-002", Some("two.rs"))]);
    let mut first = lab.start_behind_dirty_main("T-001", "one.rs");
    first.child.kill().unwrap();
    first.child.wait().unwrap();
    assert!(lab.marker("T-001").is_some());

    let stderr = lab.start("T-002").landed();
    assert!(stderr.contains("Running land check ("), "{stderr}");
    assert!(lab.journal("T-002").get("checked_with").is_none());
    assert_eq!(lab.calls(), ["T-001", "T-002"]);
    lab.assert_no_leftovers();
}

/// Lets T-001 and T-002 check together while T-009 has a waiting marker, and
/// returns the output of T-001, which leads.
fn land_two_beside_waiting(lab: &Lab, base: &str, before_check: impl FnOnce()) -> String {
    let holder = lab.check_line().acquire("T-008", |_| {}).unwrap();
    let mut lands = lab.start_in_line(&["T-001", "T-002"]);
    lab.write_waiting_marker("T-009", base, "T-001");
    before_check();
    drop(holder);
    let leader = lands.remove(0).landed();
    lands.remove(0).landed();

    for task in ["T-001", "T-002"] {
        assert_eq!(
            lab.journal(task)["checked_with"],
            serde_json::json!(["T-001", "T-002"]),
            "{task}"
        );
    }
    // Its own process removes the marker, and nobody writes it a result.
    assert!(lab.marker("T-009").is_some());
    fs::remove_file(lab.marker_path("T-009")).unwrap();
    lab.assert_no_leftovers();
    leader
}

fn lab_with_waiting(file: &str) -> Lab {
    Lab::new(&[
        ("T-001", Some("one.rs")),
        ("T-002", Some("two.rs")),
        ("T-009", Some(file)),
    ])
}

#[test]
fn a_waiting_task_that_is_already_on_main_is_left_out() {
    let lab = lab_with_waiting("nine.rs");
    let base = lab.env.main_sha();
    let leader = land_two_beside_waiting(&lab, &base, || {
        git(lab.env.root(), &["merge", "--ff-only", "t-009"]);
    });
    assert!(
        leader.contains("Checking T-001 and T-002 together ("),
        "{leader}"
    );
    assert_eq!(lab.calls(), ["T-001"]);
}

#[test]
fn a_waiting_task_that_conflicts_with_the_leader_is_left_out() {
    let lab = lab_with_waiting("nine.rs");
    lab.commit("T-009", "one.rs", "// not what T-001 adds\n");
    let base = lab.env.main_sha();
    let leader = land_two_beside_waiting(&lab, &base, || {});
    assert!(
        leader.contains("Checking T-001 and T-002 together ("),
        "{leader}"
    );
    assert_eq!(lab.calls(), ["T-001"]);
}

#[test]
fn a_waiting_task_that_breaks_gets_no_failure_and_the_rest_is_judged_again() {
    let lab = lab_with_waiting(CLASH[0]);
    lab.commit("T-009", CLASH[1], "// clashes with left.rs\n");
    let base = lab.env.main_sha();
    let leader = land_two_beside_waiting(&lab, &base, || {});
    assert!(
        leader.contains("Checking T-009, T-001 and T-002 together ("),
        "{leader}"
    );
    assert!(
        leader.contains("T-009 passed before but breaks on the current main"),
        "{leader}"
    );
}
