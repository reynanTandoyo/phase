//! Integration tests for cycle time per phase in `phase status`, `phase advance`

#[path = "support/cycle_time.rs"]
mod support;

use phase::cli::{AdvanceArgs, LogArgs, StartArgs};
use phase::cmd::lifecycle::{Lifecycle, run_in_with_dossier};
use phase::cmd::status;
use phase::select::mark::LastAudit;
use phase::state::{JournalEntry, PhaseKind};
use phase::timing::cycle_times;
use serde_json::{Value, json};
use support::*;

#[test]
fn advance_wait_before_live_test_does_not_count_as_build_time() {
    let entry = |at: &str, action: &str, details: Value| JournalEntry {
        at: at.to_owned(),
        agent: "orchestrator".to_owned(),
        action: action.to_owned(),
        details,
        prev_hash: None,
        state_hash: None,
        hash: None,
    };
    let now = chrono::DateTime::parse_from_rfc3339("2026-01-02T00:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);

    // BUILD spans 10:04..10:09 (300 s): 10 s waiting in run_build and 180 s
    // waiting for the screen in advance -> 110 s of BUILD time; LIVE_TEST keeps
    // its full 120 s. Advance entries without waited_ms keep working as before.
    let entries = vec![
        entry(
            "2026-01-01T10:00:00Z",
            "start",
            json!({ "phase": "CODE", "cycle_id": "c1" }),
        ),
        entry(
            "2026-01-01T10:02:00Z",
            "advance",
            json!({ "from": "CODE", "to": "TEST" }),
        ),
        entry(
            "2026-01-01T10:04:00Z",
            "advance",
            json!({ "from": "TEST", "to": "BUILD", "waited_ms": 0 }),
        ),
        entry(
            "2026-01-01T10:05:00Z",
            "run_build",
            json!({ "waited_ms": 10_000 }),
        ),
        entry(
            "2026-01-01T10:09:00Z",
            "advance",
            json!({ "from": "BUILD", "to": "LIVE_TEST", "waited_ms": 180_000 }),
        ),
        entry(
            "2026-01-01T10:11:00Z",
            "advance",
            json!({ "from": "LIVE_TEST", "to": "DONE", "waited_ms": 0 }),
        ),
    ];
    let cycles = cycle_times(&entries, now);
    assert_eq!(cycles.len(), 1);
    let cycle = &cycles[0];
    assert_eq!(cycle.code_seconds, 120.0);
    assert_eq!(cycle.test_seconds, 120.0);
    assert_eq!(cycle.build_seconds, 110.0);
    assert_eq!(cycle.live_test_seconds, 120.0);
    assert_eq!(cycle.total_seconds, 470.0);
    assert_eq!(cycle.waited_seconds, 190.0);

    // Also verify the DONE report and `phase log --cycles` surface the advance wait.
    let fx = Fixture::new();
    let todo = EmptyTodo;
    let dossier = EmptyDossier;
    run_in_with_dossier(
        &Lifecycle::Start(&StartArgs {
            only: Vec::new(),
            exclude: Vec::new(),
        }),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();
    let head = fx.head();
    fx.store()
        .mutate_locked_with_journal(
            JournalEntry::new(
                "orchestrator",
                "advance",
                json!({ "from": "CODE", "to": "BUILD", "waited_ms": 0 }),
            ),
            |state| {
                state.phase = PhaseKind::Build;
                state.test_stamp = Some(stamp(&head, "echo test"));
                state.build_stamp = Some(stamp(&head, "echo build"));
                Ok(())
            },
        )
        .unwrap();
    fx.store()
        .mutate_locked_with_journal(
            JournalEntry::new(
                "orchestrator",
                "advance",
                json!({ "from": "BUILD", "to": "LIVE_TEST", "waited_ms": 180_000 }),
            ),
            |state| {
                state.phase = PhaseKind::LiveTest;
                state.live_stamp = Some(stamp(&head, "echo ok"));
                Ok(())
            },
        )
        .unwrap();

    let done_report = run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();
    assert!(
        done_report.human.contains(" · waited 3m00s"),
        "expected advance wait in DONE report:\n{}",
        done_report.human
    );
    let done_json = json_envelope(&done_report);
    assert_eq!(
        done_json["data"]["cycle_time"]["waited_seconds"],
        json!(180.0)
    );
    assert_eq!(done_json["data"]["cycle_time"]["build_seconds"], json!(0.0));

    let log_report = run_in_with_dossier(
        &Lifecycle::Log(&LogArgs {
            limit: 20,
            cycles: true,
        }),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();
    assert!(
        log_report.human.contains(" · waited 3m00s"),
        "expected advance wait in log --cycles:\n{}",
        log_report.human
    );
}

#[test]
fn status_counts_finished_cycles_since_last_audit_from_journal() {
    let fx = Fixture::new();
    write_file(
        &fx.root,
        "phase.toml",
        &format!("{PHASE_TOML}test_cmd = \"phase test-changed\"\n"),
    );
    commit_all(&fx.root, "configure test-changed");

    let store = fx.store();
    // Write 10 finished cycles before an audit, plus 9 after it.
    let write_cycle = |day: u32| {
        let start = JournalEntry {
            at: format!("2026-02-{day:02}T09:00:00Z"),
            agent: "orchestrator".to_owned(),
            action: "start".to_owned(),
            details: json!({"phase": "CODE", "cycle_id": format!("c-{day:02}")}),
            prev_hash: None,
            state_hash: None,
            hash: None,
        };
        let done = JournalEntry {
            at: format!("2026-02-{day:02}T10:00:00Z"),
            agent: "orchestrator".to_owned(),
            action: "advance".to_owned(),
            details: json!({"from": "LIVE_TEST", "to": "DONE", "outcome": "clean"}),
            prev_hash: None,
            state_hash: None,
            hash: None,
        };
        store.append_journal(&start).unwrap();
        store.append_journal(&done).unwrap();
    };
    for day in 1..=10 {
        write_cycle(day);
    }

    let audit = LastAudit {
        at: "2026-02-10T11:00:00Z".to_owned(),
        commit: fx.head(),
        units: 42,
        missed: Vec::new(),
    };
    audit.save(store.phase_dir()).unwrap();

    for day in 11..=19 {
        write_cycle(day);
    }

    store
        .mutate_locked_with_journal(JournalEntry::new("test", "setup", json!({})), |state| {
            state.phase = PhaseKind::Done;
            Ok(())
        })
        .unwrap();

    let nine = status::run_in_with_dossier(&fx.repo(), &EmptyTodo, &EmptyDossier, false).unwrap();
    assert_eq!(nine.data["last_audit"]["cycles_since"], json!(9));
    assert!(nine.data.get("audit_hint").is_none());

    // One more finished cycle brings cycles_since to 10 and turns on the hint.
    write_cycle(20);
    let ten = status::run_in_with_dossier(&fx.repo(), &EmptyTodo, &EmptyDossier, false).unwrap();
    assert_eq!(ten.data["last_audit"]["cycles_since"], json!(10));
    assert!(
        ten.human.contains("phase test-changed --audit"),
        "{}",
        ten.human
    );
    assert!(ten.data["audit_hint"].is_string());
}
