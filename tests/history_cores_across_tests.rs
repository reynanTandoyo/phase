//! Tests for the record of each cycle built from the journal (T-289; DEC-072).

#[path = "support/history.rs"]
mod support;

use phase::history::{RunTarget, SharedRuns, SharedWith, StepCount, history, totals};
use serde_json::json;
use support::*;

#[test]
fn cores_memory_and_shared_runs_for_new_old_and_mixed_entries() {
    let entries = vec![
        // Old cycle: no cpu_ms, peak_memory_bytes or shared_with.
        start("10:00:00", "old"),
        advance("10:01:00", "CODE", "TEST"),
        entry(
            "10:05:00",
            "run_test",
            json!({
                "sha": "aaa", "outcome": "fail", "exit_code": 1, "duration_ms": 60_000
            }),
        ),
        entry("10:06:00", "off", json!({"from": "TEST", "to": "OFF"})),
        // New cycle: shared build, shared failing test, unshared passing test,
        // unshared failing test, and a shared passing test with stages + checks.
        start("11:00:00", "new"),
        advance("11:01:00", "CODE", "TEST"),
        // Unshared passing test: 60s cmd + 10s stage + 30s checks = 100s total;
        // cpu_ms = 250_000 -> 2.5 cores.
        entry(
            "11:05:00",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "pass", "exit_code": 0,
                "duration_ms": 60_000, "checks_ms": 30_000, "waited_ms": 0,
                "stages": [{"name": "quick", "passed": true, "seconds": 10.0}],
                "deferred_checks": {"checked": 1, "given_back": [], "retried": []},
                "cpu_ms": 250_000, "peak_memory_bytes": 536_870_912_u64,
                "shared_with": [],
            }),
        ),
        // Shared failing test: duration 100s, cpu 180s -> 1.8 cores.
        entry(
            "11:10:00",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "fail", "exit_code": 101,
                "duration_ms": 100_000, "waited_ms": 5_000,
                "cpu_ms": 180_000, "peak_memory_bytes": 2_147_483_648_u64,
                "shared_with": [{"project": "MusicDownloader", "target": "build"}],
            }),
        ),
        // Unshared failing test: duration 0 -> average_cores None; peak 0 -> None.
        entry(
            "11:12:00",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "fail", "exit_code": 1,
                "duration_ms": 0, "cpu_ms": 100, "peak_memory_bytes": 0,
                "shared_with": [],
            }),
        ),
        // Shared passing test.
        entry(
            "11:15:00",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "pass", "exit_code": 0,
                "duration_ms": 50_000, "cpu_ms": 50_000,
                "peak_memory_bytes": 1_073_741_824_u64,
                "shared_with": [{"project": "Alpha", "target": "test"}],
            }),
        ),
        advance("11:16:00", "TEST", "BUILD"),
        // Shared passing build: 15m 10s = 910_000 ms, 1.4 cores = 1_274_000 ms.
        entry(
            "11:32:00",
            "run_build",
            json!({
                "sha": "bbb", "outcome": "pass", "exit_code": 0,
                "duration_ms": 910_000, "waited_ms": 0,
                "cpu_ms": 1_274_000, "peak_memory_bytes": 3_650_722_202_u64,
                "shared_with": [{"project": "MusicDownloader", "target": "test"}],
            }),
        ),
        // Malformed shared_with and negative cpu_ms are treated as unknown.
        entry(
            "11:33:00",
            "build_bounce",
            json!({
                "from": "BUILD", "to": "CODE", "exit_code": 1, "duration_ms": 10_000,
                "cpu_ms": -5, "peak_memory_bytes": "bad", "shared_with": [1],
            }),
        ),
        entry("11:35:00", "off", json!({"from": "CODE", "to": "OFF"})),
    ];

    let result = build(&entries, "12:00:00");
    // Old cycle: all three are unknown (None), never 0 or empty.
    let old_run = &result.cycles[0].runs[0];
    assert_eq!(old_run.average_cores, None);
    assert_eq!(old_run.peak_memory_bytes, None);
    assert_eq!(old_run.shared_with, None);

    // New cycle runs.
    let new_runs = &result.cycles[1].runs;
    assert_eq!(new_runs[0].average_cores, Some(2.5));
    assert_eq!(new_runs[0].peak_memory_bytes, Some(536_870_912));
    assert_eq!(new_runs[0].shared_with, Some(Vec::new()));

    assert_eq!(new_runs[1].average_cores, Some(1.8));
    assert_eq!(new_runs[1].peak_memory_bytes, Some(2_147_483_648));
    assert_eq!(
        new_runs[1].shared_with,
        Some(vec![SharedWith {
            project: Some("MusicDownloader".to_owned()),
            target: Some("build".to_owned()),
        }])
    );

    // Zero duration and zero peak memory stay unknown (None).
    assert_eq!(new_runs[2].average_cores, None);
    assert_eq!(new_runs[2].peak_memory_bytes, None);
    assert_eq!(new_runs[2].shared_with, Some(Vec::new()));

    assert_eq!(new_runs[3].average_cores, Some(1.0));
    assert_eq!(new_runs[4].average_cores, Some(1.4));
    assert_eq!(new_runs[4].peak_memory_bytes, Some(3_650_722_202));
    assert_eq!(
        new_runs[4].shared_with,
        Some(vec![SharedWith {
            project: Some("MusicDownloader".to_owned()),
            target: Some("test".to_owned()),
        }])
    );

    // Malformed fields stay unknown (None).
    assert_eq!(new_runs[5].average_cores, None);
    assert_eq!(new_runs[5].peak_memory_bytes, None);
    assert_eq!(new_runs[5].shared_with, None);

    // Totals: old failed test is NOT counted as shared or unshared.
    assert_eq!(
        result.totals.shared_runs,
        SharedRuns {
            shared: 3,
            shared_tests: 2,
            shared_test_failures: 1,
            unshared_tests: 2,
            unshared_test_failures: 1,
        }
    );
    // Selection of only the old cycle has all zeros in shared_runs.
    assert_eq!(
        totals(&result.cycles[..1]).shared_runs,
        SharedRuns::default()
    );

    // JSON carries the same values (and nulls for the old cycle).
    let value = serde_json::to_value(&result).unwrap();
    assert!(value["cycles"][0]["runs"][0]["average_cores"].is_null());
    assert!(value["cycles"][0]["runs"][0]["peak_memory_bytes"].is_null());
    assert!(value["cycles"][0]["runs"][0]["shared_with"].is_null());
    assert_eq!(value["cycles"][1]["runs"][4]["average_cores"], json!(1.4));
    assert_eq!(
        value["cycles"][1]["runs"][4]["peak_memory_bytes"],
        json!(3_650_722_202_u64)
    );
    assert_eq!(
        value["cycles"][1]["runs"][4]["shared_with"],
        json!([{"project": "MusicDownloader", "target": "test"}])
    );
    assert_eq!(
        value["totals"]["shared_runs"],
        json!({
            "shared": 3,
            "shared_tests": 2,
            "shared_test_failures": 1,
            "unshared_tests": 2,
            "unshared_test_failures": 1,
        })
    );
}

#[test]
fn plain_runs_belong_to_the_cycle_that_closed_last_and_change_no_totals() {
    let plain = |time: &str, target: &str| {
        entry(
            time,
            "plain_run",
            json!({"target": target, "outcome": "pass", "duration_ms": 5000,
                "waited_ms": 1000, "sha": "abc"}),
        )
    };
    let mut entries = vec![plain("08:00:00", "test")];
    entries.extend(full_cycle());
    let without = history(&entries, at("23:00:00"));
    entries.extend([
        plain("22:00:00", "test"),
        plain("22:01:00", "build"),
        plain("22:02:00", "live-check"),
    ]);
    let result = history(&entries, at("23:00:00"));

    assert_eq!(result.skipped_entries, 0);
    let later: Vec<RunTarget> = result
        .cycles
        .last()
        .unwrap()
        .later_runs
        .iter()
        .map(|run| run.target)
        .collect();
    assert_eq!(
        later,
        [RunTarget::Test, RunTarget::Build, RunTarget::LiveCheck]
    );
    assert_eq!(result.totals, without.totals);
}

#[test]
fn passed_only_alone_counts_across_cycles_and_retry_time_in_start_and_cores() {
    let entries = vec![
        // Old cycle: no passed_only_alone or retry_alone.
        start("09:00:00", "old"),
        advance("09:01:00", "CODE", "TEST"),
        entry(
            "09:05:00",
            "run_test",
            json!({"sha": "aaa", "outcome": "pass", "exit_code": 0, "duration_ms": 60_000}),
        ),
        entry("09:06:00", "off", json!({"from": "TEST", "to": "OFF"})),
        // First cycle with retry_alone: 60s first run + 10s stage + 20s checks + 30s retry + 15s retry wait = 135s
        // for started_at; active time for average_cores leaves out retry_alone.waited_ms -> 120s.
        // cpu_ms = 270_000 -> 270 / 120 = 2.25 average cores.
        start("10:00:00", "c1"),
        advance("10:01:00", "CODE", "TEST"),
        entry(
            "10:10:00",
            "run_test",
            json!({
                "sha": "bbb", "outcome": "pass", "exit_code": 0,
                "duration_ms": 60_000, "checks_ms": 20_000, "waited_ms": 25_000,
                "stages": [{"name": "quick", "passed": true, "seconds": 10.0}],
                "deferred_checks": {"checked": 1, "given_back": [], "retried": []},
                "cpu_ms": 270_000,
                "passed_only_alone": ["api", "db"],
                "retry_alone": {
                    "duration_ms": 30_000,
                    "waited_ms": 15_000,
                    "failed_twice": [],
                    "problem": null,
                },
            }),
        ),
        entry("10:11:00", "off", json!({"from": "TEST", "to": "OFF"})),
        // Second cycle: same step "api" passes only alone again, plus a run whose
        // retry waited 10s and did not start (no duration_ms).
        start("11:00:00", "c2"),
        advance("11:01:00", "CODE", "TEST"),
        entry(
            "11:05:00",
            "run_test",
            json!({
                "sha": "ccc", "outcome": "fail", "exit_code": 1,
                "duration_ms": 40_000, "waited_ms": 10_000,
                "cpu_ms": 100_000,
                "passed_only_alone": [],
                "retry_alone": {
                    "waited_ms": 10_000,
                    "failed_twice": [],
                    "problem": "files changed",
                },
            }),
        ),
        entry(
            "11:10:00",
            "run_test",
            json!({
                "sha": "ccc", "outcome": "pass", "exit_code": 0,
                "duration_ms": 50_000, "waited_ms": 0,
                "passed_only_alone": ["api"],
                "retry_alone": {
                    "duration_ms": 5_000,
                    "waited_ms": 0,
                    "failed_twice": [],
                    "problem": null,
                },
            }),
        ),
        entry("11:11:00", "off", json!({"from": "TEST", "to": "OFF"})),
    ];

    let result = build(&entries, "12:00:00");
    assert_eq!(result.skipped_entries, 0);

    // Old entry reads with None (null in JSON).
    let old_run = &result.cycles[0].runs[0];
    assert_eq!(old_run.passed_only_alone, None);
    assert_eq!(old_run.retry_alone_seconds, None);

    // First cycle test run: first-run seconds stays 60s; retry_alone_seconds is 30s;
    // started_at subtracts all 135s (including retry wait); average_cores divides
    // 270s by active 120s (excluding retry wait, keeping retry_alone.duration_ms) = 2.25.
    let c1_run = &result.cycles[1].runs[0];
    assert_eq!(c1_run.seconds, Some(60.0));
    assert_eq!(c1_run.retry_alone_seconds, Some(30.0));
    assert_eq!(c1_run.waited_seconds, Some(25.0));
    assert_eq!(c1_run.started_at, Some(at("10:07:45").to_rfc3339()));
    assert_eq!(c1_run.average_cores, Some(2.25));
    assert_eq!(
        c1_run.passed_only_alone,
        Some(vec!["api".to_owned(), "db".to_owned()])
    );

    // Second cycle first run: retry waited 10s without starting -> started_at subtracts
    // 50s -> 11:04:10; average_cores leaves out retry wait -> 100 / 40 = 2.5.
    let c2_aborted = &result.cycles[2].runs[0];
    assert_eq!(c2_aborted.seconds, Some(40.0));
    assert_eq!(c2_aborted.retry_alone_seconds, None);
    assert_eq!(c2_aborted.started_at, Some(at("11:04:10").to_rfc3339()));
    assert_eq!(c2_aborted.average_cores, Some(2.5));
    assert_eq!(c2_aborted.passed_only_alone, Some(Vec::new()));

    // Totals: "api" appears in two cycles (count 2), "db" in one (count 1), most frequent first.
    assert_eq!(
        result.totals.passed_only_alone,
        vec![
            StepCount {
                step: "api".to_owned(),
                count: 2,
            },
            StepCount {
                step: "db".to_owned(),
                count: 1,
            },
        ]
    );

    let value = serde_json::to_value(&result).unwrap();
    assert!(value["cycles"][0]["runs"][0]["passed_only_alone"].is_null());
    assert!(value["cycles"][0]["runs"][0]["retry_alone_seconds"].is_null());
    assert_eq!(
        value["cycles"][1]["runs"][0]["passed_only_alone"],
        json!(["api", "db"])
    );
    assert_eq!(
        value["cycles"][1]["runs"][0]["retry_alone_seconds"],
        json!(30.0)
    );
    assert_eq!(
        value["totals"]["passed_only_alone"],
        json!([{"step": "api", "count": 2}, {"step": "db", "count": 1}])
    );
}
