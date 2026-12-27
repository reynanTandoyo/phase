//! Shared helpers of the `e2e_lifecycle_*` tests.

#![allow(dead_code)]

use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::sync::OnceLock;
use tempfile::TempDir;

pub type TestResult = Result<(), Box<dyn Error>>;

// ---------------------------------------------------------------------------
// Compiled fake executables (built once per test binary, copied per sandbox)
// ---------------------------------------------------------------------------

pub struct CompiledFakes {
    pub todo: Vec<u8>,
    pub dossier: Vec<u8>,
    pub orca: Vec<u8>,
    pub gate_script: Vec<u8>,
}

pub static COMPILED_FAKES: OnceLock<CompiledFakes> = OnceLock::new();

pub fn compiled_fakes() -> &'static CompiledFakes {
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

pub fn compile_fake(dir: &Path, name: &str, source: &str) -> Vec<u8> {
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
pub const FAKE_DOSSIER_SRC: &str = r#"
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
pub const FAKE_TODO_SRC: &str = r#"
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
pub const FAKE_ORCA_SRC: &str = r#"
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
pub const FAKE_GATE_SCRIPT_SRC: &str = r#"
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
pub const INIT_TEST_CMD: &str = "\ntest_cmd = \"phase test-changed\"";

// ---------------------------------------------------------------------------
// Per-test sandbox
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct FakeTask {
    pub id: String,
    pub title: String,
    pub status: String,
    pub difficulty: Option<u8>,
    pub done_by: Option<String>,
}

impl FakeTask {
    pub fn open(id: &str, title: &str, difficulty: u8) -> Self {
        Self {
            id: id.to_owned(),
            title: title.to_owned(),
            status: "open".to_owned(),
            difficulty: Some(difficulty),
            done_by: None,
        }
    }
}

pub struct E2eEnv {
    pub _tmp: TempDir,
    pub root: PathBuf,
    pub worktrees_dir: PathBuf,
    pub bin_dir: PathBuf,
    pub state_dir: PathBuf,
    pub todo_ready: PathBuf,
    pub dossier_ready: PathBuf,
    pub todo_tasks: PathBuf,
    pub orca_log: PathBuf,
    pub tasks: Vec<FakeTask>,
}
