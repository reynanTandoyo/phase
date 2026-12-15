//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

use std::fs;
use std::path::Path;
use std::process::Command;

use phase::accepted;
use phase::cli::{RunArgs, RunTarget};
use phase::cmd::Ctx;
use phase::cmd::run::run as run_cmd;
use phase::error::EXIT_REFUSED;
use phase::git::Repo;
use phase::integrity;
use phase::state::{JournalEntry, PhaseKind, Stamp, StampOutcome, StateStore};
use serde_json::json;
use tempfile::TempDir;

struct TestRepo {
    _tmp: TempDir,
    repo: Repo,
    store: StateStore,
}

impl TestRepo {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        git(root, &["init", "-b", "main"]);
        git(root, &["config", "user.name", "Test User"]);
        git(root, &["config", "user.email", "test@example.com"]);

        fs::write(root.join("app.txt"), "initial\n").unwrap();
        git(root, &["add", "app.txt"]);
        git(root, &["commit", "-m", "initial commit"]);

        let repo = Repo::discover(root).unwrap();
        let store = StateStore::from_repo(&repo);
        Self {
            _tmp: tmp,
            repo,
            store,
        }
    }

    fn write_accepted_config(&self, test_cmd: &str, build_cmd: &str, live_check_cmd: &str) {
        let toml = format!(
            "test_cmd = \"{test_cmd}\"\nbuild_cmd = \"{build_cmd}\"\nlive_check_cmd = \"{live_check_cmd}\"\n"
        );
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }

    fn set_state(&self, mutate: impl FnOnce(&mut phase::state::CycleState)) {
        let entry = JournalEntry::new("test", "setup", json!({}));
        self.store
            .mutate_locked_with_journal(entry, |state| {
                mutate(state);
                Ok(())
            })
            .unwrap();
    }

    fn ctx(&self) -> Ctx {
        Ctx {
            json: true,
            dir: self.repo.root().to_path_buf(),
        }
    }

    fn commit_file(&self, rel: &str, content: &str, msg: &str) -> String {
        let path = self.repo.root().join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, content).unwrap();
        git(self.repo.root(), &["add", rel]);
        git(self.repo.root(), &["commit", "-m", msg]);
        self.repo.head_sha().unwrap()
    }
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn pass_stamp(sha: &str, command: &str) -> Stamp {
    Stamp {
        sha: sha.to_owned(),
        at: "2026-01-01T00:00:00Z".to_owned(),
        command: command.to_owned(),
        exit_code: 0,
        outcome: StampOutcome::Pass,
    }
}

#[test]
fn run_refuses_without_accepted_config() {
    let env = TestRepo::new();
    env.set_state(|s| s.phase = PhaseKind::Test);

    let err = run_cmd(
        &RunArgs {
            target: RunTarget::Test,
        },
        &env.ctx(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(err.fixes().iter().any(|f| f.contains("phase start")));
}

#[test]
fn run_test_stamps_head_on_success() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.set_state(|s| s.phase = PhaseKind::Test);
    let head = env.repo.head_sha().unwrap();

    let report = run_cmd(
        &RunArgs {
            target: RunTarget::Test,
        },
        &env.ctx(),
    )
    .unwrap();
    assert_eq!(report.command, "run test");
    assert!(report.next.iter().any(|n| n == "phase advance"));

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.test_stamp.expect("test_stamp should be recorded");
    assert_eq!(stamp.sha, head);
    assert_eq!(stamp.outcome, StampOutcome::Pass);
    assert_eq!(stamp.exit_code, 0);
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_test_leaves_test_open_on_failure() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 1", "exit 0", "exit 0");
    env.set_state(|s| s.phase = PhaseKind::Test);

    let err = run_cmd(
        &RunArgs {
            target: RunTarget::Test,
        },
        &env.ctx(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(!err.fixes().is_empty());

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Test);
    assert!(state.test_stamp.is_none());
}

#[test]
fn run_test_refuses_in_wrong_phase() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");

    for phase in [
        PhaseKind::Off,
        PhaseKind::Code,
        PhaseKind::Build,
        PhaseKind::LiveTest,
        PhaseKind::Done,
    ] {
        env.set_state(|s| s.phase = phase);
        let err = run_cmd(
            &RunArgs {
                target: RunTarget::Test,
            },
            &env.ctx(),
        )
        .unwrap_err();
        assert_eq!(err.exit_code(), EXIT_REFUSED);
        assert!(
            !err.fixes().is_empty(),
            "wrong phase {phase} should include a fix command"
        );
    }
}

#[test]
fn run_build_stamps_head_when_test_stamp_is_fresh() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    let head = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let report = run_cmd(
        &RunArgs {
            target: RunTarget::Build,
        },
        &env.ctx(),
    )
    .unwrap();
    assert_eq!(report.command, "run build");

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.build_stamp.expect("build_stamp should be recorded");
    assert_eq!(stamp.sha, head);
    assert_eq!(stamp.outcome, StampOutcome::Pass);
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn todo_commit_does_not_make_test_stamp_stale_for_build() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    let test_head = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&test_head, "exit 0"));
    });

    let todo_head = env.commit_file("TODO.md", "- [x] T-018\n", "update TODO.md");
    assert_ne!(test_head, todo_head);

    let report = run_cmd(
        &RunArgs {
            target: RunTarget::Build,
        },
        &env.ctx(),
    )
    .unwrap();
    assert_eq!(report.command, "run build");

    let state = env.store.read_unlocked().unwrap();
    let stamp = state.build_stamp.expect("build_stamp should be recorded");
    assert_eq!(stamp.sha, todo_head);
    assert_eq!(stamp.outcome, StampOutcome::Pass);
}

#[test]
fn run_build_refuses_when_test_stamp_is_stale() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    let test_head = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&test_head, "exit 0"));
    });

    env.commit_file("app.txt", "changed\n", "edit code after test");

    let err = run_cmd(
        &RunArgs {
            target: RunTarget::Build,
        },
        &env.ctx(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(!err.fixes().is_empty());
}

#[test]
fn run_build_failure_bounces_to_code_and_clears_stamps() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 1", "exit 0");
    let head = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, "exit 0"));
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let err = run_cmd(
        &RunArgs {
            target: RunTarget::Build,
        },
        &env.ctx(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);

    let state = env.store.read_unlocked().unwrap();
    assert_eq!(state.phase, PhaseKind::Code);
    assert!(state.test_stamp.is_none());
    assert!(state.build_stamp.is_none());
    assert!(state.live_stamp.is_none());
    assert!(integrity::verify(&env.store).is_ok());

    let journal = env.store.read_journal().unwrap();
    assert_eq!(journal.last().unwrap().action, "build_bounce");
}

#[test]
fn run_build_refuses_in_wrong_phase() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.set_state(|s| s.phase = PhaseKind::Test);

    let err = run_cmd(
        &RunArgs {
            target: RunTarget::Build,
        },
        &env.ctx(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(!err.fixes().is_empty());
}

#[test]
fn run_live_check_records_pass_and_fail_outcomes() {
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();

    // Passing live-check
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let pass_report = run_cmd(
        &RunArgs {
            target: RunTarget::LiveCheck,
        },
        &env.ctx(),
    )
    .unwrap();
    assert_eq!(pass_report.command, "run live-check");
    assert!(pass_report.next.iter().any(|n| n == "phase advance"));
    let state = env.store.read_unlocked().unwrap();
    let stamp = state.live_stamp.expect("live_stamp should be recorded");
    assert_eq!(stamp.sha, head);
    assert_eq!(stamp.outcome, StampOutcome::Pass);
    assert_eq!(stamp.exit_code, 0);

    // Failing live-check still records Fail stamp and tells agent to file bugs via todo add
    env.write_accepted_config("exit 0", "exit 0", "exit 2");
    let fail_report = run_cmd(
        &RunArgs {
            target: RunTarget::LiveCheck,
        },
        &env.ctx(),
    )
    .unwrap();
    assert_eq!(fail_report.command, "run live-check");
    assert!(
        fail_report.next.iter().any(|n| n.starts_with("todo add")),
        "failed live-check should guide agent to file failures with todo add"
    );
    let state = env.store.read_unlocked().unwrap();
    let stamp = state.live_stamp.expect("live_stamp should be recorded");
    assert_eq!(stamp.sha, head);
    assert_eq!(stamp.outcome, StampOutcome::Fail);
    assert_eq!(stamp.exit_code, 2);
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_live_check_refuses_when_build_stamp_is_stale_or_wrong_phase() {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    let build_head = env.repo.head_sha().unwrap();

    // Wrong phase
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.build_stamp = Some(pass_stamp(&build_head, "exit 0"));
    });
    let err = run_cmd(
        &RunArgs {
            target: RunTarget::LiveCheck,
        },
        &env.ctx(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(!err.fixes().is_empty());

    // Stale build stamp in LIVE_TEST
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&build_head, "exit 0"));
    });
    env.commit_file("app.txt", "dirty after build\n", "edit after build");
    let err = run_cmd(
        &RunArgs {
            target: RunTarget::LiveCheck,
        },
        &env.ctx(),
    )
    .unwrap_err();
    assert_eq!(err.exit_code(), EXIT_REFUSED);
    assert!(!err.fixes().is_empty());
}

// ------------------------------------------------------------ run clean (DEC-024)

impl TestRepo {
    fn write_accepted_toml(&self, toml: &str) {
        accepted::write_accepted_bytes(&self.repo, toml.as_bytes()).unwrap();
    }
}

fn run_clean() -> RunArgs {
    RunArgs {
        target: RunTarget::Clean,
    }
}

#[test]
fn run_clean_is_refused_before_done() {
    let env = TestRepo::new();
    env.write_accepted_toml(
        "live_check_cmd = \"exit 0\"\nclean_cmd = \"echo cleaned > clean_marker.txt\"\n",
    );
    for phase in [
        PhaseKind::Code,
        PhaseKind::Test,
        PhaseKind::Build,
        PhaseKind::LiveTest,
    ] {
        env.set_state(|s| s.phase = phase);
        let err = run_cmd(&run_clean(), &env.ctx()).unwrap_err();
        assert_eq!(err.exit_code(), EXIT_REFUSED, "phase {phase}");
        assert_eq!(err.code(), "gate_refused", "phase {phase}");
        assert!(err.fixes().iter().any(|f| f == "phase status"));
        assert!(err.to_string().contains("DONE"), "{err}");
        assert!(
            !env.repo.root().join("clean_marker.txt").exists(),
            "the clean command must not run in {phase}"
        );
    }
}

#[test]
fn run_clean_runs_the_command_in_done_without_a_stamp() {
    let env = TestRepo::new();
    env.write_accepted_toml(
        "live_check_cmd = \"exit 0\"\nclean_cmd = \"echo cleaned > clean_marker.txt\"\n",
    );
    env.set_state(|s| s.phase = PhaseKind::Done);
    let before = env.store.read_unlocked().unwrap();
    let journal_before = env.store.read_journal().unwrap().len();

    let report = run_cmd(&run_clean(), &env.ctx()).unwrap();
    assert_eq!(report.command, "run clean");
    assert_eq!(report.data["ran"], true);
    assert!(env.repo.root().join("clean_marker.txt").is_file());

    let after = env.store.read_unlocked().unwrap();
    assert_eq!(after.phase, PhaseKind::Done);
    assert_eq!(after.test_stamp, before.test_stamp);
    assert_eq!(after.build_stamp, before.build_stamp);
    assert_eq!(after.live_stamp, before.live_stamp);

    let journal = env.store.read_journal().unwrap();
    assert_eq!(journal.len(), journal_before + 1);
    assert_eq!(journal[journal.len() - 1].action, "run_clean");
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn run_clean_runs_in_off() {
    let env = TestRepo::new();
    env.write_accepted_toml(
        "live_check_cmd = \"exit 0\"\nclean_cmd = \"echo cleaned > clean_marker.txt\"\n",
    );
    env.set_state(|s| s.phase = PhaseKind::Off);
    run_cmd(&run_clean(), &env.ctx()).unwrap();
    assert!(env.repo.root().join("clean_marker.txt").is_file());
}

#[test]
fn run_clean_reports_a_failing_command() {
    let env = TestRepo::new();
    env.write_accepted_toml("live_check_cmd = \"exit 0\"\nclean_cmd = \"exit 3\"\n");
    env.set_state(|s| s.phase = PhaseKind::Done);
    let err = run_cmd(&run_clean(), &env.ctx()).unwrap_err();
    assert_eq!(err.code(), "command_failed");
    assert!(err.to_string().contains('3'), "{err}");
}

#[test]
fn run_clean_with_nothing_configured_is_ok_and_names_the_key() {
    let env = TestRepo::new();
    env.write_accepted_toml("live_check_cmd = \"exit 0\"\n");
    env.set_state(|s| s.phase = PhaseKind::Done);
    let journal_before = env.store.read_journal().unwrap().len();

    let report = run_cmd(&run_clean(), &env.ctx()).unwrap();
    assert_eq!(report.command, "run clean");
    assert_eq!(report.data["ran"], false);
    assert!(report.next.iter().any(|n| n.contains("clean_cmd")));
    assert_eq!(env.store.read_journal().unwrap().len(), journal_before);
}

#[test]
fn run_clean_with_presets_that_have_no_default_runs_nothing() {
    let env = TestRepo::new();
    env.write_accepted_toml("presets = [\"python\", \"node\"]\nlive_check_cmd = \"exit 0\"\n");
    env.set_state(|s| s.phase = PhaseKind::Done);
    let report = run_cmd(&run_clean(), &env.ctx()).unwrap();
    assert_eq!(report.data["ran"], false);
}
