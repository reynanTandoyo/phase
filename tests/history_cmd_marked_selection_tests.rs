//! Tests for `phase history` (T-291; DEC-072).

#[path = "support/history_cmd.rs"]
mod support;

use phase::cli::HistoryArgs;
use phase::cmd::history::report;
use serde_json::json;
use support::*;

#[test]
fn selection_share_is_shown_in_list_and_detail_with_all_tests_marked_and_old_cycles_empty() {
    let entries = vec![
        // Old cycle: before test selection existed -> shows nothing, not zero.
        entry(
            "2026-01-01T10:00:00Z",
            "start",
            json!({"cycle_id": "old", "scope": {"only": ["T-10"], "exclude": []}}),
        ),
        entry(
            "2026-01-01T10:05:00Z",
            "run_test",
            json!({"sha": "aaa", "outcome": "pass", "exit_code": 0, "duration_ms": 10_000}),
        ),
        entry(
            "2026-01-01T10:10:00Z",
            "off",
            json!({"from": "TEST", "to": "OFF"}),
        ),
        // Single-stack selective cycle.
        entry(
            "2026-01-02T10:00:00Z",
            "start",
            json!({"cycle_id": "single", "scope": {"only": ["T-10"], "exclude": []}}),
        ),
        entry(
            "2026-01-02T10:05:00Z",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "pass", "exit_code": 0, "duration_ms": 10_000,
                "selection": {
                    "all": false, "audit": false, "traced": true,
                    "stacks": {"rust": {"units": 161, "picked": 21, "skipped": 140}},
                },
            }),
        ),
        entry(
            "2026-01-02T10:10:00Z",
            "off",
            json!({"from": "TEST", "to": "OFF"}),
        ),
        // Single-run all-tests cycle.
        entry(
            "2026-01-03T10:00:00Z",
            "start",
            json!({"cycle_id": "whole", "scope": {"only": ["T-10"], "exclude": []}}),
        ),
        entry(
            "2026-01-03T10:05:00Z",
            "run_test",
            json!({
                "sha": "ccc", "outcome": "pass", "exit_code": 0, "duration_ms": 30_000,
                "selection": {
                    "all": true, "audit": false, "traced": true,
                    "stacks": {"rust": {"units": 50, "picked": 50, "skipped": 0}},
                    "whole": ["rust"],
                },
            }),
        ),
        entry(
            "2026-01-03T10:10:00Z",
            "off",
            json!({"from": "TEST", "to": "OFF"}),
        ),
        // Multi-stack cycle: one selective run, one --all run, and a later --audit plain run.
        entry(
            "2026-01-04T10:00:00Z",
            "start",
            json!({"cycle_id": "multi", "scope": {"only": ["T-11"], "exclude": []}}),
        ),
        entry(
            "2026-01-04T10:05:00Z",
            "run_test",
            json!({
                "sha": "ddd", "outcome": "fail", "exit_code": 1, "duration_ms": 10_000,
                "selection": {
                    "all": false, "audit": false, "traced": true,
                    "stacks": {
                        "js": {"units": 11, "picked": 1, "skipped": 10},
                        "rust": {"units": 150, "picked": 20, "skipped": 130},
                    },
                },
            }),
        ),
        entry(
            "2026-01-04T10:10:00Z",
            "run_test",
            json!({
                "sha": "ddd", "outcome": "pass", "exit_code": 0, "duration_ms": 40_000,
                "selection": {
                    "all": true, "audit": false, "traced": true,
                    "stacks": {
                        "js": {"units": 11, "picked": 11, "skipped": 0},
                        "rust": {"units": 150, "picked": 150, "skipped": 0},
                    },
                    "whole": ["js", "rust"],
                },
            }),
        ),
        entry(
            "2026-01-04T10:15:00Z",
            "off",
            json!({"from": "TEST", "to": "OFF"}),
        ),
        entry(
            "2026-01-04T10:20:00Z",
            "plain_run",
            json!({
                "target": "test", "sha": "ddd", "outcome": "pass", "exit_code": 0,
                "duration_ms": 50_000,
                "selection": {
                    "all": false, "audit": true, "traced": true,
                    "stacks": {
                        "js": {"units": 11, "picked": 11, "skipped": 0},
                        "rust": {"units": 150, "picked": 150, "skipped": 0},
                    },
                    "whole": ["js", "rust"],
                },
            }),
        ),
        // Mixed-stack run where only one stack ran with --all.
        entry(
            "2026-01-05T10:00:00Z",
            "start",
            json!({"cycle_id": "mixed", "scope": {"only": ["T-11"], "exclude": []}}),
        ),
        entry(
            "2026-01-05T10:05:00Z",
            "run_test",
            json!({
                "sha": "eee", "outcome": "fail", "exit_code": 0, "duration_ms": 15_000,
                "selection": {
                    "all": true, "audit": false, "traced": true,
                    "stacks": {
                        "js": {"units": 10, "picked": 1, "skipped": 9},
                        "python": {"units": 5, "picked": 5, "skipped": 0},
                    },
                    "whole": ["python"],
                },
            }),
        ),
        entry(
            "2026-01-05T10:10:00Z",
            "off",
            json!({"from": "TEST", "to": "OFF"}),
        ),
    ];

    let rec = record(&entries);

    // List view: old cycle shows no Tests: line; newer cycles show their share and all-tests markers.
    let list = report(&HistoryArgs::default(), &rec, &[], &titles()).unwrap();
    let old_block = list.human.split("Cycle old ").nth(1).unwrap();
    assert!(!old_block.contains("Tests:"), "{old_block}");
    assert!(
        list.human
            .contains("  Tests: 21 of 161 picked, 140 skipped (13%)"),
        "{}",
        list.human
    );
    assert!(
        list.human
            .contains("  Tests: 50 of 50 picked, 0 skipped (100%, all tests)"),
        "{}",
        list.human
    );
    assert!(
        list.human.contains(
            "  Tests: 182 of 322 picked, 140 skipped (57%, 1 of 2 runs with all tests; js 12/22, rust 170/300)"
        ),
        "{}",
        list.human
    );

    // Detail view for old cycle: no Tests: line, JSON omits selection keys.
    let old_detail = report(&which("old"), &rec, &[], &titles()).unwrap();
    assert!(!old_detail.human.contains("Tests:"), "{}", old_detail.human);
    let old_cycle_json = old_detail.data["cycles"][0].as_object().unwrap();
    assert!(old_cycle_json.get("test_selection").is_none());
    assert!(
        old_detail.data["cycles"][0]["runs"][0]
            .as_object()
            .unwrap()
            .get("selection")
            .is_none()
    );

    // Detail view for single-stack cycle: no redundant per-stack lines.
    let single_detail = report(&which("single"), &rec, &[], &titles()).unwrap();
    assert!(
        single_detail
            .human
            .contains("    Tests: 21 of 161 picked, 140 skipped (13%)"),
        "{}",
        single_detail.human
    );
    assert!(
        !single_detail.human.contains("      rust:"),
        "{}",
        single_detail.human
    );

    // Detail view for multi-stack cycle: each run + later run has per-stack shares and markers.
    let multi_detail = report(&which("multi"), &rec, &[], &titles()).unwrap();
    for expected in [
        "    Tests: 21 of 161 picked, 140 skipped (13%)",
        "      js: 1 of 11 picked, 10 skipped (9%)",
        "      rust: 20 of 150 picked, 130 skipped (13%)",
        "    Tests: 161 of 161 picked, 0 skipped (100%, all tests)",
        "      js: 11 of 11 picked, 0 skipped (100%)",
        "      rust: 150 of 150 picked, 0 skipped (100%)",
        "    Tests: 161 of 161 picked, 0 skipped (100%, all tests, audit)",
    ] {
        assert!(
            multi_detail.human.contains(expected),
            "`{expected}` missing in:\n{}",
            multi_detail.human
        );
    }
    assert_eq!(
        multi_detail.data["cycles"][0]["runs"][0]["selection"]["picked"],
        21
    );
    assert_eq!(
        multi_detail.data["cycles"][0]["runs"][1]["selection"]["all"],
        true
    );
    assert_eq!(
        multi_detail.data["cycles"][0]["later_runs"][0]["selection"]["audit"],
        true
    );

    // Detail view for mixed-stack run: marks only the stack that ran whole.
    let mixed_detail = report(&which("mixed"), &rec, &[], &titles()).unwrap();
    assert!(
        mixed_detail
            .human
            .contains("    Tests: 6 of 15 picked, 9 skipped (40%)\n"),
        "{}",
        mixed_detail.human
    );
    assert!(
        mixed_detail
            .human
            .contains("      js: 1 of 10 picked, 9 skipped (10%)\n"),
        "{}",
        mixed_detail.human
    );
    assert!(
        mixed_detail
            .human
            .contains("      python: 5 of 5 picked, 0 skipped (100%, all tests)"),
        "{}",
        mixed_detail.human
    );
}
