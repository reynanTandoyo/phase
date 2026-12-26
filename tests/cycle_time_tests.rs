//! Integration tests for cycle time per phase in `phase status`, `phase advance`
//! (reaching DONE), `phase finish` and `phase log --cycles` (T-259; DEC-066).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use phase::cli::{AdvanceArgs, FinishArgs, LogArgs, StartArgs};
use phase::cmd::lifecycle::{Lifecycle, format_cycle_times, run_in_with_dossier};
use phase::cmd::{Ctx, Report, finish, status};
use phase::error::PhaseError;
use phase::gates::{DossierInspector, TodoInspector};
use phase::git::Repo;
use phase::output;
use phase::select::mark::LastAudit;
use phase::state::{JournalEntry, PhaseKind, Stamp, StampOutcome, StateStore};
use phase::timing::{CycleTimes, cycle_times};
use phase::todo_cli::TaskInfo;
use serde_json::{Value, json};
use tempfile::TempDir;

/// Only Claude workers, so the gates need no Antigravity hook (DEC-067).
const PHASE_TOML: &str = r#"live_check_cmd = "echo ok"
agents.levels.1 = [{ runner = "claude", model = "claude-test" }]
agents.levels.2 = [{ runner = "claude", model = "claude-test" }]
agents.levels.3 = [{ runner = "claude", model = "claude-test" }]
"#;
const CLAUDE_HOOK: &str = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"phase guard"}]}]}}"#;

struct Fixture {
    _tmp: TempDir,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        write_file(&root, "phase.toml", PHASE_TOML);
        write_file(&root, ".claude/settings.json", CLAUDE_HOOK);
        write_file(&root, "TODO.md", "# tasks\n");
        write_file(&root, "src/lib.rs", "pub fn a() {}\n");
        commit_all(&root, "initial");
        Self { _tmp: tmp, root }
    }

    fn repo(&self) -> Repo {
        Repo::discover(&self.root).unwrap()
    }

    fn store(&self) -> StateStore {
        StateStore::from_repo(&self.repo())
    }

    fn head(&self) -> String {
        git(&self.root, &["rev-parse", "HEAD"])
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Phase Test",
            "-c",
            "user.email=phase@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn write_file(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn commit_all(root: &Path, message: &str) -> String {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", message]);
    git(root, &["rev-parse", "HEAD"])
}

#[derive(Default)]
struct EmptyTodo;

impl TodoInspector for EmptyTodo {
    fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        Ok(Vec::new())
    }

    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        Err(PhaseError::gate_refused(format!("unknown task {id}")))
    }

    fn max_task_id(&self) -> Result<u32, PhaseError> {
        Ok(0)
    }

    fn pending_deferred_checks(&self) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }
}

#[derive(Default)]
struct EmptyDossier;

impl DossierInspector for EmptyDossier {
    fn findings_for_task(&self, _task_id: &str) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }
}

fn json_envelope(report: &Report) -> Value {
    let mut buf: Vec<u8> = Vec::new();
    output::write_ok(
        &mut buf,
        true,
        &report.command,
        report.data.clone(),
        &report.human,
        &report.next,
    )
    .unwrap();
    serde_json::from_slice(&buf).unwrap()
}

fn stamp(sha: &str, cmd: &str) -> Stamp {
    Stamp {
        sha: sha.to_owned(),
        at: chrono::Utc::now().to_rfc3339(),
        command: cmd.to_owned(),
        exit_code: 0,
        outcome: StampOutcome::Pass,
    }
}

#[test]
fn cycle_time_appears_in_status_done_log_cycles_and_finish() {
    let fx = Fixture::new();
    let todo = EmptyTodo;
    let dossier = EmptyDossier;

    // Start a cycle in CODE.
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

    // `phase status` in CODE shows `Time:` with `(now)` on CODE and `data.time` in JSON.
    let status_code = status::run_in_with_dossier(&fx.repo(), &todo, &dossier, false).unwrap();
    assert!(
        status_code.human.contains("Time: CODE ")
            && status_code.human.contains("(now)")
            && status_code.human.contains(" · TEST ")
            && status_code.human.contains(" · BUILD ")
            && status_code.human.contains(" · LIVE_TEST ")
            && status_code.human.contains(" · total "),
        "unexpected status output in CODE:\n{}",
        status_code.human
    );
    let status_code_json = json_envelope(&status_code);
    assert_eq!(status_code_json["data"]["time"]["current"], json!("CODE"));

    // CODE -> TEST
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();

    // Record a passing test run and stamp.
    let head = fx.head();
    fx.store()
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "run_test", json!({"outcome": "pass"})),
            |state| {
                state.test_stamp = Some(stamp(&head, "echo test"));
                Ok(())
            },
        )
        .unwrap();

    // TEST -> BUILD
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();

    // Record a passing build run and stamp.
    fx.store()
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "run_build", json!({"outcome": "pass"})),
            |state| {
                state.build_stamp = Some(stamp(&head, "echo build"));
                Ok(())
            },
        )
        .unwrap();

    // BUILD -> LIVE_TEST
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();

    // Record a passing live-check run and stamp.
    fx.store()
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "run_live_check", json!({"outcome": "pass"})),
            |state| {
                state.live_stamp = Some(stamp(&head, "echo ok"));
                Ok(())
            },
        )
        .unwrap();

    // LIVE_TEST -> DONE prints `Cycle time:` and puts `data.cycle_time` in JSON.
    let done_report = run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();
    assert!(
        done_report.human.contains("Cycle time: CODE ")
            && !done_report.human.contains("(now)")
            && done_report.human.contains(" · total ")
            && !done_report.human.contains("waited "),
        "unexpected DONE report:\n{}",
        done_report.human
    );
    let done_json = json_envelope(&done_report);
    assert!(done_json["data"]["cycle_time"].is_object());
    assert_eq!(done_json["data"]["cycle_time"]["test_runs"], json!(1));
    assert_eq!(done_json["data"]["cycle_time"]["build_runs"], json!(1));
    assert_eq!(done_json["data"]["cycle_time"]["live_check_runs"], json!(1));
    assert_eq!(
        done_json["data"]["cycle_time"]["waited_seconds"],
        json!(0.0)
    );

    // `phase status` in DONE shows `Time:` without `(now)`.
    let status_done = status::run_in_with_dossier(&fx.repo(), &todo, &dossier, false).unwrap();
    assert!(
        status_done.human.contains("Time: CODE ") && !status_done.human.contains("(now)"),
        "unexpected status output in DONE:\n{}",
        status_done.human
    );
    let status_done_json = json_envelope(&status_done);
    assert!(status_done_json["data"]["time"]["current"].is_null());
    assert_eq!(status_done_json["data"]["phase"], json!(PhaseKind::Done));

    // `phase log --cycles` lists the cycle with run counts and `data.cycles` in JSON.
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
        log_report.human.contains("Cycles: newest 1 of 1 cycles")
            && log_report.human.contains("UTC")
            && log_report.human.contains("tests 1, builds 1, live 1")
            && !log_report.human.contains("waited "),
        "unexpected log --cycles output:\n{}",
        log_report.human
    );
    let log_json = json_envelope(&log_report);
    let cycles = log_json["data"]["cycles"].as_array().unwrap();
    assert_eq!(cycles.len(), 1);
    assert_eq!(cycles[0]["test_runs"], json!(1));
    assert_eq!(cycles[0]["build_runs"], json!(1));
    assert_eq!(cycles[0]["live_check_runs"], json!(1));

    // `phase finish --dry-run` prints `Cycle time:` and puts `data.cycle_time` in JSON.
    let ctx = Ctx {
        dir: fx.root.clone(),
        json: false,
        quiet: false,
    };
    let finish_report = finish::run_in(&FinishArgs { dry_run: true }, &ctx, None).unwrap();
    assert!(
        finish_report.human.contains("Cycle time: CODE ")
            && !finish_report.human.contains("(now)")
            && finish_report.human.contains(" · total "),
        "unexpected finish output:\n{}",
        finish_report.human
    );
    let finish_json = json_envelope(&finish_report);
    assert!(finish_json["data"]["cycle_time"].is_object());
}

#[test]
fn waited_time_appears_in_format_and_log_cycles_only_when_above_zero() {
    let base = CycleTimes {
        cycle_id: Some("c1".to_owned()),
        started_at: "2026-01-01T10:00:00Z".to_owned(),
        ended_at: Some("2026-01-01T10:10:00Z".to_owned()),
        current: None,
        code_seconds: 300.0,
        test_seconds: 120.0,
        build_seconds: 60.0,
        live_test_seconds: 30.0,
        total_seconds: 510.0,
        waited_seconds: 0.0,
        test_runs: 1,
        build_runs: 1,
        live_check_runs: 1,
    };
    assert_eq!(
        format_cycle_times(&base),
        "CODE 5m00s · TEST 2m00s · BUILD 1m00s · LIVE_TEST 30s · total 8m30s"
    );

    let with_wait = CycleTimes {
        waited_seconds: 90.0,
        ..base
    };
    assert_eq!(
        format_cycle_times(&with_wait),
        "CODE 5m00s · TEST 2m00s · BUILD 1m00s · LIVE_TEST 30s · total 8m30s · waited 1m30s"
    );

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
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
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
                "run_test",
                json!({"outcome": "pass", "waited_ms": 90_000}),
            ),
            |state| {
                state.test_stamp = Some(stamp(&head, "echo test"));
                Ok(())
            },
        )
        .unwrap();
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();

    // A failed build bounces to CODE and counts as a build run with its wait.
    fx.store()
        .mutate_locked_with_journal(
            JournalEntry::new(
                "orchestrator",
                "build_bounce",
                json!({"from": "BUILD", "to": "CODE", "waited_ms": 30_000}),
            ),
            |state| {
                state.phase = PhaseKind::Code;
                state.test_stamp = None;
                state.build_stamp = None;
                state.live_stamp = None;
                Ok(())
            },
        )
        .unwrap();

    // Advance back through TEST, BUILD, LIVE_TEST and DONE.
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();
    fx.store()
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "run_test", json!({"outcome": "pass"})),
            |state| {
                state.test_stamp = Some(stamp(&head, "echo test"));
                Ok(())
            },
        )
        .unwrap();
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();
    fx.store()
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "run_build", json!({"outcome": "pass"})),
            |state| {
                state.build_stamp = Some(stamp(&head, "echo build"));
                Ok(())
            },
        )
        .unwrap();
    run_in_with_dossier(
        &Lifecycle::Advance(&AdvanceArgs::default()),
        &fx.repo(),
        &todo,
        &dossier,
    )
    .unwrap();
    fx.store()
        .mutate_locked_with_journal(
            JournalEntry::new("orchestrator", "run_live_check", json!({"outcome": "pass"})),
            |state| {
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
        done_report.human.contains(" · waited 2m00s"),
        "expected waited time in DONE report:\n{}",
        done_report.human
    );
    let done_json = json_envelope(&done_report);
    assert_eq!(
        done_json["data"]["cycle_time"]["waited_seconds"],
        json!(120.0)
    );
    assert_eq!(done_json["data"]["cycle_time"]["build_runs"], json!(2));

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
        log_report.human.contains(" · waited 2m00s")
            && log_report.human.contains("tests 2, builds 2, live 1"),
        "expected waited time and build count in log --cycles:\n{}",
        log_report.human
    );
}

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
