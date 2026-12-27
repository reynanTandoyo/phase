//! Integration tests for the lifecycle commands (`start`, `advance`, `back`,

#[path = "support/lifecycle.rs"]
mod support;

use phase::cli::StatusArgs;
use phase::cmd::status;
use phase::state::{Adoption, CycleOutcome, Deferral, PhaseKind, StampOutcome};
use support::*;

#[test]
fn status_shows_an_accepted_baseline_without_the_accept_command() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    let sha = fx.head();
    fx.edit_state(|state| {
        state.baseline = Some(recorded_baseline(&sha, &["api"], true));
    });

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert!(
        report.human.contains(&format!(
            "Baseline at {}: accepted\n1 failing step: api",
            &sha[..8]
        )),
        "{}",
        report.human
    );
    assert!(!report.human.contains("not accepted"), "{}", report.human);
    assert!(report.data["baseline"]["accepted_at"].is_string());
    assert!(
        !report
            .next
            .iter()
            .any(|cmd| cmd == "phase baseline accept --reason \"<why>\""),
        "{:?}",
        report.next
    );
    assert!(
        report
            .next
            .contains(&"todo add --title \"Fix api\" ...".to_string()),
        "{:?}",
        report.next
    );
}

#[test]
fn status_leaves_out_the_baseline_when_none_was_recorded() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert!(!report.human.contains("Baseline at"), "{}", report.human);
    assert!(!report.human.contains("failing step"), "{}", report.human);
    assert!(report.data["baseline"].is_null(), "{:?}", report.data);
    assert!(
        !report
            .next
            .iter()
            .any(|cmd| cmd == "phase baseline accept --reason \"<why>\""
                || cmd.starts_with("todo add --title")),
        "{:?}",
        report.next
    );
}

#[test]
fn status_names_at_most_ten_failing_steps_and_counts_the_rest() {
    let fx = Fixture::new();
    let todo = FakeTodo::with(&[task("T-001", "open", 2)]);
    start(&fx, &todo, &[], &[]).unwrap();
    let sha = fx.head();
    let names: Vec<String> = (1..=12).map(|n| format!("step{n:02}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    fx.edit_state(|state| {
        state.baseline = Some(recorded_baseline(&sha, &refs, false));
    });

    let report = status_run_in(&fx.repo(), &todo).unwrap();

    assert!(
        report.human.lines().any(|line| line
            == "12 failing steps: step01, step02, step03, step04, step05, step06, step07, step08, step09, step10, and 2 more"),
        "{}",
        report.human
    );
}

#[test]
fn status_shows_stale_stamps_and_config_differences() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    let old_head = fx.head();
    fx.edit_state(|state| {
        state.phase = PhaseKind::Test;
        state.test_stamp = Some(stamp(&old_head, StampOutcome::Pass));
    });

    let fresh = status::collect_with_dossier(&fx.repo(), &todo, &FakeDossier::default()).unwrap();
    assert!(fresh.stamps.test.as_ref().unwrap().fresh);
    assert!(fresh.gates.can_advance, "{:?}", fresh.gates);

    fx.write("src/lib.rs", "pub fn a() {}\npub fn b() {}\n");
    fx.commit("source change");
    fx.write(
        "phase.toml",
        "live_check_cmd = \"echo changed\"\nblocked_in_code = [\"^make\"]\n",
    );

    let report = status_run_in(&fx.repo(), &todo).unwrap();
    let data = &report.data;
    assert_eq!(data["stamps"]["test"]["fresh"], false);
    let stale: Vec<&str> = data["stamps"]["test"]["stale_paths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    assert!(stale.contains(&"src/lib.rs"), "{stale:?}");
    assert_eq!(data["gates"]["can_advance"], false);

    assert_eq!(data["config"]["has_accepted"], true);
    assert_eq!(data["config"]["has_working"], true);
    assert_eq!(data["config"]["has_loosening"], true);
    let kinds: Vec<(&str, &str)> = data["config"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["key"].as_str().unwrap(), c["kind"].as_str().unwrap()))
        .collect();
    assert!(
        kinds.contains(&("live_check_cmd", "loosening")),
        "{kinds:?}"
    );
    assert!(
        kinds.contains(&("blocked_in_code", "stricter")),
        "{kinds:?}"
    );
    assert!(report.human.contains("stale: "), "{}", report.human);
    assert!(
        report.human.contains("phase config accept"),
        "{}",
        report.human
    );
}

#[test]
fn status_counts_stale_files_and_names_a_single_stale_file() {
    let fx = Fixture::new();
    let todo = FakeTodo::default();
    start(&fx, &todo, &[], &[]).unwrap();
    let stamped_head = fx.head();
    let short = &stamped_head[..8];
    fx.edit_state(|state| {
        state.phase = PhaseKind::Test;
        state.test_stamp = Some(stamp(&stamped_head, StampOutcome::Pass));
    });

    // One changed file is named on the stamp line.
    fx.write("src/lib.rs", "pub fn a() {}\npub fn b() {}\n");
    fx.commit("one file");
    let one = status_run_in(&fx.repo(), &todo).unwrap();
    assert!(
        one.human
            .contains(&format!("  test: pass at {short} (stale: src/lib.rs)")),
        "{}",
        one.human
    );

    // Two or more changed files are counted; the active-cycle report stays full
    // otherwise (Models and Build cache remain).
    fx.write("src/other.rs", "pub fn c() {}\n");
    fx.commit("second file");
    let two = status_run_in(&fx.repo(), &todo).unwrap();
    assert!(
        two.human.contains(&format!(
            "  test: pass at {short} (stale: 2 files changed since)"
        )),
        "{}",
        two.human
    );
    // The gate blocker below still names the files that hold up the cycle.
    let stamps = two.human.split("Gates (").next().unwrap();
    assert!(!stamps.contains("src/other.rs"), "{}", two.human);
    assert!(two.human.contains("Models:"), "{}", two.human);
    assert!(two.human.contains("Build cache:"), "{}", two.human);
    assert!(
        !two.human.contains("phase status --full"),
        "active cycles keep the normal report: {}",
        two.human
    );

    // With --full, stale files are listed; stamps with different lists get their
    // own lines while stamps with the same list share one.
    let second_head = fx.head();
    fx.edit_state(|state| {
        state.build_stamp = Some(stamp(&stamped_head, StampOutcome::Pass));
        state.live_stamp = Some(stamp(&second_head, StampOutcome::Pass));
    });
    fx.write("src/third.rs", "pub fn d() {}\n");
    fx.write("src/fourth.rs", "pub fn e() {}\n");
    fx.commit("more files");

    let full = status::run_in_args(
        &fx.repo(),
        &todo,
        &FakeDossier::default(),
        &StatusArgs {
            full: true,
            ..StatusArgs::default()
        },
    )
    .unwrap();
    assert!(
        full.human.contains(
            "  stale files (test, build): src/fourth.rs, src/lib.rs, src/other.rs, src/third.rs"
        ),
        "{}",
        full.human
    );
    assert!(
        full.human
            .contains("  stale files (live-check): src/fourth.rs, src/third.rs"),
        "{}",
        full.human
    );
}

#[test]
fn status_in_done_with_84_stale_files_is_short_and_full_lists_them_once() {
    let fx = Fixture::new();
    configure(
        &fx,
        &format!("{PHASE_TOML}test_cmd = \"cargo test\"\npresets = [\"rust\"]\n"),
    );
    let todo = FakeTodo::with(&[
        task("T-001", "done", 2),
        task("T-002", "done", 2),
        task("T-003", "blocked", 2),
        task("T-004", "done", 2),
    ]);
    start(&fx, &todo, &[], &[]).unwrap();
    let stamped_head = fx.head();
    let short = &stamped_head[..8];
    fx.edit_state(|state| {
        state.phase = PhaseKind::Done;
        state.outcome = Some(CycleOutcome::Clean);
        state.open_at_start = ids(&["T-001", "T-002", "T-003", "T-004"]);
        state.test_stamp = Some(stamp(&stamped_head, StampOutcome::Pass));
        state.build_stamp = Some(stamp(&stamped_head, StampOutcome::Pass));
        state.live_stamp = Some(stamp(&stamped_head, StampOutcome::Pass));
        state
            .runs
            .record_test(run(&stamped_head, 12_000, StampOutcome::Pass, Vec::new()));
        state.deferred.push(Deferral {
            task_id: "T-003".to_string(),
            reason: "needs hand check".to_string(),
            at: "2026-12-16T00:00:00Z".to_string(),
            by: None,
        });
        state.deferred.push(Deferral {
            task_id: "T-002".to_string(),
            reason: "already closed".to_string(),
            at: "2026-12-16T00:00:00Z".to_string(),
            by: None,
        });
        state.adopted.push(Adoption {
            task_id: "T-004".to_string(),
            title: "Task T-004".to_string(),
            phase: PhaseKind::Code,
            reason: "closed by owner".to_string(),
            at: "2026-12-16T00:00:00Z".to_string(),
        });
    });

    for n in 1..=84 {
        fx.write(
            &format!("src/changed_{n:02}.rs"),
            &format!("pub fn f{n}() {{}}\n"),
        );
    }
    fx.commit("84 changed files");

    let short_report = status_run_in(&fx.repo(), &todo).unwrap();
    let short_text = human_output(&short_report);
    assert!(
        short_text.len() < 2_000,
        "short DONE report was {} chars:\n{short_text}",
        short_text.len()
    );
    assert!(short_text.starts_with("Phase: DONE"), "{short_text}");
    assert!(short_text.contains("Outcome: clean"), "{short_text}");
    assert!(short_text.contains("Scope: all tasks"), "{short_text}");
    assert!(
        short_text.contains(&format!(
            "Stamps: test pass at {short} (stale: 84 files changed since) · build pass at {short} (stale: 84 files changed since) · live-check pass at {short} (stale: 84 files changed since)"
        )),
        "{short_text}"
    );
    assert!(
        short_text.contains("Tasks: 3 finished, 1 unfinished"),
        "{short_text}"
    );
    assert!(
        short_text.contains("  T-003: needs hand check"),
        "{short_text}"
    );
    assert!(
        !short_text.contains("T-002: already closed"),
        "finished deferred task should be omitted in short DONE:\n{short_text}"
    );
    assert!(
        !short_text.contains("T-004: closed by owner"),
        "finished adopted task should be omitted in short DONE:\n{short_text}"
    );
    assert!(
        short_text.contains("warning: the next `phase start` refuses when it finds these tests"),
        "{short_text}"
    );
    assert!(short_text.contains("Integrity: ok"), "{short_text}");
    assert!(
        short_report
            .human
            .lines()
            .last()
            .is_some_and(|line| line.contains("phase status --full")),
        "{}",
        short_report.human
    );
    assert!(
        short_text.contains("Next:\n  - phase start"),
        "{short_text}"
    );
    assert!(!short_text.contains("Runs:"), "{short_text}");
    assert!(!short_text.contains("Models:"), "{short_text}");
    assert!(!short_text.contains("Build cache:"), "{short_text}");
    assert!(!short_text.contains("src/changed_42.rs"), "{short_text}");

    // JSON still carries stale_paths for every stamp.
    let envelope = json_envelope(&short_report);
    for key in ["test", "build", "live"] {
        let paths = envelope["data"]["stamps"][key]["stale_paths"]
            .as_array()
            .unwrap();
        assert_eq!(paths.len(), 84, "{key}");
    }

    // --full prints the full report and lists the 84 files once across all three stamps.
    let full_report = status::run_in_args(
        &fx.repo(),
        &todo,
        &FakeDossier::default(),
        &StatusArgs {
            full: true,
            ..StatusArgs::default()
        },
    )
    .unwrap();
    assert!(
        full_report
            .human
            .contains("  stale files (test, build, live-check): src/changed_01.rs"),
        "{}",
        full_report.human
    );
    assert_eq!(
        full_report.human.matches("src/changed_42.rs").count(),
        1,
        "each stale file must appear only once in --full"
    );
    assert!(full_report.human.contains("Runs:"), "{}", full_report.human);
    assert!(
        full_report.human.contains("Models:"),
        "{}",
        full_report.human
    );
    assert!(
        full_report.human.contains("Build cache:"),
        "{}",
        full_report.human
    );
    assert!(
        !full_report.human.contains("phase status --full"),
        "{}",
        full_report.human
    );
}
