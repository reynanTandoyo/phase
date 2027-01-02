//! `phase finish` keeps the land check cache while the build cache is within
//! its limit (T-516, GitHub #90).

#[path = "support/finish.rs"]
mod support;

use phase::state::PhaseKind;
use std::fs;
use std::path::PathBuf;
use support::*;

/// A repository in DONE with a 1_000-byte limit (`0` when `limit` is false),
/// `debug` bytes in `target/debug/big.bin` and `land` bytes in the land check
/// cache, of which `tree/` and `tree.index` are a part.
fn setup(limit: bool, clean_cmd: &str, debug: usize, release: usize, land: usize) -> TestRepo {
    let env = TestRepo::new();
    let gb = if limit { "0.000001" } else { "0" };
    env.set_config(&format!(
        "presets = [\"rust\"]\nlive_check_cmd = \"echo live\"\nmax_build_cache_gb = {gb}\nclean_cmd = '{clean_cmd}'\n"
    ));
    env.set_state(PhaseKind::Done, Vec::new());
    write_target_file(env.root(), "debug", "big.bin", debug);
    write_target_file(env.root(), "release", "app.bin", release);
    let cache = cache_dir(&env);
    fs::create_dir_all(cache.join("tree")).unwrap();
    fs::write(cache.join("tree").join("a.rs"), vec![0u8; 10]).unwrap();
    fs::write(cache.join("tree.index"), vec![0u8; 10]).unwrap();
    fs::write(cache.join("land.bin"), vec![0u8; land - 20]).unwrap();
    env
}

fn cache_dir(env: &TestRepo) -> PathBuf {
    env.root().join("target").join("phase-land-check")
}

fn clean_big() -> String {
    remove_file_clean_cmd("target/debug/big.bin")
}

/// Runs a dry run and checks that it changed and stored nothing.
fn dry_run(env: &TestRepo, reason: &str, kept: bool, line: &str) {
    let dry = env.finish_report(true).unwrap();
    assert!(cache_dir(env).join("tree.index").is_file());
    assert!(!env.cleaned());
    assert!(!env.cache_file().exists());
    let cache = &dry.data["land_check_cache"];
    assert_eq!(cache["removed"], false, "{cache}");
    assert_eq!(cache["kept"], kept, "{cache}");
    assert_eq!(cache["reason"], reason, "{cache}");
    assert!(dry.human.contains(line), "{}", dry.human);
}

#[test]
fn below_the_limit_the_folder_stays_with_tree_and_index() {
    let env = setup(true, &clean_big(), 100, 100, 300);
    dry_run(
        &env,
        "under_limit",
        true,
        "Land check cache: would be kept (500 B of 0.000001 GB).",
    );

    let report = env.finish_report(false).unwrap();
    assert!(cache_dir(&env).join("tree").join("a.rs").is_file());
    assert!(cache_dir(&env).join("tree.index").is_file());
    assert!(!env.cleaned());
    assert_eq!(report.data["land_check_cache"]["removed"], false);
    assert_eq!(report.data["land_check_cache"]["kept"], true);
    assert_eq!(report.data["land_check_cache"]["reason"], "under_limit");
    assert!(
        report
            .human
            .contains("Land check cache: kept (500 B of 0.000001 GB)."),
        "{}",
        report.human
    );
}

#[test]
fn a_folder_above_half_of_the_limit_is_removed_first() {
    let env = setup(true, &clean_big(), 300, 100, 900);
    dry_run(&env, "over_limit", false, "would be removed first");

    let report = env.finish_report(false).unwrap();
    assert!(!cache_dir(&env).exists());
    assert!(!env.cleaned(), "the rest is within the limit");
    assert_eq!(report.data["land_check_cache"]["removed"], true);
    assert_eq!(report.data["land_check_cache"]["kept"], false);
    assert_eq!(report.data["land_check_cache"]["reason"], "over_limit");
    assert_eq!(report.data["clean"]["reason"], "under_limit");
    assert_eq!(report.data["clean"]["cache_bytes"], 400);
}

#[test]
fn a_small_folder_stays_when_the_clean_command_is_enough() {
    let env = setup(true, &clean_big(), 900, 100, 300);
    dry_run(
        &env,
        "over_limit",
        false,
        "would be removed if the clean command is not enough",
    );

    let report = env.finish_report(false).unwrap();
    assert!(env.cleaned());
    assert!(cache_dir(&env).join("tree.index").is_file());
    assert_eq!(report.data["land_check_cache"]["kept"], true);
    assert_eq!(report.data["land_check_cache"]["reason"], "over_limit");
    assert_eq!(report.data["clean"]["cache_bytes_after"], 400);
    assert!(
        report
            .human
            .contains("Land check cache: kept (400 B of 0.000001 GB)."),
        "{}",
        report.human
    );
    assert!(!report.human.contains("still above"), "{}", report.human);
}

#[test]
fn a_small_folder_is_removed_when_the_clean_command_is_not_enough() {
    let env = setup(true, &clean_big(), 300, 800, 300);
    dry_run(&env, "over_limit", false, "if the clean command is not");

    let report = env.finish_report(false).unwrap();
    assert!(env.cleaned());
    assert!(!cache_dir(&env).exists());
    assert_eq!(report.data["land_check_cache"]["removed"], true);
    assert_eq!(report.data["clean"]["cache_bytes"], 1_400);
    assert_eq!(report.data["clean"]["cache_bytes_after"], 800);
    assert!(!report.human.contains("still above"), "{}", report.human);
}

#[test]
fn the_warning_uses_the_last_measurement() {
    let env = setup(true, &clean_big(), 300, 1_200, 300);
    let report = env.finish_report(false).unwrap();
    assert!(!cache_dir(&env).exists());
    assert_eq!(report.data["clean"]["cache_bytes_after"], 1_200);
    assert!(
        report
            .human
            .contains("still above the limit after clean: 1.20 KB"),
        "{}",
        report.human
    );
}

#[test]
fn limit_zero_removes_the_folder() {
    let env = setup(false, &clean_big(), 100, 100, 300);
    dry_run(&env, "no_limit", false, "would remove");

    let report = env.finish_report(false).unwrap();
    assert!(!cache_dir(&env).exists());
    assert!(env.cleaned());
    assert_eq!(report.data["land_check_cache"]["removed"], true);
    assert_eq!(report.data["land_check_cache"]["kept"], false);
    assert_eq!(report.data["land_check_cache"]["reason"], "no_limit");
}
