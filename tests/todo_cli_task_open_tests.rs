#[path = "support/todo_cli.rs"]
mod support;

use phase::error::PhaseError;
use phase::todo_cli::TaskInfo;
use support::*;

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

const SHOW_MILESTONE_SAMPLE: &str = r#"{"schema":"todo.show.v1","ok":true,"data":{"id":"T-077","title":"[M15] Sub-milestone","section":"Tasks","status":"open","owner":null,"difficulty":null,"type":"milestone","milestone":"T-050","milestones":[{"id":"T-050","title":"[M14] Top","status":"open"}],"children":["T-080"],"notes":[]},"warnings":[]}"#;

/// A task two levels below a milestone: `milestones` is listed top down.
const SHOW_NESTED_SAMPLE: &str = r#"{"schema":"todo.show.v1","ok":true,"data":{"id":"T-090","title":"Deep task","section":"Tasks","status":"open","owner":null,"difficulty":"1","type":"feature","milestone":"T-080","milestones":[{"id":"T-050","title":"[M14] Top","status":"open"},{"id":"T-080","title":"[M15] Sub","status":"open"}],"notes":[]},"warnings":[]}"#;

/// Open rows of `todo list --status all --json --fields milestone`: a task
/// two levels below a milestone, and the sub-milestone that is already done.
const LIST_NESTED_SAMPLE: &str = r#"{"schema":"todo.list.v1","ok":true,"data":{"archive":false,"count":4,"tasks":[
  {"id":"T-050","title":"[M14] Top","status":"open","type":"milestone","values":{"milestone":null}},
  {"id":"T-080","title":"[M15] Sub","status":"done","type":"milestone","values":{"milestone":"T-050"}},
  {"id":"T-090","title":"Deep task","status":"open","difficulty":"1","type":"feature","values":{"milestone":"T-080"}},
  {"id":"T-091","title":"Top-level task","status":"open","difficulty":"1","type":"feature","values":{"milestone":"T-050"}},
  {"id":"T-092","title":"Orphan task","status":"open","difficulty":"1","type":"feature","values":{"milestone":null}}
]},"warnings":[]}"#;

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
fn open_tasks_does_not_retry_without_fields() {
    // todo 1.6.0 is required (DEC-038): a todo that rejects --fields is an
    // error, not a reason to run the list again without it.
    let fake = FakeTodo::by_fields(
        Reply::new("", FIELDS_REJECTED_STDERR, 2),
        Reply::new(LIST_OPEN_SAMPLE, "", 0),
    );
    let err = fake
        .cli()
        .open_tasks()
        .expect_err("a rejected --fields must not be retried");

    assert!(
        matches!(err, PhaseError::CommandFailed { .. }),
        "expected CommandFailed, got {err:?}"
    );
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

/// `todo list --status all` for the tests of inherited dependencies: T-103 sits
/// under T-102 under T-101 (done) under T-100. T-200 and T-201 are unfinished,
/// T-202 is done.
const LIST_INHERITED_SAMPLE: &str = r#"{"schema":"todo.list.v1","ok":true,"data":{"tasks":[
  {"id":"T-100","title":"Top","status":"open","type":"milestone","depends":["T-201","T-202","T-102"],"values":{"milestone":null}},
  {"id":"T-101","title":"Done","status":"done","type":"milestone","depends":["T-203"],"values":{"milestone":"T-100"}},
  {"id":"T-102","title":"Sub","status":"open","type":"milestone","depends":["t-200","T-201","T-103"],"values":{"milestone":"T-101"}},
  {"id":"T-103","title":"Task","status":"open","type":"feature","depends":["T-200"],"values":{"milestone":"T-102"}},
  {"id":"T-200","title":"A","status":"open","type":"question"},
  {"id":"T-201","title":"B","status":"open","type":"question"},
  {"id":"T-202","title":"C","status":"done","type":"question"},
  {"id":"T-203","title":"D","status":"open","type":"question"}
]},"warnings":[]}"#;

/// The plain `todo list` answer: the unfinished rows of the sample above.
fn list_unfinished() -> String {
    LIST_INHERITED_SAMPLE
        .lines()
        .filter(|line| !line.contains(r#""status":"done""#))
        .collect::<Vec<_>>()
        .join("\n")
}

fn show(id: &str, milestones: &str, dependencies: &[(&str, bool)]) -> String {
    let dependencies: Vec<String> = dependencies
        .iter()
        .map(|(dep, done)| format!(r#"{{"id":"{dep}","satisfied":{done}}}"#))
        .collect();
    format!(
        r#"{{"schema":"todo.show.v1","ok":true,"data":{{"id":"{id}","title":"x","status":"open","milestones":[{milestones}],"dependencies":[{}]}}}}"#,
        dependencies.join(",")
    )
}

/// A fake `todo` that answers each command line from its own file:
/// `show-<id>`, `all` or `plain`. A missing file is an unexpected call.
fn routed_todo(replies: &[(&str, String)]) -> (tempfile::TempDir, phase::todo_cli::TodoCli) {
    let dir = tempfile::TempDir::new().expect("create temp dir");
    for (name, body) in replies {
        std::fs::write(dir.path().join(name), body).expect("write reply");
    }

    #[cfg(windows)]
    let (name, content) = (
        "todo.cmd",
        "@echo off\r\nif \"%1\"==\"show\" (type \"%~dp0show-%2\" & exit /b)\r\nif \"%3\"==\"all\" (type \"%~dp0all\" & exit /b)\r\ntype \"%~dp0plain\"\r\n",
    );
    #[cfg(unix)]
    let (name, content) = (
        "todo.sh",
        "#!/bin/sh\nd=$(dirname \"$0\")\nif [ \"$1\" = show ]; then cat \"$d/show-$2\"; elif [ \"$3\" = all ]; then cat \"$d/all\"; else cat \"$d/plain\"; fi\n",
    );
    let script = dir.path().join(name);
    std::fs::write(&script, content).expect("write fake todo");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let cli = phase::todo_cli::TodoCli::new(&script);
    (dir, cli)
}

#[test]
fn open_tasks_waits_for_the_dependencies_of_the_milestones_above() {
    let (_dir, cli) = routed_todo(&[
        ("all", LIST_INHERITED_SAMPLE.to_owned()),
        ("plain", list_unfinished()),
    ]);
    let tasks = cli.open_tasks().expect("list open tasks");

    let task = tasks.iter().find(|t| t.id == "T-103").expect("T-103");
    // Own first; T-102 (itself an ancestor), T-103, the finished T-202 and the
    // T-203 of the done milestone are left out.
    assert_eq!(task.waiting_on, vec!["T-200", "T-201"]);
}

#[test]
fn task_waits_for_the_dependencies_of_the_milestones_above() {
    let milestones = r#"{"id":"T-100","status":"open"},{"id":"T-101","status":"done"},{"id":"T-102","status":"open"}"#;
    // No `show-T-101`: asking the done milestone would fail the call.
    let (_dir, cli) = routed_todo(&[
        ("show-T-103", show("T-103", milestones, &[("T-200", false)])),
        (
            "show-T-102",
            show(
                "T-102",
                "",
                &[("t-200", false), ("T-201", false), ("T-103", false)],
            ),
        ),
        (
            "show-T-100",
            show(
                "T-100",
                "",
                &[("T-202", true), ("T-102", false), ("T-204", false)],
            ),
        ),
    ]);
    let info = cli.task("T-103").expect("parse task");

    assert_eq!(info.waiting_on, vec!["T-200", "T-201", "T-204"]);
}

#[test]
fn task_ignores_a_missing_milestone_and_returns_other_errors() {
    let task = show("T-103", r#"{"id":"T-102","status":"open"}"#, &[]);
    let missing = r#"{"ok":false,"error":{"code":"NOT_FOUND","message":"not found"}}"#;
    let (_dir, cli) = routed_todo(&[
        ("show-T-103", task.clone()),
        ("show-T-102", missing.to_owned()),
    ]);
    assert!(cli.task("T-103").expect("parse task").waiting_on.is_empty());

    let broken = r#"{"ok":false,"error":{"code":"NO_FILE","message":"no TODO.md"}}"#;
    let (_dir, cli) = routed_todo(&[("show-T-103", task), ("show-T-102", broken.to_owned())]);
    let err = cli.task("T-103").expect_err("other errors are returned");
    assert!(matches!(err, PhaseError::CommandFailed { .. }), "{err:?}");
}
