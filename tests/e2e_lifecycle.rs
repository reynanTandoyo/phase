//! Full end-to-end delivery lifecycle and linked-worktree integration test suite (T-028).
//!
//! Drives the compiled `phase` binary via `assert_cmd` against temporary git
//! repositories with fake `todo`, `dossier`, `orca` and test/build/live-check
//! executables compiled once with `rustc` and placed first on `PATH` (so bare
//! executable names resolve reliably on Windows as well as Unix).

use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Output, Stdio};
use std::sync::OnceLock;

use assert_cmd::Command as AssertCommand;
use phase::error::{EXIT_OK, EXIT_REFUSED, EXIT_USAGE};
use phase::git::Repo;
use phase::integrity;
use phase::lock::FileLock;
use phase::state::StateStore;
use serde_json::{Value, json};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

// ---------------------------------------------------------------------------
// Compiled fake executables (built once per test binary, copied per sandbox)
// ---------------------------------------------------------------------------

struct CompiledFakes {
    todo: Vec<u8>,
    dossier: Vec<u8>,
    orca: Vec<u8>,
    gate_script: Vec<u8>,
}

static COMPILED_FAKES: OnceLock<CompiledFakes> = OnceLock::new();

fn compiled_fakes() -> &'static CompiledFakes {
    COMPILED_FAKES.get_or_init(|| {
        let build_dir = TempDir::new().expect("create temp dir for fake binaries");
        CompiledFakes {
            todo: compile_fake(build_dir.path(), "todo", FAKE_TODO_SRC),
            dossier: compile_fake(build_dir.path(), "dossier", FAKE_DOSSIER_SRC),
            orca: compile_fake(build_dir.path(), "orca", FAKE_ORCA_SRC),
            gate_script: compile_fake(build_dir.path(), "gate-script", FAKE_GATE_SCRIPT_SRC),
        }
    })
}

fn compile_fake(dir: &Path, name: &str, source: &str) -> Vec<u8> {
    let src_path = dir.join(format!("{name}.rs"));
    let exe_path = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    fs::write(&src_path, source).expect("write fake tool source");

    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| OsString::from("rustc"));
    let output = Process::new(rustc)
        .arg("--edition=2021")
        .arg("-o")
        .arg(&exe_path)
        .arg(&src_path)
        .stdin(Stdio::null())
        .output()
        .expect("spawn rustc for fake tool");

    assert!(
        output.status.success(),
        "rustc failed to build fake {name}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::read(&exe_path).expect("read compiled fake binary")
}

/// Fake `dossier` binary, ready when the marker file in `FAKE_DOSSIER_READY`
/// exists:
/// - `found ... --task <id>`: records a finding linked to `<id>` in
///   `findings.txt` next to the marker file
/// - `list [--task <id>] ... --json`: lists the recorded findings (of `<id>`
///   only, with `--task`) in a `dossier.list.v1` envelope
/// - anything else (`where --json`): `{"ok":true,"data":{"running_version":"1.8.0"}}`
const FAKE_DOSSIER_SRC: &str = r#"
use std::fs;
use std::io::Write;
use std::path::Path;

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == flag)
        .and_then(|index| args.get(index + 1))
        .cloned()
}

fn main() {
    let marker = std::env::var_os("FAKE_DOSSIER_READY");
    let ready = marker
        .as_ref()
        .map(|path| Path::new(path).is_file())
        .unwrap_or(false);
    if !ready {
        println!("{{\"ok\":false}}");
        std::process::exit(1);
    }
    let marker = marker.unwrap();
    let findings = Path::new(&marker)
        .parent()
        .expect("marker has a parent")
        .join("findings.txt");
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("found") => {
            let task = flag_value(&args, "--task").unwrap_or_default();
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&findings)
                .expect("open findings file");
            writeln!(file, "{task}").expect("record finding");
            println!("{{\"ok\":true}}");
        }
        Some("list") => {
            let wanted = flag_value(&args, "--task");
            let recorded = fs::read_to_string(&findings).unwrap_or_default();
            let entries: Vec<String> = recorded
                .lines()
                .enumerate()
                .filter(|(_, task)| wanted.as_deref().map_or(true, |want| want == *task))
                .map(|(index, _)| {
                    format!(
                        "{{\"id\":\"FND-{:03}\",\"kind\":\"finding\",\"status\":\"draft\"}}",
                        index + 1
                    )
                })
                .collect();
            println!(
                "{{\"data\":[{}],\"ok\":true,\"schema\":\"dossier.list.v1\",\"warnings\":[]}}",
                entries.join(",")
            );
        }
        _ => println!("{{\"ok\":true,\"data\":{{\"running_version\":\"1.8.0\"}}}}"),
    }
}
"#;

/// Fake `todo` binary:
/// - `where --json`: ready when `FAKE_TODO_READY` exists
/// - `show <id> --json`: reads TSV task file at `FAKE_TODO_TASKS`
/// - `list [--status all] --json`: returns all tasks from `FAKE_TODO_TASKS`
/// - `brief <id>`: returns a brief string for `<id>`
/// - `verify --wave --json`: returns an empty passing `todo.verify.v1` wave
///
/// TSV format per line: `ID\tTITLE\tSTATUS\tDIFFICULTY\tDONE_BY`
const FAKE_TODO_SRC: &str = r#"
use std::fs;
use std::path::Path;

struct Task {
    id: String,
    title: String,
    status: String,
    difficulty: Option<u8>,
    done_by: Option<String>,
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

fn load_tasks() -> Vec<Task> {
    let Ok(path) = std::env::var("FAKE_TODO_TASKS") else {
        return Vec::new();
    };
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 3 {
            continue;
        }
        let difficulty = parts
            .get(3)
            .and_then(|s| s.trim().parse::<u8>().ok());
        let done_by = parts
            .get(4)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        out.push(Task {
            id: parts[0].trim().to_owned(),
            title: parts[1].trim().to_owned(),
            status: parts[2].trim().to_owned(),
            difficulty,
            done_by,
        });
    }
    out
}

fn task_json(task: &Task) -> String {
    let diff = match task.difficulty {
        Some(n) => n.to_string(),
        None => "null".to_owned(),
    };
    let notes = match &task.done_by {
        Some(agent) => format!(
            "[{{\"agent\":\"{}\",\"text\":\"done: completed\"}}]",
            escape_json(agent)
        ),
        None => "[]".to_owned(),
    };
    format!(
        "{{\"id\":\"{}\",\"title\":\"{}\",\"status\":\"{}\",\"difficulty\":{},\"notes\":{}}}",
        escape_json(&task.id),
        escape_json(&task.title),
        escape_json(&task.status),
        diff,
        notes
    )
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let sub = args.first().map(String::as_str).unwrap_or("");
    match sub {
        "where" => {
            let ready = std::env::var_os("FAKE_TODO_READY")
                .map(|path| Path::new(&path).is_file())
                .unwrap_or(false);
            if ready {
                println!("{{\"ok\":true,\"data\":{{\"running_version\":\"1.8.0\"}}}}");
            } else {
                println!("{{\"ok\":false}}");
                std::process::exit(1);
            }
        }
        "show" => {
            let id = args.get(1).map(String::as_str).unwrap_or("");
            let tasks = load_tasks();
            if let Some(task) = tasks.iter().find(|t| t.id.eq_ignore_ascii_case(id)) {
                println!("{{\"ok\":true,\"data\":{}}}", task_json(task));
            } else {
                println!(
                    "{{\"ok\":false,\"error\":{{\"code\":\"NOT_FOUND\",\"message\":\"task {} not found\",\"task\":\"{}\"}}}}",
                    escape_json(id),
                    escape_json(id)
                );
                std::process::exit(1);
            }
        }
        "list" => {
            let tasks = load_tasks();
            let rendered: Vec<String> = tasks.iter().map(task_json).collect();
            println!("{{\"ok\":true,\"data\":{{\"tasks\":[{}]}}}}", rendered.join(","));
        }
        "brief" => {
            let id = args.get(1).map(String::as_str).unwrap_or("");
            let tasks = load_tasks();
            if let Some(task) = tasks.iter().find(|t| t.id.eq_ignore_ascii_case(id)) {
                println!(
                    "{} · {}\nFiles you may change (files):\n- src/{}.rs",
                    task.id,
                    task.title,
                    task.id.to_ascii_lowercase()
                );
            } else {
                eprintln!("task {id} not found");
                std::process::exit(1);
            }
        }
        "verify" => {
            println!(
                "{{\"schema\":\"todo.verify.v1\",\"ok\":true,\"data\":{{\"checked\":0,\"passed\":[],\"failed\":[],\"given_back\":[]}},\"warnings\":[]}}"
            );
        }
        other => {
            eprintln!("fake todo: unsupported subcommand {other}");
            std::process::exit(2);
        }
    }
}
"#;

/// Fake `orca` binary:
/// - `orca agent installed --json`: reports both `claude` and `antigravity`
/// - `orca orchestration worker-start ...`: appends tab-separated args to
///   `FAKE_ORCA_LOG` and returns `{"ok":true,"result":{"dispatch_id":"disp-e2e"}}`
///   plus, when `FAKE_ORCA_WORKTREE_DIR` is set, the receipt's `worktreePath`
///   (`<dir>/<--name>`) and `branch` (`feat/<--name>`), as real Orca names them
const FAKE_ORCA_SRC: &str = r#"
use std::fs::OpenOptions;
use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("agent") {
        println!("{{\"ok\":true,\"result\":{{\"agents\":[{{\"id\":\"claude\",\"name\":\"Claude\"}},{{\"id\":\"antigravity\",\"name\":\"Antigravity\"}}]}}}}");
        return;
    }
    if let Ok(log_path) = std::env::var("FAKE_ORCA_LOG") {
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log_path) {
            let _ = writeln!(file, "{}", args.join("\t"));
        }
    }
    let name = args
        .iter()
        .position(|arg| arg == "--name")
        .and_then(|index| args.get(index + 1))
        .cloned();
    match (std::env::var("FAKE_ORCA_WORKTREE_DIR"), name) {
        (Ok(dir), Some(name)) => {
            let path = std::path::Path::new(&dir).join(&name);
            let path = path.to_string_lossy().replace('\\', "/");
            println!(
                "{{\"ok\":true,\"result\":{{\"dispatch_id\":\"disp-e2e\",\"worktreePath\":\"{path}\",\"branch\":\"feat/{name}\"}}}}"
            );
        }
        _ => println!("{{\"ok\":true,\"result\":{{\"dispatch_id\":\"disp-e2e\"}}}}"),
    }
}
"#;

/// Fake test/build/live-check runner: `gate-script <target>` fails with exit 1
/// when `<FAKE_SCRIPT_DIR>/<target>.fail` exists, otherwise exits 0.
const FAKE_GATE_SCRIPT_SRC: &str = r#"
use std::path::PathBuf;

fn main() {
    let target = std::env::args().nth(1).unwrap_or_else(|| "default".to_owned());
    let dir = std::env::var_os("FAKE_SCRIPT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    if dir.join(format!("{target}.fail")).is_file() {
        eprintln!("gate-script: {target} failed");
        std::process::exit(1);
    }
    println!("gate-script: {target} passed");
}
"#;

/// The test_cmd line that `phase init` writes for a Rust project.
const INIT_TEST_CMD: &str = "\ntest_cmd = \"phase test-changed\"";

// ---------------------------------------------------------------------------
// Per-test sandbox
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct FakeTask {
    id: String,
    title: String,
    status: String,
    difficulty: Option<u8>,
    done_by: Option<String>,
}

impl FakeTask {
    fn open(id: &str, title: &str, difficulty: u8) -> Self {
        Self {
            id: id.to_owned(),
            title: title.to_owned(),
            status: "open".to_owned(),
            difficulty: Some(difficulty),
            done_by: None,
        }
    }
}

struct E2eEnv {
    _tmp: TempDir,
    root: PathBuf,
    worktrees_dir: PathBuf,
    bin_dir: PathBuf,
    state_dir: PathBuf,
    todo_ready: PathBuf,
    dossier_ready: PathBuf,
    todo_tasks: PathBuf,
    orca_log: PathBuf,
    tasks: Vec<FakeTask>,
}

impl E2eEnv {
    fn new() -> Result<Self, Box<dyn Error>> {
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

        git(&root, &["init", "-q", "-b", "main"]);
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

    fn init_prereqs(&self) -> Result<(), Box<dyn Error>> {
        fs::write(&self.todo_ready, "ready\n")?;
        fs::write(&self.dossier_ready, "ready\n")?;
        Ok(())
    }

    fn set_tasks(&mut self, tasks: Vec<FakeTask>) -> Result<(), Box<dyn Error>> {
        self.tasks = tasks;
        self.flush_tasks()
    }

    fn mark_done(&mut self, id: &str, done_by: &str) -> Result<(), Box<dyn Error>> {
        let task = self
            .tasks
            .iter_mut()
            .find(|t| t.id.eq_ignore_ascii_case(id))
            .ok_or_else(|| format!("task {id} not found in test fixture"))?;
        task.status = "done".to_owned();
        task.done_by = Some(done_by.to_owned());
        self.flush_tasks()
    }

    fn add_task(&mut self, task: FakeTask) -> Result<(), Box<dyn Error>> {
        self.tasks.push(task);
        self.flush_tasks()
    }

    fn flush_tasks(&self) -> Result<(), Box<dyn Error>> {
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

    fn set_script_fail(&self, target: &str, fail: bool) -> Result<(), Box<dyn Error>> {
        let marker = self.state_dir.join(format!("{target}.fail"));
        if fail {
            fs::write(&marker, "fail\n")?;
        } else if marker.exists() {
            fs::remove_file(&marker)?;
        }
        Ok(())
    }

    fn path_env(&self) -> Result<OsString, Box<dyn Error>> {
        let mut paths = vec![self.bin_dir.clone()];
        if let Some(existing) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&existing));
        }
        Ok(std::env::join_paths(paths)?)
    }

    fn cmd(&self, dir: &Path) -> Result<AssertCommand, Box<dyn Error>> {
        let mut cmd = AssertCommand::new(env!("CARGO_BIN_EXE_phase"));
        cmd.env("PATH", self.path_env()?)
            .env("FAKE_TODO_READY", &self.todo_ready)
            .env("FAKE_DOSSIER_READY", &self.dossier_ready)
            .env("FAKE_TODO_TASKS", &self.todo_tasks)
            .env("FAKE_ORCA_LOG", &self.orca_log)
            .env("FAKE_ORCA_WORKTREE_DIR", &self.worktrees_dir)
            .env("FAKE_SCRIPT_DIR", &self.state_dir)
            .arg("--dir")
            .arg(dir);
        Ok(cmd)
    }

    /// Runs the fake `dossier` binary with `args` in the repository root.
    fn dossier(&self, args: &[&str]) -> Result<Output, Box<dyn Error>> {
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

    fn phase_json(&self, args: &[&str]) -> Result<(i32, Value), Box<dyn Error>> {
        self.phase_json_in(&self.root, args)
    }

    fn phase_json_in(&self, dir: &Path, args: &[&str]) -> Result<(i32, Value), Box<dyn Error>> {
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

    fn phase_json_with_stdin(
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

    fn run_guard(&self, payload: &Value) -> Result<Output, Box<dyn Error>> {
        let body = serde_json::to_string(payload)?;
        let output = self
            .cmd(&self.root)?
            .arg("guard")
            .write_stdin(body)
            .output()?;
        Ok(output)
    }

    fn configure_commands_and_hooks(&self) -> Result<(), Box<dyn Error>> {
        self.configure_with_test_cmd("test_cmd = \"gate-script test\"")
    }

    /// Sets the commands in the `phase.toml` that `phase init` wrote, with
    /// `test_cmd` as the whole test_cmd line, and installs the hooks.
    fn configure_with_test_cmd(&self, test_cmd: &str) -> Result<(), Box<dyn Error>> {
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

    fn commit_file(&self, rel: &str, content: &str, msg: &str) -> String {
        write_repo_file(&self.root, rel, content);
        git(&self.root, &["add", rel]);
        git(&self.root, &["commit", "-q", "-m", msg]);
        git(&self.root, &["rev-parse", "HEAD"])
    }

    fn repo(&self) -> Result<Repo, Box<dyn Error>> {
        Ok(Repo::discover(&self.root)?)
    }

    fn store(&self) -> Result<StateStore, Box<dyn Error>> {
        Ok(StateStore::from_repo(&self.repo()?))
    }

    fn orca_calls(&self) -> Result<Vec<Vec<String>>, Box<dyn Error>> {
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

fn install_binary(bin_dir: &Path, name: &str, bytes: &[u8]) -> Result<(), Box<dyn Error>> {
    let dest = bin_dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    fs::write(&dest, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

fn write_repo_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, content).expect("write repo file");
}

fn git(dir: &Path, args: &[&str]) -> String {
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

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].as_str())
}

fn assert_guard_denied(output: &Output, context: &str) -> Result<Value, Box<dyn Error>> {
    assert_eq!(
        output.status.code(),
        Some(EXIT_OK),
        "{context}: guard must exit 0 even when denying; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let body: Value = serde_json::from_slice(&output.stdout).map_err(|err| {
        format!(
            "{context}: expected deny JSON on stdout: {err}; stdout={}",
            String::from_utf8_lossy(&output.stdout)
        )
    })?;
    assert_eq!(
        body["hookSpecificOutput"]["permissionDecision"], "deny",
        "{context}: expected deny decision, got {body}"
    );
    Ok(body)
}

fn assert_guard_allowed(output: &Output, context: &str) {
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

// ---------------------------------------------------------------------------
// 1. Full end-to-end delivery lifecycle + linked worktree + journal audit
// ---------------------------------------------------------------------------

#[test]
fn e2e_full_delivery_lifecycle_and_linked_worktree() -> TestResult {
    let mut env = E2eEnv::new()?;

    // 1. Commands refused before todo and dossier are initialized.
    let (code, body) = env.phase_json(&["init"])?;
    assert_eq!(code, EXIT_USAGE, "{body}");
    assert_eq!(body["ok"], false, "{body}");
    assert_eq!(body["error"]["code"], "prereq_missing", "{body}");
    assert_eq!(
        body["error"]["fixes"],
        json!(["todo init", "dossier init --code <CODE>"]),
        "{body}"
    );

    let (code, body) = env.phase_json(&["status"])?;
    assert_eq!(code, EXIT_USAGE, "{body}");
    assert_eq!(body["error"]["code"], "prereq_missing", "{body}");

    // Initialize fake todo and dossier, then run `phase init`.
    env.init_prereqs()?;
    let (code, body) = env.phase_json(&["init"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["ok"], true, "{body}");
    assert_eq!(body["data"]["presets"], json!(["rust"]), "{body}");
    assert!(env.root.join("phase.toml").is_file());

    // Configure test/build/live-check commands and install Claude + Antigravity hooks.
    env.configure_commands_and_hooks()?;

    // Seed a level-1 task and two level-3 tasks.
    env.set_tasks(vec![
        FakeTask::open("T-001", "Level one task", 1),
        FakeTask::open("T-002", "Level three task alpha", 3),
        FakeTask::open("T-003", "Level three task beta", 3),
    ])?;

    // 2. Start cycle: first phase.toml accepted and frozen.
    let (code, body) = env.phase_json(&["start"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["phase"], "CODE", "{body}");
    assert_eq!(body["data"]["config"]["first_accept"], true, "{body}");
    assert_eq!(body["data"]["config"]["updated"], true, "{body}");

    // The cycle froze the models in force (DEC-067).
    let repo = phase::git::Repo::discover(&env.root)?;
    let state = phase::state::StateStore::from_repo(&repo).read_unlocked()?;
    assert_eq!(
        state.agent_levels,
        phase::levels::effective(&Default::default())
    );

    // 3. Dispatch level-1 and two level-3 tasks; verify DEC-016 model/effort and alternation.
    let (code, body) = env.phase_json(&["dispatch", "T-001"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["record"]["runner"], "claude", "{body}");
    assert_eq!(
        body["data"]["record"]["model"], "claude-haiku-5-5",
        "{body}"
    );
    assert_eq!(body["data"]["record"]["effort"], "xhigh", "{body}");
    assert_eq!(
        body["data"]["record"]["agent_name"], "phase-T-001-claude",
        "{body}"
    );

    let (code, body) = env.phase_json(&["dispatch", "T-002"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["record"]["runner"], "antigravity", "{body}");
    assert_eq!(
        body["data"]["record"]["model"], "gemini-4-neon-xhigh",
        "{body}"
    );
    assert_eq!(body["data"]["record"]["effort"], "default", "{body}");
    assert_eq!(
        body["data"]["record"]["agent_name"], "phase-T-002-antigravity",
        "{body}"
    );

    let (code, body) = env.phase_json(&["dispatch", "T-003"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["record"]["runner"], "claude", "{body}");
    assert_eq!(body["data"]["record"]["model"], "claude-opus-5-6", "{body}");
    assert_eq!(body["data"]["record"]["effort"], "low", "{body}");
    assert_eq!(
        body["data"]["record"]["agent_name"], "phase-T-003-claude",
        "{body}"
    );

    let orca_calls = env.orca_calls()?;
    assert_eq!(orca_calls.len(), 3, "expected 3 worker-start calls to orca");
    assert_eq!(flag_value(&orca_calls[0], "--agent"), Some("claude"));
    assert_eq!(
        flag_value(&orca_calls[0], "--model"),
        Some("claude-haiku-5-5")
    );
    assert_eq!(flag_value(&orca_calls[0], "--effort"), Some("xhigh"));

    assert_eq!(flag_value(&orca_calls[1], "--agent"), Some("antigravity"));
    assert_eq!(
        flag_value(&orca_calls[1], "--model"),
        Some("gemini-4-neon-xhigh")
    );
    assert_eq!(flag_value(&orca_calls[1], "--effort"), None);

    assert_eq!(flag_value(&orca_calls[2], "--agent"), Some("claude"));
    assert_eq!(
        flag_value(&orca_calls[2], "--model"),
        Some("claude-opus-5-6")
    );
    assert_eq!(flag_value(&orca_calls[2], "--effort"), Some("low"));

    // 4. Guard in CODE blocks direct Agent launch naming a task and blocks test runs.
    let agent_payload = json!({
        "tool_name": "Agent",
        "tool_input": {
            "prompt": "Implement T-001 directly",
            "description": "Work on T-001"
        },
        "cwd": env.root.display().to_string(),
    });
    assert_guard_denied(&env.run_guard(&agent_payload)?, "direct Agent launch")?;

    let test_run_payload = json!({
        "tool_name": "Bash",
        "tool_input": { "command": "cargo test" },
        "cwd": env.root.display().to_string(),
    });
    assert_guard_denied(&env.run_guard(&test_run_payload)?, "cargo test in CODE")?;

    // 5. Advance refused when a task was finished under another agent name; fix it.
    env.mark_done("T-001", "rogue-agent")?;
    env.mark_done("T-002", "phase-T-002-antigravity")?;
    env.mark_done("T-003", "phase-T-003-claude")?;

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "gate_refused", "{body}");
    let msg = body["error"]["message"].as_str().unwrap_or("");
    assert!(
        msg.contains("rogue-agent") && msg.contains("phase-T-001-claude"),
        "expected wrong agent refusal, got: {body}"
    );

    env.mark_done("T-001", "phase-T-001-claude")?;

    // 6. Linked worktree with unmerged commit shares state and blocks advance until merged.
    let wt_path = env.worktrees_dir.join("t-001");
    git(
        &env.root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/t-001",
            wt_path.to_str().expect("utf8 path"),
        ],
    );
    write_repo_file(
        &wt_path,
        "src/feature.rs",
        "pub fn feature() -> u32 { 1 }\n",
    );
    git(&wt_path, &["add", "src/feature.rs"]);
    git(&wt_path, &["commit", "-q", "-m", "T-001: add feature"]);

    // Linked worktree reads the shared state in <git-common-dir>/phase/.
    let (wt_code, wt_status) = env.phase_json_in(&wt_path, &["status"])?;
    assert_eq!(wt_code, EXIT_OK, "{wt_status}");
    assert_eq!(wt_status["data"]["phase"], "CODE", "{wt_status}");

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "gate_refused", "{body}");
    let msg = body["error"]["message"].as_str().unwrap_or("");
    assert!(
        msg.contains("feat/t-001") && msg.contains("not merged"),
        "expected unmerged worktree refusal, got: {body}"
    );

    // Merge the linked worktree branch into main and advance CODE -> TEST.
    git(
        &env.root,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "merge feat/t-001",
            "feat/t-001",
        ],
    );
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["from"], "CODE", "{body}");
    assert_eq!(body["data"]["to"], "TEST", "{body}");

    // 7. TEST: run test fails -> fix -> passes -> TODO.md keeps stamp fresh -> source commit makes it stale -> re-run -> advance to BUILD.
    env.set_script_fail("test", true)?;
    let (code, body) = env.phase_json(&["run", "test"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "command_failed", "{body}");

    env.set_script_fail("test", false)?;
    let (code, body) = env.phase_json(&["run", "test"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["outcome"], "pass", "{body}");

    // A TODO.md commit keeps the test stamp fresh (DEC-019 clean_ignore).
    env.commit_file("TODO.md", "# Demo tasks\n- [x] T-001\n", "update TODO.md");
    let head_after_todo = git(&env.root, &["rev-parse", "HEAD"]);
    let stamp_sha = body["data"]["stamp"]["sha"].as_str().unwrap_or("");
    assert_ne!(stamp_sha, head_after_todo);
    let repo = env.repo()?;
    assert!(
        repo.is_fresh(stamp_sha, &["TODO.md".to_owned()]),
        "TODO.md commit should keep stamp fresh"
    );

    // A source commit makes the test stamp stale and blocks `phase advance`.
    env.commit_file(
        "src/lib.rs",
        "pub fn answer() -> u32 { 43 }\n",
        "update source in TEST",
    );
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "gate_refused", "{body}");
    let msg = body["error"]["message"].as_str().unwrap_or("");
    assert!(
        msg.contains("stale"),
        "expected stale stamp refusal: {body}"
    );

    // Re-run tests, then commit another TODO.md update and verify `phase advance` still succeeds.
    let (code, body) = env.phase_json(&["run", "test"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["outcome"], "pass", "{body}");

    env.commit_file(
        "TODO.md",
        "# Demo tasks\n- [x] T-001\n- [x] T-002\n",
        "second TODO.md update",
    );
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["from"], "TEST", "{body}");
    assert_eq!(body["data"]["to"], "BUILD", "{body}");

    // 8. BUILD: run build fails and bounces to CODE -> fix -> re-test -> build passes -> advance to LIVE_TEST.
    env.set_script_fail("build", true)?;
    let (code, body) = env.phase_json(&["run", "build"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "command_failed", "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("bounced back to CODE"),
        "{body}"
    );

    let (code, status) = env.phase_json(&["status"])?;
    assert_eq!(code, EXIT_OK, "{status}");
    assert_eq!(status["data"]["phase"], "CODE", "{status}");

    // Fix build, commit, advance CODE -> TEST, re-test, advance TEST -> BUILD, run build, advance BUILD -> LIVE_TEST.
    env.set_script_fail("build", false)?;
    env.commit_file(
        "src/lib.rs",
        "pub fn answer() -> u32 { 44 }\n",
        "fix build failure",
    );

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["to"], "TEST", "{body}");

    let (code, body) = env.phase_json(&["run", "test"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["outcome"], "pass", "{body}");

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["to"], "BUILD", "{body}");

    let (code, body) = env.phase_json(&["run", "build"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["outcome"], "pass", "{body}");

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["from"], "BUILD", "{body}");
    assert_eq!(body["data"]["to"], "LIVE_TEST", "{body}");
    assert_eq!(body["data"]["live_start_max_task_id"], 3, "{body}");

    // 9. LIVE_TEST: guard blocks source edit, allows TODO.md.
    let src_edit = json!({
        "tool_name": "Edit",
        "tool_input": {
            "file_path": "src/lib.rs",
            "old_string": "44",
            "new_string": "45"
        },
        "cwd": env.root.display().to_string(),
    });
    assert_guard_denied(&env.run_guard(&src_edit)?, "source edit in LIVE_TEST")?;

    let todo_edit = json!({
        "tool_name": "Edit",
        "tool_input": {
            "file_path": "TODO.md",
            "old_string": "# Demo tasks",
            "new_string": "# Demo tasks (updated)"
        },
        "cwd": env.root.display().to_string(),
    });
    assert_guard_allowed(&env.run_guard(&todo_edit)?, "TODO.md edit in LIVE_TEST");

    // 10. live-check fails -> advance refused until a todo task is added and linked to a
    //     dossier finding -> advance to DONE (bugs_filed).
    env.set_script_fail("live", true)?;
    let (code, body) = env.phase_json(&["run", "live-check"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["outcome"], "fail", "{body}");

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "gate_refused", "{body}");

    // A task filed in todo without a linked dossier finding still blocks DONE (DEC-027).
    env.add_task(FakeTask::open("T-004", "Fix live-check regression", 2))?;
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "gate_refused", "{body}");
    let message = body["error"]["message"].as_str().unwrap_or("");
    assert!(
        message.contains("task T-004 (Fix live-check regression) was filed during LIVE_TEST but has no dossier finding (DEC-027)"),
        "{body}"
    );

    let found = env.dossier(&[
        "found",
        "live-check regression",
        "--task",
        "T-004",
        "--topic",
        "cli",
        "--evidence",
        "phase run live-check failed",
    ])?;
    assert!(found.status.success(), "{found:?}");

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["from"], "LIVE_TEST", "{body}");
    assert_eq!(body["data"]["to"], "DONE", "{body}");
    assert_eq!(body["data"]["outcome"], "bugs_filed", "{body}");

    // 11. Assert journal.jsonl holds the complete ordered, hash-chained audit trail
    //     and no temp files or held locks remain.
    let store = env.store()?;
    integrity::verify(&store)?;

    let entries = store.read_journal()?;
    let actions: Vec<&str> = entries.iter().map(|e| e.action.as_str()).collect();
    assert_eq!(
        actions,
        vec![
            "start",
            "dispatch",
            "dispatch",
            "dispatch",
            "advance",        // CODE -> TEST
            "run_test",       // failed test run, journaled too (DEC-040)
            "run_test",       // first passing test
            "run_test",       // re-run after stale source commit
            "advance",        // TEST -> BUILD
            "build_bounce",   // BUILD -> CODE
            "advance",        // CODE -> TEST
            "run_test",       // re-test after build fix
            "advance",        // TEST -> BUILD
            "run_build",      // build passes
            "advance",        // BUILD -> LIVE_TEST
            "run_live_check", // live-check fails (Fail stamp)
            "advance",        // LIVE_TEST -> DONE (bugs_filed)
        ]
    );

    let mut expected_prev: Option<&str> = None;
    for entry in &entries {
        assert_eq!(entry.prev_hash.as_deref(), expected_prev);
        assert!(entry.state_hash.is_some());
        assert!(entry.hash.is_some());
        expected_prev = entry.hash.as_deref();
    }
    let final_state = store.read_unlocked()?;
    assert_eq!(final_state.journal_head.as_deref(), expected_prev);

    // No atomic-write temp files remain in `<git-common-dir>/phase/`.
    for entry in fs::read_dir(store.phase_dir())? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        assert!(
            !name.ends_with(".tmp"),
            "unexpected leftover temp file in phase dir: {name}"
        );
    }
    // The OS lock on `state.lock` is released (non-blocking acquire succeeds).
    let lock = FileLock::try_acquire(store.lock_path())?;
    drop(lock);

    Ok(())
}

// ---------------------------------------------------------------------------
// 2. Loosening phase.toml change refuses the next `phase start`
// ---------------------------------------------------------------------------

#[test]
fn loosening_phase_toml_refuses_next_start() -> TestResult {
    let env = E2eEnv::new()?;
    env.init_prereqs()?;

    let (code, body) = env.phase_json(&["init"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    env.configure_commands_and_hooks()?;

    // Run a clean cycle with no open tasks to reach DONE.
    let (code, body) = env.phase_json(&["start"])?;
    assert_eq!(code, EXIT_OK, "{body}");

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}"); // CODE -> TEST
    let (code, body) = env.phase_json(&["run", "test"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}"); // TEST -> BUILD
    let (code, body) = env.phase_json(&["run", "build"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}"); // BUILD -> LIVE_TEST
    let (code, body) = env.phase_json(&["run", "live-check"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}"); // LIVE_TEST -> DONE
    assert_eq!(body["data"]["to"], "DONE", "{body}");
    assert_eq!(body["data"]["outcome"], "clean", "{body}");

    // Loosen phase.toml by disabling agent dispatch enforcement.
    let config_path = env.root.join("phase.toml");
    let config = fs::read_to_string(&config_path)?;
    let loosened = config.replace("enforce = true", "enforce = false");
    assert_ne!(config, loosened, "phase.toml should contain enforce = true");
    fs::write(&config_path, loosened)?;

    let (code, diff) = env.phase_json(&["config", "diff"])?;
    assert_eq!(code, EXIT_OK, "{diff}");
    assert_eq!(diff["data"]["has_loosening"], true, "{diff}");

    let (code, body) = env.phase_json(&["start"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["ok"], false, "{body}");
    assert_eq!(body["error"]["code"], "gate_refused", "{body}");
    assert_eq!(
        body["error"]["hint"], "phase config accept",
        "expected owner accept hint: {body}"
    );

    Ok(())
}

// ---------------------------------------------------------------------------
// 3. Hand-editing state.json refuses advance while guard fails open
// ---------------------------------------------------------------------------

#[test]
fn hand_edited_state_refuses_advance_while_guard_fails_open() -> TestResult {
    let env = E2eEnv::new()?;
    env.init_prereqs()?;

    let (code, body) = env.phase_json(&["init"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    env.configure_commands_and_hooks()?;

    let (code, body) = env.phase_json(&["start"])?;
    assert_eq!(code, EXIT_OK, "{body}");

    let store = env.store()?;
    let original_state = fs::read_to_string(store.state_path())?;

    // Case A: valid JSON hand-edited so the hash chain no longer matches.
    // `gates::check_advance` propagates `integrity::verify` as `integrity_error`
    // pointing to `phase repair`, while the guard never runs `integrity::verify`.
    let tampered = original_state.replace("\"CODE\"", "\"TEST\"");
    assert_ne!(tampered, original_state);
    fs::write(store.state_path(), tampered)?;

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "integrity_error", "{body}");
    let msg = body["error"]["message"].as_str().unwrap_or("");
    assert!(
        msg.contains("hash mismatch"),
        "expected hash mismatch message: {body}"
    );
    let fixes = body["error"]["fixes"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        fixes.iter().any(|f| f.as_str() == Some("phase repair")),
        "expected phase repair fix: {body}"
    );

    // Case B: corrupt JSON in state.json makes `advance` refuse directly with
    // `integrity_error` while `phase guard` fails open (exit 0, empty stdout,
    // one-line warning on stderr).
    fs::write(store.state_path(), "{corrupt state json")?;

    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "integrity_error", "{body}");

    let payload = json!({
        "tool_name": "Bash",
        "tool_input": { "command": "cargo test" },
        "cwd": env.root.display().to_string(),
    });
    let guard_out = env.run_guard(&payload)?;
    assert_guard_allowed(&guard_out, "guard fail-open on corrupt state.json");
    let stderr = String::from_utf8_lossy(&guard_out.stderr);
    assert!(
        stderr.contains("phase guard:") && stderr.contains("allowing the tool call"),
        "expected fail-open warning on stderr, got: {stderr}"
    );

    Ok(())
}

// ---------------------------------------------------------------------------
// 4. `off` and `set --force` refuse with OwnerRequired under piped stdin
// ---------------------------------------------------------------------------

#[test]
fn off_and_set_force_refuse_with_owner_required_under_piped_stdin() -> TestResult {
    let env = E2eEnv::new()?;
    env.init_prereqs()?;

    let (code, body) = env.phase_json(&["init"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    env.configure_commands_and_hooks()?;

    let (code, body) = env.phase_json(&["start"])?;
    assert_eq!(code, EXIT_OK, "{body}");

    let (code, body) = env.phase_json_with_stdin(&["off"], "yes-off\n")?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["ok"], false, "{body}");
    assert_eq!(body["error"]["code"], "owner_required", "{body}");
    assert_eq!(body["error"]["hint"], "phase off", "{body}");

    let (code, body) = env.phase_json_with_stdin(
        &["set", "done", "--force", "--reason", "bypass"],
        "yes-set\n",
    )?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["ok"], false, "{body}");
    assert_eq!(body["error"]["code"], "owner_required", "{body}");
    assert!(
        body["error"]["hint"]
            .as_str()
            .unwrap_or("")
            .contains("phase set done --force"),
        "{body}"
    );

    // State remains CODE and hash chain remains intact.
    let store = env.store()?;
    integrity::verify(&store)?;
    assert_eq!(store.read_unlocked()?.phase.as_str(), "CODE");

    Ok(())
}

// ---------------------------------------------------------------------------
// 5. The test_cmd of `phase init` works from the first cycle; a whole-suite one
//    is refused (DEC-079)
// ---------------------------------------------------------------------------

#[test]
fn the_first_cycle_after_init_gets_its_stamp_through_test_changed() -> TestResult {
    let env = E2eEnv::new()?;
    env.init_prereqs()?;
    // `phase test-changed` in test_cmd is the binary under test.
    install_binary(
        &env.bin_dir,
        "phase",
        &fs::read(env!("CARGO_BIN_EXE_phase"))?,
    )?;
    write_repo_file(&env.root, ".gitignore", "target/\n");
    write_repo_file(
        &env.root,
        "tests/answer.rs",
        "#[test]\nfn is_the_answer() {\n    assert_eq!(demo::answer(), 42);\n}\n",
    );
    let lockfile = Process::new("cargo")
        .arg("generate-lockfile")
        .current_dir(&env.root)
        .output()?;
    assert!(lockfile.status.success(), "{lockfile:?}");

    let (code, body) = env.phase_json(&["init"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    env.configure_with_test_cmd("test_cmd = \"cargo test\"")?;

    let (code, body) = env.phase_json(&["start"])?;
    assert_eq!(code, EXIT_REFUSED, "{body}");
    assert_eq!(body["error"]["code"], "gate_refused", "{body}");
    let line = INIT_TEST_CMD.trim_start();
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("the tests of rust") && message.contains(line)),
        "{body}"
    );
    assert_eq!(body["error"]["fixes"], json!([line]), "{body}");
    assert_eq!(env.store()?.read_unlocked()?.phase.as_str(), "OFF");

    // The tracer has its own tests; without it this one is quick.
    let config_path = env.root.join("phase.toml");
    let config = fs::read_to_string(&config_path)?;
    let config = config.replace("\ntest_cmd = \"cargo test\"", INIT_TEST_CMD);
    fs::write(
        &config_path,
        format!("{config}\n[test_select]\ntracer = \"off\"\n"),
    )?;
    git(
        &env.root,
        &["commit", "-q", "-am", "test_cmd of phase init"],
    );

    let (code, body) = env.phase_json(&["start"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    let (code, body) = env.phase_json(&["run", "test"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["outcome"], "pass", "{body}");
    assert_eq!(
        body["data"]["selection"]["stacks"],
        json!({ "rust": { "units": 1, "picked": 1, "skipped": 0 } }),
        "{body}"
    );
    let (code, body) = env.phase_json(&["advance"])?;
    assert_eq!(code, EXIT_OK, "{body}");
    assert_eq!(body["data"]["to"], "BUILD", "{body}");

    Ok(())
}
