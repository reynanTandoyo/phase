//! Integration tests for `phase run` (`test`, `build`, `live-check`) (T-018).

#[path = "support/run_1.rs"]
mod support1;
#[path = "support/run_2.rs"]
mod support2;

use phase::accepted;
use phase::cli::{RunArgs, RunTarget};
use phase::cmd::run::{output_tail, run as run_cmd, run_with_verifier};
use phase::integrity;
use phase::state::PhaseKind;
use serde_json::json;
use std::fs;
use std::path::Path;
use support1::*;
use support2::*;
use tempfile::TempDir;

// ------------------------------------ failed-run output_tail in journal (T-290)

fn write_toml_config(env: &TestRepo, test_cmd: &str, build_cmd: &str, live_check_cmd: &str) {
    let toml = format!(
        "test_cmd = {}\nbuild_cmd = {}\nlive_check_cmd = {}\n",
        serde_json::to_string(test_cmd).unwrap(),
        serde_json::to_string(build_cmd).unwrap(),
        serde_json::to_string(live_check_cmd).unwrap(),
    );
    accepted::write_accepted_bytes(&env.repo, toml.as_bytes()).unwrap();
}

fn print_file_cmd(path: &Path, exit_code: i32) -> String {
    if cfg!(windows) {
        format!("type \"{}\" & exit /b {exit_code}", path.display())
    } else {
        format!("cat '{}' ; exit {exit_code}", path.display())
    }
}

fn print_stdout_stderr_cmd(out_path: &Path, err_path: &Path, exit_code: i32) -> String {
    if cfg!(windows) {
        format!(
            "type \"{}\" & type \"{}\" 1>&2 & exit /b {exit_code}",
            out_path.display(),
            err_path.display()
        )
    } else {
        format!(
            "cat '{}' ; cat '{}' >&2 ; exit {exit_code}",
            out_path.display(),
            err_path.display()
        )
    }
}

#[test]
fn failed_test_cmd_records_output_tail_and_passes_integrity_check() {
    let env = TestRepo::new();
    let fixtures = TempDir::new().unwrap();
    let out_file = fixtures.path().join("out.txt");
    let err_file = fixtures.path().join("err.txt");
    fs::write(&out_file, "running 3 tests\ntest alpha ... FAILED\n").unwrap();
    fs::write(&err_file, "thread 'alpha' panicked at src/lib.rs:42\n").unwrap();

    let cmd = print_stdout_stderr_cmd(&out_file, &err_file, 101);
    write_toml_config(&env, &cmd, "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    let entry = last_journal_entry(&env, "run_test");
    let tail = entry["details"]["output_tail"]
        .as_str()
        .expect("failed test_cmd must record output_tail");
    assert!(tail.contains("stdout:\n"), "{tail}");
    assert!(tail.contains("test alpha ... FAILED"), "{tail}");
    assert!(tail.contains("\nstderr:\n"), "{tail}");
    assert!(
        tail.contains("thread 'alpha' panicked at src/lib.rs:42"),
        "{tail}"
    );
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn failed_test_stage_records_output_tail_and_passes_integrity_check() {
    let env = TestRepo::new();
    let fixtures = TempDir::new().unwrap();
    let err_file = fixtures.path().join("stage_err.txt");
    fs::write(&err_file, "error[E0308]: mismatched types\n").unwrap();

    let stage_cmd = print_file_cmd(&err_file, 1);
    let toml = format!(
        "test_cmd = \"exit 0\"\nbuild_cmd = \"exit 0\"\nlive_check_cmd = \"exit 0\"\n\n[[test_stages]]\nname = \"lint\"\ncmd = {}\n",
        serde_json::to_string(&stage_cmd).unwrap(),
    );
    accepted::write_accepted_bytes(&env.repo, toml.as_bytes()).unwrap();
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    let entry = last_journal_entry(&env, "run_test");
    assert_eq!(entry["details"]["failed_stage"], json!("lint"));
    let tail = entry["details"]["output_tail"]
        .as_str()
        .expect("failed test stage must record output_tail");
    assert_eq!(tail, "error[E0308]: mismatched types");
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn failed_build_records_output_tail_and_passes_integrity_check() {
    let env = TestRepo::new();
    let fixtures = TempDir::new().unwrap();
    let out_file = fixtures.path().join("build_err.txt");
    fs::write(&out_file, "linking failed: undefined symbol foo\n").unwrap();

    let head = env.repo.head_sha().unwrap();
    let cmd = print_file_cmd(&out_file, 1);
    write_toml_config(&env, "exit 0", &cmd, "exit 0");
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    run_cmd(
        &RunArgs {
            target: RunTarget::Build,
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
    )
    .unwrap_err();

    let entry = last_journal_entry(&env, "build_bounce");
    let tail = entry["details"]["output_tail"]
        .as_str()
        .expect("failed build must record output_tail");
    assert_eq!(tail, "linking failed: undefined symbol foo");
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn failed_live_check_records_output_tail_in_journal_and_json_report() {
    let env = TestRepo::new();
    let fixtures = TempDir::new().unwrap();
    let out_file = fixtures.path().join("live_err.txt");
    fs::write(&out_file, "GET /health -> 503 Service Unavailable\n").unwrap();

    let head = env.repo.head_sha().unwrap();
    let cmd = print_file_cmd(&out_file, 1);
    write_toml_config(&env, "exit 0", "exit 0", &cmd);
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, "exit 0"));
    });

    let report = run_cmd(&live_check_run(), &env.ctx()).unwrap();
    assert_eq!(
        report.data["output_tail"],
        json!("GET /health -> 503 Service Unavailable")
    );

    let entry = last_journal_entry(&env, "run_live_check");
    assert_eq!(
        entry["details"]["output_tail"],
        json!("GET /health -> 503 Service Unavailable")
    );
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn passed_runs_do_not_record_output_tail() {
    let env = TestRepo::new();
    let fixtures = TempDir::new().unwrap();
    let out_file = fixtures.path().join("ok.txt");
    fs::write(&out_file, "everything looks good\n").unwrap();

    let ok_cmd = print_file_cmd(&out_file, 0);
    write_toml_config(&env, &ok_cmd, &ok_cmd, &ok_cmd);

    // Passed test run.
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);
    run_test_report(&env, &wave);
    assert!(
        last_journal_entry(&env, "run_test")["details"]
            .get("output_tail")
            .is_none()
    );

    // Passed build run.
    let head = env.repo.head_sha().unwrap();
    env.set_state(|s| {
        s.phase = PhaseKind::Build;
        s.test_stamp = Some(pass_stamp(&head, &ok_cmd));
    });
    run_cmd(
        &RunArgs {
            target: RunTarget::Build,
            no_wait: false,
            priority: None,
        },
        &env.ctx(),
    )
    .unwrap();
    assert!(
        last_journal_entry(&env, "run_build")["details"]
            .get("output_tail")
            .is_none()
    );

    // Passed live check run.
    env.set_state(|s| {
        s.phase = PhaseKind::LiveTest;
        s.build_stamp = Some(pass_stamp(&head, &ok_cmd));
    });
    let report = run_cmd(&live_check_run(), &env.ctx()).unwrap();
    assert!(report.data.get("output_tail").is_none());
    assert!(
        last_journal_entry(&env, "run_live_check")["details"]
            .get("output_tail")
            .is_none()
    );
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn output_tail_cuts_long_output_at_front_by_lines_and_characters() {
    // More than 30 non-empty lines with blank lines mixed in.
    let mut many_lines = String::new();
    for i in 1..=45 {
        many_lines.push_str(&format!("line-{i:02}\n\n"));
    }
    let tail = output_tail(&many_lines, "").unwrap();
    let lines: Vec<&str> = tail.lines().collect();
    assert_eq!(lines.len(), 30);
    assert_eq!(lines.first(), Some(&"line-16"));
    assert_eq!(lines.last(), Some(&"line-45"));

    // More than 3000 characters: cut at the front, keeping the end.
    let long_line = format!("{}TAIL-END", "x".repeat(4000));
    let tail = output_tail(&long_line, "").unwrap();
    assert_eq!(tail.chars().count(), 3000);
    assert!(tail.ends_with("TAIL-END"));

    // Both stdout and stderr captured apart: keeps the end of each within both limits.
    let big_out = (1..=40)
        .map(|i| format!("out-{i:02}-{}", "a".repeat(200)))
        .collect::<Vec<_>>()
        .join("\n");
    let big_err = (1..=40)
        .map(|i| format!("err-{i:02}-{}", "b".repeat(200)))
        .collect::<Vec<_>>()
        .join("\n");
    let both = output_tail(&big_out, &big_err).unwrap();
    assert!(both.lines().count() <= 30, "{}", both.lines().count());
    assert!(both.chars().count() <= 3000, "{}", both.chars().count());
    assert!(both.contains("stdout:\n"), "{both}");
    assert!(both.contains("\nstderr:\n"), "{both}");
    assert!(both.contains("out-40-"), "{both}");
    assert!(both.contains("err-40-"), "{both}");
}

#[test]
fn output_tail_strips_ansi_colour_codes() {
    let env = TestRepo::new();
    let fixtures = TempDir::new().unwrap();
    let color_file = fixtures.path().join("color.txt");
    fs::write(
        &color_file,
        "\x1b[31merror\x1b[0m: \x1b[1;33massertion failed\x1b[0m\n\x1b[32m   \x1b[0m\n\x1b]8;;https://example.com\x1b\\details\x1b]8;;\x1b\\\n",
    )
    .unwrap();

    let cmd = print_file_cmd(&color_file, 1);
    write_toml_config(&env, &cmd, "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    let entry = last_journal_entry(&env, "run_test");
    let tail = entry["details"]["output_tail"]
        .as_str()
        .expect("failed run must record output_tail");
    assert_eq!(tail, "error: assertion failed\ndetails");
    assert!(!tail.contains('\x1b'));
    assert!(integrity::verify(&env.store).is_ok());
}

#[test]
fn output_tail_handles_non_utf8_bytes_and_passes_integrity_check() {
    let env = TestRepo::new();
    let fixtures = TempDir::new().unwrap();
    let raw_file = fixtures.path().join("non_utf8.bin");
    fs::write(&raw_file, b"before \xff\xfe after\n").unwrap();

    let cmd = print_file_cmd(&raw_file, 1);
    write_toml_config(&env, &cmd, "exit 0", "exit 0");
    env.enter_test_with_cycle_task();
    let wave = FakeWave::passing(0, &[]);

    run_with_verifier(&run_test_args(), &env.ctx(), &wave).unwrap_err();

    let entry = last_journal_entry(&env, "run_test");
    let tail = entry["details"]["output_tail"]
        .as_str()
        .expect("failed run with non-UTF-8 output must still record output_tail");
    assert!(tail.contains("before "), "{tail}");
    assert!(tail.contains(" after"), "{tail}");
    assert!(integrity::verify(&env.store).is_ok());
}
