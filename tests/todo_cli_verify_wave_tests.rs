#[path = "support/todo_cli.rs"]
mod support;

use phase::error::PhaseError;
use phase::todo_cli::{PendingCheck, VerifyFailure, VerifyWaveOutcome};
use support::*;

const VERIFY_WAVE_OFF_SAMPLE: &str = r#"{"schema":"todo.verify.v1","ok":false,"error":{"code":"VERIFY_NOT_RUN","message":"verify is disabled in todo.toml"},"warnings":[]}"#;

const VERIFY_WAVE_CLAIMED_SAMPLE: &str = r#"{"schema":"todo.verify.v1","ok":false,"error":{"code":"ALREADY_CLAIMED","message":"tasks still claimed: T-010, T-011"},"warnings":[]}"#;

/// `todo verify --retry-given-back --only T-002,T-003` (todo 1.6.0): both tasks
/// now pass and are made done again.
const VERIFY_RETRY_PASS_SAMPLE: &str = r#"{"schema":"todo.verify.v1","ok":true,"data":{"checked":2,"passed":["T-002","T-003"],"failed":[],"given_back":[]},"warnings":[]}"#;

const VERIFY_MARKED_SAMPLE: &str =
    r#"{"schema":"todo.verify.v1","ok":true,"data":{"marked":["T-001"]},"warnings":[]}"#;

const DONE_OK_SAMPLE: &str =
    r#"{"schema":"todo.done.v1","ok":true,"data":{"id":"T-113","status":"done"},"warnings":[]}"#;

const DONE_REFUSED_SAMPLE: &str = r#"{"schema":"todo.done.v1","ok":false,"error":{"code":"ALREADY_CLAIMED","message":"T-113 is claimed by another agent"},"warnings":[]}"#;

const DONE_NOT_FOUND_SAMPLE: &str = r#"{"schema":"todo.done.v1","ok":false,"error":{"code":"NOT_FOUND","message":"task T-113 not found","task":"T-113"},"warnings":[]}"#;

/// `todo list --status done --json --fields verify,verified` (DEC-030). T-010
/// and T-014 have a check that has not run; the others do not: the check ran,
/// there is no check, the check is `false`, the command is empty, or the row
/// has no values. T-014 comes first in the list, so the result must be sorted.
const DONE_DEFERRED_PENDING_SAMPLE: &str = r#"{"schema":"todo.list.v1","ok":true,"data":{"archive":false,"count":7,"tasks":[
  {"id":"T-014","title":"Verified column missing","status":"done","values":{"verify":"cargo test --test b"}},
  {"id":"T-010","title":"Check not run yet","status":"done","values":{"verify":"cargo test --test a","verified":null}},
  {"id":"T-011","title":"Check ran","status":"done","values":{"verify":"cargo test --test a","verified":"2026-12-16T10:00:00+01:00"}},
  {"id":"T-012","title":"No check","status":"done","values":{"verify":null,"verified":null}},
  {"id":"T-013","title":"Check disabled","status":"done","values":{"verify":"false","verified":null}},
  {"id":"T-015","title":"Empty check","status":"done","values":{"verify":"","verified":null}},
  {"id":"T-016","title":"No values","status":"done"}
]},"warnings":[]}"#;

#[test]
fn verify_wave_parses_passing_envelope() {
    let fake = FakeTodo::new(VERIFY_WAVE_PASS_SAMPLE, "", 0);
    let outcome = fake
        .cli()
        .verify_wave("phase")
        .expect("parse passing verify wave");

    assert_eq!(
        outcome,
        VerifyWaveOutcome::Ran {
            checked: 2,
            passed: vec!["T-001".to_owned(), "T-002".to_owned()],
            failed: Vec::new(),
            given_back: Vec::new(),
        }
    );
}

#[test]
fn verify_wave_parses_failing_envelope_on_exit_one() {
    let fake = FakeTodo::new(VERIFY_WAVE_FAIL_SAMPLE, "", 1);
    let outcome = fake
        .cli()
        .verify_wave("phase")
        .expect("parse failing verify wave");

    assert_eq!(
        outcome,
        VerifyWaveOutcome::Ran {
            checked: 2,
            passed: vec!["T-001".to_owned()],
            failed: vec![VerifyFailure {
                task: "T-002".to_owned(),
                exit_code: Some(1),
                last_line: "test foo failed".to_owned(),
                timed_out: false,
                log: Some(".todo/logs/T-002.log".to_owned()),
            }],
            given_back: vec!["T-002".to_owned()],
        }
    );
}

#[test]
fn verify_wave_maps_verify_not_run_to_off() {
    let fake = FakeTodo::new(VERIFY_WAVE_OFF_SAMPLE, "", 5);
    let outcome = fake
        .cli()
        .verify_wave("phase")
        .expect("map VERIFY_NOT_RUN to Off");

    assert_eq!(outcome, VerifyWaveOutcome::Off);
}

#[test]
fn verify_wave_maps_already_claimed_to_gate_refused() {
    let fake = FakeTodo::new(VERIFY_WAVE_CLAIMED_SAMPLE, "", 1);
    let err = fake
        .cli()
        .verify_wave("phase")
        .expect_err("ALREADY_CLAIMED must fail");

    assert!(
        matches!(err, PhaseError::GateRefused { .. }),
        "expected GateRefused, got {err:?}"
    );
    assert!(err.to_string().contains("T-010"), "{err}");
    assert!(err.to_string().contains("T-011"), "{err}");
    assert_eq!(
        err.hint(),
        Some("finish or release the claimed tasks, then run `phase run test` again")
    );
    assert_eq!(err.fixes(), &["todo list".to_owned()]);
}

#[test]
fn verify_wave_maps_other_errors_and_bad_json_to_command_failed() {
    let fake = FakeTodo::new(VERIFY_WAVE_OTHER_ERROR_SAMPLE, "", 4);
    let err = fake
        .cli()
        .verify_wave("phase")
        .expect_err("other error must fail");
    assert!(
        matches!(err, PhaseError::CommandFailed { .. }),
        "expected CommandFailed, got {err:?}"
    );
    assert!(err.to_string().contains("TODO.md not found"), "{err}");

    let bad_json = FakeTodo::new("not json", "", 0);
    let err = bad_json
        .cli()
        .verify_wave("phase")
        .expect_err("bad json must fail closed");
    assert!(
        matches!(err, PhaseError::CommandFailed { .. }),
        "expected CommandFailed, got {err:?}"
    );
}

#[test]
fn retry_given_back_parses_passed_and_failed_envelope() {
    let fake = FakeTodo::new(VERIFY_RETRY_MIXED_SAMPLE, "", 1);
    let outcome = fake
        .cli()
        .retry_given_back("phase")
        .expect("parse retried verify");

    assert_eq!(
        outcome,
        VerifyWaveOutcome::Ran {
            checked: 2,
            passed: vec!["T-002".to_owned()],
            failed: vec![VerifyFailure {
                task: "T-003".to_owned(),
                exit_code: Some(1),
                last_line: "test bar failed".to_owned(),
                timed_out: false,
                log: Some(".todo/logs/T-003.log".to_owned()),
            }],
            given_back: vec!["T-003".to_owned()],
        }
    );
    assert_eq!(
        fake.last_args(),
        "verify --retry-given-back --json --agent phase"
    );
}

#[test]
fn retry_given_back_maps_verify_not_run_to_off() {
    let fake = FakeTodo::new(VERIFY_WAVE_OFF_SAMPLE, "", 5);
    let outcome = fake
        .cli()
        .retry_given_back("phase")
        .expect("map VERIFY_NOT_RUN to Off");

    assert_eq!(outcome, VerifyWaveOutcome::Off);
}

#[test]
fn verify_wave_only_passes_the_ids_after_only() {
    let fake = FakeTodo::new(VERIFY_WAVE_PASS_SAMPLE, "", 0);
    let ids = vec!["T-001".to_owned(), "T-002".to_owned()];
    let outcome = fake
        .cli()
        .verify_wave_only("phase", &ids)
        .expect("parse passing limited verify wave");

    assert_eq!(
        outcome,
        VerifyWaveOutcome::Ran {
            checked: 2,
            passed: vec!["T-001".to_owned(), "T-002".to_owned()],
            failed: Vec::new(),
            given_back: Vec::new(),
        }
    );
    assert_eq!(
        fake.last_args().replace(['"', '\''], ""),
        "verify --wave --json --agent phase --only T-001,T-002"
    );
}

#[test]
fn verify_wave_only_parses_failing_envelope_on_exit_one() {
    let fake = FakeTodo::new(VERIFY_WAVE_FAIL_SAMPLE, "", 1);
    let ids = vec!["T-001".to_owned(), "T-002".to_owned()];
    let outcome = fake
        .cli()
        .verify_wave_only("phase", &ids)
        .expect("parse failing limited verify wave");

    assert_eq!(
        outcome,
        VerifyWaveOutcome::Ran {
            checked: 2,
            passed: vec!["T-001".to_owned()],
            failed: vec![VerifyFailure {
                task: "T-002".to_owned(),
                exit_code: Some(1),
                last_line: "test foo failed".to_owned(),
                timed_out: false,
                log: Some(".todo/logs/T-002.log".to_owned()),
            }],
            given_back: vec!["T-002".to_owned()],
        }
    );
    assert_eq!(
        fake.last_args().replace(['"', '\''], ""),
        "verify --wave --json --agent phase --only T-001,T-002"
    );
}

#[test]
fn retry_given_back_only_passes_the_ids_after_only() {
    let fake = FakeTodo::new(VERIFY_RETRY_PASS_SAMPLE, "", 0);
    let ids = vec!["T-002".to_owned(), "T-003".to_owned()];
    let outcome = fake
        .cli()
        .retry_given_back_only("phase", &ids)
        .expect("parse passing limited retry");

    assert_eq!(
        outcome,
        VerifyWaveOutcome::Ran {
            checked: 2,
            passed: vec!["T-002".to_owned(), "T-003".to_owned()],
            failed: Vec::new(),
            given_back: Vec::new(),
        }
    );
    assert_eq!(
        fake.last_args().replace(['"', '\''], ""),
        "verify --retry-given-back --json --agent phase --only T-002,T-003"
    );
}

#[test]
fn retry_given_back_only_parses_passed_and_failed_envelope() {
    let fake = FakeTodo::new(VERIFY_RETRY_MIXED_SAMPLE, "", 1);
    let ids = vec!["T-002".to_owned(), "T-003".to_owned()];
    let outcome = fake
        .cli()
        .retry_given_back_only("phase", &ids)
        .expect("parse mixed limited retry");

    assert_eq!(
        outcome,
        VerifyWaveOutcome::Ran {
            checked: 2,
            passed: vec!["T-002".to_owned()],
            failed: vec![VerifyFailure {
                task: "T-003".to_owned(),
                exit_code: Some(1),
                last_line: "test bar failed".to_owned(),
                timed_out: false,
                log: Some(".todo/logs/T-003.log".to_owned()),
            }],
            given_back: vec!["T-003".to_owned()],
        }
    );
    assert_eq!(
        fake.last_args().replace(['"', '\''], ""),
        "verify --retry-given-back --json --agent phase --only T-002,T-003"
    );
}

#[test]
fn only_variants_with_no_ids_run_nothing() {
    let fake = FakeTodo::new(VERIFY_WAVE_PASS_SAMPLE, "", 0);
    let none: Vec<String> = Vec::new();
    let empty = VerifyWaveOutcome::Ran {
        checked: 0,
        passed: Vec::new(),
        failed: Vec::new(),
        given_back: Vec::new(),
    };

    let wave = fake
        .cli()
        .verify_wave_only("phase", &none)
        .expect("an empty wave runs nothing");
    assert_eq!(wave, empty);
    let retry = fake
        .cli()
        .retry_given_back_only("phase", &none)
        .expect("an empty retry runs nothing");
    assert_eq!(retry, empty);
    assert!(
        !fake.args_log.exists(),
        "todo must not run with an empty --only"
    );
}

#[test]
fn mark_verified_passes_ids_and_note_and_returns_the_marked_tasks() {
    let fake = FakeTodo::new(VERIFY_MARKED_SAMPLE, "", 0);
    let ids = vec!["T-001".to_owned(), "T-002".to_owned()];
    let marked = fake
        .cli()
        .mark_verified("phase", &ids, "covered by test_cmd")
        .expect("parse the marked tasks");

    assert_eq!(marked, ["T-001"], "only what todo marked counts");
    assert_eq!(
        fake.last_args().replace(['"', '\''], ""),
        "verify --mark-verified --json --agent phase --only T-001,T-002 --note covered by test_cmd"
    );
}

#[test]
fn mark_verified_runs_nothing_without_ids_and_reports_a_refusal() {
    let fake = FakeTodo::new(VERIFY_WAVE_OTHER_ERROR_SAMPLE, "", 4);
    let marked = fake.cli().mark_verified("phase", &[], "note").unwrap();
    assert!(marked.is_empty());
    assert!(!fake.args_log.exists(), "todo must not run without IDs");

    let err = fake
        .cli()
        .mark_verified("phase", &["T-001".to_owned()], "note")
        .expect_err("a refusal is an error");
    assert!(err.to_string().contains("TODO.md not found"), "{err}");
}

#[test]
fn done_passes_commit_agent_note_and_always_the_deferred_check() {
    let fake = FakeTodo::new(DONE_OK_SAMPLE, "", 0);
    fake.cli()
        .done("T-113", "abc1234", "phase-T-113-claude", "landed the task")
        .expect("finish with the check deferred");

    let args = fake.last_args();
    assert!(
        args.starts_with("done T-113 --commit abc1234 --agent phase-T-113-claude --note"),
        "{args}"
    );
    assert!(args.contains("landed the task"), "{args}");
    assert!(args.contains("--json"), "{args}");
    assert!(args.contains("--defer-verify"), "{args}");
    assert!(!args.contains("--no-verify"), "{args}");
    assert!(!args.contains("--force"), "{args}");
}

#[test]
fn done_error_envelope_maps_to_command_failed() {
    let fake = FakeTodo::new(DONE_REFUSED_SAMPLE, "", 1);
    let err = fake
        .cli()
        .done("T-113", "abc1234", "phase-T-113-claude", "landed the task")
        .expect_err("a refused done must fail");

    assert!(
        matches!(err, PhaseError::CommandFailed { .. }),
        "expected CommandFailed, got {err:?}"
    );
    assert!(
        err.to_string().contains("claimed by another agent"),
        "{err}"
    );
}

#[test]
fn done_not_found_maps_to_gate_refused_naming_id() {
    let fake = FakeTodo::new(DONE_NOT_FOUND_SAMPLE, "", 1);
    let err = fake
        .cli()
        .done("T-113", "abc1234", "phase-T-113-claude", "landed the task")
        .expect_err("a missing task must fail");

    assert!(
        matches!(err, PhaseError::GateRefused { .. }),
        "expected GateRefused, got {err:?}"
    );
    assert!(err.to_string().contains("T-113"), "{err}");
}

#[test]
fn pending_deferred_checks_lists_done_tasks_whose_check_has_not_run() {
    let fake = FakeTodo::new(DONE_DEFERRED_PENDING_SAMPLE, "", 0);
    let ids = fake
        .cli()
        .pending_deferred_checks()
        .expect("list pending deferred checks");

    assert_eq!(ids, vec!["T-010".to_owned(), "T-014".to_owned()]);
    let checks = fake.cli().pending_checks().expect("list pending checks");
    assert_eq!(
        checks,
        [
            ("T-010", "cargo test --test a"),
            ("T-014", "cargo test --test b")
        ]
        .map(|(task, verify)| PendingCheck {
            task: task.to_owned(),
            verify: verify.to_owned(),
        })
    );
    // The comma makes phase quote the value for the shell ("…" on Windows,
    // '…' elsewhere); todo receives it without the quotes.
    assert_eq!(
        fake.last_args().replace(['"', '\''], ""),
        "list --status done --json --fields verify,verified"
    );
}
