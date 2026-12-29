//! `phase land` checks all waiting tasks in one go (T-472, DEC-099, GitHub #84).
//!
//! The real `phase` runs with a fake `cargo` that counts its calls. Tests hold
//! the two lines themselves, so the order of events never depends on time.

#[path = "support/land_1.rs"]
mod support1;
#[path = "support/land_2.rs"]
mod support2;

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
use support1::*;
use support2::*;

/// The folder in which the fake cargo logs its calls and looks for `.wait` files.
const CARGO_DIR_ENV: &str = "PHASE_LAND_TOGETHER_CARGO_DIR";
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

    fn land_line(&self) -> LandLine {
        LandLine::at(self.env.repo.phase_dir())
    }

    fn wait_for_land_line(&self, waiting: usize) {
        wait_until("place in the land line", || {
            self.land_line().snapshot().waiting.len() == waiting
        });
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

    fn is_on_main(&self, file: &str) -> bool {
        self.env.root().join("crates/app/src").join(file).is_file()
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
fn tasks_that_finish_during_a_check_land_after_one_more_check() {
    let lab = Lab::new(&[
        ("T-001", Some("one.rs")),
        ("T-002", Some("two.rs")),
        ("T-003", Some("three.rs")),
        ("T-004", Some("four.rs")),
    ]);
    lab.block("T-001");
    lab.block("T-002");

    let first = lab.start("T-001");
    wait_until("first check", || lab.calls().len() == 1);
    let mut group = lab.start_in_line(&["T-002", "T-003", "T-004"]);
    lab.release("T-001");
    first.landed();

    wait_until("shared check", || lab.calls().len() == 2);
    let status = lab.command(lab.env.root(), &["status"]).output().unwrap();
    let status = String::from_utf8_lossy(&status.stdout).into_owned();
    let line = status
        .lines()
        .find(|line| line.starts_with("Checking: "))
        .unwrap_or_else(|| panic!("no Checking line: {status}"));
    assert!(
        line.starts_with("Checking: T-002, T-003, T-004 together for "),
        "{line}"
    );
    assert!(!line.contains("waiting"), "{line}");

    lab.release("T-002");
    let leader = group.remove(0).landed();
    assert!(
        leader.contains("Checking T-002, T-003 and T-004 together (`cargo check"),
        "{leader}"
    );
    for land in group {
        let stderr = land.landed();
        assert!(!stderr.contains("Checking T-"), "{stderr}");
    }

    assert_eq!(lab.calls(), ["T-001", "T-002"]);
    assert_eq!(lab.landed().len(), 4);
    assert!(lab.journal("T-001").get("checked_with").is_none());
    for task in ["T-002", "T-003", "T-004"] {
        let details = lab.journal(task);
        let expected = serde_json::json!(["T-002", "T-003", "T-004"]);
        assert_eq!(details["checked_with"], expected, "{task}");
        assert_eq!(details["land_check"]["checked_with"], expected, "{task}");
    }
    lab.assert_no_leftovers();
}

#[test]
fn of_two_tasks_that_break_together_only_the_later_one_gets_the_error() {
    let lab = Lab::new(&[("T-001", Some(CLASH[0])), ("T-002", Some(CLASH[1]))]);
    let holder = lab.check_line().acquire("T-009", |_| {}).unwrap();
    let mut lands = lab.start_in_line(&["T-001", "T-002"]);
    drop(holder);

    let (ok, stderr) = lands.pop().unwrap().finish();
    lands.pop().unwrap().landed();

    assert!(!ok, "{stderr}");
    assert!(stderr.contains("left and right clash"), "{stderr}");
    assert!(
        stderr.contains("checked together with T-001, and this task is the one that breaks"),
        "{stderr}"
    );
    assert_eq!(lab.calls(), ["T-001", "T-001"]);
    assert_eq!(lab.landed(), ["T-001"]);
    assert!(lab.is_on_main(CLASH[0]) && !lab.is_on_main(CLASH[1]));
    lab.assert_no_leftovers();
}

#[test]
fn the_next_task_leads_when_the_leader_is_killed() {
    let lab = Lab::new(&[
        ("T-001", Some("one.rs")),
        ("T-002", Some("two.rs")),
        ("T-003", Some("three.rs")),
    ]);
    lab.block("T-001");
    let holder = lab.check_line().acquire("T-009", |_| {}).unwrap();
    let mut lands = lab.start_in_line(&["T-001", "T-002", "T-003"]);
    drop(holder);
    wait_until("check of the group", || lab.calls().len() == 1);

    let mut leader = lands.remove(0);
    leader.child.kill().unwrap();
    leader.child.wait().unwrap();
    // The fake cargo may outlive its phase; let it end.
    lab.release("T-001");

    let next = lands.remove(0).landed();
    assert!(
        next.contains("Checking T-002 and T-003 together ("),
        "{next}"
    );
    lands.remove(0).landed();

    assert_eq!(lab.calls(), ["T-001", "T-002"]);
    let mut landed = lab.landed();
    landed.sort();
    assert_eq!(landed, ["T-002", "T-003"]);
    assert!(!lab.is_on_main("one.rs"));
}

#[test]
fn a_task_with_a_new_commit_after_its_result_is_checked_again() {
    let lab = Lab::new(&[("T-001", Some("one.rs")), ("T-002", Some("two.rs"))]);
    let land_holder = lab.land_line().acquire("T-009", |_| {}).unwrap();
    let check_holder = lab.check_line().acquire("T-009", |_| {}).unwrap();
    let lands = lab.start_in_line(&["T-001", "T-002"]);
    drop(check_holder);
    lab.wait_for_land_line(2);
    assert_eq!(lab.calls(), ["T-001"]);

    let worktree = lab.worktree("T-002");
    fs::write(worktree.join("crates/app/src/late.rs"), "// late\n").unwrap();
    git(&worktree, &["add", "."]);
    git(&worktree, &["commit", "-m", "T-002: late"]);
    drop(land_holder);
    for land in lands {
        land.landed();
    }

    // Who lands first is open. T-001 needs a new check too when T-002 was first,
    // because its late commit was not part of the group.
    assert!(lab.calls().iter().any(|task| task == "T-002"));
    let details = lab.journal("T-002");
    assert_eq!(details["land_check"]["status"], "repeated");
    assert!(details.get("checked_with").is_none(), "{details}");
    assert!(lab.is_on_main("late.rs") && lab.is_on_main("one.rs"));
}

#[test]
fn a_task_that_lands_without_a_check_does_not_void_the_pass() {
    let lab = Lab::new(&[
        ("T-001", Some("one.rs")),
        ("T-002", Some("two.rs")),
        ("T-003", None),
    ]);
    let land_holder = lab.land_line().acquire("T-009", |_| {}).unwrap();
    let check_holder = lab.check_line().acquire("T-009", |_| {}).unwrap();
    // T-003 needs no check, so it is the first in the land line.
    let text_only = lab.start("T-003");
    lab.wait_for_land_line(1);
    let lands = lab.start_in_line(&["T-001", "T-002"]);
    drop(check_holder);
    lab.wait_for_land_line(3);
    drop(land_holder);
    text_only.landed();
    for land in lands {
        land.landed();
    }

    assert_eq!(lab.calls(), ["T-001"]);
    assert_eq!(lab.landed().first().map(String::as_str), Some("T-003"));
    assert_eq!(lab.journal("T-003")["land_check"]["status"], "skipped");
    for task in ["T-001", "T-002"] {
        let details = lab.journal(task);
        assert_eq!(details["land_check"]["status"], "reused", "{task}");
        assert_eq!(
            details["checked_with"],
            serde_json::json!(["T-001", "T-002"]),
            "{task}"
        );
    }
    lab.assert_no_leftovers();
}
