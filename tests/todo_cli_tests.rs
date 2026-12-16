use std::fs;
use std::path::PathBuf;

use phase::error::PhaseError;
use phase::todo_cli::{TaskInfo, TodoCli, VerifyFailure, VerifyWaveOutcome};
use tempfile::TempDir;

/// What the fake `todo` prints on stdout and stderr, and the code it exits with.
#[derive(Clone)]
struct Reply {
    stdout: String,
    stderr: String,
    exit_code: i32,
}

impl Reply {
    fn new(stdout: &str, stderr: &str, exit_code: i32) -> Self {
        Self {
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
            exit_code,
        }
    }
}

struct FakeTodo {
    _dir: TempDir,
    script: PathBuf,
    /// Where the script writes the arguments of each call.
    args_log: PathBuf,
}

impl FakeTodo {
    fn new(stdout: &str, stderr: &str, exit_code: i32) -> Self {
        let reply = Reply::new(stdout, stderr, exit_code);
        Self::by_fields(reply.clone(), reply)
    }

    /// A fake whose reply depends on its arguments: `with_fields` when the
    /// call carries `--fields`, `plain` otherwise.
    fn by_fields(with_fields: Reply, plain: Reply) -> Self {
        let dir = TempDir::new().expect("create temp dir");
        let args_log = dir.path().join("args.txt");
        let write = |name: &str, body: &str| {
            let path = dir.path().join(name);
            fs::write(&path, body).expect("write fixture");
            path
        };
        let with_out = write("with_stdout.txt", &with_fields.stdout);
        let with_err = write("with_stderr.txt", &with_fields.stderr);
        let plain_out = write("plain_stdout.txt", &plain.stdout);
        let plain_err = write("plain_stderr.txt", &plain.stderr);

        #[cfg(windows)]
        let script = {
            let path = dir.path().join("fake_todo.cmd");
            let content = format!(
                "@echo off\r\necho %*> \"{}\"\r\necho %* | findstr /C:\"--fields\" >nul\r\nif errorlevel 1 goto plain\r\ntype \"{}\"\r\ntype \"{}\" 1>&2\r\nexit /b {}\r\n:plain\r\ntype \"{}\"\r\ntype \"{}\" 1>&2\r\nexit /b {}\r\n",
                args_log.display(),
                with_out.display(),
                with_err.display(),
                with_fields.exit_code,
                plain_out.display(),
                plain_err.display(),
                plain.exit_code
            );
            fs::write(&path, content).expect("write fake_todo.cmd");
            path
        };

        #[cfg(unix)]
        let script = {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.path().join("fake_todo.sh");
            let content = format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" > \"{}\"\ncase \"$*\" in\n*--fields*)\ncat \"{}\"\ncat \"{}\" >&2\nexit {}\n;;\nesac\ncat \"{}\"\ncat \"{}\" >&2\nexit {}\n",
                args_log.display(),
                with_out.display(),
                with_err.display(),
                with_fields.exit_code,
                plain_out.display(),
                plain_err.display(),
                plain.exit_code
            );
            fs::write(&path, content).expect("write fake_todo.sh");
            let mut perms = fs::metadata(&path).expect("metadata").permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&path, perms).expect("chmod +x");
            path
        };

        Self {
            _dir: dir,
            script,
            args_log,
        }
    }

    fn cli(&self) -> TodoCli {
        TodoCli::new(&self.script)
    }

    /// The arguments of the fake's last call, as one line.
    fn last_args(&self) -> String {
        fs::read_to_string(&self.args_log)
            .expect("the fake todo records its arguments")
            .trim()
            .to_owned()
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
            is_milestone: false,
            ancestors: vec!["T-001".to_owned()],
            waiting_on: Vec::new(),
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

const SHOW_MILESTONE_SAMPLE: &str = r#"{"schema":"todo.show.v1","ok":true,"data":{"id":"T-077","title":"[M15] Sub-milestone","section":"Tasks","status":"open","owner":null,"difficulty":null,"type":"milestone","milestone":"T-050","milestones":[{"id":"T-050","title":"[M14] Top","status":"open"}],"children":["T-080"],"notes":[]},"warnings":[]}"#;

/// A task two levels below a milestone: `milestones` is listed top down.
const SHOW_NESTED_SAMPLE: &str = r#"{"schema":"todo.show.v1","ok":true,"data":{"id":"T-090","title":"Deep task","section":"Tasks","status":"open","owner":null,"difficulty":"1","type":"feature","milestone":"T-080","milestones":[{"id":"T-050","title":"[M14] Top","status":"open"},{"id":"T-080","title":"[M15] Sub","status":"open"}],"notes":[]},"warnings":[]}"#;

#[test]
fn task_reads_milestone_type_as_is_milestone() {
    let fake = FakeTodo::new(SHOW_MILESTONE_SAMPLE, "", 0);
    let info = fake.cli().task("T-077").expect("parse milestone");

    assert!(info.is_milestone);
    assert_eq!(info.ancestors, vec!["T-050".to_owned()]);
}

#[test]
fn task_is_not_a_milestone_for_a_work_task() {
    let fake = FakeTodo::new(SHOW_CLAIMED_SAMPLE, "", 0);
    let info = fake.cli().task("T-033").expect("parse claimed task");

    assert!(!info.is_milestone);
    // No `milestones` array: the direct parent is the only ancestor.
    assert_eq!(info.ancestors, vec!["T-014".to_owned()]);
}

#[test]
fn task_lists_all_parent_milestones_nearest_first() {
    let fake = FakeTodo::new(SHOW_NESTED_SAMPLE, "", 0);
    let info = fake.cli().task("T-090").expect("parse nested task");

    assert_eq!(info.milestone.as_deref(), Some("T-080"));
    assert_eq!(info.ancestors, vec!["T-080".to_owned(), "T-050".to_owned()]);
}

/// Open rows of `todo list --status all --json --fields milestone`: a task
/// two levels below a milestone, and the sub-milestone that is already done.
const LIST_NESTED_SAMPLE: &str = r#"{"schema":"todo.list.v1","ok":true,"data":{"archive":false,"count":4,"tasks":[
  {"id":"T-050","title":"[M14] Top","status":"open","type":"milestone","values":{"milestone":null}},
  {"id":"T-080","title":"[M15] Sub","status":"done","type":"milestone","values":{"milestone":"T-050"}},
  {"id":"T-090","title":"Deep task","status":"open","difficulty":"1","type":"feature","values":{"milestone":"T-080"}},
  {"id":"T-091","title":"Top-level task","status":"open","difficulty":"1","type":"feature","values":{"milestone":"T-050"}},
  {"id":"T-092","title":"Orphan task","status":"open","difficulty":"1","type":"feature","values":{"milestone":null}}
]},"warnings":[]}"#;

#[test]
fn open_tasks_lists_all_parent_milestones_nearest_first() {
    let fake = FakeTodo::new(LIST_NESTED_SAMPLE, "", 0);
    let tasks = fake.cli().open_tasks().expect("list open tasks");

    let ancestors: Vec<(&str, &[String], bool)> = tasks
        .iter()
        .map(|t| (t.id.as_str(), t.ancestors.as_slice(), t.is_milestone))
        .collect();
    assert_eq!(
        ancestors,
        vec![
            (
                "T-090",
                &["T-080".to_owned(), "T-050".to_owned()][..],
                false
            ),
            ("T-091", &["T-050".to_owned()][..], false),
            ("T-092", &[][..], false),
        ]
    );
}

#[test]
fn open_tasks_ancestor_walk_stops_at_a_cycle() {
    let body = r#"{"schema":"todo.list.v1","ok":true,"data":{"archive":false,"count":3,"tasks":[
  {"id":"T-010","title":"A","status":"open","type":"milestone","values":{"milestone":"T-011"}},
  {"id":"T-011","title":"B","status":"open","type":"milestone","values":{"milestone":"T-010"}},
  {"id":"T-012","title":"Task","status":"open","type":"feature","values":{"milestone":"T-010"}}
]},"warnings":[]}"#;
    let fake = FakeTodo::new(body, "", 0);
    let tasks = fake.cli().open_tasks().expect("list open tasks");

    assert_eq!(tasks.len(), 1);
    assert_eq!(
        tasks[0].ancestors,
        vec!["T-010".to_owned(), "T-011".to_owned()]
    );
}

#[test]
fn open_tasks_asks_todo_for_every_parent_in_one_list() {
    let fake = FakeTodo::new(LIST_NESTED_SAMPLE, "", 0);
    fake.cli().open_tasks().expect("list open tasks");

    let args = fake.last_args().replace(['"', '\''], "");
    assert_eq!(args, "list --status all --json --fields milestone");
}

/// `todo list --json --fields milestone` (todo 1.4+): the milestone sits in `values`.
const LIST_VALUES_MILESTONE_SAMPLE: &str = r#"{"schema":"todo.list.v1","ok":true,"data":{"archive":false,"count":4,"tasks":[
  {"id":"T-104","title":"Top-level milestone","status":"open","difficulty":"1","type":"feature","milestone":"T-090"},
  {"id":"T-127","title":"Milestone in values","status":"open","difficulty":"1","type":"feature","values":{"milestone":"T-105","priority":2}},
  {"id":"T-128","title":"Empty milestone in values","status":"open","type":"feature","values":{"milestone":null}},
  {"id":"T-129","title":"Top-level wins over values","status":"open","type":"feature","milestone":"T-105","values":{"milestone":"T-106"}}
]},"warnings":[]}"#;

/// The same rows as `todo list --json` gives without `--fields`: no milestone anywhere.
const LIST_WITHOUT_FIELDS_SAMPLE: &str = r#"{"schema":"todo.list.v1","ok":true,"data":{"archive":false,"count":4,"tasks":[
  {"id":"T-104","title":"Top-level milestone","status":"open","difficulty":"1","type":"feature"},
  {"id":"T-127","title":"Milestone in values","status":"open","difficulty":"1","type":"feature"},
  {"id":"T-128","title":"Empty milestone in values","status":"open","type":"feature"},
  {"id":"T-129","title":"Top-level wins over values","status":"open","type":"feature"}
]},"warnings":[]}"#;

/// What an argument parser prints for a flag it does not know (todo 1.3).
const FIELDS_REJECTED_STDERR: &str =
    "error: unexpected argument '--fields' found\n\nUsage: todo list [OPTIONS]\n";

#[test]
fn open_tasks_reads_milestone_from_values_or_top_level() {
    let fake = FakeTodo::new(LIST_VALUES_MILESTONE_SAMPLE, "", 0);
    let tasks = fake.cli().open_tasks().expect("list open tasks");

    let milestones: Vec<(&str, Option<&str>)> = tasks
        .iter()
        .map(|t| (t.id.as_str(), t.milestone.as_deref()))
        .collect();
    assert_eq!(
        milestones,
        vec![
            ("T-104", Some("T-090")),
            ("T-127", Some("T-105")),
            ("T-128", None),
            ("T-129", Some("T-105")),
        ]
    );
}

#[test]
fn open_tasks_asks_todo_for_the_milestone_column() {
    // Without `--fields milestone` the fake answers with no milestones at all,
    // so a milestone here proves the flag was sent.
    let fake = FakeTodo::by_fields(
        Reply::new(LIST_VALUES_MILESTONE_SAMPLE, "", 0),
        Reply::new(LIST_WITHOUT_FIELDS_SAMPLE, "", 0),
    );
    let tasks = fake.cli().open_tasks().expect("list open tasks");

    let t127 = tasks
        .iter()
        .find(|t| t.id == "T-127")
        .expect("T-127 is listed");
    assert_eq!(t127.milestone.as_deref(), Some("T-105"));
}

#[test]
fn open_tasks_retries_without_fields_when_todo_is_too_old() {
    let fake = FakeTodo::by_fields(
        Reply::new("", FIELDS_REJECTED_STDERR, 2),
        Reply::new(LIST_OPEN_SAMPLE, "", 0),
    );
    let tasks = fake
        .cli()
        .open_tasks()
        .expect("fall back to the call without --fields");

    let ids: Vec<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec!["T-004", "T-005", "T-006"]);
    assert_eq!(tasks[0].milestone.as_deref(), Some("T-001"));
}

#[test]
fn open_tasks_does_not_retry_for_other_failures() {
    let body = r#"{"schema":"todo.list.v1","ok":false,"error":{"code":"NO_FILE","message":"TODO.md not found in this repository"},"warnings":[]}"#;
    let fake = FakeTodo::by_fields(Reply::new(body, "", 4), Reply::new(LIST_OPEN_SAMPLE, "", 0));
    let err = fake
        .cli()
        .open_tasks()
        .expect_err("a failure unrelated to --fields must not be retried");

    assert!(
        matches!(err, PhaseError::CommandFailed { .. }),
        "expected CommandFailed, got {err:?}"
    );
}

#[test]
fn max_task_id_retries_without_fields_when_todo_is_too_old() {
    let fake = FakeTodo::by_fields(
        Reply::new("", FIELDS_REJECTED_STDERR, 2),
        Reply::new(LIST_ALL_SAMPLE, "", 0),
    );
    let max_id = fake
        .cli()
        .max_task_id()
        .expect("fall back to the call without --fields");
    assert_eq!(max_id, 42);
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

const LIST_DEPENDS_SAMPLE: &str = r#"{"schema":"todo.list.v1","ok":true,"data":{"archive":false,"count":6,"tasks":[
  {"id":"T-020","title":"[M3] Milestone","status":"open","type":"milestone","depends":[]},
  {"id":"T-021","title":"Waits for the milestone","status":"open","difficulty":"2","type":"feature","depends":["T-020"]},
  {"id":"T-022","title":"Waits for one open task","status":"open","difficulty":"2","type":"feature","depends":["T-002","T-023","T-099"]},
  {"id":"T-023","title":"Claimed dependency","status":"claimed","owner":"phase-T-023-claude","difficulty":"1","type":"feature","depends":[]},
  {"id":"T-024","title":"No depends field","status":"open","difficulty":"1","type":"feature"},
  {"id":"T-025","title":"Waits for an open question","status":"blocked","difficulty":"1","type":"bug","depends":["t-026"]},
  {"id":"T-026","title":"Open question","status":"open","type":"question","depends":null}
]},"warnings":[]}"#;

const SHOW_DEPENDENCIES_SAMPLE: &str = r#"{"schema":"todo.show.v1","ok":true,"data":{"id":"T-030","title":"Waits for T-028","status":"open","owner":null,"difficulty":"3","type":"feature","milestone":"T-020","depends":["T-027","T-028","T-029"],"dependencies":[
  {"raw":"T-027","id":"T-027","exists":true,"archived":true,"status":"done","title":"Done","satisfied":true},
  {"raw":"T-028","id":"T-028","exists":true,"archived":false,"status":"open","title":"Open","satisfied":false},
  {"raw":"T-029","id":"T-029","exists":true,"archived":false,"status":"claimed","title":"Claimed","satisfied":false}
]},"warnings":[]}"#;

#[test]
fn open_tasks_reads_depends_against_the_same_list_including_milestones() {
    let fake = FakeTodo::new(LIST_DEPENDS_SAMPLE, "", 0);
    let tasks = fake.cli().open_tasks().expect("list open tasks");

    let waiting: Vec<(&str, Vec<&str>)> = tasks
        .iter()
        .map(|t| {
            (
                t.id.as_str(),
                t.waiting_on.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        waiting,
        vec![
            ("T-021", vec!["T-020"]),
            ("T-022", vec!["T-023"]),
            ("T-023", vec![]),
            ("T-024", vec![]),
            ("T-025", vec!["t-026"]),
        ]
    );
}

#[test]
fn task_reads_unsatisfied_dependencies_from_show() {
    let fake = FakeTodo::new(SHOW_DEPENDENCIES_SAMPLE, "", 0);
    let info = fake
        .cli()
        .task("T-030")
        .expect("parse task with dependencies");

    assert_eq!(info.waiting_on, vec!["T-028", "T-029"]);
}

#[test]
fn task_without_dependencies_waits_for_nothing() {
    // `depends` alone (no `dependencies[]`) does not say whether it is finished.
    let fake = FakeTodo::new(SHOW_DONE_SAMPLE, "", 0);
    let info = fake.cli().task("T-003").expect("parse done task");
    assert!(info.waiting_on.is_empty(), "{:?}", info.waiting_on);

    let fake = FakeTodo::new(SHOW_CLAIMED_SAMPLE, "", 0);
    let info = fake.cli().task("T-033").expect("parse claimed task");
    assert!(info.waiting_on.is_empty(), "{:?}", info.waiting_on);
}

const VERIFY_WAVE_PASS_SAMPLE: &str = r#"{"schema":"todo.verify.v1","ok":true,"data":{"checked":2,"passed":["T-001","T-002"],"failed":[],"given_back":[]},"warnings":[]}"#;

const VERIFY_WAVE_FAIL_SAMPLE: &str = r#"{"schema":"todo.verify.v1","ok":true,"data":{"checked":2,"passed":["T-001"],"failed":[{"task":"T-002","exit_code":1,"last_line":"test foo failed","timed_out":false,"log":".todo/logs/T-002.log"}],"given_back":["T-002"]},"warnings":[]}"#;

const VERIFY_WAVE_OFF_SAMPLE: &str = r#"{"schema":"todo.verify.v1","ok":false,"error":{"code":"VERIFY_NOT_RUN","message":"verify is disabled in todo.toml"},"warnings":[]}"#;

const VERIFY_WAVE_CLAIMED_SAMPLE: &str = r#"{"schema":"todo.verify.v1","ok":false,"error":{"code":"ALREADY_CLAIMED","message":"tasks still claimed: T-010, T-011"},"warnings":[]}"#;

const VERIFY_WAVE_OTHER_ERROR_SAMPLE: &str = r#"{"schema":"todo.verify.v1","ok":false,"error":{"code":"NO_FILE","message":"TODO.md not found"},"warnings":[]}"#;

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

/// `todo verify --retry-given-back` (todo 1.5.0): T-002 is made done again,
/// T-003 still fails and is given back.
const VERIFY_RETRY_MIXED_SAMPLE: &str = r#"{"schema":"todo.verify.v1","ok":true,"data":{"checked":2,"passed":["T-002"],"failed":[{"task":"T-003","exit_code":1,"last_line":"test bar failed","timed_out":false,"log":".todo/logs/T-003.log"}],"given_back":["T-003"]},"warnings":[]}"#;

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

/// `todo verify --retry-given-back --only T-002,T-003` (todo 1.6.0): both tasks
/// now pass and are made done again.
const VERIFY_RETRY_PASS_SAMPLE: &str = r#"{"schema":"todo.verify.v1","ok":true,"data":{"checked":2,"passed":["T-002","T-003"],"failed":[],"given_back":[]},"warnings":[]}"#;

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
fn supports_retry_given_back_is_true_when_help_lists_the_flag() {
    let help = "Usage: todo verify [OPTIONS]\n\nOptions:\n      --wave\n      --retry-given-back  Finish again the tasks a failed check gave back\n      --json\n";
    let fake = FakeTodo::new(help, "", 0);

    assert!(fake.cli().supports_retry_given_back());
    assert_eq!(fake.last_args(), "verify --help");
}

#[test]
fn supports_retry_given_back_is_false_without_the_flag_or_on_error() {
    let help = "Usage: todo verify [OPTIONS]\n\nOptions:\n      --wave\n      --json\n";
    let fake = FakeTodo::new(help, "", 0);
    assert!(!fake.cli().supports_retry_given_back());

    let fake = FakeTodo::new("", "error: unrecognized subcommand 'verify'\n", 2);
    assert!(!fake.cli().supports_retry_given_back());
}

const DONE_OK_SAMPLE: &str =
    r#"{"schema":"todo.done.v1","ok":true,"data":{"id":"T-113","status":"done"},"warnings":[]}"#;

const DONE_REFUSED_SAMPLE: &str = r#"{"schema":"todo.done.v1","ok":false,"error":{"code":"ALREADY_CLAIMED","message":"T-113 is claimed by another agent"},"warnings":[]}"#;

const DONE_NOT_FOUND_SAMPLE: &str = r#"{"schema":"todo.done.v1","ok":false,"error":{"code":"NOT_FOUND","message":"task T-113 not found","task":"T-113"},"warnings":[]}"#;

#[test]
fn done_with_defer_verify_passes_commit_agent_note_and_the_flag() {
    let fake = FakeTodo::new(DONE_OK_SAMPLE, "", 0);
    fake.cli()
        .done(
            "T-113",
            "abc1234",
            "phase-T-113-claude",
            "landed the task",
            true,
        )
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
fn done_without_defer_verify_skips_the_check_with_no_verify_and_force() {
    let fake = FakeTodo::new(DONE_OK_SAMPLE, "", 0);
    fake.cli()
        .done(
            "T-113",
            "abc1234",
            "phase-T-113-claude",
            "landed the task",
            false,
        )
        .expect("finish with the check skipped");

    let args = fake.last_args();
    assert!(
        args.starts_with("done T-113 --commit abc1234 --agent phase-T-113-claude --note"),
        "{args}"
    );
    assert!(args.contains("landed the task"), "{args}");
    assert!(args.contains("--json"), "{args}");
    assert!(args.contains("--no-verify --force"), "{args}");
    assert!(!args.contains("--defer-verify"), "{args}");
}

#[test]
fn done_error_envelope_maps_to_command_failed() {
    let fake = FakeTodo::new(DONE_REFUSED_SAMPLE, "", 1);
    let err = fake
        .cli()
        .done(
            "T-113",
            "abc1234",
            "phase-T-113-claude",
            "landed the task",
            true,
        )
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
        .done(
            "T-113",
            "abc1234",
            "phase-T-113-claude",
            "landed the task",
            true,
        )
        .expect_err("a missing task must fail");

    assert!(
        matches!(err, PhaseError::GateRefused { .. }),
        "expected GateRefused, got {err:?}"
    );
    assert!(err.to_string().contains("T-113"), "{err}");
}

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
fn pending_deferred_checks_lists_done_tasks_whose_check_has_not_run() {
    let fake = FakeTodo::new(DONE_DEFERRED_PENDING_SAMPLE, "", 0);
    let ids = fake
        .cli()
        .pending_deferred_checks()
        .expect("list pending deferred checks");

    assert_eq!(ids, vec!["T-010".to_owned(), "T-014".to_owned()]);
    // The comma makes phase quote the value for the shell ("…" on Windows,
    // '…' elsewhere); todo receives it without the quotes.
    assert_eq!(
        fake.last_args().replace(['"', '\''], ""),
        "list --status done --json --fields verify,verified"
    );
}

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
