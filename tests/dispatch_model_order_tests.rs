//! Integration tests for `phase dispatch` and `phase model` (T-042; DEC-016,

#[path = "support/dispatch_1.rs"]
mod support1;
#[path = "support/dispatch_2.rs"]
mod support2;

use phase::cmd::dispatch::brief_path;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use support1::*;

#[test]
fn the_work_order_holds_the_rules_the_agent_name_and_the_brief() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-002", "open", Some(2))]);
    fx.start(&todo, &[]);

    let report = dispatch(&fx, &todo, &orca, "T-002", None).unwrap();

    let path = brief_path(&fx.repo(), "T-002");
    assert!(path.ends_with(Path::new("phase").join("briefs").join("T-002.md")));
    assert!(path.starts_with(fx.repo().common_dir()));
    assert_eq!(report.data["brief"], path.display().to_string());
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("TODO_AGENT=phase-T-002-claude"), "{text}");
    assert!(
        text.contains("todo claim T-002 --agent phase-T-002-claude"),
        "{text}"
    );
    assert!(text.contains("never run tests"), "{text}");
    assert!(text.contains("phase land T-002 --note"), "{text}");
    assert!(text.contains("phase leave T-002"), "{text}");
    assert!(!text.contains("todo done T-002"), "{text}");
    assert!(!text.contains("--defer-verify"), "{text}");
    assert!(
        text.contains("never run `todo done` or `todo verify` yourself in CODE"),
        "{text}"
    );
    assert!(
        text.contains("report it with `todo stuck` and do not debug it"),
        "{text}"
    );
    assert!(text.contains("Files you may change (files):"), "{text}");
    assert!(text.contains("src/t-002.rs"), "{text}");
    let rules_at = text.find("Worker rules").unwrap();
    let brief_at = text.find("Files you may change").unwrap();
    assert!(rules_at < brief_at, "{text}");
}

#[test]
fn the_work_order_names_the_fallback_runner() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    orca.fail("claude");
    let todo = FakeTodo::with(&[task("T-003", "open", Some(3))]);
    fx.start(&todo, &[]);

    dispatch(&fx, &todo, &orca, "T-003", None).unwrap();

    let text = fs::read_to_string(brief_path(&fx.repo(), "T-003")).unwrap();
    assert!(
        text.contains("TODO_AGENT=phase-T-003-antigravity"),
        "{text}"
    );
    assert!(!text.contains("phase-T-003-claude"), "{text}");
}

// ---------------------------------------------------------------------------
// phase model
// ---------------------------------------------------------------------------

#[test]
fn model_previews_the_selection_without_launching_or_recording() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-003", "open", Some(3))]);
    fx.start(&todo, &[]);
    let journal_before = fx.journal().len();

    let report = model(&fx, &todo, &orca, "T-003").unwrap();

    assert_eq!(report.command, "model");
    assert_eq!(report.data["task_id"], "T-003");
    assert_eq!(report.data["level"], 3);
    assert_eq!(
        report.data["selected"],
        json!({
            "runner": "claude",
            "model": "claude-opus-5-6",
            "effort": "high",
            "agent_name": "phase-T-003-claude",
        })
    );
    let fallbacks = report.data["fallbacks"].as_array().unwrap();
    assert_eq!(fallbacks.len(), 1);
    assert_eq!(fallbacks[0]["runner"], "antigravity");
    assert_eq!(fallbacks[0]["model"], "gemini-4-neon");
    assert_eq!(fallbacks[0]["effort"], "medium");
    assert!(report.human.contains("claude-opus-5-6"), "{}", report.human);
    assert!(report.human.contains("gemini-4-neon"), "{}", report.human);
    assert_eq!(report.next, vec!["phase dispatch T-003".to_string()]);

    assert!(orca.calls().is_empty(), "{:?}", orca.calls());
    assert!(fx.state().dispatches.is_empty());
    assert_eq!(fx.journal().len(), journal_before);
    assert!(!brief_path(&fx.repo(), "T-003").exists());
}

#[test]
fn model_follows_this_cycles_usage() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[
        task("T-001", "open", Some(3)),
        task("T-002", "open", Some(3)),
    ]);
    fx.start(&todo, &[]);
    dispatch(&fx, &todo, &orca, "T-001", None).unwrap();

    let report = model(&fx, &todo, &orca, "T-002").unwrap();

    assert_eq!(report.data["selected"]["runner"], "antigravity");
    assert_eq!(report.data["fallbacks"][0]["runner"], "claude");
    assert_eq!(report.data["usage"], json!({"claude": 1}));
}

#[test]
fn model_works_without_a_cycle_from_the_working_config() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-001", "open", Some(1))]);

    let report = model(&fx, &todo, &orca, "T-001").unwrap();

    assert_eq!(report.data["selected"]["model"], "claude-haiku-5-5");
    assert_eq!(report.data["selected"]["effort"], "high");
    assert_eq!(report.data["fallbacks"], json!([]));
    assert!(orca.calls().is_empty());
}

#[test]
fn model_refuses_level_5() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-005", "open", Some(5))]);

    let error = refusal(model(&fx, &todo, &orca, "T-005"));

    assert_refused(&error, "must be split");
}

#[test]
fn model_data_serializes_as_json() {
    let fx = Fixture::new();
    let orca = FakeOrca::new();
    let todo = FakeTodo::with(&[task("T-004", "open", Some(4))]);

    let report = model(&fx, &todo, &orca, "T-004").unwrap();

    let keys: Vec<&str> = report
        .data
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    for key in [
        "task_id",
        "title",
        "level",
        "selected",
        "fallbacks",
        "usage",
    ] {
        assert!(keys.contains(&key), "{keys:?}");
    }
    assert!(matches!(report.data["usage"], Value::Object(_)));
    assert_eq!(report.data["fallbacks"][0]["model"], "gemini-4-neon-xhigh");
    assert_eq!(report.data["fallbacks"][0]["effort"], "default");
    assert!(
        report
            .human
            .contains("gemini-4-neon-xhigh (model default effort)"),
        "{}",
        report.human
    );
}
