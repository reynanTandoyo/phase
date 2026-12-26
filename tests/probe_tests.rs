//! Integration tests for `phase run probe` (T-319, DEC-076, GitHub #34).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Barrier, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use phase::accepted;
use phase::cli::{RunArgs, RunProbeArgs, RunTarget, StartArgs};
use phase::cmd::Ctx;
use phase::cmd::lifecycle::{Lifecycle, run_in};
use phase::cmd::probe::{PROBE_ACTION, build_command, check_command};
use phase::cmd::run::run as run_cmd;
use phase::config::{CompiledConfig, PhaseConfig};
use phase::error::{EXIT_LOCK_BUSY, EXIT_REFUSED, EXIT_USAGE, PhaseError};
use phase::gates::{self, DossierInspector, TodoInspector};
use phase::git::{Repo, normalize_path};
use phase::integrity;
use phase::queue::{QUEUE_DIR_ENV, Queue, Request, Target};
use phase::state::{CycleState, DispatchRecord, JournalEntry, PhaseKind, StateStore};
use phase::todo_cli::TaskInfo;
use serde_json::{Value, json};
use tempfile::TempDir;

/// Stands in for `todo` and `dossier` when running the real `phase` binary.
const FAKE_TOOL: &str = r#"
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
const PROBE_HELPER: &str = r#"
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

struct Tools {
    bin_dir: PathBuf,
    helper: PathBuf,
}

fn tools() -> &'static Tools {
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

fn helper_cmd(args: &[&str]) -> Vec<String> {
    let mut parts = vec![tools().helper.display().to_string()];
    parts.extend(args.iter().map(|s| (*s).to_owned()));
    parts
}

fn git(dir: &Path, args: &[&str]) {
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

struct NoTasks;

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

const DEFAULT_TOML: &str = r#"
presets = ["rust"]
test_cmd = "my-custom-test-script --all"
build_cmd = "cargo build --release"
live_check_cmd = "my-live-check --smoke"
"#;

struct Env {
    _tmp: TempDir,
    repo: Repo,
    store: StateStore,
}

impl Env {
    fn new(phase: PhaseKind, toml: &str) -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "user.name", "Test User"]);
        git(root, &["config", "user.email", "test@example.com"]);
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

    fn state(&self) -> CycleState {
        self.store.read_unlocked().unwrap()
    }

    fn run_in_dir(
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
        };
        let ctx = Ctx {
            json: true,
            dir: dir.to_path_buf(),
            quiet: true,
        };
        run_cmd(&args, &ctx)
    }

    fn run(&self, reason: &str, command: Vec<String>) -> Result<phase::cmd::Report, PhaseError> {
        self.run_in_dir(self.repo.root(), reason, command)
    }

    fn probe_entries(&self) -> Vec<JournalEntry> {
        self.store
            .read_journal()
            .unwrap()
            .into_iter()
            .filter(|entry| entry.action == PROBE_ACTION)
            .collect()
    }
}

fn path_with_tools() -> std::ffi::OsString {
    let mut paths = vec![tools().bin_dir.clone()];
    if let Some(existing) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&existing));
    }
    std::env::join_paths(paths).unwrap()
}

// ------------------------------------------------------------------ core behavior

#[test]
fn build_command_runs_in_code_and_writes_no_stamp_or_run_record() {
    let env = Env::new(PhaseKind::Code, DEFAULT_TOML);
    let before = env.state();

    // `cargo build` is blocked directly in CODE by the Rust preset, but allowed
    // through `phase run probe` as long as it does not contain `build_cmd`
    // (`cargo build --release`).
    let report = env
        .run(
            "check cargo build options in CODE",
            vec!["cargo".to_owned(), "build".to_owned(), "--help".to_owned()],
        )
        .expect("build command should run via probe in CODE");
    assert_eq!(report.command, "run probe");
    assert_eq!(report.data["target"], "probe");
    assert_eq!(report.data["outcome"], "pass");
    assert_eq!(report.data["exit_code"], 0);
    assert_eq!(report.data["command"], "cargo build --help");
    assert_eq!(report.data["reason"], "check cargo build options in CODE");
    assert_eq!(report.data["agent"], "orchestrator");
    assert_eq!(report.data["number"], 1);
    assert_eq!(report.data["limit"], 5);
    assert!(report.data["duration_ms"].is_u64());
    assert!(report.human.contains("No stamp was recorded"));

    let after = env.state();
    assert_eq!(after.phase, PhaseKind::Code);
    assert_eq!(after.probes_used, 1);
    assert_eq!(after.test_stamp, before.test_stamp);
    assert_eq!(after.build_stamp, before.build_stamp);
    assert_eq!(after.live_stamp, before.live_stamp);
    assert!(after.runs.is_empty());
    assert!(after.after_cycle.is_empty());
    integrity::verify(&env.store).unwrap();

    let entries = env.probe_entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].agent, "orchestrator");
    assert_eq!(entries[0].details["command"], "cargo build --help");
    assert_eq!(
        entries[0].details["reason"],
        "check cargo build options in CODE"
    );
    assert_eq!(entries[0].details["outcome"], "pass");
    assert!(entries[0].details.get("task").is_none());
}

#[test]
fn probe_runs_in_test_and_changes_no_stamp_or_gate() {
    let env = Env::new(PhaseKind::Test, DEFAULT_TOML);
    let config = accepted::load_accepted(&env.repo).unwrap().unwrap();

    // Before the probe, TEST -> BUILD is refused because there is no test stamp.
    let blockers_before =
        gates::check_advance(&env.state(), &config, &env.repo, &NoTasks, &NoTasks).unwrap();
    assert!(!blockers_before.is_empty());

    let report = env
        .run("measure helper work in TEST", helper_cmd(&["work"]))
        .expect("probe should run in TEST");
    assert_eq!(report.data["phase"], "TEST");
    assert_eq!(report.data["outcome"], "pass");

    let after = env.state();
    assert_eq!(after.phase, PhaseKind::Test);
    assert_eq!(after.probes_used, 1);
    assert!(after.test_stamp.is_none());
    assert!(after.build_stamp.is_none());
    assert!(after.live_stamp.is_none());
    assert!(after.runs.is_empty());

    // After the probe, TEST -> BUILD is still blocked by the exact same missing stamp.
    let blockers_after =
        gates::check_advance(&after, &config, &env.repo, &NoTasks, &NoTasks).unwrap();
    assert_eq!(blockers_after, blockers_before);

    let entry = env.probe_entries().pop().unwrap();
    assert!(entry.details["duration_ms"].is_u64());
    #[cfg(windows)]
    {
        assert!(entry.details["cpu_ms"].is_u64(), "{}", entry.details);
        assert!(
            entry.details["peak_memory_bytes"].as_u64().unwrap_or(0) > 0,
            "{}",
            entry.details
        );
    }
    integrity::verify(&env.store).unwrap();
}

#[test]
fn probe_refuses_phases_other_than_code_and_test() {
    for phase in [
        PhaseKind::Off,
        PhaseKind::Build,
        PhaseKind::LiveTest,
        PhaseKind::Done,
    ] {
        let env = Env::new(phase, DEFAULT_TOML);
        let journal_before = env.store.read_journal().unwrap().len();
        let err = env
            .run("measure something", helper_cmd(&["ok"]))
            .expect_err(&format!("phase {phase} should refuse probe"));
        assert_eq!(err.code(), "gate_refused", "{phase}: {err}");
        assert_eq!(err.exit_code(), EXIT_REFUSED);
        assert!(
            err.to_string().contains(phase.as_str()),
            "{phase}: message should name current phase: {err}"
        );
        assert!(err.hint().is_some(), "{phase}: should explain why");
        assert_eq!(env.state().probes_used, 0);
        assert_eq!(env.store.read_journal().unwrap().len(), journal_before);
    }
}

#[test]
fn probe_runs_in_the_folder_it_was_started_in_from_main_and_worktree() {
    let env = Env::new(PhaseKind::Code, DEFAULT_TOML);

    // 1. Subdirectory of the main checkout.
    let main_sub = env.repo.root().join("crates").join("sub");
    fs::create_dir_all(&main_sub).unwrap();
    let main_cwd_file = env.repo.root().join("main-cwd.txt");
    env.run_in_dir(
        &main_sub,
        "check subdir cwd",
        helper_cmd(&["cwd", &main_cwd_file.display().to_string()]),
    )
    .expect("probe in subdir should succeed");
    let recorded_main_cwd = normalize_path(Path::new(
        fs::read_to_string(&main_cwd_file).unwrap().trim(),
    ));
    assert_eq!(recorded_main_cwd, normalize_path(&main_sub));

    // 2. Linked task worktree with a matching dispatch record.
    let wt_parent = TempDir::new().unwrap();
    let wt_root = wt_parent.path().join("t-319-wt");
    git(
        env.repo.root(),
        &[
            "worktree",
            "add",
            "-b",
            "feature/t-319",
            &wt_root.display().to_string(),
        ],
    );
    let wt_sub = wt_root.join("nested");
    fs::create_dir_all(&wt_sub).unwrap();

    env.store
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "dispatch", json!({})),
            |state| {
                state.dispatches.push(DispatchRecord {
                    task_id: "T-319".to_owned(),
                    level: 3,
                    runner: "antigravity".to_owned(),
                    model: "gemini-4-neon-xhigh".to_owned(),
                    effort: "default".to_owned(),
                    agent_name: "phase-T-319-antigravity".to_owned(),
                    at: "2026-12-26T09:05:00Z".to_owned(),
                    fallback_reason: None,
                    worktree_path: Some(wt_root.display().to_string()),
                    branch: Some("feature/t-319".to_owned()),
                });
                Ok(())
            },
        )
        .unwrap();

    let wt_cwd_file = wt_parent.path().join("wt-cwd.txt");
    let report = env
        .run_in_dir(
            &wt_sub,
            "measure in task worktree",
            helper_cmd(&["cwd", &wt_cwd_file.display().to_string()]),
        )
        .expect("probe in task worktree should succeed");
    let recorded_wt_cwd =
        normalize_path(Path::new(fs::read_to_string(&wt_cwd_file).unwrap().trim()));
    assert_eq!(recorded_wt_cwd, normalize_path(&wt_sub));
    assert_eq!(report.data["agent"], "phase-T-319-antigravity");
    assert_eq!(report.data["task"], "T-319");

    let entries = env.probe_entries();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].agent, "phase-T-319-antigravity");
    assert_eq!(entries[1].details["task"], "T-319");
    assert_eq!(env.state().probes_used, 2);
    integrity::verify(&env.store).unwrap();
}

// ------------------------------------------------------------------ refusals

#[test]
fn cargo_test_test_cmd_build_cmd_live_check_and_unsplit_commands_are_refused() {
    let env = Env::new(PhaseKind::Code, DEFAULT_TOML);
    let journal_before = env.store.read_journal().unwrap().len();

    let refused_cases: &[(&str, Vec<&str>)] = &[
        ("cargo test", vec!["cargo", "test"]),
        ("cargo test --lib", vec!["cargo", "test", "--lib"]),
        ("cargo nextest", vec!["cargo", "nextest", "run"]),
        ("wrapped cargo test", vec!["bash -c 'cargo test'"]),
        ("cmd cargo test", vec!["cmd /c \"cargo test\""]),
        ("pwsh cargo test", vec!["pwsh -Command 'cargo test'"]),
        ("test_cmd exact", vec!["my-custom-test-script", "--all"]),
        (
            "contains test_cmd",
            vec!["echo hi && my-custom-test-script --all"],
        ),
        ("build_cmd exact", vec!["cargo", "build", "--release"]),
        (
            "contains build_cmd",
            vec!["cd sub && cargo build --release"],
        ),
        ("live_check_cmd exact", vec!["my-live-check", "--smoke"]),
        ("phase test-changed", vec!["phase", "test-changed"]),
        ("todo verify", vec!["todo", "verify", "T-1"]),
        ("nested phase run", vec!["phase", "run", "build"]),
        ("unbalanced quote", vec!["echo 'unterminated"]),
        ("unbalanced paren", vec!["echo $(date"]),
        ("opaque pwsh", vec!["pwsh -EncodedCommand aGVsbG8="]),
    ];

    for (label, parts) in refused_cases {
        let command: Vec<String> = parts.iter().map(|s| (*s).to_owned()).collect();
        let err = env
            .run("should be refused", command)
            .expect_err(&format!("{label} must be refused"));
        assert_eq!(err.code(), "gate_refused", "{label}: {err}");
        assert_eq!(err.exit_code(), EXIT_REFUSED, "{label}: {err}");
    }

    assert_eq!(env.state().probes_used, 0);
    assert_eq!(env.store.read_journal().unwrap().len(), journal_before);
}

#[test]
fn check_command_enforces_every_presets_test_runners() {
    let config = CompiledConfig::compile(PhaseConfig {
        presets: vec![
            "python".to_owned(),
            "rust".to_owned(),
            "flutter".to_owned(),
            "node".to_owned(),
        ],
        test_cmd: Some("custom-test-suite".to_owned()),
        build_cmd: Some("cargo build --release".to_owned()),
        live_check_cmd: "my-app --version".to_owned(),
        ..PhaseConfig::default()
    })
    .unwrap();

    for refused in [
        "pytest -q",
        "uv run pytest",
        "python -m pytest tests/",
        "python3 -m unittest discover",
        "cargo test",
        "cargo +nightly test --test foo",
        "cargo nextest run",
        "cargo t",
        "cargo --locked test",
        "tox -e py312",
        "npm t",
        "node --test",
        "phase baseline",
        "phase --dir sub run test",
        "flutter test",
        "dart test",
        "npm test",
        "npm run test",
        "npm run test:unit",
        "pnpm test",
        "yarn test",
        "bun test",
        "npx vitest run",
        "npx jest",
        "custom-test-suite --fast",
        "cargo build --release",
        "cargo build --release --bins --example probe",
        "cargo build --release --all-targets",
        "cargo build --release --example probe && cargo build --release",
        "my-app --version",
        "echo 'unclosed",
    ] {
        assert!(
            check_command(refused, &config).is_err(),
            "expected `{refused}` to be refused"
        );
    }

    for allowed in [
        "cargo build",
        "cargo build --bin bench --release",
        "cargo build --example perf --release",
        "cargo build --release --example probe",
        "cargo build --release --example=probe",
        "cargo build --release --bench speed",
        "cargo build --release --example probe && target\\release\\examples\\probe.exe",
        "cargo --locked build",
        "cargo run --example test",
        "node bench.js",
        "phase status",
        "flutter build apk --debug",
        "python -m build",
        "echo \"cargo test\"",
        "phase test-changed --dry-run",
    ] {
        assert!(
            check_command(allowed, &config).is_ok(),
            "expected `{allowed}` to be allowed"
        );
    }
}

#[test]
fn empty_reason_or_empty_command_is_invalid_args() {
    let env = Env::new(PhaseKind::Code, DEFAULT_TOML);
    let err = env.run("   ", helper_cmd(&["ok"])).unwrap_err();
    assert_eq!(err.exit_code(), EXIT_USAGE);
    assert_eq!(err.code(), "invalid_args");

    let err = env.run("measure", vec!["   ".to_owned()]).unwrap_err();
    assert_eq!(err.exit_code(), EXIT_USAGE);
    assert_eq!(err.code(), "invalid_args");

    assert!(build_command(&[]).is_err());
    assert_eq!(env.state().probes_used, 0);
}

#[test]
fn command_words_are_quoted_so_that_arguments_survive_the_shell() {
    let build = |parts: &[&str]| {
        let parts: Vec<String> = parts.iter().map(|part| (*part).to_owned()).collect();
        build_command(&parts).unwrap()
    };
    assert_eq!(build(&["a b && c"]), "a b && c");
    assert_eq!(build(&["cargo", "build"]), "cargo build");
    #[cfg(windows)]
    {
        assert_eq!(build(&["tool", r"C:\my dir\"]), r#"tool "C:\my dir\\""#);
        assert_eq!(build(&["tool", r#"say "hi""#]), r#"tool "say \"hi\"""#);
    }
    #[cfg(not(windows))]
    assert_eq!(build(&["tool", "it's"]), r"tool 'it'\''s'");
}

// ------------------------------------------------------------------ time limit & failure

#[test]
fn probe_time_limit_stops_a_slow_command_and_records_timed_out() {
    // 0.01 minutes = 600 ms.
    let toml = format!("probe_minutes = 0.01\n{DEFAULT_TOML}");
    let env = Env::new(PhaseKind::Code, &toml);

    let started = Instant::now();
    let err = env
        .run("measure slow command", helper_cmd(&["sleep", "30000"]))
        .expect_err("slow probe must time out");
    let elapsed = started.elapsed();

    assert!(
        elapsed < Duration::from_secs(15),
        "probe should stop at 0.01 min, took {elapsed:?}"
    );
    assert_eq!(err.code(), "command_failed");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.to_string().contains("timed out"), "{err}");

    let state = env.state();
    assert_eq!(state.probes_used, 1);
    assert!(state.test_stamp.is_none());
    assert!(state.runs.is_empty());
    integrity::verify(&env.store).unwrap();

    let entries = env.probe_entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].details["outcome"], "timed_out");
    assert_eq!(entries[0].details["timed_out"], true);
    assert_eq!(entries[0].details["exit_code"], 124);
}

#[test]
fn failing_probe_records_fail_without_changing_phase_or_stamps() {
    let env = Env::new(PhaseKind::Code, DEFAULT_TOML);
    let err = env
        .run("measure failure", helper_cmd(&["fail", "7", "bad number"]))
        .expect_err("non-zero probe should fail");
    assert_eq!(err.code(), "command_failed");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.to_string().contains("exit code 7"), "{err}");

    let state = env.state();
    assert_eq!(state.phase, PhaseKind::Code);
    assert_eq!(state.probes_used, 1);
    assert!(state.test_stamp.is_none());
    assert!(state.runs.is_empty());
    integrity::verify(&env.store).unwrap();

    let entry = env.probe_entries().pop().unwrap();
    assert_eq!(entry.details["outcome"], "fail");
    assert_eq!(entry.details["exit_code"], 7);
    assert!(
        entry.details["output_tail"]
            .as_str()
            .unwrap_or_default()
            .contains("bad number")
    );
}

// ------------------------------------------------------------------ count & off switch

#[test]
fn sixth_probe_is_refused_and_phase_start_resets_count_to_zero() {
    let env = Env::new(PhaseKind::Code, DEFAULT_TOML);

    for nth in 1..=5 {
        let report = env
            .run(&format!("probe {nth}"), helper_cmd(&["ok"]))
            .expect("probes 1..=5 should succeed");
        assert_eq!(report.data["number"], nth);
        assert_eq!(report.data["limit"], 5);
        assert_eq!(env.state().probes_used, nth);
    }

    let marker = env.repo.root().join("sixth-ran.txt");
    let err = env
        .run(
            "sixth probe",
            helper_cmd(&["touch", &marker.display().to_string()]),
        )
        .expect_err("sixth probe must be refused");
    assert_eq!(err.code(), "gate_refused");
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.to_string().contains("5 of 5"), "{err}");
    assert!(!marker.exists(), "sixth probe must not execute");
    assert_eq!(env.state().probes_used, 5);
    assert_eq!(env.probe_entries().len(), 5);

    // Move to DONE and start a fresh cycle: probes_used resets to 0 and is omitted.
    env.store
        .mutate_locked_with_journal(
            JournalEntry::new("owner", "set", json!({"from": "CODE", "to": "DONE"})),
            |state| {
                state.phase = PhaseKind::Done;
                Ok(())
            },
        )
        .unwrap();
    let start_args = StartArgs {
        only: Vec::new(),
        exclude: Vec::new(),
    };
    run_in(&Lifecycle::Start(&start_args), &env.repo, &NoTasks).unwrap();

    let fresh = env.state();
    assert_eq!(fresh.phase, PhaseKind::Code);
    assert_eq!(fresh.probes_used, 0);
    let raw_state = fs::read_to_string(env.store.state_path()).unwrap();
    assert!(!raw_state.contains("probes_used"), "{raw_state}");
    integrity::verify(&env.store).unwrap();

    // A new probe works in the new cycle.
    let report = env
        .run("first probe of next cycle", helper_cmd(&["ok"]))
        .unwrap();
    assert_eq!(report.data["number"], 1);
    assert_eq!(env.state().probes_used, 1);
}

#[test]
fn two_concurrent_workers_cannot_both_take_the_last_probe_slot() {
    let env = Env::new(PhaseKind::Code, DEFAULT_TOML);
    // Use 4 of the 5 probes first so only 1 slot remains.
    env.store
        .mutate_locked_with_journal(JournalEntry::new("test", "setup", json!({})), |state| {
            state.probes_used = 4;
            Ok(())
        })
        .unwrap();

    let barrier = Arc::new(Barrier::new(2));
    let root = env.repo.root().to_path_buf();
    let m1 = root.join("race-1.txt");
    let m2 = root.join("race-2.txt");

    let handles: Vec<_> = [(1, m1.clone()), (2, m2.clone())]
        .into_iter()
        .map(|(id, marker)| {
            let barrier = Arc::clone(&barrier);
            let dir = root.clone();
            thread::spawn(move || {
                barrier.wait();
                let args = RunArgs {
                    target: RunTarget::Probe(RunProbeArgs {
                        reason: format!("race worker {id}"),
                        command: helper_cmd(&["touch", &marker.display().to_string()]),
                    }),
                    no_wait: false,
                };
                let ctx = Ctx {
                    json: true,
                    dir,
                    quiet: true,
                };
                run_cmd(&args, &ctx)
            })
        })
        .collect();

    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let ok_count = results.iter().filter(|r| r.is_ok()).count();
    let refused_count = results
        .iter()
        .filter(|r| matches!(r, Err(PhaseError::GateRefused { .. })))
        .count();
    assert_eq!(ok_count, 1, "exactly one worker may take the last probe");
    assert_eq!(refused_count, 1, "the second worker must be refused");
    assert_eq!(
        usize::from(m1.exists()) + usize::from(m2.exists()),
        1,
        "only the winning probe command may execute"
    );
    assert_eq!(env.state().probes_used, 5);
    integrity::verify(&env.store).unwrap();
}

#[test]
fn probe_minutes_zero_and_probes_per_cycle_zero_switch_probes_off() {
    let off_minutes = Env::new(
        PhaseKind::Code,
        &format!("probe_minutes = 0\n{DEFAULT_TOML}"),
    );
    let marker = off_minutes.repo.root().join("should-not-run.txt");
    let err = off_minutes
        .run(
            "probe while off",
            helper_cmd(&["touch", &marker.display().to_string()]),
        )
        .expect_err("probe_minutes = 0 must refuse");
    assert_eq!(err.code(), "gate_refused");
    assert!(err.to_string().contains("probe_minutes = 0"), "{err}");
    assert!(!marker.exists());
    assert_eq!(off_minutes.state().probes_used, 0);

    let off_count = Env::new(
        PhaseKind::Code,
        &format!("probes_per_cycle = 0\n{DEFAULT_TOML}"),
    );
    let err = off_count
        .run("probe while count 0", helper_cmd(&["ok"]))
        .expect_err("probes_per_cycle = 0 must refuse");
    assert_eq!(err.code(), "gate_refused");
    assert!(err.to_string().contains("probes_per_cycle = 0"), "{err}");
    assert_eq!(off_count.state().probes_used, 0);
}

// ------------------------------------------------------------------ compute queue

#[test]
fn probe_waits_its_turn_in_compute_lane_and_wait_time_does_not_count_toward_limit() {
    // 0.05 min = 3.0 seconds limit. We hold the Compute lane for 3.5 seconds
    // (longer than the probe time limit!) so the test proves BOTH that the
    // probe waits in the Compute lane AND that waiting time does not eat into
    // `probe_minutes`.
    let toml = format!("probe_minutes = 0.05\n{DEFAULT_TOML}");
    let env = Env::new(PhaseKind::Code, &toml);
    let queue_dir = TempDir::new().unwrap();
    let queue = Queue::at(queue_dir.path());

    // Hold the Compute lane exclusively so the probe must wait.
    let holder = queue
        .acquire(
            &Request {
                target: Target::Test,
                repo_root: env.repo.root().to_path_buf(),
                expected_ms: Some(1000),
                alone: true,
                expected_peak_bytes: None,
            },
            false,
            |_| {},
        )
        .unwrap();

    // First verify `--no-wait` returns exit code 3 (lock busy) and uses no probe slot.
    let no_wait_output = Command::new(env!("CARGO_BIN_EXE_phase"))
        .args([
            "run",
            "probe",
            "--no-wait",
            "--json",
            "--dir",
            &env.repo.root().display().to_string(),
            "--reason",
            "busy check",
            "--",
            &tools().helper.display().to_string(),
            "ok",
        ])
        .env(QUEUE_DIR_ENV, queue_dir.path())
        .env("PATH", path_with_tools())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(
        no_wait_output.status.code(),
        Some(EXIT_LOCK_BUSY),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&no_wait_output.stdout),
        String::from_utf8_lossy(&no_wait_output.stderr)
    );
    assert_eq!(env.state().probes_used, 0);

    // Now start a waiting probe via the real binary.
    let child = Command::new(env!("CARGO_BIN_EXE_phase"))
        .args([
            "run",
            "probe",
            "--json",
            "--dir",
            &env.repo.root().display().to_string(),
            "--reason",
            "measure after queue wait",
            "--",
            &tools().helper.display().to_string(),
            "ok",
        ])
        .env(QUEUE_DIR_ENV, queue_dir.path())
        .env("PATH", path_with_tools())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    // Wait until the probe is visibly waiting in the Compute lane.
    let deadline = Instant::now() + Duration::from_secs(30);
    while !queue
        .snapshot()
        .compute
        .waiting
        .iter()
        .any(|entry| entry.target == Target::Probe)
    {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for probe to enter Compute queue: {:?}",
            queue.snapshot()
        );
        thread::sleep(Duration::from_millis(20));
    }

    // Hold the lane longer than `probe_minutes` (3.0 s) before releasing.
    thread::sleep(Duration::from_millis(3_300));
    drop(holder);

    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "probe should pass after wait (time in line must not count toward probe_minutes)\nstdout: {stdout}\nstderr: {stderr}"
    );
    let envelope: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["command"], "run probe");
    assert_eq!(envelope["data"]["outcome"], "pass");
    assert!(
        envelope["data"]["waited_ms"].as_u64().unwrap_or(0) >= 3_000,
        "expected waited_ms >= 3000: {}",
        envelope["data"]
    );
    assert!(
        envelope["data"]["duration_ms"].as_u64().unwrap_or(u64::MAX) < 3_000,
        "expected duration_ms < 3000: {}",
        envelope["data"]
    );
    assert_eq!(env.state().probes_used, 1);
    integrity::verify(&env.store).unwrap();
}
