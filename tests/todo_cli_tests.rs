use std::fs;
use std::path::PathBuf;

use phase::error::PhaseError;
use phase::todo_cli::{TaskInfo, TodoCli};
use tempfile::TempDir;

struct FakeTodo {
    _dir: TempDir,
    script: PathBuf,
}

impl FakeTodo {
    fn new(stdout: &str, stderr: &str, exit_code: i32) -> Self {
        let dir = TempDir::new().expect("create temp dir");
        let stdout_path = dir.path().join("stdout.txt");
        let stderr_path = dir.path().join("stderr.txt");
        fs::write(&stdout_path, stdout).expect("write stdout fixture");
        fs::write(&stderr_path, stderr).expect("write stderr fixture");

        #[cfg(windows)]
        let script = {
            let path = dir.path().join("fake_todo.cmd");
            let content = format!(
                "@echo off\r\ntype \"{}\"\r\ntype \"{}\" 1>&2\r\nexit /b {exit_code}\r\n",
                stdout_path.display(),
                stderr_path.display()
            );
            fs::write(&path, content).expect("write fake_todo.cmd");
            path
        };

        #[cfg(unix)]
        let script = {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.path().join("fake_todo.sh");
            let content = format!(
                "#!/bin/sh\ncat \"{}\"\ncat \"{}\" >&2\nexit {exit_code}\n",
                stdout_path.display(),
                stderr_path.display()
            );
            fs::write(&path, content).expect("write fake_todo.sh");
            let mut perms = fs::metadata(&path).expect("metadata").permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&path, perms).expect("chmod +x");
            path
        };

        Self { _dir: dir, script }
    }

    fn cli(&self) -> TodoCli {
        TodoCli::new(&self.script)
    }
}

const SHOW_DONE_SAMPLE: &str = r#"{"schema":"todo.show.v1","ok":true,"data":{"id":"T-003","title":"Implement typed PhaseError exit codes (0/1/2/3) and minimal lib/main entrypoints","section":"Tasks","archived":false,"status":"done","owner":"phase-T-003-claude","claimed":null,"stale":false,"priority":"P1","difficulty":"1","type":"feature","area":"cli","goal":null,"milestone":"T-001","milestones":[{"id":"T-001","title":"[M1] Project bootstrap","status":"open"}],"children":[],"depends":["T-002"],"notes":[{"date":"2026-12-15","agent":"antigravity","text":"added","line":65},{"date":"2026-12-15","agent":"phase-T-003-claude","text":"done — Added PhaseError with 11 typed variants.","line":66}],"extra_unknown_field":true},"warnings":[]}"#;

const SHOW_CLAIMED_SAMPLE: &str = r#"{"schema":"todo.show.v1","ok":true,"data":{"id":"T-033","title":"Implement the todo CLI adapter","section":"Tasks","status":"claimed","owner":"phase-T-033-antigravity","difficulty":"2","type":"feature","milestone":"T-014","notes":[{"date":"2026-12-15","agent":"claude-opus-5.5","text":"added","line":559}]},"warnings":[]}"#;

const SHOW_NOT_FOUND_SAMPLE: &str = r#"{"schema":"todo.show.v1","ok":false,"error":{"code":"NOT_FOUND","message":"task T-999 not found","task":"T-999"},"warnings":[]}"#;

const LIST_OPEN_SAMPLE: &str = r#"{"schema":"todo.list.v1","ok":true,"data":{"archive":false,"count":8,"tasks":[
  {"id":"T-001","title":"[M1] Milestone","status":"open","owner":null,"difficulty":null,"type":"milestone","milestone":null},
  {"id":"T-003","title":"Already done","status":"done","owner":"phase-T-003-claude","difficulty":"1","type":"feature","milestone":"T-001"},
  {"id":"T-004","title":"Claimed work","status":"claimed","owner":"phase-T-004-claude","difficulty":"1","type":"feature","milestone":"T-001"},
  {"id":"T-005","title":"Open work","status":"open","owner":null,"difficulty":"2","type":"feature","milestone":"T-001"},
  {"id":"T-006","title":"Blocked work","status":"blocked","owner":null,"difficulty":"3","type":"bug","milestone":"T-001"},
  {"id":"T-007","title":"Open question","status":"open","owner":null,"difficulty":null,"type":"question","milestone":null},
  {"id":"T-008","title":"Open idea","status":"open","owner":null,"difficulty":null,"type":"idea","milestone":null},
  {"id":"T-009","title":"Dropped task","status":"dropped","owner":null,"difficulty":"1","type":"chore","milestone":"T-001"}
]},"warnings":[]}"#;

const LIST_ALL_SAMPLE: &str = r#"{"schema":"todo.list.v1","ok":true,"data":{"archive":false,"count":4,"tasks":[
  {"id":"T-001","title":"[M1] Milestone","status":"open","type":"milestone"},
  {"id":"T-012","title":"Open task","status":"open","type":"feature"},
  {"id":"T-042","title":"Done highest task","status":"done","type":"feature"},
  {"id":"T-033","title":"Claimed task","status":"claimed","type":"feature"}
]},"warnings":[]}"#;

const LIST_EMPTY_SAMPLE: &str = r#"{"schema":"todo.list.v1","ok":true,"data":{"archive":false,"count":0,"tasks":[]},"warnings":[]}"#;

const BRIEF_SAMPLE: &str = "T-033 · Implement the todo CLI adapter\n\nSteps:\n1. Run todo schema\n";

#[test]
fn task_parses_done_task_including_done_by_and_difficulty() {
    let fake = FakeTodo::new(SHOW_DONE_SAMPLE, "", 0);
    let info = fake.cli().task("T-003").expect("parse done task");

    assert_eq!(
        info,
        TaskInfo {
            id: "T-003".to_owned(),
            title:
                "Implement typed PhaseError exit codes (0/1/2/3) and minimal lib/main entrypoints"
                    .to_owned(),
            status: "done".to_owned(),
            owner: Some("phase-T-003-claude".to_owned()),
            done_by: Some("phase-T-003-claude".to_owned()),
            difficulty: Some(1),
            milestone: Some("T-001".to_owned()),
        }
    );
}

#[test]
fn task_parses_claimed_task_without_done_note() {
    let fake = FakeTodo::new(SHOW_CLAIMED_SAMPLE, "", 0);
    let info = fake.cli().task("T-033").expect("parse claimed task");

    assert_eq!(info.id, "T-033");
    assert_eq!(info.status, "claimed");
    assert_eq!(info.owner.as_deref(), Some("phase-T-033-antigravity"));
    assert_eq!(info.done_by, None);
    assert_eq!(info.difficulty, Some(2));
    assert_eq!(info.milestone.as_deref(), Some("T-014"));
}

#[test]
fn task_maps_missing_task_to_gate_refused_naming_id() {
    let fake = FakeTodo::new(SHOW_NOT_FOUND_SAMPLE, "", 1);
    let err = fake
        .cli()
        .task("T-999")
        .expect_err("missing task must fail");

    assert!(
        matches!(err, PhaseError::GateRefused { .. }),
        "expected GateRefused, got {err:?}"
    );
    assert!(
        err.to_string().contains("T-999"),
        "error should name T-999, got: {err}"
    );
}

#[test]
fn open_tasks_filters_to_active_work_tasks_only() {
    let fake = FakeTodo::new(LIST_OPEN_SAMPLE, "", 0);
    let tasks = fake.cli().open_tasks().expect("list open tasks");

    let ids: Vec<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec!["T-004", "T-005", "T-006"]);
}

#[test]
fn brief_returns_work_order_text() {
    let fake = FakeTodo::new(BRIEF_SAMPLE, "linked worktree: using TODO.md\n", 0);
    let text = fake.cli().brief("T-033").expect("fetch brief");

    assert!(text.contains("T-033"));
    assert!(text.contains("Run todo schema"));
}

#[test]
fn brief_maps_missing_task_to_gate_refused_naming_id() {
    let fake = FakeTodo::new("", "error: task T-999 not found\n", 1);
    let err = fake
        .cli()
        .brief("T-999")
        .expect_err("missing brief must fail");

    assert!(
        matches!(err, PhaseError::GateRefused { .. }),
        "expected GateRefused, got {err:?}"
    );
    assert!(
        err.to_string().contains("T-999"),
        "error should name T-999, got: {err}"
    );
}

#[test]
fn max_task_id_returns_highest_number_across_all_statuses() {
    let fake = FakeTodo::new(LIST_ALL_SAMPLE, "", 0);
    let max_id = fake.cli().max_task_id().expect("compute max task id");
    assert_eq!(max_id, 42);
}

#[test]
fn max_task_id_returns_zero_when_empty() {
    let fake = FakeTodo::new(LIST_EMPTY_SAMPLE, "", 0);
    let max_id = fake.cli().max_task_id().expect("empty max task id");
    assert_eq!(max_id, 0);
}

#[test]
fn malformed_json_maps_to_command_failed() {
    let fake = FakeTodo::new("{not valid json", "", 0);
    let err = fake
        .cli()
        .task("T-033")
        .expect_err("malformed json must fail");

    assert!(
        matches!(err, PhaseError::CommandFailed { .. }),
        "expected CommandFailed, got {err:?}"
    );
}

#[test]
fn failing_todo_error_envelope_preserves_message() {
    let body = r#"{"schema":"todo.list.v1","ok":false,"error":{"code":"NO_FILE","message":"TODO.md not found in this repository"},"warnings":[]}"#;
    let fake = FakeTodo::new(body, "", 4);
    let err = fake
        .cli()
        .open_tasks()
        .expect_err("failing todo call must fail");

    assert!(
        matches!(err, PhaseError::CommandFailed { .. }),
        "expected CommandFailed, got {err:?}"
    );
    assert!(
        err.to_string().contains("TODO.md not found"),
        "expected todo message, got: {err}"
    );
}
