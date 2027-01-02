//! Shared helpers of the `probe_*` tests.

#![allow(dead_code)]

#[path = "new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use phase::accepted;
use phase::cli::{RunArgs, RunProbeArgs, RunTarget};
use phase::cmd::Ctx;
use phase::cmd::probe::PROBE_ACTION;
use phase::cmd::run::run as run_cmd;
use phase::error::PhaseError;
use phase::gates::{DossierInspector, TodoInspector};
use phase::git::Repo;
use phase::state::{CycleState, JournalEntry, PhaseKind, StateStore};
use phase::todo_cli::TaskInfo;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use tempfile::TempDir;

/// Stands in for `todo` and `dossier` when running the real `phase` binary.
pub const FAKE_TOOL: &str = r#"
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let data = match args.first().map(String::as_str) {
        Some("where") => "{\"running_version\": \"1.8.0\"}",
        Some("list") if args.iter().any(|arg| arg == "--kind") => "[]",
        Some("list") => "{\"tasks\": []}",
        _ => "{}",
    };
    println!("{{\"ok\": true, \"data\": {data}}}");
}
"#;

/// Cross-platform helper binary for deterministic probe commands without shell
/// or environment-variable races between parallel tests.
pub const PROBE_HELPER: &str = r#"
use std::env;
use std::fs;
use std::thread;
use std::time::Duration;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("ok") => {
            println!("probe ok");
        }
        Some("touch") => {
            let path = args.get(1).expect("touch needs path");
            let content = args.get(2).map(String::as_str).unwrap_or("ran");
            fs::write(path, content).expect("write marker");
        }
        Some("cwd") => {
            let path = args.get(1).expect("cwd needs path");
            let cwd = env::current_dir().expect("current_dir");
            fs::write(path, cwd.display().to_string()).expect("write cwd");
        }
        Some("sleep") => {
            let ms: u64 = args.get(1).expect("sleep needs ms").parse().expect("ms");
            println!("sleeping");
            thread::sleep(Duration::from_millis(ms));
        }
        Some("fail") => {
            let code: i32 = args.get(1).expect("fail needs code").parse().expect("code");
            let msg = args.get(2).map(String::as_str).unwrap_or("probe failed");
            eprintln!("{msg}");
            std::process::exit(code);
        }
        Some("work") => {
            let mut buf = vec![1u8; 4 * 1024 * 1024];
            let mut acc: u64 = 0;
            for _ in 0..20 {
                for byte in &mut buf {
                    *byte = byte.wrapping_add(1);
                    acc = acc.wrapping_add(u64::from(*byte));
                }
            }
            println!("work {acc}");
        }
        other => {
            eprintln!("unknown helper action: {other:?}");
            std::process::exit(2);
        }
    }
}
"#;

pub struct Tools {
    pub bin_dir: PathBuf,
    pub helper: PathBuf,
}

pub fn tools() -> &'static Tools {
    static TOOLS: OnceLock<Tools> = OnceLock::new();
    TOOLS.get_or_init(|| {
        let bin = Path::new(env!("CARGO_TARGET_TMPDIR")).join("probe_test_tools");
        let tool_src = bin.join("fake_tool.rs");
        let helper_src = bin.join("probe_helper.rs");
        let exe = |name| bin.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        let (todo, dossier, helper) = (exe("todo"), exe("dossier"), exe("probe_helper"));

        let up_to_date = fs::read_to_string(&tool_src).is_ok_and(|t| t == FAKE_TOOL)
            && fs::read_to_string(&helper_src).is_ok_and(|t| t == PROBE_HELPER)
            && todo.exists()
            && dossier.exists()
            && helper.exists();
        if !up_to_date {
            fs::create_dir_all(&bin).unwrap();
            let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
            let compile = |source_text: &str, out: &Path| {
                let work = TempDir::new().unwrap();
                let src = work.path().join("main.rs");
                fs::write(&src, source_text).unwrap();
                let output = Command::new(&rustc)
                    .arg("--edition=2021")
                    .arg("-o")
                    .arg(out)
                    .arg(&src)
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{output:?}");
            };
            compile(FAKE_TOOL, &todo);
            fs::copy(&todo, &dossier).unwrap();
            compile(PROBE_HELPER, &helper);
            fs::write(&tool_src, FAKE_TOOL).unwrap();
            fs::write(&helper_src, PROBE_HELPER).unwrap();
        }
        Tools {
            bin_dir: bin,
            helper,
        }
    })
}

pub fn helper_cmd(args: &[&str]) -> Vec<String> {
    let mut parts = vec![tools().helper.display().to_string()];
    parts.extend(args.iter().map(|s| (*s).to_owned()));
    parts
}

pub fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_PREFIX")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

pub struct NoTasks;

impl TodoInspector for NoTasks {
    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        Err(PhaseError::gate_refused(format!("no task {id}")))
    }

    fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        Ok(Vec::new())
    }

    fn max_task_id(&self) -> Result<u32, PhaseError> {
        Ok(0)
    }

    fn pending_deferred_checks(&self) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }
}

impl DossierInspector for NoTasks {
    fn findings_for_task(&self, _id: &str) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }
}

pub const DEFAULT_TOML: &str = r#"
presets = ["rust"]
test_cmd = "my-custom-test-script --all"
build_cmd = "cargo build --release"
live_check_cmd = "my-live-check --smoke"
"#;

pub struct Env {
    pub _tmp: TempDir,
    pub repo: Repo,
    pub store: StateStore,
}

impl Env {
    pub fn new(phase: PhaseKind, toml: &str) -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        new_repo(
            root,
            &[
                ("user.name", "Test User"),
                ("user.email", "test@example.com"),
            ],
        );
        fs::write(root.join("phase.toml"), toml).unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "initial commit"]);

        let repo = Repo::discover(root).unwrap();
        accepted::write_accepted_bytes(&repo, toml.as_bytes()).unwrap();
        let store = StateStore::from_repo(&repo);
        let sha = repo.head_sha().unwrap();
        let entry = JournalEntry::new(
            "orchestrator",
            "start",
            json!({
                "phase": phase,
                "cycle_id": "cycle-probe-test",
                "scope": {"only": [], "exclude": []},
                "open_at_start": [],
            }),
        );
        store
            .mutate_locked_with_journal(entry, |state| {
                state.phase = phase;
                state.cycle_id = Some("cycle-probe-test".to_owned());
                state.started_at = Some("2026-12-26T09:00:00Z".to_owned());
                state.start_sha = Some(sha);
                Ok(())
            })
            .unwrap();
        Self {
            _tmp: tmp,
            repo,
            store,
        }
    }

    pub fn state(&self) -> CycleState {
        self.store.read_unlocked().unwrap()
    }

    pub fn run_in_dir(
        &self,
        dir: &Path,
        reason: &str,
        command: Vec<String>,
    ) -> Result<phase::cmd::Report, PhaseError> {
        let args = RunArgs {
            target: RunTarget::Probe(RunProbeArgs {
                reason: reason.to_owned(),
                command,
            }),
            no_wait: false,
            priority: None,
        };
        let ctx = Ctx {
            json: true,
            dir: dir.to_path_buf(),
            quiet: true,
        };
        run_cmd(&args, &ctx)
    }

    pub fn run(
        &self,
        reason: &str,
        command: Vec<String>,
    ) -> Result<phase::cmd::Report, PhaseError> {
        self.run_in_dir(self.repo.root(), reason, command)
    }

    pub fn probe_entries(&self) -> Vec<JournalEntry> {
        self.store
            .read_journal()
            .unwrap()
            .into_iter()
            .filter(|entry| entry.action == PROBE_ACTION)
            .collect()
    }
}
