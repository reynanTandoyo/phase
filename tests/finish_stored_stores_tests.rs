//! Integration tests for `phase finish` (T-057, T-324, DEC-077).

#[path = "support/finish.rs"]
mod support;

use phase::state::PhaseKind;
use std::fs;
use support::*;

#[test]
fn dry_run_above_limit_says_would_clean_and_stores_nothing() {
    let env = TestRepo::new();
    env.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = \"{CLEAN_CMD}\"\n"
    ));
    env.set_state(PhaseKind::Done, Vec::new());
    write_target_file(env.root(), "debug", "big.bin", 2_000);
    let journal_before = env.store.read_journal().unwrap().len();

    let dry = env.finish_report(true).unwrap();
    assert!(!env.cleaned(), "dry run must not run clean");
    assert!(
        !env.cache_file().exists(),
        "dry run must not store build-cache.json even when nothing is left out"
    );
    assert_eq!(env.store.read_journal().unwrap().len(), journal_before);
    assert_eq!(dry.data["clean"]["reason"], "over_limit");
    assert_eq!(dry.data["clean"]["cache_bytes"], 2_000);
    assert_eq!(dry.data["clean"]["limit_gb"], 0.000001);
    assert_eq!(dry.data["clean"]["ran"], false);
    assert!(dry.data["clean"].get("cache_bytes_after").is_none());
    assert!(
        dry.human.contains("would run")
            && dry.human.contains("2.00 KB")
            && dry.human.contains("0.000001 GB"),
        "{}",
        dry.human
    );

    // An existing stored measurement stays untouched by --dry-run.
    let status = env.status_report();
    assert_eq!(status.data["build_cache"]["bytes"], 2_000);
    let stored_before = fs::read_to_string(env.cache_file()).unwrap();
    write_target_file(env.root(), "debug", "big.bin", 3_000);
    let dry2 = env.finish_report(true).unwrap();
    assert_eq!(dry2.data["clean"]["cache_bytes"], 3_000);
    assert_eq!(
        fs::read_to_string(env.cache_file()).unwrap(),
        stored_before,
        "dry run must not overwrite build-cache.json"
    );
}

#[test]
fn old_stored_cache_size_is_not_used_by_finish() {
    // Case A: stored size is below the limit, but disk grew above the limit.
    let env_a = TestRepo::new();
    let clean_cmd = remove_file_clean_cmd("target/debug/a.bin");
    env_a.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = '{clean_cmd}'\n"
    ));
    env_a.set_state(PhaseKind::Done, Vec::new());

    write_target_file(env_a.root(), "debug", "a.bin", 200);
    assert_eq!(env_a.status_report().data["build_cache"]["bytes"], 200);
    write_target_file(env_a.root(), "debug", "a.bin", 2_000);
    // Confirm status reuses the old 200-byte measurement.
    assert_eq!(env_a.status_report().data["build_cache"]["bytes"], 200);

    let report_a = env_a.finish_report(false).unwrap();
    assert!(env_a.cleaned(), "finish must measure fresh and clean");
    assert_eq!(report_a.data["clean"]["reason"], "over_limit");
    assert_eq!(report_a.data["clean"]["cache_bytes"], 2_000);
    assert_eq!(report_a.data["clean"]["cache_bytes_after"], 0);
    assert_eq!(report_a.data["clean"]["ran"], true);
    assert_eq!(env_a.status_report().data["build_cache"]["bytes"], 0);

    // Case B: stored size is above the limit, but disk shrank below the limit.
    let env_b = TestRepo::new();
    env_b.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = \"{CLEAN_CMD}\"\n"
    ));
    env_b.set_state(PhaseKind::Done, Vec::new());

    write_target_file(env_b.root(), "debug", "a.bin", 2_000);
    assert_eq!(env_b.status_report().data["build_cache"]["bytes"], 2_000);
    write_target_file(env_b.root(), "debug", "a.bin", 200);
    // Confirm status still reuses the stale 2_000-byte measurement.
    assert_eq!(env_b.status_report().data["build_cache"]["bytes"], 2_000);

    let report_b = env_b.finish_report(false).unwrap();
    assert!(!env_b.cleaned(), "finish must measure fresh and keep");
    assert_eq!(report_b.data["clean"]["reason"], "under_limit");
    assert_eq!(report_b.data["clean"]["cache_bytes"], 200);
    assert_eq!(report_b.data["clean"]["ran"], false);
    assert!(report_b.data["clean"].get("cache_bytes_after").is_none());
    let status_b = env_b.status_report();
    assert_eq!(status_b.data["build_cache"]["bytes"], 200);
    assert_eq!(status_b.data["build_cache"]["over"], false);
}
