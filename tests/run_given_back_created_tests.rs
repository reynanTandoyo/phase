//! Integration tests for the given-back retry of `phase run test` and the
//! tasks created during the cycle (T-483).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::cli::{RunArgs, RunTarget, RunTestArgs};
use phase::cmd::run::{WaveVerifier, run_with_verifier};
use phase::error::PhaseError;
use phase::gates::TodoInspector;
use phase::state::{Deferral, PhaseKind};
use phase::todo_cli::{TaskInfo, VerifyWaveOutcome};
use support1::*;

/// A todo that lists `tasks` with their statuses. A task whose check failed is
/// blocked and no longer pending, so `open_tasks` is the only place it shows.
struct TodoWave {
    wave: FakeWave,
    tasks: Vec<TaskInfo>,
}

impl TodoInspector for TodoWave {
    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        self.tasks
            .iter()
            .find(|task| task.id.eq_ignore_ascii_case(id))
            .cloned()
            .ok_or_else(|| PhaseError::gate_refused(format!("task {id} not found in todo")))
    }

    fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        Ok(self
            .tasks
            .iter()
            .filter(|task| matches!(task.status.as_str(), "open" | "claimed" | "blocked"))
            .cloned()
            .collect())
    }

    fn max_task_id(&self) -> Result<u32, PhaseError> {
        Ok(0)
    }
}

impl WaveVerifier for TodoWave {
    fn verify_wave(
        &self,
        agent: &str,
        only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        self.wave.verify_wave(agent, only)
    }

    fn retry_given_back(
        &self,
        agent: &str,
        only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        self.wave.retry_given_back(agent, only)
    }

    fn inspector(&self) -> Option<&dyn TodoInspector> {
        Some(self)
    }
}

/// A task in `milestone` with `status`, as todo lists it.
fn task_in(id: &str, milestone: &str, status: &str) -> TaskInfo {
    TaskInfo {
        id: id.to_owned(),
        title: format!("Task {id}"),
        status: status.to_owned(),
        milestone: Some(milestone.to_owned()),
        ancestors: vec![milestone.to_owned()],
        ..TaskInfo::default()
    }
}

/// Runs `phase run test` in TEST with `--only M1`, T-001 open at start and the
/// highest task ID at start 5 (so a task numbered above 5 was created during the
/// cycle), with `tasks` in todo and the IDs in `deferred` deferred. Returns the
/// IDs the given-back retry was given.
fn retry_ids_for(tasks: Vec<TaskInfo>, deferred: &[&str]) -> Vec<String> {
    let env = TestRepo::new();
    env.write_accepted_config("exit 0", "exit 0", "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.scope_only = vec!["M1".to_owned()];
        s.open_at_start = vec!["T-001".to_owned()];
        s.start_max_task_id = Some(5);
        s.deferred = deferred
            .iter()
            .map(|id| Deferral {
                task_id: (*id).to_owned(),
                reason: "later".to_owned(),
                at: "2026-12-29T00:00:00Z".to_owned(),
                by: None,
            })
            .collect();
    });
    let wave = TodoWave {
        wave: FakeWave::passing(0, &[]),
        tasks,
    };

    run_with_verifier(
        &RunArgs {
            target: RunTarget::Test(RunTestArgs::default()),
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
        &wave,
    )
    .unwrap();

    let calls = wave.wave.retry_only_args();
    assert_eq!(calls.len(), 1, "the retry runs once");
    calls
        .into_iter()
        .next()
        .flatten()
        .expect("the retry gets the cycle's IDs")
}

#[test]
fn run_test_retries_a_blocked_task_created_in_scope_during_the_cycle() {
    let ids = retry_ids_for(vec![task_in("T-006", "M1", "blocked")], &[]);
    assert_eq!(ids, vec!["T-001".to_owned(), "T-006".to_owned()]);
}

#[test]
fn run_test_skips_a_blocked_task_created_outside_the_scope() {
    let ids = retry_ids_for(vec![task_in("T-006", "M2", "blocked")], &[]);
    assert_eq!(ids, vec!["T-001".to_owned()]);
}

#[test]
fn run_test_skips_a_blocked_task_that_existed_before_the_cycle() {
    // T-003 is numbered below the start maximum 5: finished before the cycle.
    let ids = retry_ids_for(vec![task_in("T-003", "M1", "blocked")], &[]);
    assert_eq!(ids, vec!["T-001".to_owned()]);
}

#[test]
fn run_test_skips_a_deferred_blocked_task() {
    let ids = retry_ids_for(vec![task_in("T-006", "M1", "blocked")], &["T-006"]);
    assert_eq!(ids, vec!["T-001".to_owned()]);
}

#[test]
fn run_test_skips_an_open_task_that_is_not_blocked() {
    let ids = retry_ids_for(vec![task_in("T-006", "M1", "open")], &[]);
    assert_eq!(ids, vec!["T-001".to_owned()]);
}

#[test]
fn run_test_retries_only_the_blocked_tasks_among_mixed_statuses() {
    let ids = retry_ids_for(
        vec![
            task_in("T-006", "M1", "blocked"),
            task_in("T-007", "M1", "open"),
            task_in("T-008", "M2", "blocked"),
            task_in("T-009", "M1", "blocked"),
        ],
        &["T-009"],
    );
    assert_eq!(ids, vec!["T-001".to_owned(), "T-006".to_owned()]);
}
