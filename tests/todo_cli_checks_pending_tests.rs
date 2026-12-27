#[path = "support/todo_cli.rs"]
mod support;

use phase::error::PhaseError;
use support::*;

/// Done tasks whose check ran, or that have no check: none is pending.
const DONE_DEFERRED_NONE_PENDING_SAMPLE: &str = r#"{"schema":"todo.list.v1","ok":true,"data":{"archive":false,"count":3,"tasks":[
  {"id":"T-020","title":"Check ran","status":"done","values":{"verify":"cargo test --test a","verified":"2026-12-16T10:00:00+01:00"}},
  {"id":"T-021","title":"No check","status":"done","values":{"verify":null,"verified":null}},
  {"id":"T-022","title":"Check disabled","status":"done","values":{"verify":"false"}}
]},"warnings":[]}"#;

#[test]
fn pending_deferred_checks_is_empty_when_every_check_ran_or_is_absent() {
    let fake = FakeTodo::new(DONE_DEFERRED_NONE_PENDING_SAMPLE, "", 0);
    let ids = fake
        .cli()
        .pending_deferred_checks()
        .expect("list pending deferred checks");

    assert!(ids.is_empty(), "{ids:?}");
}

#[test]
fn pending_deferred_checks_maps_error_envelope_to_command_failed() {
    let body = r#"{"schema":"todo.list.v1","ok":false,"error":{"code":"NO_FILE","message":"TODO.md not found in this repository"},"warnings":[]}"#;
    let fake = FakeTodo::new(body, "", 4);
    let err = fake
        .cli()
        .pending_deferred_checks()
        .expect_err("a failing todo list must fail");

    assert!(
        matches!(err, PhaseError::CommandFailed { .. }),
        "expected CommandFailed, got {err:?}"
    );
    assert!(err.to_string().contains("TODO.md not found"), "{err}");
}
