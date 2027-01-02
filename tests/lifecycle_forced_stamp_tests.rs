//! Integration tests for the lifecycle commands (`start`, `advance`, `back`,

#[path = "support/lifecycle.rs"]
mod support;

use phase::cli::{AdvanceArgs, OffArgs, PhaseName, SetArgs};
use phase::cmd::Ctx;
use phase::cmd::lifecycle::{
    Lifecycle, claim_screen_for_forced_live_test, forced_set_notes, run_in_with_ctx,
    run_in_with_dossier,
};
use phase::git::Repo;
use phase::queue::{Queue, Request, Target};
use phase::state::{JournalEntry, PhaseKind, StampOutcome, StateStore};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use support::*;
use tempfile::TempDir;

// These tests check the notes `set --force` prints through `forced_set_notes`, the function `set` calls (GitHub #22).

const TEST_NOTE_PREFIX: &str =
    "note: there is no fresh passing test stamp; phase run build refuses without one.";

const TEST_FIX_PREFIX: &str = "to get one: phase set test --force --reason";

const BUILD_NOTE_PREFIX: &str =
    "note: there is no fresh passing build stamp; phase run live-check refuses without one.";

const BUILD_FIX_PREFIX: &str = "to get one: phase set build --force --reason";

const CHILD_ENV: &str = "PHASE_LIFECYCLE_OWNER_CHILD";

const CHILD_REPO_ENV: &str = "PHASE_LIFECYCLE_OWNER_REPO";

/// Runs the probe for `action` in a child with piped stdin and stderr.
fn probe_owner_action(action: &str, repo: &Path) -> String {
    let exe = std::env::current_exe().unwrap();
    let output = Command::new(exe)
        .args([
            "--exact",
            "owner_probe_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_ENV, action)
        .env(CHILD_REPO_ENV, repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "probe child failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The value of the `key=value` marker the child printed. libtest writes
/// `test owner_probe_child ... ` without a newline, so the first marker can
/// share a line with it; the marker is found anywhere in the line.
fn probe_value<'a>(stdout: &'a str, key: &str) -> Option<&'a str> {
    let marker = format!("{key}=");
    stdout.lines().find_map(|line| {
        line.find(&marker)
            .map(|at| line[at + marker.len()..].trim_end())
    })
}

// ---------------------------------------------------------------------------
// set and off: a reason or a terminal
// ---------------------------------------------------------------------------

#[test]
fn set_without_force_or_reason_is_invalid() {
    let fx = Fixture::new();
    let no_force = SetArgs {
        phase: PhaseName::Done,
        force: false,
        reason: Some("ship".to_string()),
    };
    let err = run_in(&Lifecycle::Set(&no_force), &fx.repo(), &FakeTodo::default()).unwrap_err();
    assert_refused(&err, "invalid_args");
    assert!(
        err.fixes()[0].starts_with("phase set done --force"),
        "{err:?}"
    );

    let no_reason = SetArgs {
        phase: PhaseName::Done,
        force: true,
        reason: Some("   ".to_string()),
    };
    let err = run_in(
        &Lifecycle::Set(&no_reason),
        &fx.repo(),
        &FakeTodo::default(),
    )
    .unwrap_err();
    assert_refused(&err, "invalid_args");
    assert_eq!(fx.state().phase, PhaseKind::Off);
}

#[test]
fn forced_build_without_a_test_stamp_prints_the_note() {
    let fx = Fixture::new();
    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();

    let notes = forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::Build);

    assert_eq!(notes.len(), 2, "{notes:?}");
    assert_eq!(notes[0], TEST_NOTE_PREFIX);
    assert!(notes[1].starts_with(TEST_FIX_PREFIX), "{notes:?}");
    assert!(
        notes[1].contains("phase run test (green), then phase advance"),
        "{notes:?}"
    );
}

#[test]
fn forced_build_with_a_fresh_test_stamp_prints_no_note() {
    let fx = Fixture::new();
    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| state.test_stamp = Some(stamp(&head, StampOutcome::Pass)));

    assert!(forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::Build).is_empty());
}

#[test]
fn forced_build_with_a_stale_or_failed_test_stamp_prints_the_note() {
    let fx = Fixture::new();
    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| state.test_stamp = Some(stamp(&head, StampOutcome::Fail)));
    assert_eq!(
        forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::Build)[0],
        TEST_NOTE_PREFIX
    );

    fx.edit_state(|state| state.test_stamp = Some(stamp(&head, StampOutcome::Pass)));
    fx.write("src/lib.rs", "pub fn b() {}\n");
    fx.commit("change code after the tests passed");
    assert_eq!(
        forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::Build)[0],
        TEST_NOTE_PREFIX
    );
}

#[test]
fn forced_live_test_needs_a_fresh_build_stamp_too() {
    let fx = Fixture::new();
    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| state.test_stamp = Some(stamp(&head, StampOutcome::Pass)));

    let notes = forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::LiveTest);
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert_eq!(notes[0], BUILD_NOTE_PREFIX);
    assert!(notes[1].starts_with(BUILD_FIX_PREFIX), "{notes:?}");

    fx.edit_state(|state| state.build_stamp = Some(stamp(&head, StampOutcome::Pass)));
    assert!(forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::LiveTest).is_empty());
    assert!(forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::Done).is_empty());
}

#[test]
fn forced_done_without_stamps_names_both_runs() {
    let fx = Fixture::new();
    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();

    let notes = forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::Done);

    assert_eq!(notes.len(), 4, "{notes:?}");
    assert_eq!(notes[0], TEST_NOTE_PREFIX);
    assert_eq!(notes[2], BUILD_NOTE_PREFIX);
    assert!(notes[3].starts_with(BUILD_FIX_PREFIX), "{notes:?}");
}

#[test]
fn forced_code_and_test_need_no_stamp_note() {
    let fx = Fixture::new();
    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();

    assert!(forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::Code).is_empty());
    assert!(forced_set_notes(&fx.repo(), &fx.state(), PhaseKind::Test).is_empty());
}

/// Runs only in the child process: tries `off` and prints the outcome.
#[test]
fn owner_probe_child() {
    if std::env::var_os(CHILD_ENV).is_none() {
        return;
    }
    let repo_dir = PathBuf::from(std::env::var_os(CHILD_REPO_ENV).unwrap());
    let repo = Repo::discover(&repo_dir).unwrap();
    let todo = FakeTodo::default();
    match run_in(&Lifecycle::Off(&OffArgs { reason: None }), &repo, &todo) {
        Ok(_) => println!("OWNER_OUTCOME=ok"),
        Err(error) => {
            println!("OWNER_OUTCOME=err");
            println!("OWNER_CODE={}", error.code());
        }
    }
}

#[test]
fn off_without_a_reason_is_refused_under_piped_stdin() {
    let fx = Fixture::new();
    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();
    let before = fx.state();
    let journal_len = fx.journal().len();

    let off_out = probe_owner_action("off", &fx.root);
    assert_eq!(
        probe_value(&off_out, "OWNER_CODE"),
        Some("invalid_args"),
        "{off_out}"
    );
    assert_eq!(fx.state(), before);
    assert_eq!(fx.journal().len(), journal_len);
}

#[test]
fn set_and_off_with_a_reason_record_the_orchestrator() {
    let fx = Fixture::new();
    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();
    let todo = FakeTodo::default();

    let set_args = SetArgs {
        phase: PhaseName::Test,
        force: true,
        reason: Some("skip the gates".to_string()),
    };
    run_in(&Lifecycle::Set(&set_args), &fx.repo(), &todo).unwrap();
    let off_args = OffArgs {
        reason: Some("pause".to_string()),
    };
    let report = run_in(&Lifecycle::Off(&off_args), &fx.repo(), &todo).unwrap();

    assert!(report.human.contains("Reason: pause"), "{}", report.human);
    assert_eq!(fx.state().phase, PhaseKind::Off);
    let journal = fx.journal();
    let off = journal.last().unwrap();
    assert_eq!(
        (off.action.as_str(), off.agent.as_str()),
        ("off", "orchestrator")
    );
    assert_eq!(off.details["reason"], "pause");
}

#[test]
fn forced_live_test_claims_free_screen_and_notes_busy_screen() {
    let queue_dir = TempDir::new().unwrap();
    let queue = Queue::at(queue_dir.path());
    let fx = Fixture::new();
    start(&fx, &FakeTodo::default(), &[], &[]).unwrap();
    let cycle_id = fx.state().cycle_id.unwrap();

    // Free screen: claims it, and once the state is LIVE_TEST the claim counts.
    let claim =
        claim_screen_for_forced_live_test(&queue, &fx.repo(), Some(cycle_id.as_str())).unwrap();
    assert!(claim.claimed());
    assert_eq!(claim.note, None);
    fx.edit_state(|state| state.phase = PhaseKind::LiveTest);
    drop(claim);
    assert_eq!(queue.snapshot().live.claim.unwrap().project, "repo");

    // Busy screen: another project holds the claim; forcing never waits, leaves
    // the holder's claim intact and produces one note naming the holder.
    let other_dir = TempDir::new().unwrap();
    let other_root = other_dir.path().join("Zephium");
    fs::create_dir_all(&other_root).unwrap();
    new_repo(&other_root, &[]);
    write_file(&other_root, "phase.toml", PHASE_TOML);
    commit_all(&other_root, "initial");
    let other_repo = Repo::discover(&other_root).unwrap();
    let other_store = StateStore::from_repo(&other_repo);
    other_store
        .mutate_locked_with_journal(JournalEntry::new("test", "setup", json!({})), |state| {
            state.phase = PhaseKind::LiveTest;
            state.cycle_id = Some("c-other".to_owned());
            Ok(())
        })
        .unwrap();
    queue.remove_screen_claim().unwrap();
    let guard = queue
        .acquire(
            &Request {
                target: Target::LiveTest,
                repo_root: other_repo.root().to_path_buf(),
                expected_ms: None,
                alone: false,
                expected_peak_bytes: None,
            },
            false,
            |_| {},
        )
        .unwrap();
    assert!(
        guard
            .claim_screen(other_repo.common_dir(), "c-other")
            .unwrap()
    );
    drop(guard);

    let busy =
        claim_screen_for_forced_live_test(&queue, &fx.repo(), Some(cycle_id.as_str())).unwrap();
    assert!(!busy.claimed());
    assert_eq!(
        busy.note.as_deref(),
        Some("note: Zephium has the screen; this project did not claim it.")
    );
    assert_eq!(queue.snapshot().live.claim.unwrap().project, "Zephium");
}

/// Runs only in the child process so `PHASE_QUEUE_DIR` is isolated from other tests.
#[test]
fn quiet_advance_probe_child() {
    let Some(mode) = std::env::var_os(QUIET_ADVANCE_PROBE_ENV) else {
        return;
    };
    let queue_dir = PathBuf::from(std::env::var_os("PHASE_QUEUE_DIR").unwrap());
    let queue = Queue::at(&queue_dir);
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    let dossier = FakeDossier::default();
    start(&fx, &todo, &[], &[]).unwrap();
    let head = fx.head();
    fx.edit_state(|state| {
        state.phase = PhaseKind::Build;
        state.test_stamp = Some(stamp(&head, StampOutcome::Pass));
        state.build_stamp = Some(stamp(&head, StampOutcome::Pass));
    });

    let args = AdvanceArgs {
        no_wait: true,
        priority: None,
    };
    let report = match mode.to_str().unwrap() {
        "no_ctx" => run_in_with_dossier(&Lifecycle::Advance(&args), &fx.repo(), &todo, &dossier),
        "quiet_ctx" => {
            let ctx = Ctx {
                json: false,
                dir: fx.root.clone(),
                quiet: true,
            };
            run_in_with_ctx(
                &Lifecycle::Advance(&args),
                &fx.repo(),
                &todo,
                &dossier,
                Some(&ctx),
            )
        }
        other => panic!("unknown quiet advance probe mode {other}"),
    }
    .unwrap();
    assert_eq!(report.data["to"], "LIVE_TEST");
    assert_eq!(report.data["waited_ms"], 0);
    assert_eq!(fx.state().phase, PhaseKind::LiveTest);
    // Neither mode may overwrite or create a screen claim.
    if let Some(claim) = queue.snapshot().live.claim {
        assert_ne!(claim.repo_root, fx.repo().root());
    }
}
