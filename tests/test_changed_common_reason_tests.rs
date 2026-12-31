//! Tests of `phase test-changed --dry-run` when many units share one reason,
//! and of the `PATH` folders it names (T-500).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/test_changed_1.rs"]
mod support1;
#[path = "support/test_changed_2.rs"]
mod support2;

use std::fs;
use std::time::Duration;

use phase::cmd::Report;
use phase::select::trace::{current_env_snapshot, env_value_hash};
use support1::{dry_run, write};
use support2::PyProject;

const GONE: &str = if cfg!(windows) {
    "C:\\phase-gone-folder"
} else {
    "/phase-gone-folder"
};

/// A project with `units` test files that all passed once, traced.
fn passed_project(units: usize) -> PyProject {
    let extra: Vec<String> = (2..units).map(|n| format!("t{n:02}")).collect();
    let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
    let project = PyProject::new(&extra, None);
    let tracer = project.tracer(&[], Duration::ZERO);
    project
        .run(&Default::default(), &tracer.factory())
        .expect("first run");
    project
}

/// Makes the recorded passes look as if they ran in another environment. With
/// `path` they ran with that `PATH`, else only the digest differs.
fn change_recorded_env(project: &PyProject, path: Option<&str>) {
    let now = current_env_snapshot();
    let now_path = now.path.expect("PATH");
    let folder = project.repo.phase_dir().join("test-select");
    for entry in fs::read_dir(folder).expect("store folder") {
        let file = entry.expect("entry").path();
        if !file.is_file() {
            continue;
        }
        let Ok(mut text) = fs::read_to_string(&file) else {
            continue;
        };
        text = text.replace(&now.digest, &"0".repeat(now.digest.len()));
        if let Some(path) = path {
            let hash = env_value_hash(&now_path);
            text = text.replace(&hash, &"0".repeat(hash.len()));
            text = text.replace(
                &serde_json::to_string(&now_path).unwrap(),
                &serde_json::to_string(path).unwrap(),
            );
        }
        fs::write(&file, text).expect("write store");
    }
}

fn dry(project: &PyProject) -> Report {
    let tracer = project.tracer(&[], Duration::ZERO);
    project.run(&dry_run(), &tracer.factory()).expect("dry run")
}

fn unit_lines(text: &str) -> usize {
    text.lines()
        .filter(|line| line.starts_with("  run "))
        .count()
}

#[test]
fn a_common_reason_is_said_once() {
    let project = passed_project(5);
    change_recorded_env(&project, None);

    let report = dry(&project);

    let text = &report.human;
    assert_eq!(text.matches("environment changed").count(), 1, "{text}");
    assert!(text.contains("All 5 units: environment changed"), "{text}");
    assert_eq!(unit_lines(text), 5, "{text}");
    let selected = report.data["selected"].as_array().expect("selected");
    assert_eq!(selected.len(), 5);
    assert!(
        selected
            .iter()
            .all(|unit| unit["reason"] == "environment changed"),
        "{}",
        report.data
    );
    assert!(report.data.get("path_change").is_none(), "{}", report.data);
}

#[test]
fn different_reasons_are_said_for_each_unit() {
    let project = passed_project(4);
    change_recorded_env(&project, None);
    write(
        project.root(),
        "tests/test_new.py",
        "def test_it():\n    assert True\n",
    );

    let text = dry(&project).human;

    assert!(!text.contains("All "), "{text}");
    assert_eq!(text.matches("(environment changed)").count(), 4, "{text}");
}

#[test]
fn more_than_ten_units_are_counted() {
    let project = passed_project(13);
    change_recorded_env(&project, None);

    let text = dry(&project).human;

    assert!(text.contains("All 13 units: environment changed"), "{text}");
    assert_eq!(unit_lines(&text), 10, "{text}");
    assert!(text.contains("\n  and 3 more"), "{text}");
}

#[test]
fn a_changed_path_names_the_new_and_the_gone_folders() {
    let project = passed_project(4);
    let now = current_env_snapshot().path.expect("PATH");
    let mut folders: Vec<_> = std::env::split_paths(&now)
        .filter(|folder| !folder.as_os_str().is_empty())
        .collect();
    let added = folders.remove(0);
    folders.retain(|folder| *folder != added);
    folders.insert(0, GONE.into());
    let old = std::env::join_paths(folders).expect("join");
    change_recorded_env(&project, Some(old.to_str().expect("text")));

    let report = dry(&project);

    let text = &report.human;
    let added = added.to_string_lossy();
    assert!(
        text.contains("All 4 units: environment changed: PATH"),
        "{text}"
    );
    assert!(
        text.contains(&format!("\nPATH folders added: {added}")),
        "{text}"
    );
    assert!(
        text.contains(&format!("\nPATH folders removed: {GONE}")),
        "{text}"
    );
    assert_eq!(report.data["path_change"]["added"][0], added.as_ref());
    assert_eq!(report.data["path_change"]["removed"][0], GONE);
}
