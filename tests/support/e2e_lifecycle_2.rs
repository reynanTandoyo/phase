//! Shared helpers of the `e2e_lifecycle_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use super::support1::*;
use assert_cmd::Command as AssertCommand;
use phase::error::EXIT_OK;
use phase::git::Repo;
use phase::state::StateStore;
use serde_json::Value;
use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::{Command as Process, Output, Stdio};
use tempfile::TempDir;

impl E2eEnv {
    pub fn new() -> Result<Self, Box<dyn Error>> {
        let tmp = TempDir::new()?;
        let root = tmp.path().join("repo");
        let worktrees_dir = tmp.path().join("worktrees");
        let bin_dir = tmp.path().join("bin");
        let state_dir = tmp.path().join("fake-state");

        fs::create_dir_all(&root)?;
        fs::create_dir_all(&worktrees_dir)?;
        fs::create_dir_all(&bin_dir)?;
        fs::create_dir_all(&state_dir)?;

        let fakes = compiled_fakes();
        install_binary(&bin_dir, "todo", &fakes.todo)?;
        install_binary(&bin_dir, "dossier", &fakes.dossier)?;
        install_binary(&bin_dir, "orca", &fakes.orca)?;
        install_binary(&bin_dir, "gate-script", &fakes.gate_script)?;

        new_repo(&root, &[]);
        write_repo_file(
            &root,
            "Cargo.toml",
            // Without doc tests the crate has no test unit, so the lifecycle
            // tests may use a fake test_cmd (DEC-079).
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[lib]\ndoctest = false\n",
        );
        write_repo_file(&root, "src/lib.rs", "pub fn answer() -> u32 { 42 }\n");
        write_repo_file(&root, "TODO.md", "# Demo tasks\n");
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "initial commit"]);

        let todo_ready = state_dir.join("todo.ready");
        let dossier_ready = state_dir.join("dossier.ready");
        let todo_tasks = state_dir.join("tasks.tsv");
        let orca_log = state_dir.join("orca.log");
        fs::write(&todo_tasks, "")?;

        Ok(Self {
            _tmp: tmp,
            root,
            worktrees_dir,
            bin_dir,
            state_dir,
            todo_ready,
            dossier_ready,
            todo_tasks,
            orca_log,
            tasks: Vec::new(),
        })
    }

    pub fn init_prereqs(&self) -> Result<(), Box<dyn Error>> {
        fs::write(&self.todo_ready, "ready\n")?;
        fs::write(&self.dossier_ready, "ready\n")?;
        Ok(())
    }

    pub fn set_tasks(&mut self, tasks: Vec<FakeTask>) -> Result<(), Box<dyn Error>> {
        self.tasks = tasks;
        self.flush_tasks()
    }

    pub fn mark_done(&mut self, id: &str, done_by: &str) -> Result<(), Box<dyn Error>> {
        let task = self
            .tasks
            .iter_mut()
            .find(|t| t.id.eq_ignore_ascii_case(id))
            .ok_or_else(|| format!("task {id} not found in test fixture"))?;
        task.status = "done".to_owned();
        task.done_by = Some(done_by.to_owned());
        self.flush_tasks()
    }

    pub fn add_task(&mut self, task: FakeTask) -> Result<(), Box<dyn Error>> {
        self.tasks.push(task);
        self.flush_tasks()
    }

    pub fn flush_tasks(&self) -> Result<(), Box<dyn Error>> {
        let mut lines = Vec::with_capacity(self.tasks.len());
        for task in &self.tasks {
            let diff = task.difficulty.map(|n| n.to_string()).unwrap_or_default();
            let done_by = task.done_by.as_deref().unwrap_or("");
            lines.push(format!(
                "{}\t{}\t{}\t{}\t{}",
                task.id, task.title, task.status, diff, done_by
            ));
        }
        fs::write(&self.todo_tasks, lines.join("\n"))?;
        Ok(())
    }

    pub fn set_script_fail(&self, target: &str, fail: bool) -> Result<(), Box<dyn Error>> {
        let marker = self.state_dir.join(format!("{target}.fail"));
        if fail {
            fs::write(&marker, "fail\n")?;
        } else if marker.exists() {
            fs::remove_file(&marker)?;
        }
        Ok(())
    }

    pub fn path_env(&self) -> Result<OsString, Box<dyn Error>> {
        let mut paths = vec![self.bin_dir.clone()];
        if let Some(existing) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&existing));
        }
        Ok(std::env::join_paths(paths)?)
    }

    pub fn cmd(&self, dir: &Path) -> Result<AssertCommand, Box<dyn Error>> {
        let mut cmd = AssertCommand::new(env!("CARGO_BIN_EXE_phase"));
        cmd.env("PATH", self.path_env()?)
            .env("FAKE_TODO_READY", &self.todo_ready)
            .env("FAKE_DOSSIER_READY", &self.dossier_ready)
            .env("FAKE_TODO_TASKS", &self.todo_tasks)
            .env("FAKE_ORCA_LOG", &self.orca_log)
            .env("FAKE_ORCA_WORKTREE_DIR", &self.worktrees_dir)
            .env("FAKE_SCRIPT_DIR", &self.state_dir)
            // Not the queue of this PC: other tests and projects are in it.
            .env("PHASE_QUEUE_DIR", self.state_dir.join("queue"))
            .arg("--dir")
            .arg(dir);
        Ok(cmd)
    }

    /// Runs the fake `dossier` binary with `args` in the repository root.
    pub fn dossier(&self, args: &[&str]) -> Result<Output, Box<dyn Error>> {
        let exe = self
            .bin_dir
            .join(format!("dossier{}", std::env::consts::EXE_SUFFIX));
        Ok(Process::new(exe)
            .args(args)
            .current_dir(&self.root)
            .env("FAKE_DOSSIER_READY", &self.dossier_ready)
            .stdin(Stdio::null())
            .output()?)
    }

    pub fn phase_json(&self, args: &[&str]) -> Result<(i32, Value), Box<dyn Error>> {
        self.phase_json_in(&self.root, args)
    }

    pub fn phase_json_in(&self, dir: &Path, args: &[&str]) -> Result<(i32, Value), Box<dyn Error>> {
        let output = self
            .cmd(dir)?
            .arg("--json")
            .args(args)
            .write_stdin("")
            .output()?;
        let code = output.status.code().unwrap_or(-1);
        let value: Value = serde_json::from_slice(&output.stdout).map_err(|err| {
            format!(
                "invalid JSON from `phase --json {}` (exit {code}): {err}\nstdout: {}\nstderr: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        })?;
        Ok((code, value))
    }

    pub fn phase_json_with_stdin(
        &self,
        args: &[&str],
        stdin_text: &str,
    ) -> Result<(i32, Value), Box<dyn Error>> {
        let output = self
            .cmd(&self.root)?
            .arg("--json")
            .args(args)
            .write_stdin(stdin_text)
            .output()?;
        let code = output.status.code().unwrap_or(-1);
        let value: Value = serde_json::from_slice(&output.stdout).map_err(|err| {
            format!(
                "invalid JSON from `phase --json {}` (exit {code}): {err}\nstdout: {}\nstderr: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        })?;
        Ok((code, value))
    }

    pub fn run_guard(&self, payload: &Value) -> Result<Output, Box<dyn Error>> {
        let body = serde_json::to_string(payload)?;
        let output = self
            .cmd(&self.root)?
            .arg("guard")
            .write_stdin(body)
            .output()?;
        Ok(output)
    }

    pub fn configure_commands_and_hooks(&self) -> Result<(), Box<dyn Error>> {
        self.configure_with_test_cmd("test_cmd = \"gate-script test\"")
    }

    /// Sets the commands in the `phase.toml` that `phase init` wrote, with
    /// `test_cmd` as the whole test_cmd line, and installs the hooks.
    pub fn configure_with_test_cmd(&self, test_cmd: &str) -> Result<(), Box<dyn Error>> {
        let config_path = self.root.join("phase.toml");
        let original = fs::read_to_string(&config_path)?;
        assert!(original.contains(INIT_TEST_CMD), "{original}");
        let updated = original
            .replace(INIT_TEST_CMD, &format!("\n{test_cmd}"))
            .replace(
                "# build_cmd = \"<command that builds the project>\"",
                "build_cmd = \"gate-script build\"",
            )
            .replace(
                "live_check_cmd = \"\"",
                "live_check_cmd = \"gate-script live\"",
            );
        fs::write(&config_path, updated)?;

        let (code, body) = self.phase_json(&["hooks", "install"])?;
        assert_eq!(code, EXIT_OK, "hooks install failed: {body}");
        assert_eq!(body["ok"], true, "{body}");

        git(&self.root, &["add", "-A"]);
        git(
            &self.root,
            &["commit", "-q", "-m", "configure phase.toml and hooks"],
        );
        Ok(())
    }

    pub fn commit_file(&self, rel: &str, content: &str, msg: &str) -> String {
        write_repo_file(&self.root, rel, content);
        git(&self.root, &["add", rel]);
        git(&self.root, &["commit", "-q", "-m", msg]);
        git(&self.root, &["rev-parse", "HEAD"])
    }

    pub fn repo(&self) -> Result<Repo, Box<dyn Error>> {
        Ok(Repo::discover(&self.root)?)
    }

    pub fn store(&self) -> Result<StateStore, Box<dyn Error>> {
        Ok(StateStore::from_repo(&self.repo()?))
    }

    pub fn orca_calls(&self) -> Result<Vec<Vec<String>>, Box<dyn Error>> {
        if !self.orca_log.exists() {
            return Ok(Vec::new());
        }
        let raw = fs::read_to_string(&self.orca_log)?;
        Ok(raw
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| line.split('\t').map(str::to_owned).collect())
            .collect())
    }
}

pub fn install_binary(bin_dir: &Path, name: &str, bytes: &[u8]) -> Result<(), Box<dyn Error>> {
    let dest = bin_dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    fs::write(&dest, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

pub fn write_repo_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, content).expect("write repo file");
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = Process::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Phase E2E",
            "-c",
            "user.email=phase-e2e@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

pub fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].as_str())
}

pub fn assert_guard_allowed(output: &Output, context: &str) {
    assert_eq!(
        output.status.code(),
        Some(EXIT_OK),
        "{context}: guard must exit 0; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stdout.is_empty(),
        "{context}: expected empty stdout on allow, got {}",
        String::from_utf8_lossy(&output.stdout)
    );
}
