//! Integration tests for `phase adopt` (T-251; DEC-062, GitHub #24).

#[path = "support/adopt.rs"]
mod support;

use phase::cmd::adopt::run_in;
use phase::error::EXIT_USAGE;
use phase::state::PhaseKind;
use support::*;

#[test]
fn out_of_scope_task_is_refused() {
    let (_tmp, store) = cycle(PhaseKind::Code, &["T-010"], &[]);
    let todo = FakeTodo::with(&[task("T-001", "done"), task("T-010", "done")]);

    let err = run_in(&args("T-001", "probe"), &store, &todo).unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string().contains("outside this cycle's scope"),
        "{err}"
    );
    assert!(store.read_unlocked().unwrap().adopted.is_empty());
}

#[test]
fn excluded_task_is_refused() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &["T-001"]);
    let todo = FakeTodo::with(&[task("T-001", "done")]);

    let err = run_in(&args("T-001", "probe"), &store, &todo).unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert!(
        err.to_string().contains("outside this cycle's scope"),
        "{err}"
    );
    assert!(store.read_unlocked().unwrap().adopted.is_empty());
}

#[test]
fn a_task_is_adopted_only_once_per_cycle() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &[]);
    let todo = FakeTodo::with(&[task("T-001", "done")]);
    run_in(&args("T-001", "first reason"), &store, &todo).unwrap();

    let err = run_in(&args("T-001", "second reason"), &store, &todo).unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert!(err.to_string().contains("already adopted"), "{err}");
    let state = store.read_unlocked().unwrap();
    assert_eq!(state.adopted.len(), 1);
    assert_eq!(state.adopted[0].reason, "first reason");
    // One start entry and one adopt entry; the refused call wrote nothing.
    assert_eq!(store.read_journal().unwrap().len(), 2);
}

#[test]
fn unknown_task_is_refused() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &[]);
    let todo = FakeTodo::with(&[]);

    let err = run_in(&args("T-404", "probe"), &store, &todo).unwrap_err();

    assert_eq!(err.code(), "gate_refused");
    assert!(err.to_string().contains("T-404 not found"), "{err}");
    assert!(store.read_unlocked().unwrap().adopted.is_empty());
}

#[test]
fn empty_task_id_or_reason_is_invalid_arguments() {
    let (_tmp, store) = cycle(PhaseKind::Code, &[], &[]);
    let todo = FakeTodo::with(&[task("T-001", "done")]);

    for (id, reason) in [("T-001", "   "), ("  ", "probe")] {
        let err = run_in(&args(id, reason), &store, &todo).unwrap_err();

        assert_eq!(err.code(), "invalid_args", "id={id:?} reason={reason:?}");
        assert_eq!(err.exit_code(), EXIT_USAGE, "id={id:?} reason={reason:?}");
    }
    assert!(store.read_unlocked().unwrap().adopted.is_empty());
    assert_eq!(store.read_journal().unwrap().len(), 1);
}
