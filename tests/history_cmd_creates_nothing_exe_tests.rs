//! Tests for `phase history` (T-291; DEC-072).

#[path = "support/history_cmd.rs"]
mod support;

use std::process::Command as Process;
use support::*;

#[test]
fn empty_journal_works_without_todo_and_creates_nothing() {
    let (dir, _repo) = temp_repo();
    let output = Process::new(env!("CARGO_BIN_EXE_phase"))
        .args(["history", "--dir"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("No cycles in the journal."), "{text}");
    assert!(!dir.path().join(".git").join("phase").exists());
}
