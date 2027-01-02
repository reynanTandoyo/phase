//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::cli::{RunArgs, RunTarget};
use phase::cmd::run::{run as run_cmd, run_with_verifier};
use phase::queue::{Queue, Request, Target};
use phase::state::PhaseKind;
use serde_json::json;
use std::path::Path;
use std::process::Command;
use support1::*;
use support2::*;
use tempfile::TempDir;

// ------------------------------------------------ covered task checks (DEC-071)

/// A command that reports `ids` as covered and then runs `then`.
fn covering_cmd(ids: &[&str], then: &str) -> String {
    let (path, separator) = if cfg!(windows) {
        ("%PHASE_COVERED_CHECKS_PATH%", "& ")
    } else {
        ("$PHASE_COVERED_CHECKS_PATH", "; ")
    };
    let mut parts: Vec<String> = ids
        .iter()
        .map(|id| format!("echo {id} >> {path}"))
        .collect();
    parts.push(then.to_owned());
    parts.join(separator)
}

/// Puts the cycle in TEST with T-001, T-002 and T-003 in scope and returns a
/// passing verifier that knows them, and T-009 from before the cycle, as pending.
fn enter_test_with_pending_checks(env: &TestRepo) -> FakeWave {
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.open_at_start = vec!["T-001".to_owned(), "T-002".to_owned(), "T-003".to_owned()];
    });
    FakeWave::passing(0, &[]).with_pending_tasks(
        ["T-001", "T-002", "T-003", "T-009"]
            .map(|id| done_in(id, "M1"))
            .to_vec(),
    )
}

const QUIET_LIVE_PROBE_ENV: &str = "PHASE_RUN_QUIET_LIVE_PROBE";

#[test]
fn covered_checks_are_marked_after_a_pass_and_do_not_run() {
    let env = TestRepo::new();
    let cmd = covering_cmd(&["t-001", "T-003", "T-001"], "exit 0");
    env.write_accepted_config(&cmd, "exit 0", "exit 0");
    let wave = enter_test_with_pending_checks(&env);
    let head = env.repo.head_sha().unwrap();

    let report = run_test_report(&env, &wave);

    let marked = wave.marked.borrow();
    assert_eq!(marked.len(), 1);
    assert_eq!(marked[0].0, ids(&["T-001", "T-003"]));
    assert!(marked[0].1.contains("test_cmd"), "{}", marked[0].1);
    assert!(marked[0].1.contains(&head), "{}", marked[0].1);
    assert_eq!(wave.wave_only_args(), vec![Some(ids(&["T-002"]))]);
    let covered = json!(["T-001", "T-003"]);
    assert_eq!(report.data["deferred_checks"]["covered"], covered);
    assert_eq!(
        last_run_details(&env)["deferred_checks"]["covered"],
        covered
    );
    assert_eq!(report.data["warnings"], json!([]));
    assert!(
        report
            .human
            .contains("task checks: 2 covered by this run, 1 to run"),
        "{}",
        report.human
    );
    assert!(env.store.read_unlocked().unwrap().test_stamp.is_some());
}

#[test]
fn no_wave_runs_when_test_cmd_covered_every_check() {
    let env = TestRepo::new();
    let cmd = covering_cmd(&["T-001", "T-002", "T-003"], "exit 0");
    env.write_accepted_config(&cmd, "exit 0", "exit 0");
    let wave = enter_test_with_pending_checks(&env);

    let report = run_test_report(&env, &wave);

    assert_eq!(wave.call_count(), 0);
    assert_eq!(wave.retry_only_args().len(), 1, "the retry still runs");
    assert_eq!(report.data["outcome"], json!("pass"));
}

#[test]
fn a_failed_test_cmd_marks_nothing_and_runs_no_check() {
    let env = TestRepo::new();
    let cmd = covering_cmd(&["T-001"], "exit 1");
    env.write_accepted_config(&cmd, "exit 0", "exit 0");
    let wave = enter_test_with_pending_checks(&env);

    let err = run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    assert!(wave.marked.borrow().is_empty());
    assert_eq!(wave.call_count(), 0);
    assert!(wave.retry_only_args().is_empty());
    assert!(err.to_string().ends_with("TEST remains open"), "{err}");
    let checks = last_run_details(&env)["deferred_checks"].clone();
    assert_eq!(checks["covered"], json!([]));
    assert_eq!(checks["not_run"], json!(["T-001", "T-002", "T-003"]));
}

#[test]
fn a_failed_test_cmd_runs_no_check_over_every_task() {
    let env = TestRepo::new();
    env.write_accepted_toml(&format!(
        "test_cmd = '{}'\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\ndeferred_checks = \"all\"\n",
        covering_cmd(&["T-001", "T-009"], "exit 1")
    ));
    let wave = enter_test_with_pending_checks(&env);

    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    assert!(wave.marked.borrow().is_empty());
    assert!(wave.retry_only_args().is_empty());
    assert!(wave.wave_only_args().is_empty());
    assert_eq!(
        last_run_details(&env)["deferred_checks"]["not_run"],
        json!(["T-001", "T-002", "T-003", "T-009"])
    );
}

#[test]
fn an_excused_failure_marks_nothing_and_runs_every_check() {
    let env = TestRepo::new();
    let cmd = covering_cmd(&["T-001"], failing_steps_cmd());
    env.write_accepted_config(&cmd, "exit 0", "exit 0");
    let wave = enter_test_with_pending_checks(&env);
    let sha = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.baseline = Some(make_baseline(
            &sha,
            &["lint", "e2e"],
            Some("2026-01-01T00:05:00Z"),
        ));
    });

    let report = run_test_report(&env, &wave);

    assert_eq!(report.data["outcome"], json!("pass"));
    assert!(wave.marked.borrow().is_empty());
    assert_eq!(
        wave.wave_only_args(),
        vec![Some(ids(&["T-001", "T-002", "T-003"]))]
    );
    assert_eq!(report.data["deferred_checks"]["covered"], json!([]));
}

#[test]
fn a_changed_head_marks_nothing_and_runs_every_check() {
    let env = TestRepo::new();
    let cmd = covering_cmd(&["T-001"], "git commit -q --allow-empty -m moved");
    env.write_accepted_config(&cmd, "exit 0", "exit 0");
    let wave = enter_test_with_pending_checks(&env);
    let before = env.repo.head_sha().unwrap();

    let report = run_test_report(&env, &wave);

    assert_ne!(env.repo.head_sha().unwrap(), before, "test_cmd moved HEAD");
    assert!(wave.marked.borrow().is_empty());
    assert_eq!(
        wave.wave_only_args(),
        vec![Some(ids(&["T-001", "T-002", "T-003"]))]
    );
    assert!(report.human.contains("HEAD changed"), "{}", report.human);
}

#[test]
fn unknown_reported_ids_are_ignored_with_one_warning() {
    let env = TestRepo::new();
    // T-009 has a pending check but is not in the scope of this cycle.
    let cmd = covering_cmd(&["T-777", "T-002", "T-009"], "exit 0");
    env.write_accepted_config(&cmd, "exit 0", "exit 0");
    let wave = enter_test_with_pending_checks(&env);

    let report = run_test_report(&env, &wave);

    assert_eq!(wave.marked.borrow()[0].0, ids(&["T-002"]));
    let warnings = report.data["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let warning = warnings[0].as_str().unwrap();
    assert!(warning.ends_with("ignored: T-777, T-009"), "{warning}");
    assert!(report.human.contains(warning), "{}", report.human);
}

#[test]
fn a_report_of_an_earlier_run_does_not_count() {
    let env = TestRepo::new();
    let cmd = covering_cmd(&["T-001"], "exit 1");
    env.write_accepted_config(&cmd, "exit 0", "exit 0");
    let wave = enter_test_with_pending_checks(&env);
    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    let report = run_test_report(&env, &wave);

    assert!(wave.marked.borrow().is_empty());
    assert_eq!(
        wave.wave_only_args().last(),
        Some(&Some(ids(&["T-001", "T-002", "T-003"])))
    );
    assert_eq!(report.data["deferred_checks"]["covered"], json!([]));
    assert!(
        report
            .human
            .contains("task checks: 0 covered by this run, 3 to run"),
        "{}",
        report.human
    );
}

#[test]
fn covered_checks_run_when_todo_cannot_mark_them() {
    let env = TestRepo::new();
    let cmd = covering_cmd(&["T-001"], "exit 0");
    env.write_accepted_config(&cmd, "exit 0", "exit 0");
    let mut wave = enter_test_with_pending_checks(&env);
    wave.refuse_mark = true;

    let report = run_test_report(&env, &wave);

    assert_eq!(
        wave.wave_only_args(),
        vec![Some(ids(&["T-001", "T-002", "T-003"]))]
    );
    assert_eq!(report.data["deferred_checks"]["covered"], json!([]));
    assert!(
        report.human.contains("TODO.md is locked"),
        "{}",
        report.human
    );
}

#[test]
fn stages_and_test_cmd_get_the_pending_checks_of_the_cycle() {
    let env = TestRepo::new();
    let copy = |file: &str| {
        if cfg!(windows) {
            format!("type %PHASE_TASK_CHECKS_PATH% > {file}")
        } else {
            format!("cat $PHASE_TASK_CHECKS_PATH > {file}")
        }
    };
    let stage = covering_cmd(&["T-002"], &copy("stage.txt"));
    env.write_accepted_config_with_stages(&copy("test.txt"), &[("quick", &stage)]);
    let wave = enter_test_with_pending_checks(&env);

    run_test_report(&env, &wave);

    for file in ["stage.txt", "test.txt"] {
        let checks: Vec<serde_json::Value> = env
            .file_lines(file)
            .iter()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            checks,
            ["T-001", "T-002", "T-003"]
                .map(|id| json!({ "task": id, "verify": format!("check \"{id}\"") })),
            "{file}"
        );
    }
    assert_eq!(
        wave.marked.borrow()[0].0,
        ids(&["T-002"]),
        "a stage may report too"
    );
}

/// Runs only in the child process so `PHASE_QUEUE_DIR` is isolated from other tests.
#[test]
fn quiet_live_check_probe_child() {
    if std::env::var_os(QUIET_LIVE_PROBE_ENV).is_none() {
        return;
    }
    let env = TestRepo::new();
    let head = env.repo.head_sha().unwrap();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.cycle_id = Some("c-quiet".to_owned());
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let report = run_cmd(
        &RunArgs {
            target: RunTarget::LiveCheck,
            no_wait: true,
            priority: None,
        },
        &env.ctx(),
    )
    .unwrap();
    assert_eq!(report.data["waited_ms"], 0);
    let queue_dir = std::path::PathBuf::from(std::env::var_os("PHASE_QUEUE_DIR").unwrap());
    if let Some(claim) = Queue::at(&queue_dir).snapshot().live.claim {
        assert_ne!(claim.repo_root, env.repo.root());
    }
}

#[test]
fn quiet_live_check_does_not_queue_and_claims_nothing() {
    let exe = std::env::current_exe().unwrap();
    let run_probe = |queue_dir: &Path| {
        let output = Command::new(&exe)
            .args([
                "--exact",
                "quiet_live_check_probe_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(QUIET_LIVE_PROBE_ENV, "1")
            .env("PHASE_QUEUE_DIR", queue_dir)
            .env_remove("PHASE_QUEUE_TOKEN")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "quiet live-check probe failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };

    // Free queue: quiet live-check writes no screen claim.
    let free_queue = TempDir::new().unwrap();
    run_probe(free_queue.path());
    assert_eq!(Queue::at(free_queue.path()).snapshot().live.claim, None);

    // Busy queue: another project holds the screen; quiet live-check does not queue.
    let busy_queue = TempDir::new().unwrap();
    let holder = TestRepo::new();
    holder.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.cycle_id = Some("c-holder".to_owned());
    });
    let queue = Queue::at(busy_queue.path());
    let guard = queue
        .acquire(
            &Request {
                target: Target::LiveTest,
                repo_root: holder.repo.root().to_path_buf(),
                expected_ms: None,
                alone: false,
                expected_peak_bytes: None,
            },
            false,
            |_| {},
        )
        .unwrap();
    assert!(
        guard
            .claim_screen(holder.repo.common_dir(), "c-holder")
            .unwrap()
    );
    drop(guard);

    run_probe(busy_queue.path());
    assert_eq!(
        queue.snapshot().live.claim.unwrap().repo_root,
        holder.repo.root()
    );
}
