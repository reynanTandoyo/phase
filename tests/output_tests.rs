//! Tests for the shared output: the human report and the `--json` envelope,
//! including the next steps, hints, fix commands and UTF-8 text.

use std::error::Error;
use std::io;

use phase::error::PhaseError;
use phase::output::{ErrorPayload, JsonEnvelope, write_err, write_ok};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn Error>>;

#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct Status {
    phase: String,
    tasks: u32,
}

fn status() -> Status {
    Status {
        phase: "CODE".to_owned(),
        tasks: 3,
    }
}

fn steps(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

/// Runs a writer into a buffer and returns what it wrote, which must be UTF-8.
fn captured(write: impl FnOnce(&mut Vec<u8>) -> io::Result<()>) -> Result<String, Box<dyn Error>> {
    let mut buffer = Vec::new();
    write(&mut buffer)?;
    Ok(String::from_utf8(buffer)?)
}

/// Parses output that must be exactly one compact JSON line ending in a newline.
fn one_json_line(text: &str) -> Result<Value, Box<dyn Error>> {
    assert_eq!(
        text.matches('\n').count(),
        1,
        "JSON must be one line: {text:?}"
    );
    assert!(
        text.ends_with('\n'),
        "JSON must end with a newline: {text:?}"
    );
    Ok(serde_json::from_str(text)?)
}

#[test]
fn success_json_has_every_key_and_a_null_error() -> TestResult {
    let text = captured(|out| {
        write_ok(
            out,
            true,
            "status",
            status(),
            "unused in JSON",
            &steps(&["phase run test"]),
        )
    })?;
    assert_eq!(
        one_json_line(&text)?,
        json!({
            "ok": true,
            "command": "status",
            "data": {"phase": "CODE", "tasks": 3},
            "next": ["phase run test"],
            "error": null
        })
    );
    Ok(())
}

#[test]
fn success_json_with_no_next_steps_has_an_empty_list() -> TestResult {
    let text = captured(|out| write_ok(out, true, "status", (), "", &[]))?;
    assert_eq!(
        one_json_line(&text)?,
        json!({"ok": true, "command": "status", "data": null, "next": [], "error": null})
    );
    Ok(())
}

#[test]
fn failure_json_carries_code_hint_and_fixes_in_order() -> TestResult {
    let error = PhaseError::gate_refused("stamp for CODE is stale")
        .with_hint("the code changed after the last test run")
        .with_fix("phase run test")
        .with_fix("phase status");
    let text = captured(|out| write_err(out, true, "advance", &error, &steps(&["phase status"])))?;
    assert_eq!(
        one_json_line(&text)?,
        json!({
            "ok": false,
            "command": "advance",
            "data": null,
            "next": ["phase status"],
            "error": {
                "code": "gate_refused",
                "message": "stamp for CODE is stale",
                "hint": "the code changed after the last test run",
                "fixes": ["phase run test", "phase status"]
            }
        })
    );
    Ok(())
}

#[test]
fn failure_json_uses_null_hint_and_empty_fixes_when_none_are_given() -> TestResult {
    let error = PhaseError::lock_busy("held by another agent");
    let text = captured(|out| write_err(out, true, "run", &error, &[]))?;
    assert_eq!(
        one_json_line(&text)?,
        json!({
            "ok": false,
            "command": "run",
            "data": null,
            "next": [],
            "error": {
                "code": "lock_busy",
                "message": "held by another agent",
                "hint": null,
                "fixes": []
            }
        })
    );
    Ok(())
}

#[test]
fn io_failure_maps_to_the_io_error_code() {
    let error: PhaseError = io::Error::new(io::ErrorKind::NotFound, "missing file").into();
    let payload = ErrorPayload::from_error(&error);
    assert_eq!(payload.code, "io_error");
    assert_eq!(payload.message, "missing file");
    assert_eq!(payload.hint, None);
    assert!(payload.fixes.is_empty());
}

#[test]
fn envelope_round_trips_through_serde() -> TestResult {
    let envelope = JsonEnvelope::success("status", status(), &steps(&["phase run test"]));
    let text = serde_json::to_string(&envelope)?;
    let back: JsonEnvelope<Status> = serde_json::from_str(&text)?;
    assert_eq!(back, envelope);
    Ok(())
}

#[test]
fn human_success_prints_the_body_then_the_next_steps() -> TestResult {
    let text = captured(|out| {
        write_ok(
            out,
            false,
            "status",
            status(),
            "phase CODE\n3 tasks in scope\n",
            &steps(&["phase run test", "phase status"]),
        )
    })?;
    assert_eq!(
        text,
        "phase CODE\n3 tasks in scope\n\nNext:\n  - phase run test\n  - phase status\n"
    );
    Ok(())
}

#[test]
fn human_success_without_next_steps_has_no_next_block() -> TestResult {
    let text = captured(|out| write_ok(out, false, "status", status(), "phase CODE\n", &[]))?;
    assert_eq!(text, "phase CODE\n");
    assert!(!text.contains("Next:"));
    Ok(())
}

#[test]
fn human_success_adds_the_missing_newline_before_the_next_steps() -> TestResult {
    let text = captured(|out| {
        write_ok(
            out,
            false,
            "status",
            status(),
            "phase CODE",
            &steps(&["phase status"]),
        )
    })?;
    assert_eq!(text, "phase CODE\n\nNext:\n  - phase status\n");
    Ok(())
}

#[test]
fn human_success_with_an_empty_body_starts_with_the_next_steps() -> TestResult {
    let text = captured(|out| write_ok(out, false, "status", (), "", &steps(&["phase status"])))?;
    assert_eq!(text, "Next:\n  - phase status\n");
    Ok(())
}

#[test]
fn human_failure_prints_error_hint_fixes_then_the_next_steps() -> TestResult {
    let error = PhaseError::gate_refused("stamp for CODE is stale")
        .with_hint("the code changed after the last test run")
        .with_fix("phase run test")
        .with_fix("phase status");
    let text = captured(|out| write_err(out, false, "advance", &error, &steps(&["phase status"])))?;
    assert_eq!(
        text,
        "error[gate_refused]: stamp for CODE is stale\n\
         \x20 hint: the code changed after the last test run\n\
         \x20 fix: phase run test\n\
         \x20 fix: phase status\n\
         \n\
         Next:\n\
         \x20 - phase status\n"
    );
    Ok(())
}

#[test]
fn human_failure_without_hint_or_next_steps_is_one_line() -> TestResult {
    let error = PhaseError::lock_busy("held by another agent");
    let text = captured(|out| write_err(out, false, "run", &error, &[]))?;
    assert_eq!(text, "error[lock_busy]: held by another agent\n");
    Ok(())
}

#[test]
fn human_output_keeps_non_ascii_text_as_the_same_utf8_bytes() -> TestResult {
    let body = "Übergang → LIVE_TEST ✓\n";
    let text = captured(|out| write_ok(out, false, "status", (), body, &[]))?;
    assert_eq!(text.as_bytes(), body.as_bytes());
    assert!(!text.contains('\r'), "no carriage returns in human output");
    Ok(())
}

#[test]
fn json_output_writes_non_ascii_text_as_raw_utf8() -> TestResult {
    let note = "Übergang → LIVE_TEST ✓";
    let text = captured(|out| write_ok(out, true, "status", json!({"note": note}), "", &[]))?;
    assert!(
        text.contains(note),
        "non-ASCII must not be escaped: {text:?}"
    );
    assert_eq!(one_json_line(&text)?["data"]["note"], note);
    Ok(())
}
