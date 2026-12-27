//! Tests of the rule that a cycle runs its tests through `phase test-changed`

#[path = "support/test_rule.rs"]
mod support;

use phase::select::mark::{StackCounts, TestSelection};
use phase::select::rule::TEST_CMD_LINE;
use phase::state::{PhaseKind, RunRecord, StampOutcome, TestRule};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use support::*;

fn selection_of(
    stacks: &[(&str, usize, usize)],
    all: bool,
    audit: bool,
    whole: &[&str],
) -> TestSelection {
    let map: BTreeMap<String, StackCounts> = stacks
        .iter()
        .map(|(name, units, picked)| {
            (
                (*name).to_owned(),
                StackCounts {
                    units: *units,
                    picked: *picked,
                    skipped: units - picked,
                },
            )
        })
        .collect();
    TestSelection {
        all,
        audit,
        traced: true,
        stacks: map,
        whole: whole
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<BTreeSet<_>>(),
    }
}

fn run_with_selection(sha: &str, selection: Option<TestSelection>) -> RunRecord {
    RunRecord {
        sha: sha.to_owned(),
        at: "2026-12-26T10:00:00Z".to_owned(),
        duration_ms: 1_500,
        exit_code: 0,
        outcome: StampOutcome::Pass,
        steps: Vec::new(),
        selection,
    }
}

// --------------------------------------------------------------- phase status

#[test]
fn status_names_what_the_next_start_refuses() {
    let node = "presets = [\"node\"]\n";
    let expired = exception("js", "2020-01-01");
    // No file has a test: status does not search them.
    let warnings = |test_cmd: &str, rest: &str| {
        Fixture::new(&[NO_TESTS], &toml(test_cmd, rest)).status_warnings()
    };

    let whole = warnings("npm run check", node);
    assert_eq!(whole.len(), 1, "{whole:?}");
    assert_contains(
        &whole[0],
        &[
            "the next `phase start` refuses when it finds these tests: neither test_cmd nor",
            "the tests of js",
            TEST_CMD_LINE,
        ],
    );
    let ended = warnings("phase test-changed", &expired);
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert_contains(
        &ended[0],
        &["the [[test_select.exception]] for js has ended"],
    );
    assert_eq!(
        warnings("npm run check", &format!("{node}{expired}")).len(),
        2
    );

    for (test_cmd, rest) in [
        ("npm run check", String::new()),
        ("phase test-changed", node.to_owned()),
        (CHECK, node.to_owned()),
        (
            "npm run check",
            format!("{node}{}", exception("js", "9999-12-31")),
        ),
        (
            "npm run check",
            format!("{node}[test_select]\nenforce = false\n"),
        ),
    ] {
        let none = warnings(test_cmd, &rest);
        assert!(none.is_empty(), "{test_cmd} {rest}: {none:?}");
    }
}

#[test]
fn status_judges_the_working_file_and_only_without_a_cycle() {
    let node = "presets = [\"node\"]\n";
    let fx = Fixture::new(&[JS], &toml("phase test-changed", node));
    fx.accept(&toml("npm run check", node));
    fx.set_state(|state| state.phase = PhaseKind::Done);
    assert!(fx.status_warnings().is_empty(), "the next start is allowed");

    fx.write("phase.toml", &toml("npm run check", node));
    assert_eq!(fx.status_warnings().len(), 1);

    fx.set_state(|state| {
        state.phase = PhaseKind::Code;
        state.test_rule = Some(TestRule::default());
    });
    assert!(fx.status_warnings().is_empty(), "phase run test refuses");
}

#[test]
fn status_shows_picked_and_skipped_tests_in_short_and_full() {
    let fx = Fixture::in_test(&[JS], &toml("phase test-changed", ""));
    let head = fx.repo.head_sha().unwrap();

    // Before a test run: no selection line and JSON key omitted.
    let before = status_report(&fx, false);
    assert!(!before.human.contains("tests:"), "{}", before.human);
    assert!(
        before.data.get("test_selection").is_none(),
        "{}",
        before.data
    );

    // Single stack in an active cycle and in DONE (short and full).
    let single = selection_of(&[("rust", 161, 21)], false, false, &[]);
    fx.set_state(|state| {
        state
            .runs
            .record_test(run_with_selection(&head, Some(single)));
    });
    let active = status_report(&fx, false);
    assert_contains(&active.human, &["tests: 21 of 161 picked, 140 skipped"]);
    assert!(!active.human.contains("  rust:"), "{}", active.human);
    assert_eq!(active.data["test_selection"]["units"], 161);
    assert_eq!(active.data["test_selection"]["picked"], 21);
    assert_eq!(active.data["test_selection"]["skipped"], 140);
    assert_eq!(
        active.data["test_selection"]["stacks"]["rust"]["picked"],
        21
    );

    fx.set_state(|state| state.phase = PhaseKind::Done);
    for full in [false, true] {
        let report = status_report(&fx, full);
        assert_contains(&report.human, &["tests: 21 of 161 picked, 140 skipped"]);
        assert!(!report.human.contains("  rust:"), "{}", report.human);
    }

    // Multiple stacks: total line plus one line per stack in short and full.
    let multi = selection_of(&[("js", 11, 1), ("rust", 150, 20)], false, false, &[]);
    fx.set_state(|state| {
        state
            .runs
            .record_test(run_with_selection(&head, Some(multi)));
    });
    for full in [false, true] {
        let report = status_report(&fx, full);
        assert_contains(
            &report.human,
            &[
                "tests: 21 of 161 picked, 140 skipped",
                "  js: 1 of 11 picked, 10 skipped",
                "  rust: 20 of 150 picked, 130 skipped",
            ],
        );
        assert_eq!(report.data["test_selection"]["stacks"]["js"]["units"], 11);
        assert_eq!(
            report.data["test_selection"]["stacks"]["rust"]["units"],
            150
        );
    }

    // All-tests run is marked on the line.
    let whole = selection_of(&[("rust", 161, 161)], true, false, &["rust"]);
    fx.set_state(|state| {
        state
            .after_cycle
            .record_test(run_with_selection(&head, Some(whole)));
    });
    let plain = status_report(&fx, false);
    assert_contains(
        &plain.human,
        &["tests: 161 of 161 picked, 0 skipped (all tests)"],
    );
    assert_eq!(plain.data["test_selection"]["all"], true);

    // Mixed multi-stack run marks only the whole stack.
    let mixed = selection_of(&[("js", 11, 1), ("python", 5, 5)], true, false, &["python"]);
    fx.set_state(|state| {
        state
            .after_cycle
            .record_test(run_with_selection(&head, Some(mixed)));
    });
    let mixed_report = status_report(&fx, false);
    assert_contains(
        &mixed_report.human,
        &[
            "tests: 6 of 16 picked, 10 skipped\n",
            "  js: 1 of 11 picked, 10 skipped\n",
            "  python: 5 of 5 picked, 0 skipped (all tests)",
        ],
    );
}

#[test]
fn status_lists_open_exceptions_with_expiry_in_short_and_full() {
    let plain = Fixture::new(&[JS], &toml("phase test-changed", ""));
    let without = status_report(&plain, false);
    assert!(
        !without.human.contains("Test exceptions"),
        "{}",
        without.human
    );
    assert!(
        without.data.get("test_exceptions").is_none(),
        "{}",
        without.data
    );

    let rest = format!(
        "{}\n{}\n{}",
        exception("dart", "9999-12-31"),
        "[[test_select.exception]]\nstack = \"js\"\nreason = \"legacy runner\"\nuntil = \"1.0.0\"\n",
        "[[test_select.exception]]\nstack = \"python\"\nreason = \"old suite\"\nuntil = \"2020-01-01\"\n",
    );
    let config_text = toml("phase test-changed", &rest);
    let fx = Fixture::new(&[NO_TESTS], &config_text);
    fx.accept(&config_text);

    for (phase, full) in [
        (PhaseKind::Off, false),
        (PhaseKind::Done, false),
        (PhaseKind::Done, true),
        (PhaseKind::Code, false),
    ] {
        fx.set_state(|state| state.phase = phase);
        let report = status_report(&fx, full);
        assert_contains(
            &report.human,
            &[
                "Test exceptions (3):",
                "  dart: needs a device (until 9999-12-31)\n",
                "  js: legacy runner (until 1.0.0, expired)",
                "  python: old suite (until 2020-01-01, expired)",
            ],
        );
        let list = report.data["test_exceptions"].as_array().unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(
            list[0],
            json!({
                "stack": "dart",
                "reason": "needs a device",
                "until": "9999-12-31",
                "expired": false,
            })
        );
        assert_eq!(list[1]["expired"], true);
        assert_eq!(list[2]["expired"], true);
    }
}
