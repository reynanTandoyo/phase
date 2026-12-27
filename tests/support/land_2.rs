//! Shared helpers of the `land_*` tests.

#![allow(dead_code)]

use super::support1::*;
use phase::state::StateStore;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use tempfile::TempDir;

#[path = "land_helpers.rs"]
pub mod helpers;
use helpers::helper_name;

/// Writes a check script that appends one line to `log` on every run and exits 0.
pub fn install_count_script(dir: &Path, log: &Path) -> String {
    #[cfg(windows)]
    {
        let script = dir.join("count_check.cmd");
        let content = format!(
            "@echo off\r\n>> \"{log}\" echo run\r\nexit /b 0\r\n",
            log = log.display()
        );
        fs::write(&script, content).unwrap();
        toml_cmd_path(&script)
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("count_check.sh");
        let content = format!(
            "#!/bin/sh\nprintf 'run\\n' >> \"{log}\"\nexit 0\n",
            log = log.display()
        );
        fs::write(&script, content).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
        toml_cmd_path(&script)
    }
}

pub fn count_lines(path: &Path) -> usize {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count()
}

pub fn last_land_journal_entry(store: &StateStore) -> serde_json::Value {
    fs::read_to_string(store.journal_path())
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .rfind(|entry| entry["action"] == "land")
        .expect("a land journal entry")
}

/// Commits a minimal virtual Cargo workspace with one zero-dependency crate
/// `crates/app` on `main`.
pub fn setup_virtual_rust_workspace(env: &TestRepo, lib_rs: &str) {
    let root = env.root();
    fs::write(root.join(".gitignore"), "/target/\nCargo.lock\n").unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"crates/app\"]\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("crates/app/src")).unwrap();
    fs::write(
        root.join("crates/app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(root.join("crates/app/src/lib.rs"), lib_rs).unwrap();
    git(root, &["add", ".gitignore", "Cargo.toml", "crates/app"]);
    git(root, &["commit", "-m", "setup rust workspace"]);
}

/// Environment variable telling `land_priority_helper` where to write its
/// Windows priority class.
pub const PRIORITY_OUT_ENV: &str = "PHASE_LAND_TEST_PRIORITY_OUT";

/// Stands in for `todo` and `dossier` in real-binary `phase land` tests: both
/// are ready, and `todo done` succeeds.
pub const FAKE_TODO_BIN: &str = r##"
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help") {
        println!("usage: todo done [--defer-verify]");
        return;
    }
    if args.first().is_some_and(|arg| arg == "where") {
        println!(r#"{{"ok":true,"data":{{"running_version":"1.8.0"}}}}"#);
        return;
    }
    let done = r#"{"schema":"todo.done.v1","ok":true,"data":{"id":"T-001"},"warnings":[]}"#;
    println!("{done}");
}
"##;

/// Builds a tiny cached `todo` and `dossier` into `CARGO_TARGET_TMPDIR` so real-binary
/// `phase land` runs find them on `PATH` on every platform without needing `.cmd`
/// resolution.
pub fn fake_todo_bin_dir() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let bin = Path::new(env!("CARGO_TARGET_TMPDIR")).join("land_fake_todo");
        let source = bin.join("fake_todo.rs");
        let tool = |name| bin.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        let (todo, dossier) = (tool("todo"), tool("dossier"));
        // The source is written last, so it vouches for both programs.
        let is_built = fs::read_to_string(&source).is_ok_and(|text| text == FAKE_TODO_BIN)
            && todo.exists()
            && dossier.exists();
        if !is_built {
            fs::create_dir_all(&bin).unwrap();
            let work = TempDir::new().unwrap();
            let new_source = work.path().join("fake_todo.rs");
            fs::write(&new_source, FAKE_TODO_BIN).unwrap();
            let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
            let output = Command::new(rustc)
                .arg("--edition=2021")
                .arg("-o")
                .arg(&todo)
                .arg(&new_source)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            fs::copy(&todo, &dossier).unwrap();
            fs::copy(&new_source, &source).unwrap();
        }
        bin
    })
}

/// Environment variable telling `fake_cargo_helper` where to append enter/leave events.
pub const FAKE_CARGO_LOG_ENV: &str = "PHASE_LAND_TEST_FAKE_CARGO_LOG";

/// Optional folder holding `<task>.wait` / `<task>.started` / `<task>.go` barrier files.
pub const FAKE_CARGO_BARRIER_DIR_ENV: &str = "PHASE_LAND_TEST_FAKE_CARGO_BARRIER_DIR";

/// Sentinel logged by `fake_cargo_helper` when `CARGO_TARGET_DIR` is unset or empty.
pub const UNSET_TARGET_DIR: &str = "<unset>";

pub fn parse_cargo_events(log_path: &Path) -> Vec<(String, String, String)> {
    fs::read_to_string(log_path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let mut parts = line.splitn(3, '\t');
            (
                parts.next().unwrap().to_owned(),
                parts.next().unwrap().to_owned(),
                parts.next().unwrap().to_owned(),
            )
        })
        .collect()
}

/// Installs a fake `cargo` wrapper in `dir/fake-cargo` that invokes
/// `fake_cargo_helper` in this test binary.
pub fn install_fake_cargo(dir: &Path) -> PathBuf {
    let bin_dir = dir.join("fake-cargo");
    fs::create_dir_all(&bin_dir).unwrap();
    let exe = std::env::current_exe().unwrap();
    #[cfg(windows)]
    {
        let script = bin_dir.join("cargo.cmd");
        let content = format!(
            "@echo off\r\n\"{}\" --exact {} --ignored --nocapture\r\nexit /b %errorlevel%\r\n",
            exe.display(),
            helper_name("fake_cargo_helper")
        );
        fs::write(&script, content).unwrap();
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = bin_dir.join("cargo");
        let content = format!(
            "#!/bin/sh\nexec \"{}\" --exact {} --ignored --nocapture\n",
            exe.display(),
            helper_name("fake_cargo_helper")
        );
        fs::write(&script, content).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin_dir
}

/// Runs the real `phase` binary with a fake `cargo` ahead of real `cargo` on
/// `PATH`, and `CARGO_TARGET_DIR` either removed (`None`) or set (`Some`).
pub fn run_phase_land_with_fake_cargo(
    dir: &Path,
    fake_cargo_dir: &Path,
    log_path: &Path,
    barrier_dir: Option<&Path>,
    cargo_target_dir: Option<&Path>,
    args: &[&str],
) -> std::process::Output {
    let mut paths = vec![
        fake_cargo_dir.to_path_buf(),
        fake_todo_bin_dir().to_path_buf(),
    ];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let mut command = Command::new(env!("CARGO_BIN_EXE_phase"));
    command
        .env("PATH", std::env::join_paths(paths).unwrap())
        .args(args)
        .arg("--dir")
        .arg(dir)
        .env(FAKE_CARGO_LOG_ENV, log_path)
        .env_remove("PHASE_QUEUE_TOKEN")
        .stdin(Stdio::null());
    match barrier_dir {
        Some(dir) => {
            command.env(FAKE_CARGO_BARRIER_DIR_ENV, dir);
        }
        None => {
            command.env_remove(FAKE_CARGO_BARRIER_DIR_ENV);
        }
    }
    match cargo_target_dir {
        Some(dir) => {
            command.env("CARGO_TARGET_DIR", dir);
        }
        None => {
            command.env_remove("CARGO_TARGET_DIR");
        }
    }
    command.output().unwrap()
}

/// Adds a fresh linked worktree without a `target/` folder that edits a Rust
/// source file inside `crates/app/src/`.
pub fn add_rust_worktree(env: &TestRepo, name: &str, file: &str) -> PathBuf {
    let path = env.add_empty_worktree(name);
    let rel = format!("crates/app/src/{file}");
    fs::write(path.join(&rel), "pub fn added() -> i32 { 1 }\n").unwrap();
    git(&path, &["add", &rel]);
    git(&path, &["commit", "-m", &format!("{name}: add {file}")]);
    path
}
