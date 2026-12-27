//! Integration tests for `phase finish` (T-057, T-324, DEC-077).

#[path = "support/finish.rs"]
mod support;

use phase::state::PhaseKind;
use serde_json::Value;
use std::fs;
use support::*;

// --- T-324 (DEC-077): clean runs only when the build cache is above max_build_cache_gb ---

#[test]
fn build_cache_at_or_below_limit_is_kept_and_clean_does_not_run() {
    let env = TestRepo::new();
    // 0.000001 GB = 1_000 bytes
    env.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = \"{CLEAN_CMD}\"\n"
    ));
    env.set_state(PhaseKind::Done, Vec::new());

    // Strictly below the limit.
    write_target_file(env.root(), "debug", "a.bin", 400);
    let report = env.finish_report(false).unwrap();
    assert!(!env.cleaned(), "clean command must not run below limit");
    assert_eq!(report.data["clean"]["command"], CLEAN_CMD);
    assert_eq!(report.data["clean"]["ran"], false);
    assert_eq!(report.data["clean"]["reason"], "under_limit");
    assert_eq!(report.data["clean"]["cache_bytes"], 400);
    assert_eq!(report.data["clean"]["limit_gb"], 0.000001);
    assert!(report.data["clean"].get("cache_bytes_after").is_none());
    assert!(report.data["clean"].get("exit_code").is_none());
    assert!(report.data["clean"].get("duration_ms").is_none());
    assert_eq!(report.data["clean"]["failed"], false);
    assert!(
        report
            .human
            .contains("Build cache kept: 400 B (limit 0.000001 GB)."),
        "{}",
        report.human
    );

    // Exactly at the limit: still kept.
    write_target_file(env.root(), "debug", "a.bin", 1_000);
    let at_limit = env.finish_report(false).unwrap();
    assert!(!env.cleaned(), "clean command must not run at the limit");
    assert_eq!(at_limit.data["clean"]["ran"], false);
    assert_eq!(at_limit.data["clean"]["reason"], "under_limit");
    assert_eq!(at_limit.data["clean"]["cache_bytes"], 1_000);
    assert!(at_limit.data["clean"].get("cache_bytes_after").is_none());
    assert!(
        at_limit
            .human
            .contains("Build cache kept: 1.00 KB (limit 0.000001 GB)."),
        "{}",
        at_limit.human
    );
}

#[test]
fn build_cache_above_limit_runs_clean_reports_after_size_and_updates_status_cache() {
    let env = TestRepo::new();
    let clean_cmd = remove_file_clean_cmd("target/debug/big.bin");
    env.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = '{clean_cmd}'\n"
    ));
    env.set_state(PhaseKind::Done, Vec::new());

    write_target_file(env.root(), "debug", "big.bin", 2_000);
    write_target_file(env.root(), "release", "app.bin", 300);

    // Seed phase status with the pre-clean size so it warns.
    let before_status = env.status_report();
    assert_eq!(before_status.data["build_cache"]["bytes"], 2_300);
    assert_eq!(before_status.data["build_cache"]["over"], true);
    assert!(before_status.human.contains("Warning: build cache"));

    let report = env.finish_report(false).unwrap();
    assert!(env.cleaned(), "clean command must run above limit");
    assert_eq!(report.data["clean"]["command"], clean_cmd);
    assert_eq!(report.data["clean"]["ran"], true);
    assert_eq!(report.data["clean"]["reason"], "over_limit");
    assert_eq!(report.data["clean"]["cache_bytes"], 2_300);
    assert_eq!(report.data["clean"]["limit_gb"], 0.000001);
    assert_eq!(report.data["clean"]["cache_bytes_after"], 300);
    assert_eq!(report.data["clean"]["exit_code"], 0);
    assert_eq!(report.data["clean"]["failed"], false);
    assert!(
        report.human.contains("2.30 KB -> 300 B")
            && report.human.contains("limit 0.000001 GB")
            && report.human.contains("passed (exit 0)"),
        "{}",
        report.human
    );
    assert!(
        !report.human.contains("still above the limit"),
        "{}",
        report.human
    );

    // phase status reads the stored post-clean size and no longer warns.
    let after_status = env.status_report();
    assert_eq!(after_status.data["build_cache"]["bytes"], 300);
    assert_eq!(after_status.data["build_cache"]["over"], false);
    assert!(
        !after_status.human.contains("Warning: build cache"),
        "{}",
        after_status.human
    );
}

#[test]
fn build_cache_still_above_limit_after_clean_explains_what_is_left_to_do() {
    let env = TestRepo::new();
    let clean_cmd = remove_file_clean_cmd("target/debug/big.bin");
    env.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = '{clean_cmd}'\n"
    ));
    env.set_state(PhaseKind::Done, Vec::new());

    write_target_file(env.root(), "debug", "big.bin", 1_500);
    // The release build alone stays above the 1_000-byte limit.
    write_target_file(env.root(), "release", "app.bin", 1_200);

    let report = env.finish_report(false).unwrap();
    assert!(env.cleaned());
    assert_eq!(report.data["clean"]["reason"], "over_limit");
    assert_eq!(report.data["clean"]["cache_bytes"], 2_700);
    assert_eq!(report.data["clean"]["cache_bytes_after"], 1_200);
    assert!(
        report.human.contains("2.70 KB -> 1.20 KB")
            && report
                .human
                .contains("Build cache is still above the limit after clean: 1.20 KB")
            && report.human.contains("release build")
            && report.human.contains("cargo clean"),
        "{}",
        report.human
    );

    let after_status = env.status_report();
    assert_eq!(after_status.data["build_cache"]["bytes"], 1_200);
    assert_eq!(after_status.data["build_cache"]["over"], true);
}

#[test]
fn limit_zero_cleans_every_time_without_measuring() {
    let env = TestRepo::new();
    env.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0\nclean_cmd = \"{CLEAN_CMD}\"\n"
    ));
    env.set_state(PhaseKind::Done, Vec::new());
    write_target_file(env.root(), "debug", "tiny.bin", 100);

    let dry = env.finish_report(true).unwrap();
    assert!(!env.cleaned());
    assert_eq!(dry.data["clean"]["ran"], false);
    assert_eq!(dry.data["clean"]["reason"], "no_limit");
    assert!(dry.data["clean"].get("cache_bytes").is_none());
    assert!(dry.data["clean"].get("limit_gb").is_none());
    assert!(dry.data["clean"].get("cache_bytes_after").is_none());
    assert!(
        dry.human.contains("would run") && dry.human.contains("max_build_cache_gb is 0"),
        "{}",
        dry.human
    );

    let report = env.finish_report(false).unwrap();
    assert!(env.cleaned());
    assert_eq!(report.data["clean"]["ran"], true);
    assert_eq!(report.data["clean"]["reason"], "no_limit");
    assert_eq!(report.data["clean"]["exit_code"], 0);
    assert!(report.data["clean"].get("cache_bytes").is_none());
    assert!(report.data["clean"].get("limit_gb").is_none());
    assert!(report.data["clean"].get("cache_bytes_after").is_none());
    assert!(
        report.human.contains("max_build_cache_gb is 0"),
        "{}",
        report.human
    );
}

#[test]
fn preset_without_cache_folder_cleans_every_time() {
    for preset in ["python", "node"] {
        let env = TestRepo::new();
        env.set_config(&format!(
            "presets = [\"{preset}\"]\nlive_check_cmd = \"echo live\"\nclean_cmd = \"{CLEAN_CMD}\"\n"
        ));
        env.set_state(PhaseKind::Done, Vec::new());

        let dry = env.finish_report(true).unwrap();
        assert!(!env.cleaned(), "{preset}");
        assert_eq!(dry.data["clean"]["ran"], false, "{preset}");
        assert_eq!(dry.data["clean"]["reason"], "no_cache_folder", "{preset}");
        assert!(dry.data["clean"].get("cache_bytes").is_none(), "{preset}");
        assert!(dry.data["clean"].get("limit_gb").is_none(), "{preset}");
        assert!(
            dry.data["clean"].get("cache_bytes_after").is_none(),
            "{preset}"
        );
        assert!(
            dry.human.contains("would run") && dry.human.contains("no preset build-cache folder"),
            "{preset}: {}",
            dry.human
        );

        let report = env.finish_report(false).unwrap();
        assert!(env.cleaned(), "{preset}");
        assert_eq!(report.data["clean"]["ran"], true, "{preset}");
        assert_eq!(
            report.data["clean"]["reason"], "no_cache_folder",
            "{preset}"
        );
        assert_eq!(report.data["clean"]["exit_code"], 0, "{preset}");
        assert!(
            report.data["clean"].get("cache_bytes").is_none(),
            "{preset}"
        );
        assert!(report.data["clean"].get("limit_gb").is_none(), "{preset}");
        assert!(
            report.data["clean"].get("cache_bytes_after").is_none(),
            "{preset}"
        );
    }
}

#[test]
fn without_clean_command_nothing_changes_in_clean_data() {
    let env = TestRepo::new();
    env.set_config("presets = [\"python\"]\nlive_check_cmd = \"echo live\"\n");
    env.set_state(PhaseKind::Done, Vec::new());

    let report = env.finish_report(false).unwrap();
    assert_eq!(report.data["clean"]["command"], Value::Null);
    assert_eq!(report.data["clean"]["ran"], false);
    assert_eq!(report.data["clean"]["failed"], false);
    assert!(report.data["clean"].get("reason").is_none());
    assert!(report.data["clean"].get("cache_bytes").is_none());
    assert!(report.data["clean"].get("limit_gb").is_none());
    assert!(report.data["clean"].get("cache_bytes_after").is_none());
    assert!(
        report.human.contains("no clean command found"),
        "{}",
        report.human
    );
}

#[test]
fn rust_workspace_in_subfolder_above_limit_is_measured_and_cleaned() {
    let env = TestRepo::new();
    let sub = env.root().join("crates");
    fs::create_dir_all(&sub).unwrap();
    fs::write(sub.join("Cargo.toml"), "[workspace]\n").unwrap();
    write_target_file(&sub, "debug", "a.bin", 2_000);
    env.set_state(PhaseKind::Done, Vec::new());

    // Without clean_cmd, --dry-run picks the subfolder preset command and sees over_limit.
    env.set_config(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\n",
    );
    let dry = env.finish_report(true).unwrap();
    assert_eq!(
        dry.data["clean"]["command"],
        "cargo clean --profile dev --manifest-path crates/Cargo.toml"
    );
    assert_eq!(dry.data["clean"]["reason"], "over_limit");
    assert_eq!(dry.data["clean"]["cache_bytes"], 2_000);
    assert_eq!(dry.data["clean"]["limit_gb"], 0.000001);
    assert_eq!(dry.data["clean"]["ran"], false);
    assert!(dry.data["clean"].get("cache_bytes_after").is_none());
    assert!(
        !env.cache_file().exists(),
        "dry run must not store build-cache.json"
    );

    // Real run with a clean command that deletes the subfolder target output.
    let clean_cmd = remove_file_clean_cmd("crates/target/debug/a.bin");
    env.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = '{clean_cmd}'\n"
    ));
    let report = env.finish_report(false).unwrap();
    assert!(env.cleaned());
    assert_eq!(report.data["clean"]["reason"], "over_limit");
    assert_eq!(report.data["clean"]["cache_bytes"], 2_000);
    assert_eq!(report.data["clean"]["cache_bytes_after"], 0);
    assert_eq!(report.data["clean"]["ran"], true);
    assert_eq!(report.data["clean"]["exit_code"], 0);
    assert_eq!(env.status_report().data["build_cache"]["bytes"], 0);
}

#[test]
fn merged_worktree_over_limit_is_removed_then_remaining_cache_is_kept() {
    let env = TestRepo::new();
    env.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = \"{CLEAN_CMD}\"\n"
    ));

    // Main target is below the 1_000-byte limit; worktree and phase-land-check are each above it.
    write_target_file(env.root(), "debug", "main.bin", 400);
    let land_check = env.root().join("target").join("phase-land-check");
    fs::create_dir_all(&land_check).unwrap();
    fs::write(land_check.join("land.bin"), vec![0u8; 2_000]).unwrap();

    let wt = env.add_worktree("t-200");
    write_target_file(&wt, "debug", "wt.bin", 2_000);
    env.merge("t-200");
    env.set_state(PhaseKind::Done, vec![record("T-200", &wt, "t-200")]);

    let report = env.finish_report(false).unwrap();
    assert!(!wt.exists(), "merged worktree must be removed first");
    assert!(
        !land_check.exists(),
        "phase-land-check must be removed first"
    );
    assert!(
        !env.cleaned(),
        "remaining main cache is below limit so clean must not run"
    );
    assert_eq!(report.data["clean"]["reason"], "under_limit");
    assert_eq!(report.data["clean"]["cache_bytes"], 400);
    assert_eq!(report.data["clean"]["limit_gb"], 0.000001);
    assert_eq!(report.data["clean"]["ran"], false);
    assert!(report.data["clean"].get("cache_bytes_after").is_none());
    assert!(
        report
            .human
            .contains("Build cache kept: 400 B (limit 0.000001 GB)."),
        "{}",
        report.human
    );

    let after_status = env.status_report();
    assert_eq!(after_status.data["build_cache"]["bytes"], 400);
    assert_eq!(after_status.data["build_cache"]["over"], false);
}

#[test]
fn dry_run_leaves_out_removable_worktree_and_land_check_and_says_kept() {
    let env = TestRepo::new();
    env.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = 0.000001\nclean_cmd = \"{CLEAN_CMD}\"\n"
    ));

    write_target_file(env.root(), "debug", "main.bin", 400);
    let land_check = env.root().join("target").join("phase-land-check");
    fs::create_dir_all(&land_check).unwrap();
    fs::write(land_check.join("land.bin"), vec![0u8; 2_000]).unwrap();

    let wt = env.add_worktree("t-201");
    write_target_file(&wt, "debug", "wt.bin", 2_000);
    env.merge("t-201");
    env.set_state(PhaseKind::Done, vec![record("T-201", &wt, "t-201")]);
    let journal_before = env.store.read_journal().unwrap().len();

    let dry = env.finish_report(true).unwrap();
    assert!(wt.is_dir(), "dry run must not remove worktree");
    assert!(
        land_check.is_dir(),
        "dry run must not remove land-check dir"
    );
    assert!(!env.cleaned(), "dry run must not run clean");
    assert!(
        !env.cache_file().exists(),
        "dry run must not store build-cache.json"
    );
    assert_eq!(env.store.read_journal().unwrap().len(), journal_before);
    assert_eq!(dry.data["clean"]["reason"], "under_limit");
    assert_eq!(dry.data["clean"]["cache_bytes"], 400);
    assert_eq!(dry.data["clean"]["limit_gb"], 0.000001);
    assert_eq!(dry.data["clean"]["ran"], false);
    assert!(dry.data["clean"].get("cache_bytes_after").is_none());
    assert!(
        dry.human
            .contains("Build cache would be kept: 400 B (limit 0.000001 GB)")
            && dry.human.contains("would not run"),
        "{}",
        dry.human
    );
}
