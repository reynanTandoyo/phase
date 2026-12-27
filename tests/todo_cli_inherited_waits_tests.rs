//! A task also waits for what the milestones above it wait for (GitHub #73).

use phase::error::PhaseError;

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
