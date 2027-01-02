//! Tests for `--priority` on `run`, `test-changed`, `baseline` and `advance` (T-505).

#[path = "support/fake_program.rs"]
mod fake_program;
#[path = "support/new_repo.rs"]
mod new_repo;
use new_repo::new_repo;

use std::env;
use std::fs;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use clap::Parser;
use phase::accepted;
use phase::cli::{
    AdvanceArgs, Cli, Command as CliCommand, Harness, HarnessArgs, HooksAction, HooksArgs, RunArgs,
    RunProbeArgs, RunTarget, RunTestArgs,
};
use phase::cmd::Ctx;
use phase::cmd::lifecycle::{self, Lifecycle};
use phase::cmd::run::{WaveVerifier, run_with_verifier};
use phase::error::PhaseError;
use phase::gates::{DossierInspector, TodoInspector};
use phase::git::Repo;
use phase::queue::{DEFAULT_PRIORITY, QUEUE_DIR_ENV, QUEUE_TOKEN_ENV, Queue, Request, Target};
use phase::state::{JournalEntry, PhaseKind, Stamp, StampOutcome, StateStore};
use phase::todo_cli::{TaskInfo, VerifyWaveOutcome};
use serde_json::json;
use tempfile::TempDir;

struct NoChecks;

impl WaveVerifier for NoChecks {
    fn verify_wave(
        &self,
        _agent: &str,
        _only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        Ok(VerifyWaveOutcome::Off)
    }

    fn retry_given_back(
        &self,
        _agent: &str,
        _only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        Ok(VerifyWaveOutcome::Off)
    }
}

struct EmptyTodo;

impl TodoInspector for EmptyTodo {
    fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        Ok(Vec::new())
    }

    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        Err(PhaseError::gate_refused(format!("unknown task {id}")))
    }

    fn max_task_id(&self) -> Result<u32, PhaseError> {
        Ok(10)
    }
}

struct EmptyDossier;

impl DossierInspector for EmptyDossier {
    fn findings_for_task(&self, _task_id: &str) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn init_repo() -> (TempDir, Repo, StateStore, String) {
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path();

    new_repo(
        root,
        &[
            ("user.email", "test@example.com"),
            ("user.name", "Test User"),
        ],
    );

    let phase_toml = concat!(
        "target_branch = \"main\"\n",
        "test_scope = \"all\"\n",
        "test_cmd = \"echo ok\"\n",
        "build_cmd = \"echo ok\"\n",
        "live_check_cmd = \"echo ok\"\n",
    );
    fs::write(root.join("phase.toml"), phase_toml).expect("write phase.toml");
    let hooks = HooksArgs {
        action: HooksAction::Install(HarnessArgs {
            harness: Harness::All,
        }),
    };
    let ctx = Ctx {
        json: true,
        dir: root.to_path_buf(),
        quiet: true,
    };
    phase::cmd::hooks::run(&hooks, &ctx).expect("install hooks");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial commit"]);

    let repo = Repo::discover(root).expect("discover repo");
    let sha = repo.head_sha().expect("head sha");
    accepted::accept_for_start(&repo).expect("accept phase.toml");
    let store = StateStore::from_repo(&repo);
    (dir, repo, store, sha)
}

fn set_phase(store: &StateStore, phase: PhaseKind, sha: &str) {
    let stamp = |command: &str| Stamp {
        sha: sha.to_owned(),
        at: "2027-01-02T12:00:00Z".to_owned(),
        command: command.to_owned(),
        exit_code: 0,
        outcome: StampOutcome::Pass,
    };
    let entry = JournalEntry::new("test", "setup", json!({ "phase": phase }));
    store
        .mutate_locked_with_journal(entry, |state| {
            state.phase = phase;
            state.cycle_id = Some("cycle-priority-test".to_owned());
            state.start_sha = Some(sha.to_owned());
            state.test_stamp = matches!(
                phase,
                PhaseKind::Test | PhaseKind::Build | PhaseKind::LiveTest
            )
            .then(|| stamp("echo ok"));
            state.build_stamp =
                matches!(phase, PhaseKind::Build | PhaseKind::LiveTest).then(|| stamp("echo ok"));
            Ok(())
        })
        .expect("set phase");
}

fn quiet_ctx(repo: &Repo) -> Ctx {
    Ctx {
        json: true,
        dir: repo.root().to_path_buf(),
        quiet: true,
    }
}

fn last_journal_entry(store: &StateStore, action: &str) -> JournalEntry {
    store
        .read_journal()
        .expect("read journal")
        .into_iter()
        .rev()
        .find(|entry| entry.action == action)
        .unwrap_or_else(|| panic!("no journal entry with action `{action}`"))
}

#[test]
fn priority_bounds_and_run_placement_parse() {
    let parse =
        |args: &[&str]| Cli::try_parse_from(std::iter::once("phase").chain(args.iter().copied()));

    let before = parse(&["run", "--priority", "0", "test"]).expect("before");
    let after = parse(&["run", "test", "--priority", "0"]).expect("after");
    assert_eq!(before, after);
    assert!(matches!(
        before.command,
        CliCommand::Run(a) if a.priority == Some(0)
    ));

    let five = parse(&["run", "test", "--priority", "5"]).expect("five");
    assert!(matches!(
        five.command,
        CliCommand::Run(a) if a.priority == Some(5)
    ));

    let none = parse(&["run", "test"]).expect("default");
    assert!(matches!(
        none.command,
        CliCommand::Run(a) if a.priority.is_none()
    ));

    assert!(parse(&["run", "test", "--priority", "6"]).is_err());
    assert!(parse(&["run", "test", "--priority", "-1"]).is_err());
}

#[test]
fn priority_out_of_range_is_refused_with_exit_2() {
    let cases: &[&[&str]] = &[
        &["run", "test", "--priority", "6"],
        &["run", "test", "--priority", "-1"],
        &["run", "--priority", "6", "build"],
        &["test-changed", "--priority", "6"],
        &["test-changed", "--priority", "-1"],
        &["baseline", "--priority", "6"],
        &["baseline", "--priority", "-1"],
        &["advance", "--priority", "6"],
        &["advance", "--priority", "-1"],
    ];
    for args in cases {
        let output = Command::new(env!("CARGO_BIN_EXE_phase"))
            .args(*args)
            .output()
            .expect("run phase");
        assert_eq!(
            output.status.code(),
            Some(2),
            "args {args:?} should exit with code 2, got {:?}: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn journal_records_priority_only_when_not_5_for_cycle_runs() {
    let (_dir, repo, store, sha) = init_repo();
    let ctx = quiet_ctx(&repo);

    // run_test
    set_phase(&store, PhaseKind::Test, &sha);
    for (priority, expected) in [(None, None), (Some(5), None), (Some(0), Some(0))] {
        let args = RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority,
        };
        run_with_verifier(&args, &ctx, &NoChecks).expect("run test");
        let entry = last_journal_entry(&store, "run_test");
        assert_eq!(
            entry.details.get("priority").and_then(|v| v.as_u64()),
            expected,
            "run_test priority={priority:?}: {}",
            entry.details
        );
    }

    // run_build
    set_phase(&store, PhaseKind::Build, &sha);
    for (priority, expected) in [(None, None), (Some(5), None), (Some(2), Some(2))] {
        let args = RunArgs {
            target: RunTarget::Build,
            no_wait: false,
            priority,
        };
        run_with_verifier(&args, &ctx, &NoChecks).expect("run build");
        let entry = last_journal_entry(&store, "run_build");
        assert_eq!(
            entry.details.get("priority").and_then(|v| v.as_u64()),
            expected,
            "run_build priority={priority:?}: {}",
            entry.details
        );
    }

    // run_live_check
    set_phase(&store, PhaseKind::LiveTest, &sha);
    for (priority, expected) in [(None, None), (Some(5), None), (Some(1), Some(1))] {
        let args = RunArgs {
            target: RunTarget::LiveCheck,
            no_wait: false,
            priority,
        };
        run_with_verifier(&args, &ctx, &NoChecks).expect("run live-check");
        let entry = last_journal_entry(&store, "run_live_check");
        assert_eq!(
            entry.details.get("priority").and_then(|v| v.as_u64()),
            expected,
            "run_live_check priority={priority:?}: {}",
            entry.details
        );
    }
}

#[test]
fn journal_records_priority_only_when_not_5_for_plain_run_and_probe() {
    let (_dir, repo, store, sha) = init_repo();
    let ctx = quiet_ctx(&repo);

    // plain_run (in DONE)
    set_phase(&store, PhaseKind::Done, &sha);
    for (priority, expected) in [(None, None), (Some(5), None), (Some(0), Some(0))] {
        let args = RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority,
        };
        run_with_verifier(&args, &ctx, &NoChecks).expect("plain run");
        let entry = last_journal_entry(&store, "plain_run");
        assert_eq!(
            entry.details.get("priority").and_then(|v| v.as_u64()),
            expected,
            "plain_run priority={priority:?}: {}",
            entry.details
        );
    }

    // probe (in CODE)
    set_phase(&store, PhaseKind::Code, &sha);
    for (priority, expected) in [(None, None), (Some(5), None), (Some(3), Some(3))] {
        let args = RunArgs {
            target: RunTarget::Probe(RunProbeArgs {
                reason: "measure".to_owned(),
                command: vec!["echo".to_owned(), "measured".to_owned()],
            }),
            no_wait: false,
            priority,
        };
        run_with_verifier(&args, &ctx, &NoChecks).expect("run probe");
        let entry = last_journal_entry(&store, "probe");
        assert_eq!(
            entry.details.get("priority").and_then(|v| v.as_u64()),
            expected,
            "probe priority={priority:?}: {}",
            entry.details
        );
    }
}

#[test]
fn journal_records_priority_only_when_not_5_for_advance_into_live_test() {
    let (_dir, repo, store, sha) = init_repo();
    let ctx = quiet_ctx(&repo);

    // TEST -> BUILD does not enter LIVE_TEST, so priority is never recorded.
    set_phase(&store, PhaseKind::Test, &sha);
    let args = AdvanceArgs {
        no_wait: false,
        priority: Some(1),
    };
    lifecycle::run_in_with_ctx(
        &Lifecycle::Advance(&args),
        &repo,
        &EmptyTodo,
        &EmptyDossier,
        Some(&ctx),
    )
    .expect("advance TEST -> BUILD");
    let entry = last_journal_entry(&store, "advance");
    assert!(
        entry.details.get("priority").is_none(),
        "TEST -> BUILD must not record priority: {}",
        entry.details
    );

    // BUILD -> LIVE_TEST records priority only when not 5.
    for (priority, expected) in [(None, None), (Some(5), None), (Some(1), Some(1))] {
        set_phase(&store, PhaseKind::Build, &sha);
        let args = AdvanceArgs {
            no_wait: false,
            priority,
        };
        lifecycle::run_in_with_ctx(
            &Lifecycle::Advance(&args),
            &repo,
            &EmptyTodo,
            &EmptyDossier,
            Some(&ctx),
        )
        .expect("advance BUILD -> LIVE_TEST");
        let entry = last_journal_entry(&store, "advance");
        assert_eq!(
            entry.details.get("priority").and_then(|v| v.as_u64()),
            expected,
            "advance BUILD -> LIVE_TEST priority={priority:?}: {}",
            entry.details
        );
    }
}

#[test]
fn queue_ticket_receives_requested_priority_and_defaults_to_5() {
    let (_dir, repo, store, sha) = init_repo();
    set_phase(&store, PhaseKind::Done, &sha);

    let queue_dir = TempDir::new().expect("queue tempdir");
    let queue_path = queue_dir.path().join("queue");
    let queue = Queue::at(&queue_path);
    let tools = TempDir::new().expect("tools tempdir");
    fake_program::install(
        tools.path(),
        &["todo", "dossier"],
        r#"fn main() { println!("{{\"ok\": true, \"data\": {{\"running_version\": \"99.0.0\"}}}}"); }"#,
    );
    let mut path = vec![tools.path().to_path_buf()];
    path.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
    let path = env::join_paths(path).expect("join PATH");

    for (extra_args, expected_level) in [(&[][..], DEFAULT_PRIORITY), (&["--priority", "1"][..], 1)]
    {
        // Hold the compute lane alone so the child waits in line with a ticket.
        let holder = queue
            .acquire(
                &Request {
                    target: Target::Test,
                    repo_root: queue_dir.path().join("holder"),
                    expected_ms: Some(60_000),
                    alone: true,
                    expected_peak_bytes: None,
                },
                false,
                |_| {},
            )
            .expect("hold compute lane");

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_phase"));
        cmd.arg("--dir")
            .arg(repo.root())
            .args(["run", "test"])
            .args(extra_args)
            .env("PATH", &path)
            .env(QUEUE_DIR_ENV, &queue_path)
            .env_remove(QUEUE_TOKEN_ENV)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = ChildGuard(cmd.spawn().expect("spawn phase"));

        let deadline = Instant::now() + Duration::from_secs(30);
        let seen_priority = loop {
            let waiting = queue.snapshot().compute.waiting;
            if let Some(entry) = waiting.first() {
                break entry.priority;
            }
            assert!(
                child.0.try_wait().expect("try_wait").is_none(),
                "child exited before queuing"
            );
            assert!(Instant::now() < deadline, "timed out waiting for ticket");
            thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(seen_priority, Some(expected_level));

        drop(holder);
        let status = child.0.wait().expect("wait child");
        assert!(status.success(), "child failed: {status:?}");
    }
}
