//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::cmd::run::changed_list_env;
use phase::state::PhaseKind;
use serde_json::json;
use std::fs;
use support1::*;

/// `count` paths of 62 characters each, all in `gen/`, in sorted order.
fn gen_paths(count: usize) -> Vec<String> {
    (0..count).map(|i| format!("gen/{i:0>54}.txt")).collect()
}

/// Puts the cycle in TEST with T-001 open at start and `start` as the start commit.
fn enter_test_started_at(env: &TestRepo, start: &str) {
    env.set_state(|s| {
        s.phase = PhaseKind::Test;
        s.open_at_start = vec!["T-001".to_owned()];
        s.start_sha = Some(start.to_owned());
    });
}

/// The lines of the file `name` in the repository root, trimmed.
fn read_lines(env: &TestRepo, name: &str) -> Vec<String> {
    fs::read_to_string(env.repo.root().join(name))
        .unwrap_or_default()
        .lines()
        .map(|line| line.trim().to_owned())
        .collect()
}

/// A `test_cmd` that writes the changed-file variables to `flags.txt`, one
/// `NAME=value` line each (`UNSET` when not set). With `copy_lists`, it also copies
/// the two list files to `files.txt` and `since.txt`. It uses no double quotes, so
/// it can sit in the TOML of `phase.toml`.
fn changed_files_probe(copy_lists: bool) -> String {
    let mut cmd = if cfg!(windows) {
        String::from(
            "(if defined PHASE_CHANGED_FILES (echo FILES=%PHASE_CHANGED_FILES%) else (echo FILES=UNSET))> flags.txt \
             & (if defined PHASE_CHANGED_SINCE_LAST_RUN (echo SINCE=%PHASE_CHANGED_SINCE_LAST_RUN%) else (echo SINCE=UNSET))>> flags.txt \
             & (if defined PHASE_CHANGED_FILES_TRUNCATED (echo FILES_TRUNCATED=%PHASE_CHANGED_FILES_TRUNCATED%) else (echo FILES_TRUNCATED=UNSET))>> flags.txt \
             & (if defined PHASE_CHANGED_SINCE_LAST_RUN_TRUNCATED (echo SINCE_TRUNCATED=%PHASE_CHANGED_SINCE_LAST_RUN_TRUNCATED%) else (echo SINCE_TRUNCATED=UNSET))>> flags.txt",
        )
    } else {
        String::from(
            "echo FILES=${PHASE_CHANGED_FILES-UNSET} > flags.txt; \
             echo SINCE=${PHASE_CHANGED_SINCE_LAST_RUN-UNSET} >> flags.txt; \
             echo FILES_TRUNCATED=${PHASE_CHANGED_FILES_TRUNCATED-UNSET} >> flags.txt; \
             echo SINCE_TRUNCATED=${PHASE_CHANGED_SINCE_LAST_RUN_TRUNCATED-UNSET} >> flags.txt",
        )
    };
    if copy_lists {
        if cfg!(windows) {
            cmd.push_str(
                " & type %PHASE_CHANGED_FILES_PATH% > files.txt & type %PHASE_CHANGED_SINCE_LAST_RUN_PATH% > since.txt",
            );
        } else {
            cmd.push_str(
                "; cat $PHASE_CHANGED_FILES_PATH > files.txt; cat $PHASE_CHANGED_SINCE_LAST_RUN_PATH > since.txt",
            );
        }
    }
    cmd
}

#[test]
fn run_test_gives_test_cmd_the_changed_files_of_the_cycle() {
    let env = TestRepo::new();
    env.write_accepted_config(&changed_files_probe(true), "exit 0", "exit 0");
    let start = env.repo.head_sha().unwrap();
    env.commit_file("src/a.txt", "a\n", "add a");
    env.commit_file("src/b.txt", "b\n", "add b");
    enter_test_started_at(&env, &start);
    let wave = FakeWave::passing(0, &[]);

    let report = run_test_report(&env, &wave);

    assert_eq!(
        read_lines(&env, "flags.txt"),
        vec![
            "FILES=src/a.txt src/b.txt",
            "SINCE=src/a.txt src/b.txt",
            "FILES_TRUNCATED=UNSET",
            "SINCE_TRUNCATED=UNSET",
        ]
    );
    assert_eq!(
        read_lines(&env, "files.txt"),
        vec!["src/a.txt", "src/b.txt"]
    );
    // No test run came before, so the files changed since the last run are the cycle's.
    assert_eq!(
        read_lines(&env, "since.txt"),
        vec!["src/a.txt", "src/b.txt"]
    );
    assert_eq!(report.data["changed_files"], json!(2));
}

#[test]
fn run_test_gives_test_cmd_the_files_changed_since_the_last_run() {
    let env = TestRepo::new();
    env.write_accepted_config(&changed_files_probe(true), "exit 0", "exit 0");
    let start = env.repo.head_sha().unwrap();
    env.commit_file("src/a.txt", "a\n", "add a");
    enter_test_started_at(&env, &start);
    let wave = FakeWave::passing(0, &[]);

    run_test_report(&env, &wave);
    assert_eq!(read_lines(&env, "since.txt"), vec!["src/a.txt"]);

    env.commit_file("src/b.txt", "b\n", "add b");
    let report = run_test_report(&env, &wave);

    assert_eq!(
        read_lines(&env, "files.txt"),
        vec!["src/a.txt", "src/b.txt"]
    );
    assert_eq!(read_lines(&env, "since.txt"), vec!["src/b.txt"]);
    assert_eq!(read_lines(&env, "flags.txt")[1], "SINCE=src/b.txt");
    assert_eq!(report.data["changed_files"], json!(2));
}

#[test]
fn run_test_flags_a_list_too_long_for_its_variable_and_still_lists_every_file() {
    let env = TestRepo::new();
    env.write_accepted_config(&changed_files_probe(true), "exit 0", "exit 0");
    let start = env.repo.head_sha().unwrap();
    let names = gen_paths(128);
    env.commit_files(&names, "add 128 files");
    enter_test_started_at(&env, &start);
    let wave = FakeWave::passing(0, &[]);

    let report = run_test_report(&env, &wave);

    // With no earlier run, both lists are the cycle's: 128 paths, over 8000 characters.
    let flags = read_lines(&env, "flags.txt");
    assert!(flags.contains(&"FILES_TRUNCATED=1".to_owned()), "{flags:?}");
    assert!(flags.contains(&"SINCE_TRUNCATED=1".to_owned()), "{flags:?}");
    assert_eq!(read_lines(&env, "files.txt"), names);
    assert_eq!(read_lines(&env, "since.txt"), names);
    assert_eq!(report.data["changed_files"], json!(128));
}

#[test]
fn run_test_sets_no_changed_file_variable_without_a_start_commit() {
    let env = TestRepo::new();
    env.write_accepted_config(&changed_files_probe(false), "exit 0", "exit 0");
    env.commit_file("src/a.txt", "a\n", "add a");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    let report = run_test_report(&env, &wave);

    assert_eq!(
        read_lines(&env, "flags.txt"),
        vec![
            "FILES=UNSET",
            "SINCE=UNSET",
            "FILES_TRUNCATED=UNSET",
            "SINCE_TRUNCATED=UNSET",
        ]
    );
    let run_dir = env.store.phase_dir().join("run");
    assert!(!run_dir.join("changed-files.txt").exists());
    assert!(!run_dir.join("changed-since-last-run.txt").exists());
    assert!(
        report.data.get("changed_files").is_none(),
        "{}",
        report.data
    );
}

#[test]
fn run_test_leaves_clean_ignored_paths_out_of_the_changed_files() {
    let env = TestRepo::new();
    env.write_accepted_toml(&format!(
        "test_cmd = \"{}\"\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\nclean_ignore = [\"TODO.md\"]\n",
        changed_files_probe(true)
    ));
    let start = env.repo.head_sha().unwrap();
    env.commit_file("src/a.txt", "a\n", "add a");
    env.commit_file("TODO.md", "- [ ] T-001\n", "update TODO.md");
    enter_test_started_at(&env, &start);
    let wave = FakeWave::passing(0, &[]);

    let report = run_test_report(&env, &wave);

    assert_eq!(read_lines(&env, "files.txt"), vec!["src/a.txt"]);
    assert_eq!(report.data["changed_files"], json!(1));
}

#[test]
fn changed_list_env_keeps_a_list_of_exactly_8000_characters_and_drops_a_longer_one() {
    // Each path is 62 characters, so 127 of them joined by single spaces are exactly 8000.
    let at_limit = gen_paths(127);
    assert!(at_limit.iter().all(|path| path.len() == 62));
    let (text, truncated) = changed_list_env(&at_limit);
    assert_eq!(text.chars().count(), 8000);
    assert_eq!(text, at_limit.join(" "));
    assert!(!truncated);

    let (text, truncated) = changed_list_env(&gen_paths(128));
    assert_eq!(text, "");
    assert!(truncated);
}
